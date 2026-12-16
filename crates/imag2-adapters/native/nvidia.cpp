// Windows x64, NVIDIA Video Codec SDK. One call owns one synchronous still-image
// session. Rust owns the input/output storage and container validation.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <ffnvcodec/dynlink_cuda.h>
#include <ffnvcodec/dynlink_nvcuvid.h>
#include <ffnvcodec/nvEncodeAPI.h>
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>
#include "transcode.h"
#include "geometry_ptx.h"
#include "variance_ptx.h"

extern "C" IMAGE_DOS_HEADER __ImageBase;

namespace {
using Byte = unsigned char;

void require(bool condition, const char* message) {
    if (!condition) throw std::runtime_error(message);
}

void check(int status, const char* action) {
    if (status != 0) throw std::runtime_error(std::string(action) + " failed (status " +
                                               std::to_string(status) + ")");
}

// Keep successfully loaded driver modules resident, independently and lazily.
HMODULE system_dll(const char* name) {
    auto dll = LoadLibraryExA(name, nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!dll) throw std::runtime_error(std::string("cannot load system ") + name +
                                        " (Win32 " + std::to_string(GetLastError()) + ")");
    return dll;
}

template<class T> T* symbol(HMODULE dll, const char* name) {
    auto ptr = GetProcAddress(dll, name);
    if (!ptr) throw std::runtime_error(std::string("missing NVIDIA driver function ") + name);
    T* fn;
    static_assert(sizeof(fn) == sizeof(ptr));
    std::memcpy(&fn, &ptr, sizeof(fn));
    return fn;
}

template<class F> struct Finally {
    F release;
    ~Finally() { release(); }
};
template<class F> Finally(F) -> Finally<F>;

// Each in-flight call owns one driver reference, even when calls overlap.
// Keep at most one idle reference so the last release doesn't reset GPU 0
// between frames. No codec session, buffer or thread binding is cached.
struct PrimaryContext {
    tcuDevicePrimaryCtxRelease* release;
    CUdevice gpu{};
    CUcontext handle = nullptr;

    explicit PrimaryContext(HMODULE cuda)
        : release(symbol<tcuDevicePrimaryCtxRelease>(cuda, "cuDevicePrimaryCtxRelease_v2")) {
        auto init = symbol<tcuInit>(cuda, "cuInit");
        auto get_device = symbol<tcuDeviceGet>(cuda, "cuDeviceGet");
        auto retain = symbol<tcuDevicePrimaryCtxRetain>(cuda, "cuDevicePrimaryCtxRetain");
        check(init(0), "cuInit");
        check(get_device(&gpu, 0), "cuDeviceGet GPU 0");
        check(retain(&handle, gpu), "cuDevicePrimaryCtxRetain");
    }
    PrimaryContext(const PrimaryContext&) = delete;
    PrimaryContext& operator=(const PrimaryContext&) = delete;
    ~PrimaryContext() { release(gpu); }
};

std::atomic<PrimaryContext*> idle{nullptr};

void release_idle() noexcept {
    delete idle.exchange(nullptr);
}

struct Frame {
    bool hevc;
    int width, height, depth;
    const Byte* input;
    size_t input_len;
    Byte* output;
    size_t capacity;
    int quantization = Standard;
    bool monochrome = false;
    bool full_range = false;

    size_t row() const { return width * (depth == 10 ? 2u : 1u); }
    size_t uv_row() const { return ((width + 1) & ~1) * (depth == 10 ? 2u : 1u); }
    size_t bytes() const { return row() * height + uv_row() * ((height + 1) / 2); }
};

void configure(NV_ENC_CONFIG& config, const Frame& frame, int quality) {
    config.gopLength = 1;
    config.frameIntervalP = 1;
    if (frame.monochrome) config.monoChromeEncoding = 1;
    const unsigned loss = 100 - quality;
    const unsigned qp = frame.hevc ? 1 + (loss * 50 + 49) / 99 : 1 + 2 * loss;
    // Presets can enable lookahead and multipass. A single image needs neither.
    auto& rc = config.rcParams;
    rc = {};
    rc.version = NV_ENC_RC_PARAMS_VER;
    rc.rateControlMode = NV_ENC_PARAMS_RC_CONSTQP;
    rc.constQP = {qp, qp, qp};
    if (frame.quantization == Iq) {
        rc.enableAQ = 1;
        rc.aqStrength = 4;
    } else if (frame.quantization == IqPlus) {
        rc.qpMapMode = NV_ENC_QP_MAP_DELTA;
    }
    const auto depth = frame.depth == 10 ? NV_ENC_BIT_DEPTH_10 : NV_ENC_BIT_DEPTH_8;
    if (frame.hevc) {
        config.profileGUID = frame.depth == 10 ? NV_ENC_HEVC_PROFILE_MAIN10_GUID
                                               : NV_ENC_HEVC_PROFILE_MAIN_GUID;
        auto& h = config.encodeCodecConfig.hevcConfig;
        if (frame.quantization != Standard) h.tfLevel = NV_ENC_TEMPORAL_FILTER_LEVEL_0;
        h.inputBitDepth = h.outputBitDepth = depth;
        h.chromaFormatIDC = 1;
        h.idrPeriod = 1;
        h.repeatSPSPPS = 1;
        auto& vui = h.hevcVUIParameters;
        vui.videoSignalTypePresentFlag = 1;
        vui.videoFormat = NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
        vui.videoFullRangeFlag = (frame.monochrome || frame.full_range) ? 1 : 0;
        vui.colourDescriptionPresentFlag = 1;
        vui.colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
        vui.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_SRGB;
        vui.colourMatrix = NV_ENC_VUI_MATRIX_COEFFS_BT709;
    } else {
        config.profileGUID = NV_ENC_AV1_PROFILE_MAIN_GUID;
        auto& a = config.encodeCodecConfig.av1Config;
        if (frame.quantization != Standard) a.tfLevel = NV_ENC_TEMPORAL_FILTER_LEVEL_0;
        a.inputBitDepth = a.outputBitDepth = depth;
        a.chromaFormatIDC = 1;
        a.idrPeriod = 1;
        a.repeatSeqHdr = 1;
        a.colorPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
        a.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_SRGB;
        a.matrixCoefficients = NV_ENC_VUI_MATRIX_COEFFS_BT709;
        a.colorRange = frame.monochrome ? 1 : 0;
    }
}

struct DeviceFrame {
    CUdeviceptr data;
    unsigned pitch;
};

void device_variance(DeviceFrame src, int w, int h, int bytes, std::vector<uint32_t>& tiles) {
    static auto cuda = system_dll("nvcuda.dll");
    static auto load = symbol<tcuModuleLoadData>(cuda, "cuModuleLoadData");
    static auto unload = symbol<tcuModuleUnload>(cuda, "cuModuleUnload");
    static auto get = symbol<tcuModuleGetFunction>(cuda, "cuModuleGetFunction");
    static auto launch = symbol<tcuLaunchKernel>(cuda, "cuLaunchKernel");
    static auto alloc = symbol<tcuMemAlloc_v2>(cuda, "cuMemAlloc_v2");
    static auto free_device = symbol<tcuMemFree_v2>(cuda, "cuMemFree_v2");
    static auto copy = symbol<tcuMemcpyDtoH_v2>(cuda, "cuMemcpyDtoH_v2");
    require(src.pitch >= unsigned(w * bytes) && !(src.pitch & 3) && src.pitch <= UINT32_MAX / h,
            "invalid IQ+ CUDA pitch");
    CUmodule module{};
    check(load(&module, variance_ptx), "cuModuleLoadData IQ+");
    Finally cleanup{[&] { unload(module); }};
    CUfunction kernel{};
    check(get(&kernel, module, "variance8"), "cuModuleGetFunction IQ+");
    CUdeviceptr data{};
    const size_t size = tiles.size() * sizeof(uint32_t);
    check(alloc(&data, size), "cuMemAlloc IQ+");
    Finally release{[&] { free_device(data); }};
    void* args[] = {&src.data, &data, &src.pitch, &w, &h, &bytes};
    check(launch(kernel, (w + 127) / 128, (h + 63) / 64, 1, 16, 8, 1, 0, nullptr, args, nullptr),
          "cuLaunchKernel IQ+");
    // Synchronous copy in the same default stream. The frame stays on device.
    check(copy(tiles.data(), data, size), "cuMemcpyDtoH IQ+ variance");
}

std::vector<int8_t> delta_map(const Frame& f, DeviceFrame device) {
    const int w = f.width, h = f.height, bytes = f.depth == 10 ? 2 : 1;
    const int cols = (w + 7) / 8, rows = (h + 7) / 8;
    std::vector<uint32_t> tiles(cols * rows);
    if (device.data) {
        device_variance(device, w, h, bytes, tiles);
    } else {
        for (int y = 0; y < h; y += 8) for (int x = 0; x < w; x += 8) {
            uint32_t sum = 0, squares = 0, n = 0;
            for (int j = y; j < std::min(y + 8, h); ++j) {
                auto p = f.input + j * f.row() + x * bytes;
                for (int i = x; i < std::min(x + 8, w); ++i, p += bytes) {
                    const uint32_t value = bytes == 1 ? p[0] : ((p[1] << 8) | p[0]) >> 6;
                    sum += value;
                    squares += value * value;
                    ++n;
                }
            }
            tiles[(y / 8) * cols + x / 8] = n * squares - sum * sum;
        }
    }
    // NVENC consumes one delta per 32x32 HEVC CTB or 64x64 AV1 superblock.
    // Each entry averages log(1 + stddev) in 8-bit units over visible tiles.
    const int side = f.hevc ? 4 : 8; // 8x8 tiles along each side
    std::vector<float> activity;
    activity.reserve(((cols + side - 1) / side) * ((rows + side - 1) / side));
    double sum = 0, squares = 0;
    for (int y = 0; y < rows; y += side) for (int x = 0; x < cols; x += side) {
        double total = 0;
        int count = 0;
        for (int j = y; j < std::min(y + side, rows); ++j) {
            for (int i = x; i < std::min(x + side, cols); ++i) {
                const int n = std::min(8, h - j * 8) * std::min(8, w - i * 8);
                total += std::log1p(std::sqrt(double(tiles[j * cols + i])) / (n * (bytes == 1 ? 1 : 4)));
                ++count;
            }
        }
        const float a = float(total / count);
        activity.push_back(a);
        sum += a;
        squares += double(a) * a;
    }
    const double mean = sum / activity.size();
    const double scale = std::sqrt(std::max(0.16, squares / activity.size() - mean * mean));
    std::vector<int8_t> map(activity.size());
    for (size_t i = 0; i < map.size(); ++i) {
        const double z = (activity[i] - mean) / scale;
        // HEVC QP steps are coarser. Leave typical blocks alone and move
        // only the flatter and busier tails by one step in either direction.
        if (f.hevc) map[i] = int8_t((z >= 0.75) - (z <= -0.75));
        else map[i] = int8_t(std::round(5 * std::clamp(z, -1.5, 1.5)));
    }
    return map;
}

size_t encode_frame(CUcontext context, const Frame& frame, int quality, int speed,
                    DeviceFrame device = {}) {
    // Keep the map alive through EOS, bitstream unlock and encoder teardown.
    std::vector<int8_t> map;
    if (frame.quantization == IqPlus) map = delta_map(frame, device);
    static auto dll = system_dll("nvEncodeAPI64.dll");
    auto version = symbol<decltype(NvEncodeAPIGetMaxSupportedVersion)>(dll, "NvEncodeAPIGetMaxSupportedVersion");
    uint32_t supported = 0;
    check(version(&supported), "NvEncodeAPIGetMaxSupportedVersion");
    require(supported >= ((NVENCAPI_MAJOR_VERSION << 4) | NVENCAPI_MINOR_VERSION),
            "NVENC API 13.1 requires NVIDIA driver 610.0 or later");
    NV_ENCODE_API_FUNCTION_LIST api{};
    api.version = NV_ENCODE_API_FUNCTION_LIST_VER;
    auto create = symbol<decltype(NvEncodeAPICreateInstance)>(dll, "NvEncodeAPICreateInstance");
    check(create(&api), "NvEncodeAPICreateInstance");
    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS open{};
    open.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
    open.deviceType = NV_ENC_DEVICE_TYPE_CUDA;
    open.device = context;
    open.apiVersion = NVENCAPI_VERSION;
    void* encoder = nullptr;
    check(api.nvEncOpenEncodeSessionEx(&open, &encoder), "nvEncOpenEncodeSessionEx");
    Finally close{[&] { api.nvEncDestroyEncoder(encoder); }};

    NV_ENC_INITIALIZE_PARAMS init{};
    init.version = NV_ENC_INITIALIZE_PARAMS_VER;
    init.encodeGUID = frame.hevc ? NV_ENC_CODEC_HEVC_GUID : NV_ENC_CODEC_AV1_GUID;
    init.presetGUID = speed == 1 ? NV_ENC_PRESET_P1_GUID :
                      speed == 4 ? NV_ENC_PRESET_P4_GUID : NV_ENC_PRESET_P7_GUID;
    init.tuningInfo = NV_ENC_TUNING_INFO_HIGH_QUALITY;
    init.encodeWidth = init.darWidth = frame.width;
    init.encodeHeight = init.darHeight = frame.height;
    init.frameRateNum = init.frameRateDen = 1;
    init.enablePTD = 1;
    NV_ENC_PRESET_CONFIG preset{};
    preset.version = NV_ENC_PRESET_CONFIG_VER;
    preset.presetCfg.version = NV_ENC_CONFIG_VER;
    check(api.nvEncGetEncodePresetConfigEx(encoder, init.encodeGUID, init.presetGUID,
                                          init.tuningInfo, &preset), "nvEncGetEncodePresetConfigEx");
    configure(preset.presetCfg, frame, quality);
    init.encodeConfig = &preset.presetCfg;
    check(api.nvEncInitializeEncoder(encoder, &init), "nvEncInitializeEncoder");

    NV_ENC_CREATE_INPUT_BUFFER input{};
    input.version = NV_ENC_CREATE_INPUT_BUFFER_VER;
    input.width = frame.width;
    input.height = frame.height;
    input.bufferFmt = frame.depth == 10 ? NV_ENC_BUFFER_FORMAT_YUV420_10BIT : NV_ENC_BUFFER_FORMAT_NV12;
    NV_ENC_REGISTER_RESOURCE reg{};
    NV_ENC_MAP_INPUT_RESOURCE mapped{};
    Finally free_input{[&] {
        if (mapped.mappedResource) api.nvEncUnmapInputResource(encoder, mapped.mappedResource);
        if (reg.registeredResource) api.nvEncUnregisterResource(encoder, reg.registeredResource);
        if (input.inputBuffer) api.nvEncDestroyInputBuffer(encoder, input.inputBuffer);
    }};
    unsigned pitch = device.pitch;
    if (device.data) {
        require(pitch >= frame.row() && !(pitch & 3), "invalid CUDA input pitch");
        reg.version = NV_ENC_REGISTER_RESOURCE_VER;
        reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR;
        reg.resourceToRegister = reinterpret_cast<void*>(device.data);
        reg.width = input.width;
        reg.height = input.height;
        reg.pitch = pitch;
        reg.bufferFormat = input.bufferFmt;
        reg.bufferUsage = NV_ENC_INPUT_IMAGE;
        check(api.nvEncRegisterResource(encoder, &reg), "nvEncRegisterResource CUDA");
        mapped.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
        mapped.registeredResource = reg.registeredResource;
        check(api.nvEncMapInputResource(encoder, &mapped), "nvEncMapInputResource CUDA");
        require(mapped.mappedResource && mapped.mappedBufferFmt == input.bufferFmt,
                "unexpected NVENC CUDA mapping");
    } else {
        check(api.nvEncCreateInputBuffer(encoder, &input), "nvEncCreateInputBuffer");
        NV_ENC_LOCK_INPUT_BUFFER lock{};
        lock.version = NV_ENC_LOCK_INPUT_BUFFER_VER;
        lock.inputBuffer = input.inputBuffer;
        check(api.nvEncLockInputBuffer(encoder, &lock), "nvEncLockInputBuffer");
        const size_t row = frame.row();
        auto* dst = static_cast<Byte*>(lock.bufferDataPtr);
        pitch = lock.pitch;
        const bool valid = dst && pitch >= row;
        if (valid) {
            for (int y = 0; y < frame.height * 3 / 2; ++y)
                std::memcpy(dst + size_t(y) * pitch, frame.input + y * row, row);
        }
        check(api.nvEncUnlockInputBuffer(encoder, input.inputBuffer), "nvEncUnlockInputBuffer");
        require(valid, "invalid NVENC input surface");
    }

    NV_ENC_CREATE_BITSTREAM_BUFFER stream{};
    stream.version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER;
    check(api.nvEncCreateBitstreamBuffer(encoder, &stream), "nvEncCreateBitstreamBuffer");
    Finally free_stream{[&] { api.nvEncDestroyBitstreamBuffer(encoder, stream.bitstreamBuffer); }};
    NV_ENC_PIC_PARAMS pic{};
    pic.version = NV_ENC_PIC_PARAMS_VER;
    pic.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
    pic.inputWidth = input.width;
    pic.inputHeight = input.height;
    pic.inputPitch = pitch;
    pic.bufferFmt = input.bufferFmt;
    pic.inputBuffer = device.data ? mapped.mappedResource : input.inputBuffer;
    pic.outputBitstream = stream.bitstreamBuffer;
    pic.encodePicFlags = NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS;
    if (!map.empty()) {
        pic.qpDeltaMap = map.data();
        pic.qpDeltaMapSize = uint32_t(map.size());
    }
    auto result = api.nvEncEncodePicture(encoder, &pic);
    if (result != NV_ENC_ERR_NEED_MORE_INPUT) check(result, "nvEncEncodePicture");
    NV_ENC_PIC_PARAMS eos{};
    eos.version = NV_ENC_PIC_PARAMS_VER;
    eos.encodePicFlags = NV_ENC_PIC_FLAG_EOS;
    check(api.nvEncEncodePicture(encoder, &eos), "nvEncEncodePicture EOS");
    NV_ENC_LOCK_BITSTREAM bits{};
    bits.version = NV_ENC_LOCK_BITSTREAM_VER;
    bits.outputBitstream = stream.bitstreamBuffer;
    check(api.nvEncLockBitstream(encoder, &bits), "nvEncLockBitstream");
    Finally unlock{[&] { api.nvEncUnlockBitstream(encoder, bits.outputBitstream); }};
    require(bits.pictureType == NV_ENC_PIC_TYPE_IDR || bits.pictureType == NV_ENC_PIC_TYPE_I,
            "NVENC did not produce an intra frame");
    require(bits.bitstreamBufferPtr && bits.bitstreamSizeInBytes && bits.bitstreamSizeInBytes <= frame.capacity,
            "empty or oversized NVENC bitstream");
    std::memcpy(frame.output, bits.bitstreamBufferPtr, bits.bitstreamSizeInBytes);
    return bits.bitstreamSizeInBytes;
}

// The CUVID parser calls these synchronously. No exceptions may cross its ABI.
struct Decoder {
    const Frame& frame;
    cudaVideoCodec codec;
    tcuvidCreateDecoder* create;
    tcuvidDecodePicture* decode;
    CUvideodecoder handle = nullptr;
    int index = -1;
    bool displayed = false;
    const char* error = nullptr;
    CUresult status = CUDA_SUCCESS;

    int fail(const char* message) { error = message; return 0; }

    static int CUDAAPI sequence(void* opaque, CUVIDEOFORMAT* fmt) noexcept {
        auto& self = *static_cast<Decoder*>(opaque);
        const Frame& f = self.frame;
        const auto& area = fmt->display_area;
        if (self.handle || fmt->codec != self.codec || !fmt->progressive_sequence ||
            fmt->chroma_format != cudaVideoChromaFormat_420 ||
            fmt->bit_depth_luma_minus8 != f.depth - 8 || fmt->bit_depth_chroma_minus8 != f.depth - 8 ||
            area.left || area.top || area.right != f.width || area.bottom != f.height ||
            fmt->coded_width < unsigned(f.width) || fmt->coded_height < unsigned(f.height) ||
            fmt->coded_width > unsigned((f.width + 127) & ~127) ||
            fmt->coded_height > unsigned((f.height + 127) & ~127) ||
            !fmt->min_num_decode_surfaces || fmt->min_num_decode_surfaces > 20)
            return self.fail("NVDEC sequence differs from expected single progressive 4:2:0 image");
        CUVIDDECODECREATEINFO info{};
        info.CodecType = fmt->codec;
        info.ChromaFormat = fmt->chroma_format;
        info.bitDepthMinus8 = fmt->bit_depth_luma_minus8;
        info.ulCreationFlags = cudaVideoCreate_PreferCUVID;
        info.ulWidth = fmt->coded_width;
        info.ulHeight = fmt->coded_height;
        info.ulNumDecodeSurfaces = fmt->min_num_decode_surfaces;
        info.ulNumOutputSurfaces = 1;
        info.OutputFormat = f.depth == 10 ? cudaVideoSurfaceFormat_P016 : cudaVideoSurfaceFormat_NV12;
        info.DeinterlaceMode = cudaVideoDeinterlaceMode_Weave;
        // NVDEC requires even output surfaces. Copy only visible rows/columns below.
        info.ulTargetWidth = (f.width + 1) & ~1;
        info.ulTargetHeight = (f.height + 1) & ~1;
        info.display_area.right = static_cast<short>(info.ulTargetWidth);
        info.display_area.bottom = static_cast<short>(info.ulTargetHeight);
        self.status = self.create(&self.handle, &info);
        if (self.status != CUDA_SUCCESS) return self.fail("cuvidCreateDecoder");
        return fmt->min_num_decode_surfaces;
    }

    static int CUDAAPI picture(void* opaque, CUVIDPICPARAMS* pic) noexcept {
        auto& self = *static_cast<Decoder*>(opaque);
        if (!self.handle || self.index >= 0 || pic->CurrPicIdx < 0 || pic->field_pic_flag || !pic->intra_pic_flag)
            return self.fail("expected one NVDEC intra picture");
        self.index = pic->CurrPicIdx;
        self.status = self.decode(self.handle, pic);
        if (self.status != CUDA_SUCCESS) return self.fail("cuvidDecodePicture");
        return 1;
    }

    static int CUDAAPI display(void* opaque, CUVIDPARSERDISPINFO* pic) noexcept {
        auto& self = *static_cast<Decoder*>(opaque);
        if (!pic || !pic->progressive_frame || self.displayed || self.index < 0 || pic->picture_index != self.index)
            return self.fail("expected one NVDEC display frame");
        self.displayed = true;
        return 1;
    }
};

void validate_transform(const Transcode& t) {
    require((t.src_hevc == 0 || t.src_hevc == 1) && (t.dst_hevc == 0 || t.dst_hevc == 1) &&
            t.width >= 256 && t.width <= 8192 && t.height >= 256 && t.height <= 8192 &&
            t.out_w >= 256 && t.out_w <= 8192 && t.out_h >= 256 && t.out_h <= 8192 &&
            !((t.width | t.height | t.out_w | t.out_h) & 1) && t.quality >= 1 && t.quality <= 100 &&
            (t.speed == 1 || t.speed == 4 || t.speed == 7), "invalid CUDA transcode parameters");
    for (int d : {t.xx, t.xy, t.yx, t.yy}) require(d >= -1 && d <= 1, "invalid CUDA step");
    require(t.xx*t.xx + t.xy*t.xy == 1 && t.yx*t.yx + t.yy*t.yy == 1 &&
            t.xx*t.yx + t.xy*t.yy == 0, "non-orthogonal CUDA transform");
    auto axis = [&](int start, int du, int dv, int limit) {
        require(start >= 0 && start < limit && (start & 1) == (du + dv < 0),
                "invalid CUDA chroma origin");
        int last = start + du * (t.out_w - 1) + dv * (t.out_h - 1);
        require(last >= 0 && last < limit, "CUDA transform outside decoded image");
    };
    axis(t.x, t.xx, t.xy, t.width);
    axis(t.y, t.yx, t.yy, t.height);
}

void orient(HMODULE cuda, DeviceFrame src, DeviceFrame dst, const Transcode& t) {
    static auto load = symbol<tcuModuleLoadData>(cuda, "cuModuleLoadData");
    static auto unload = symbol<tcuModuleUnload>(cuda, "cuModuleUnload");
    static auto get = symbol<tcuModuleGetFunction>(cuda, "cuModuleGetFunction");
    static auto launch = symbol<tcuLaunchKernel>(cuda, "cuLaunchKernel");
    static auto sync = symbol<tcuStreamSynchronize>(cuda, "cuStreamSynchronize");
    CUmodule module{};
    check(load(&module, geometry_ptx), "cuModuleLoadData orient");
    Finally cleanup{[&] { unload(module); }};
    CUfunction kernel{};
    check(get(&kernel, module, "orient"), "cuModuleGetFunction orient");
    // Bound every signed 32-bit kernel offset. NVDEC supplies a padded pitch.
    require(src.pitch <= INT32_MAX / (t.height * 3 / 2) && !(src.pitch & 3) &&
            dst.pitch <= INT32_MAX / (t.out_h * 3 / 2), "invalid CUDA plane stride");
    for (int scale : {1, 2}) {
        int n = scale * (t.depth == 10 ? 2 : 1);
        int w = t.out_w / scale, h = t.out_h / scale;
        int du = t.xx * n + t.yx * int(src.pitch), dv = t.xy * n + t.yy * int(src.pitch);
        auto in = src.data + (t.y / scale + (scale == 2 ? t.height : 0)) * src.pitch + (t.x / scale) * n;
        auto out = dst.data + (scale == 2 ? t.out_h * dst.pitch : 0);
        void* args[] = {&in, &out, &du, &dv, &dst.pitch, &w, &h, &n};
        check(launch(kernel, (w + 31) / 32, (h + 7) / 8, 1, 32, 8, 1, 0, nullptr, args, nullptr),
              "cuLaunchKernel orient");
        check(sync(nullptr), "cuStreamSynchronize orient");
    }
}

size_t transcode(HMODULE cuda, CUcontext context, const Frame& frame, DeviceFrame src, const Transcode& t) {
    Frame target{t.dst_hevc != 0, t.out_w, t.out_h, t.depth, nullptr, 0, frame.output, frame.capacity, t.quantization};
    if (t.xx == 1 && t.yy == 1 && t.out_w == t.width && t.out_h == t.height)
        return encode_frame(context, target, t.quality, t.speed, src);

    static auto alloc = symbol<tcuMemAllocPitch_v2>(cuda, "cuMemAllocPitch_v2");
    static auto free_device = symbol<tcuMemFree_v2>(cuda, "cuMemFree_v2");
    CUdeviceptr data{};
    size_t pitch{};
    check(alloc(&data, &pitch, target.row(), t.out_h * 3 / 2, 16), "cuMemAllocPitch orient");
    Finally cleanup{[&] { free_device(data); }};
    require(pitch >= target.row() && pitch <= UINT32_MAX, "unexpected CUDA pitch");
    DeviceFrame dst{data, unsigned(pitch)};
    orient(cuda, src, dst, t);
    return encode_frame(context, target, t.quality, t.speed, dst);
}

size_t decode_frame(HMODULE cuda, CUcontext context, const Frame& frame, const Transcode* transform) {
    static auto dll = system_dll("nvcuvid.dll");
    auto make_parser = symbol<tcuvidCreateVideoParser>(dll, "cuvidCreateVideoParser");
    auto parse = symbol<tcuvidParseVideoData>(dll, "cuvidParseVideoData");
    auto destroy_parser = symbol<tcuvidDestroyVideoParser>(dll, "cuvidDestroyVideoParser");
    auto destroy = symbol<tcuvidDestroyDecoder>(dll, "cuvidDestroyDecoder");
    auto map = symbol<tcuvidMapVideoFrame64>(dll, "cuvidMapVideoFrame64");
    auto unmap = symbol<tcuvidUnmapVideoFrame64>(dll, "cuvidUnmapVideoFrame64");
    auto status = symbol<tcuvidGetDecodeStatus>(dll, "cuvidGetDecodeStatus");
    auto copy = symbol<tcuMemcpy2D_v2>(cuda, "cuMemcpy2D_v2");
    Decoder decoder{frame, frame.hevc ? cudaVideoCodec_HEVC : cudaVideoCodec_AV1,
                    symbol<tcuvidCreateDecoder>(dll, "cuvidCreateDecoder"),
                    symbol<tcuvidDecodePicture>(dll, "cuvidDecodePicture")};
    Finally close{[&] { if (decoder.handle) destroy(decoder.handle); }};
    CUVIDPARSERPARAMS params{};
    params.CodecType = decoder.codec;
    params.ulMaxNumDecodeSurfaces = 1; // overridden by sequence callback
    params.pUserData = &decoder;
    params.pfnSequenceCallback = Decoder::sequence;
    params.pfnDecodePicture = Decoder::picture;
    params.pfnDisplayPicture = Decoder::display;
    CUvideoparser parser = nullptr;
    check(make_parser(&parser, &params), "cuvidCreateVideoParser");
    Finally free_parser{[&] { destroy_parser(parser); }};
    CUVIDSOURCEDATAPACKET packet{};
    packet.payload = frame.input;
    packet.payload_size = static_cast<tcu_ulong>(frame.input_len);
    packet.flags = CUVID_PKT_ENDOFSTREAM;
    auto result = parse(parser, &packet);
    if (decoder.error) {
        check(decoder.status, decoder.error);
        throw std::runtime_error(decoder.error);
    }
    check(result, "cuvidParseVideoData");
    require(decoder.displayed, "NVDEC did not display an image");
    CUVIDPROCPARAMS processing{};
    processing.progressive_frame = 1;
    CUdeviceptr surface = 0;
    unsigned pitch = 0;
    check(map(decoder.handle, decoder.index, &surface, &pitch, &processing), "cuvidMapVideoFrame64");
    Finally release{[&] { unmap(decoder.handle, surface); }};
    require(surface && pitch >= frame.uv_row(), "invalid NVDEC output surface");
    CUVIDGETDECODESTATUS state{};
    check(status(decoder.handle, decoder.index, &state), "cuvidGetDecodeStatus");
    require(state.decodeStatus == cuvidDecodeStatus_Success, "NVDEC picture corrupt or incomplete");
    // Keep the NVDEC mapping alive until the encoder releases its CUDA resource.
    if (transform) return transcode(cuda, context, frame, {surface, pitch}, *transform);
    CUDA_MEMCPY2D plane{};
    plane.srcMemoryType = CU_MEMORYTYPE_DEVICE;
    plane.srcDevice = surface;
    plane.srcPitch = pitch;
    plane.dstMemoryType = CU_MEMORYTYPE_HOST;
    plane.dstHost = frame.output;
    plane.dstPitch = plane.WidthInBytes = frame.row();
    plane.Height = frame.height;
    check(copy(&plane), "cuMemcpy2D Y");
    plane.srcY = (frame.height + 1) & ~1;
    plane.dstHost = frame.output + frame.row() * frame.height;
    plane.dstPitch = plane.WidthInBytes = frame.uv_row();
    plane.Height = (frame.height + 1) / 2;
    check(copy(&plane), "cuMemcpy2D UV");
    return frame.bytes();
}

size_t process(bool encode, const Frame& frame, int quality, int speed, const Transcode* transform = nullptr) {
    require(frame.input && frame.input_len && frame.output && frame.capacity, "missing NVIDIA buffer");
    require(frame.width > 0 && frame.height > 0 && frame.width <= 8192 && frame.height <= 8192 &&
            (frame.depth == 8 || frame.depth == 10), "invalid NVIDIA image dimensions or depth");
    if (encode) {
        require(frame.width >= 256 && frame.height >= 256 && !(frame.width & 1) && !(frame.height & 1) &&
                frame.input_len == frame.bytes(), "invalid NVENC input layout");
        require(quality >= 1 && quality <= 100 && (speed == 1 || speed == 4 || speed == 7),
                "invalid NVENC quality or preset");
    } else {
        require(frame.input_len <= UINT32_MAX && (transform || frame.capacity >= frame.bytes()), "invalid NVDEC buffer size");
    }
    static auto cuda = system_dll("nvcuda.dll");
    static auto push = symbol<tcuCtxPushCurrent_v2>(cuda, "cuCtxPushCurrent_v2");
    static auto pop = symbol<tcuCtxPopCurrent_v2>(cuda, "cuCtxPopCurrent_v2");
    std::unique_ptr<PrimaryContext> context{idle.exchange(nullptr)};
    if (!context) context = std::make_unique<PrimaryContext>(cuda);
    check(push(context->handle), "cuCtxPushCurrent");
    CUcontext popped = nullptr;
    CUresult restored{};
    size_t written;
    {
        Finally restore{[&] { restored = pop(&popped); }};
        written = encode ? encode_frame(context->handle, frame, quality, speed)
                         : decode_frame(cuda, context->handle, frame, transform);
    }
    check(restored, "cuCtxPopCurrent");
    require(popped == context->handle, "unexpected CUDA context on thread stack");

    // Register only after driver initialization. nvcuda stays loaded through
    // EXE CRT shutdown. DLL hosts must drain explicitly outside the loader lock.
    static const bool cache = reinterpret_cast<HMODULE>(&__ImageBase) != GetModuleHandleW(nullptr) ||
                              std::atexit(release_idle) == 0;
    if (cache) delete idle.exchange(context.release());
    return written;
}
} // namespace

// Call after joining frame workers and before FreeLibrary in a DLL host.
// Concurrent calls remain valid and can refill the slot. Does not load CUDA.
extern "C" void imag2_nv_release_idle() noexcept {
    release_idle();
}

// Diagnostic only: acceptance of monoChromeEncoding does not prove that the
// emitted sequence is monochrome. No input picture or bitstream is produced.
extern "C" int imag2_nv_alpha_probe(int hevc, int depth, char* report, size_t capacity) noexcept {
    int query_status = -1, mono_cap = -1, preset_status = -1, init_status = -1;
    int status = 0, close_status = -1, pop_status = -1, failed = 0;
    const char* stage = "input";
    const char* result = "rejected";
    const char* next = "none";
    if (report && capacity) report[0] = 0;
    // These are diagnostic outcomes. Other errors indicate that the probe
    // infrastructure failed, rather than establishing a feature limitation.
    auto diagnostic_status = [](int value) {
        return value == NV_ENC_SUCCESS || value == NV_ENC_ERR_UNSUPPORTED_PARAM ||
               value == NV_ENC_ERR_INVALID_PARAM || value == NV_ENC_ERR_UNSUPPORTED_DEVICE ||
               value == NV_ENC_ERR_NO_ENCODE_DEVICE || value == NV_ENC_ERR_UNIMPLEMENTED;
    };
    try {
        [&] {
            require(report && capacity && (hevc == 0 || hevc == 1) &&
                    (depth == 8 || depth == 10), "invalid alpha probe request");
            stage = "cuda";
            static auto cuda = system_dll("nvcuda.dll");
            auto push = symbol<tcuCtxPushCurrent_v2>(cuda, "cuCtxPushCurrent_v2");
            auto pop = symbol<tcuCtxPopCurrent_v2>(cuda, "cuCtxPopCurrent_v2");
            PrimaryContext context(cuda);
            status = push(context.handle);
            check(status, "cuCtxPushCurrent alpha probe");
            Finally restore{[&] {
                CUcontext popped = nullptr;
                pop_status = pop(&popped);
                if (pop_status == 0 && popped != context.handle) pop_status = -2;
            }};

            stage = "api";
            static auto dll = system_dll("nvEncodeAPI64.dll");
            auto version = symbol<decltype(NvEncodeAPIGetMaxSupportedVersion)>(dll, "NvEncodeAPIGetMaxSupportedVersion");
            uint32_t supported = 0;
            status = version(&supported);
            check(status, "NvEncodeAPIGetMaxSupportedVersion alpha probe");
            require(supported >= ((NVENCAPI_MAJOR_VERSION << 4) | NVENCAPI_MINOR_VERSION),
                    "NVENC API version too old for alpha probe");
            NV_ENCODE_API_FUNCTION_LIST api{};
            api.version = NV_ENCODE_API_FUNCTION_LIST_VER;
            auto create = symbol<decltype(NvEncodeAPICreateInstance)>(dll, "NvEncodeAPICreateInstance");
            status = create(&api);
            check(status, "NvEncodeAPICreateInstance alpha probe");
            require(api.nvEncOpenEncodeSessionEx && api.nvEncDestroyEncoder &&
                    api.nvEncGetEncodeCaps && api.nvEncGetEncodePresetConfigEx &&
                    api.nvEncInitializeEncoder, "missing alpha probe API");
            NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS open{};
            open.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
            open.deviceType = NV_ENC_DEVICE_TYPE_CUDA;
            open.device = context.handle;
            open.apiVersion = NVENCAPI_VERSION;
            void* encoder = nullptr;
            stage = "open";
            status = api.nvEncOpenEncodeSessionEx(&open, &encoder);
            require(diagnostic_status(status), "alpha probe session failure");
            if (status != NV_ENC_SUCCESS) return;
            Finally close{[&] { close_status = api.nvEncDestroyEncoder(encoder); }};

            const auto codec = hevc ? NV_ENC_CODEC_HEVC_GUID : NV_ENC_CODEC_AV1_GUID;
            NV_ENC_CAPS_PARAM caps{};
            caps.version = NV_ENC_CAPS_PARAM_VER;
            caps.capsToQuery = NV_ENC_CAPS_SUPPORT_MONOCHROME;
            stage = "query";
            status = query_status = api.nvEncGetEncodeCaps(encoder, codec, &caps, &mono_cap);
            if (query_status != NV_ENC_SUCCESS) mono_cap = -1;
            require(diagnostic_status(status), "alpha probe capability failure");
            // Attempt initialization even when the queried capability is zero.
            NV_ENC_INITIALIZE_PARAMS init{};
            init.version = NV_ENC_INITIALIZE_PARAMS_VER;
            init.encodeGUID = codec;
            init.presetGUID = NV_ENC_PRESET_P4_GUID;
            init.tuningInfo = NV_ENC_TUNING_INFO_HIGH_QUALITY;
            init.encodeWidth = init.darWidth = 512;
            init.encodeHeight = init.darHeight = 320;
            init.frameRateNum = init.frameRateDen = 1;
            init.enablePTD = 1;
            NV_ENC_PRESET_CONFIG preset{};
            preset.version = NV_ENC_PRESET_CONFIG_VER;
            preset.presetCfg.version = NV_ENC_CONFIG_VER;
            stage = "preset";
            status = preset_status = api.nvEncGetEncodePresetConfigEx(
                encoder, codec, init.presetGUID, init.tuningInfo, &preset);
            require(diagnostic_status(status), "alpha probe preset failure");
            if (status != NV_ENC_SUCCESS) return;
            Frame frame{hevc != 0, 512, 320, depth, nullptr, 0, nullptr, 0};
            configure(preset.presetCfg, frame, 90);
            preset.presetCfg.monoChromeEncoding = 1;
            // Alpha uses the entire code range; only this diagnostic overrides
            // the ordinary image configuration. Keep its documented 4:2:0 input.
            if (hevc) preset.presetCfg.encodeCodecConfig.hevcConfig.hevcVUIParameters.videoFullRangeFlag = 1;
            else preset.presetCfg.encodeCodecConfig.av1Config.colorRange = 1;
            init.encodeConfig = &preset.presetCfg;
            stage = "init";
            status = init_status = api.nvEncInitializeEncoder(encoder, &init);
            require(diagnostic_status(status), "alpha probe initialize failure");
            if (status == NV_ENC_SUCCESS) {
                result = "needs_bitstream_check";
                next = "encode_parse_decode";
            }
        }();
        if (close_status > 0 || (pop_status != -1 && pop_status != 0)) {
            stage = close_status > 0 ? "close" : "pop";
            status = close_status > 0 ? close_status : pop_status;
            throw std::runtime_error("alpha probe cleanup failure");
        }
    } catch (...) {
        failed = 1;
        result = "infrastructure_error";
        next = "none";
    }
    // A bounded, ASCII-only schema also reports exceptions without allocating
    // or escaping driver messages across the C ABI. -1 means not attempted.
    char json[768];
    const int size = std::snprintf(json, sizeof(json),
        "{\"codec\":\"%s\",\"depth\":%d,\"width\":512,\"height\":320,"
        "\"requestedMono\":1,\"fullRange\":1,\"queryStatus\":%d,\"monoCap\":%d,"
        "\"presetStatus\":%d,\"initStatus\":%d,\"closeStatus\":%d,\"popStatus\":%d,"
        "\"stage\":\"%s\",\"status\":%d,\"result\":\"%s\",\"next\":\"%s\"}",
        hevc == 1 ? "hevc" : hevc == 0 ? "av1" : "invalid", depth,
        query_status, mono_cap, preset_status, init_status, close_status, pop_status,
        stage, status, result, next);
    if (!report || size < 0 || size_t(size) >= sizeof(json) || capacity <= size_t(size)) {
        constexpr char short_report[] = "{\"error\":\"report_buffer_too_small\"}";
        if (report && capacity >= sizeof(short_report)) std::memcpy(report, short_report, sizeof(short_report));
        else if (report && capacity >= 3) std::memcpy(report, "{}", 3);
        return 1;
    }
    std::memcpy(report, json, size_t(size) + 1);
    return failed;
}

// Raw diagnostic stream for independent sequence-header and decoder checks.
// Rust supplies alpha directly as Y with neutral UV: NV12 or MSB-aligned P010.
extern "C" int imag2_nv_alpha_encode(int hevc, int depth, const unsigned char* input, size_t len,
                                    unsigned char* output, size_t capacity, size_t* written,
                                    char* error, size_t error_cap) noexcept {
    if (error && error_cap) error[0] = 0;
    if (written) *written = 0;
    try {
        require(written && (hevc == 0 || hevc == 1) && (depth == 8 || depth == 10),
                "invalid NVIDIA alpha encode request");
        Frame frame{hevc != 0, 512, 320, depth, input, len, output, capacity, Standard, true};
        *written = process(true, frame, 90, 4);
        return 0;
    } catch (const std::exception& ex) {
        if (error && error_cap) std::snprintf(error, error_cap, "%s", ex.what());
    } catch (...) {
        if (error && error_cap) std::snprintf(error, error_cap, "unexpected NVIDIA alpha encode error");
    }
    return 1;
}

// Production HEVC auxiliary alpha: full-range Y and neutral UV, still 4:2:0.
// Quality and quantization are independent of the primary image.
extern "C" int imag2_nv_hevc_alpha(int width, int height, int depth, int speed,
                                   const unsigned char* input, size_t len,
                                   unsigned char* output, size_t capacity, size_t* written,
                                   char* error, size_t error_cap) noexcept {
    if (error && error_cap) error[0] = 0;
    if (written) *written = 0;
    try {
        require(written && len <= UINT32_MAX && capacity <= UINT32_MAX,
                "invalid NVIDIA HEVC alpha buffers");
        Frame frame{true, width, height, depth, input, len, output, capacity, Standard, false, true};
        *written = process(true, frame, 100, speed);
        return 0;
    } catch (const std::exception& ex) {
        if (error && error_cap) std::snprintf(error, error_cap, "%s", ex.what());
    } catch (...) {
        if (error && error_cap) std::snprintf(error, error_cap, "unexpected NVIDIA HEVC alpha error");
    }
    return 1;
}

extern "C" int imag2_nv_transcode(const Transcode* t, const Byte* input, size_t input_len,
                                  Byte* output, size_t capacity, size_t* written,
                                  char* error, size_t error_cap) noexcept {
    if (error && error_cap) error[0] = 0;
    if (written) *written = 0;
    try {
        require(t && written, "missing NVIDIA transcode request");
        validate_transform(*t);
        require(t->quantization == Standard || t->quantization == Iq || t->quantization == IqPlus,
                "invalid NVIDIA transcode quantization");
        Frame frame{t->src_hevc != 0, t->width, t->height, t->depth, input, input_len, output, capacity};
        *written = process(false, frame, t->quality, t->speed, t);
        return 0;
    } catch (const std::exception& ex) {
        if (error && error_cap) std::snprintf(error, error_cap, "%s", ex.what());
    } catch (...) {
        if (error && error_cap) std::snprintf(error, error_cap, "unexpected CUDA transcode error");
    }
    return 1;
}

extern "C" int imag2_nv(int encode, int hevc, int width, int height, int depth, int quality, int speed,
                        int quantization,
                        const unsigned char* input, size_t input_len, unsigned char* output, size_t capacity,
                        size_t* written, char* error, size_t error_cap) noexcept {
    if (error && error_cap) error[0] = 0;
    if (written) *written = 0;
    try {
        require(written && (encode == 0 || encode == 1) && (hevc == 0 || hevc == 1), "invalid NVIDIA request");
        require(quantization == Standard || (encode && (quantization == Iq || quantization == IqPlus)),
                "invalid NVIDIA quantization");
        Frame frame{hevc != 0, width, height, depth, input, input_len, output, capacity, quantization};
        *written = process(encode != 0, frame, quality, speed);
        return 0;
    } catch (const std::exception& ex) {
        if (error && error_cap) std::snprintf(error, error_cap, "%s", ex.what());
    } catch (...) {
        if (error && error_cap) std::snprintf(error, error_cap, "unexpected NVIDIA SDK error");
    }
    return 1;
}
