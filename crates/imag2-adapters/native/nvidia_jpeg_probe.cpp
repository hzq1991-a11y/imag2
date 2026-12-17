// NVIDIA documents JPEG as Hybrid (CUDA + CPU) for NVDECODE. This file uses
// the measured nvcuvid/software-parser + NVDECODE Hybrid (CUDA + CPU) path;
// it is not a dedicated fixed-function JPEG NVDEC engine.
// imag2_nv_jpeg_probe is the diagnostic probe (unchanged 580-byte report ABI).
// imag2_nv_jpeg_decode is the production FFI returning contiguous NV12.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <ffnvcodec/dynlink_cuda.h>
#include <ffnvcodec/dynlink_nvcuvid.h>
#include <cstdio>
#include <cstring>
#include <stdexcept>
#include <string>
#include <cstdint>
#include <initializer_list>
#include <chrono>
#include <memory>
#include <mutex>

namespace {
using Byte = unsigned char;
// Shared ABI: 32 signed integers, device[128], error[256], driver version.
// Status -999 means uncalled.
enum Field { Init, Device, Retain, Push, Lock, Caps, Parser, Parse, Eos, Create,
             Decode, Map, DecodeStatus, CopyY, CopyUV, Unmap, DestroyParser,
             DestroyDecoder, DestroyLock, Pop, Release, Sequences, Pictures,
             Displays, Supported, Engines, Mask, MaxW, MaxH, CodedW, CodedH, Pitch };
enum Detail { StateBefore, SyncStatus, StateAfter, BitstreamBytes, Slices, WidthMB,
              HeightMB, Components, BitDepth, Restart, HasQuant, HasHuffman,
               ScanOffset0, ScanSize0, ScanOffset1, ScanSize1 };
enum Stage { Start, Modules, Context, ParserReady, Submitted, Ready, Copied, Cleaned, StageCount };
struct Report { int values[32]; char device[128]; char error[256]; int driver_version; int details[16]; };
static_assert(sizeof(Report) == 580);
template<class F> struct Finally { F fn; ~Finally() { fn(); } };
template<class F> Finally(F) -> Finally<F>;
void require(bool ok, const char* reason) { if (!ok) throw std::runtime_error(reason); }
void checked(int code, const char* name) {
    if (code) throw std::runtime_error(std::string(name) + " failed (status " + std::to_string(code) + ")");
}
constexpr size_t kMaxJpegInput = size_t(512) * 1024 * 1024;
size_t nv12Bytes(int width, int height) noexcept {
    const size_t pixels = size_t(width) * size_t(height);
    return pixels + pixels / 2;
}
bool validDecodeRequest(int width, int height, const Byte* input, size_t input_len,
                        const Byte* output, size_t capacity) noexcept {
    if (width < 16 || height < 16 || width > 8192 || height > 8192 || ((width | height) & 1)) return false;
    // Bounds above make pixels <= 8192*8192 and the NV12 sum overflow-free.
    return input && output && input_len >= 4 && input_len <= kMaxJpegInput &&
           capacity >= nv12Bytes(width, height);
}
struct Module {
    HMODULE handle;
    explicit Module(const wchar_t* name) : handle(LoadLibraryExW(name, nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
        require(handle != nullptr, "cannot load system NVIDIA driver DLL");
    }
    ~Module() { FreeLibrary(handle); }
    template<class T> T* get(const char* name) const {
        auto raw = GetProcAddress(handle, name);
        if (!raw) throw std::runtime_error(std::string("missing symbol ") + name);
        T* result;
        static_assert(sizeof(result) == sizeof(raw));
        std::memcpy(&result, &raw, sizeof(raw));
        return result;
    }
};

// One process-wide primary-context retain, independent per-image decoders.
// Borrowers keep modules/context alive even if a failed call evicts the owner.
// Host contract: join all workers, call release_idle, then unload this DLL.
struct DriverState {
    Module cuda{L"nvcuda.dll"}, cuvid{L"nvcuvid.dll"};
    CUdevice device{};
    CUcontext context{};
    tcuDevicePrimaryCtxRelease* release;
    DriverState() : release(cuda.get<tcuDevicePrimaryCtxRelease>("cuDevicePrimaryCtxRelease_v2")) {
        checked(cuda.get<tcuInit>("cuInit")(0), "cuInit");
        checked(cuda.get<tcuDeviceGet>("cuDeviceGet")(&device, 0), "cuDeviceGet");
        checked(cuda.get<tcuDevicePrimaryCtxRetain>("cuDevicePrimaryCtxRetain")(&context, device), "cuDevicePrimaryCtxRetain");
    }
    int close() noexcept {
        if (!context) return 0;
        context = nullptr;
        return int(release(device));
    }
    ~DriverState() { close(); }
};
struct DriverCache {
    std::mutex mutex;
    std::shared_ptr<DriverState> idle;
};
DriverCache& driverCache() { static DriverCache cache; return cache; }
std::shared_ptr<DriverState> acquireDriver() {
    auto& cache = driverCache();
    std::lock_guard<std::mutex> guard(cache.mutex);
    if (!cache.idle) cache.idle = std::make_shared<DriverState>();
    return cache.idle;
}
void evictDriver() noexcept {
    auto& cache = driverCache();
    std::lock_guard<std::mutex> guard(cache.mutex);
    cache.idle.reset();
}

// The two sinks let one decode flow drive the unchanged diagnostic report or
// a small production-only status/counter buffer. Production never allocates
// a Report and never performs the diagnostic-only driver queries.
struct DiagnosticSink {
    static constexpr bool diagnostic = true;
    static constexpr const char* sequenceError = "JPEG sequence outside baseline420 diagnostic contract";
    Report& report;
    explicit DiagnosticSink(Report& target) noexcept : report(target) {}
    void mark(Stage) noexcept {}
    int& value(Field field) noexcept { return report.values[field]; }
    int& detail(Detail detail) noexcept { return report.details[detail]; }
};
struct ProductionSink {
    static constexpr bool diagnostic = false;
    static constexpr const char* sequenceError = "JPEG sequence outside baseline420 8-bit progressive contract";
    int values[32];
    ProductionSink() noexcept {
        for (auto& slot : values) slot = -999;
        values[Sequences] = values[Pictures] = values[Displays] = 0;
    }
    int& value(Field field) noexcept { return values[field]; }
    void mark(Stage) noexcept {}
};
// Opt-in measurement of the strict production flow. Normal production and the
// historical diagnostic sink have empty marks and make no clock calls.
struct TimingSink : ProductionSink {
    using Clock = std::chrono::steady_clock;
    Clock::time_point start = Clock::now();
    uint64_t* times;
    explicit TimingSink(uint64_t* target) noexcept : times(target) {}
    void mark(Stage stage) noexcept {
        times[stage] = uint64_t(std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - start).count());
    }
};

template<class Sink>
struct Decoder {
    Sink& sink;
    int width, height;
    unsigned flags;
    CUvideoctxlock lock;
    tcuvidCreateDecoder* create;
    tcuvidDecodePicture* decode;
    CUvideodecoder handle = nullptr;
    int index = -1;
    const char* failure = nullptr;
    int failure_code = -1;
    int surface_count = 0;
    int fail(const char* message, int code = -1) noexcept { failure = message; failure_code = code; return 0; }

    static int CUDAAPI sequence(void* opaque, CUVIDEOFORMAT* format) noexcept {
        auto& s = *static_cast<Decoder*>(opaque);
        auto& out = s.sink;
        ++out.value(Sequences);
        if (!format || s.handle) return s.fail("expected one JPEG sequence");
        if constexpr (Sink::diagnostic) {
            out.value(CodedW) = int(format->coded_width); out.value(CodedH) = int(format->coded_height);
        }
        auto area = format->display_area;
        if (format->codec != cudaVideoCodec_JPEG || format->chroma_format != cudaVideoChromaFormat_420 ||
            format->bit_depth_luma_minus8 || format->bit_depth_chroma_minus8 ||
            !format->progressive_sequence || area.left || area.top ||
            area.right != s.width || area.bottom != s.height ||
            format->coded_width < unsigned(s.width) || format->coded_height < unsigned(s.height) ||
            format->coded_width > unsigned((s.width + 127) & ~127) ||
            format->coded_height > unsigned((s.height + 127) & ~127) || format->min_num_decode_surfaces > 20)
            return s.fail(Sink::sequenceError);
        CUVIDDECODECREATEINFO info{};
        info.CodecType = cudaVideoCodec_JPEG;
        info.ChromaFormat = cudaVideoChromaFormat_420;
        info.ulWidth = format->coded_width; info.ulHeight = format->coded_height;
        info.ulNumDecodeSurfaces = format->min_num_decode_surfaces ? format->min_num_decode_surfaces : 2;
        info.ulCreationFlags = s.flags; info.vidLock = s.lock;
        info.OutputFormat = cudaVideoSurfaceFormat_NV12;
        info.DeinterlaceMode = cudaVideoDeinterlaceMode_Weave;
        info.ulTargetWidth = s.width; info.ulTargetHeight = s.height;
        info.display_area.right = short(s.width); info.display_area.bottom = short(s.height);
        info.ulNumOutputSurfaces = 1;
        out.value(Create) = s.create(&s.handle, &info);
        if (out.value(Create)) return s.fail("cuvidCreateDecoder JPEG", out.value(Create));
        s.surface_count = int(info.ulNumDecodeSurfaces);
        return int(info.ulNumDecodeSurfaces);
    }
    static int CUDAAPI picture(void* opaque, CUVIDPICPARAMS* picture) noexcept {
        auto& s = *static_cast<Decoder*>(opaque);
        auto& out = s.sink;
        ++out.value(Pictures);
        if (!picture || !s.handle || s.index >= 0 || picture->CurrPicIdx < 0 || picture->field_pic_flag)
            return s.fail("expected one JPEG picture");
        if constexpr (Sink::diagnostic) {
            out.detail(BitstreamBytes) = int(picture->nBitstreamDataLen);
            out.detail(Slices) = int(picture->nNumSlices);
            out.detail(WidthMB) = picture->PicWidthInMbs; out.detail(HeightMB) = picture->FrameHeightInMbs;
            const auto& jpeg = picture->CodecSpecific.jpeg;
            out.detail(Components) = jpeg.numComponents; out.detail(BitDepth) = jpeg.bitDepth;
            out.detail(Restart) = jpeg.restartInterval; out.detail(HasQuant) = jpeg.hasQMatrix; out.detail(HasHuffman) = jpeg.hasHuffman;
            out.detail(ScanOffset0) = int(jpeg.scanOffset[0]); out.detail(ScanSize0) = int(jpeg.scanSize[0]);
            out.detail(ScanOffset1) = int(jpeg.scanOffset[1]); out.detail(ScanSize1) = int(jpeg.scanSize[1]);
        } else {
            // The proven Hybrid software-parser route leaves CUVIDJPEGPICPARAMS
            // detail fields (bitDepth/components/...) zero, so those cannot be
            // used for validation. Enforce the structural picture contract.
            if (picture->CurrPicIdx >= s.surface_count || !picture->pBitstreamData ||
                picture->nBitstreamDataLen == 0 || picture->nNumSlices == 0 ||
                picture->PicWidthInMbs <= 0 || picture->FrameHeightInMbs <= 0)
                return s.fail("JPEG picture outside baseline420 8-bit progressive contract");
        }
        s.index = picture->CurrPicIdx;
        out.value(Decode) = s.decode(s.handle, picture);
        if (out.value(Decode)) return s.fail("cuvidDecodePicture JPEG", out.value(Decode));
        return 1;
    }
    static int CUDAAPI display(void* opaque, CUVIDPARSERDISPINFO* picture) noexcept {
        auto& s = *static_cast<Decoder*>(opaque);
        ++s.sink.value(Displays);
        if (!picture || s.sink.value(Displays) != 1 || s.index < 0 || picture->picture_index != s.index)
            return s.fail("expected one JPEG display frame");
        return 1;
    }
};

// Shared internal decode flow. It throws std::runtime_error with the diagnostic
// messages for the probe; the production wrapper turns the same throw into its
// error buffer. Per-image resources are released in reverse order by Finally
// guards, including on exceptions. Production borrows the cached primary context;
// diagnostics retain and release an independent reference on every invocation.
template<class Sink>
void decodeJpegHybrid(int width, int height, unsigned flags,
    const Byte* input, size_t input_len, Byte* output, size_t capacity, Sink& out) {
    out.mark(Start);
    // Diagnostics keep their historical independent cold lifecycle and report.
    std::shared_ptr<DriverState> shared;
    std::unique_ptr<Module> cold_cuda, cold_cuvid;
    if constexpr (Sink::diagnostic) {
        cold_cuda = std::make_unique<Module>(L"nvcuda.dll");
        cold_cuvid = std::make_unique<Module>(L"nvcuvid.dll");
    } else {
        shared = acquireDriver();
    }
    const Module& cuda = shared ? shared->cuda : *cold_cuda;
    const Module& cuvid = shared ? shared->cuvid : *cold_cuvid;
    auto release = cuda.get<tcuDevicePrimaryCtxRelease>("cuDevicePrimaryCtxRelease_v2");
    auto pop = cuda.get<tcuCtxPopCurrent_v2>("cuCtxPopCurrent_v2");
    auto lock_destroy = cuvid.get<tcuvidCtxLockDestroy>("cuvidCtxLockDestroy");
    auto destroy_parser = cuvid.get<tcuvidDestroyVideoParser>("cuvidDestroyVideoParser");
    auto destroy_decoder = cuvid.get<tcuvidDestroyDecoder>("cuvidDestroyDecoder");
    auto unmap = cuvid.get<tcuvidUnmapVideoFrame64>("cuvidUnmapVideoFrame64");
    out.mark(Modules);
    out.value(Init) = shared ? 0 : cuda.get<tcuInit>("cuInit")(0); checked(out.value(Init), "cuInit");
    if constexpr (Sink::diagnostic)
        checked(cuda.get<tcuDriverGetVersion>("cuDriverGetVersion")(&out.report.driver_version), "cuDriverGetVersion");
    CUdevice device = shared ? shared->device : CUdevice{};
    out.value(Device) = shared ? 0 : cuda.get<tcuDeviceGet>("cuDeviceGet")(&device, 0); checked(out.value(Device), "cuDeviceGet");
    if constexpr (Sink::diagnostic)
        checked(cuda.get<tcuDeviceGetName>("cuDeviceGetName")(out.report.device, 128, device), "cuDeviceGetName");
    CUcontext context = shared ? shared->context : CUcontext{};
    out.value(Retain) = shared ? 0 : cuda.get<tcuDevicePrimaryCtxRetain>("cuDevicePrimaryCtxRetain")(&context, device);
    checked(out.value(Retain), "cuDevicePrimaryCtxRetain");
    Finally release_context{[&] { if (!shared) out.value(Release) = release(device); }};
    out.value(Push) = cuda.get<tcuCtxPushCurrent_v2>("cuCtxPushCurrent_v2")(context); checked(out.value(Push), "cuCtxPushCurrent");
    Finally restore{[&] {
        CUcontext previous{};
        out.value(Pop) = pop(&previous);
        if (!out.value(Pop) && previous != context) out.value(Pop) = -1;
    }};
    CUvideoctxlock lock{};
    out.value(Lock) = cuvid.get<tcuvidCtxLockCreate>("cuvidCtxLockCreate")(&lock, context); checked(out.value(Lock), "cuvidCtxLockCreate");
    Finally free_lock{[&] { out.value(DestroyLock) = lock_destroy(lock); }};
    out.mark(Context);
    if constexpr (Sink::diagnostic) {
        CUVIDDECODECAPS caps{};
        caps.eCodecType = cudaVideoCodec_JPEG; caps.eChromaFormat = cudaVideoChromaFormat_420;
        out.value(Caps) = cuvid.get<tcuvidGetDecoderCaps>("cuvidGetDecoderCaps")(&caps);
        out.value(Supported) = caps.bIsSupported; out.value(Engines) = caps.nNumNVDECs; out.value(Mask) = caps.nOutputFormatMask;
        out.value(MaxW) = int(caps.nMaxWidth); out.value(MaxH) = int(caps.nMaxHeight);
        // Caps is evidence only. Always try real Hybrid decode even when it says no.
    }
    Decoder<Sink> decoder{out, width, height, flags, lock,
        cuvid.get<tcuvidCreateDecoder>("cuvidCreateDecoder"), cuvid.get<tcuvidDecodePicture>("cuvidDecodePicture")};
    Finally free_decoder{[&] { if (decoder.handle) out.value(DestroyDecoder) = destroy_decoder(decoder.handle); }};
    CUVIDPARSERPARAMS params{};
    params.CodecType = cudaVideoCodec_JPEG; params.ulMaxNumDecodeSurfaces = 1;
    params.ulMaxDisplayDelay = 0; params.pUserData = &decoder;
    params.pfnSequenceCallback = Decoder<Sink>::sequence;
    params.pfnDecodePicture = Decoder<Sink>::picture; params.pfnDisplayPicture = Decoder<Sink>::display;
    CUvideoparser parser{};
    out.value(Parser) = cuvid.get<tcuvidCreateVideoParser>("cuvidCreateVideoParser")(&parser, &params);
    checked(out.value(Parser), "cuvidCreateVideoParser JPEG");
    Finally free_parser{[&] { out.value(DestroyParser) = destroy_parser(parser); }};
    auto parse = cuvid.get<tcuvidParseVideoData>("cuvidParseVideoData");
    out.mark(ParserReady);
    CUVIDSOURCEDATAPACKET packet{};
    packet.payload = input; packet.payload_size = static_cast<tcu_ulong>(input_len);
    packet.flags = CUVID_PKT_ENDOFPICTURE;
    out.value(Parse) = parse(parser, &packet);
    // Submit explicit EOS even after refusal so reports distinguish parse/drain.
    CUVIDSOURCEDATAPACKET eos{}; eos.flags = CUVID_PKT_ENDOFSTREAM;
    out.value(Eos) = parse(parser, &eos);
    if (decoder.failure) {
        if constexpr (Sink::diagnostic) {
            throw std::runtime_error(decoder.failure);
        } else {
            if (decoder.failure_code != -1)
                throw std::runtime_error(std::string(decoder.failure) + " failed (status " + std::to_string(decoder.failure_code) + ")");
            throw std::runtime_error(decoder.failure);
        }
    }
    checked(out.value(Parse), "cuvidParseVideoData JPEG"); checked(out.value(Eos), "JPEG EOS");
    require(out.value(Sequences) == 1 && out.value(Pictures) == 1 && out.value(Displays) == 1 && decoder.handle,
            "JPEG parser did not produce exactly one decoded/displayed picture");
    out.mark(Submitted);
    CUVIDPROCPARAMS process{}; process.progressive_frame = 1;
    CUdeviceptr surface{}; unsigned pitch{};
    out.value(Map) = cuvid.get<tcuvidMapVideoFrame64>("cuvidMapVideoFrame64")(decoder.handle, decoder.index, &surface, &pitch, &process);
    checked(out.value(Map), "cuvidMapVideoFrame64 JPEG");
    Finally release_surface{[&] { out.value(Unmap) = unmap(decoder.handle, surface); }};
    require(surface && pitch >= unsigned(width) && pitch <= UINT32_MAX / unsigned(height * 3 / 2), "invalid JPEG mapped pitch");
    out.value(Pitch) = int(pitch);
    CUVIDGETDECODESTATUS state{};
    auto get_status = cuvid.get<tcuvidGetDecodeStatus>("cuvidGetDecodeStatus");
    out.value(DecodeStatus) = get_status(decoder.handle, decoder.index, &state);
    if constexpr (Sink::diagnostic) {
        out.detail(StateBefore) = int(state.decodeStatus);
        // Map can return while JPEG's status remains InProgress. Synchronize
        // once explicitly, then recheck. This is not a timeout: the synchronous
        // driver operation can still block until its work finishes.
        if (!out.value(DecodeStatus) && state.decodeStatus == cuvidDecodeStatus_InProgress) {
            out.detail(SyncStatus) = cuda.get<tcuCtxSynchronize>("cuCtxSynchronize")();
            checked(out.detail(SyncStatus), "cuCtxSynchronize JPEG status");
            state = {};
            out.value(DecodeStatus) = get_status(decoder.handle, decoder.index, &state);
        }
        out.detail(StateAfter) = int(state.decodeStatus);
        // Historical diagnostic behavior: the optional status query may fail
        // (recorded as-is) without rejecting an otherwise copied frame. Keep
        // this non-strict success record for existing scripts.
        if (!out.value(DecodeStatus) && state.decodeStatus != cuvidDecodeStatus_Success)
            throw std::runtime_error(std::string("JPEG picture corrupt/incomplete (decodeStatus ") + std::to_string(int(state.decodeStatus)) + ")");
    } else {
        // Production is strict: the status API must succeed, an InProgress
        // result gets one cuCtxSynchronize plus one re-query, and the final
        // state must be Success. Error/Concealed/Invalid fail immediately.
        checked(out.value(DecodeStatus), "cuvidGetDecodeStatus JPEG");
        if (state.decodeStatus == cuvidDecodeStatus_InProgress) {
            auto sync = cuda.get<tcuCtxSynchronize>("cuCtxSynchronize");
            const int sync_status = int(sync());
            checked(sync_status, "cuCtxSynchronize JPEG status");
            state = {};
            out.value(DecodeStatus) = get_status(decoder.handle, decoder.index, &state);
            checked(out.value(DecodeStatus), "cuvidGetDecodeStatus JPEG after sync");
        }
        if (state.decodeStatus != cuvidDecodeStatus_Success)
            throw std::runtime_error(std::string("JPEG decode status is not Success (decodeStatus ") + std::to_string(int(state.decodeStatus)) + ")");
    }
    out.mark(Ready);
    // Confirm source/destination geometry and capacity immediately before the
    // two copies. Bounds were already checked at entry and by the pitch check.
    require(output && capacity >= nv12Bytes(width, height), "invalid JPEG decode output buffer");
    require(surface && pitch >= unsigned(width), "invalid JPEG mapped surface");
    auto copy = cuda.get<tcuMemcpy2D_v2>("cuMemcpy2D_v2");
    CUDA_MEMCPY2D plane{};
    plane.srcMemoryType = CU_MEMORYTYPE_DEVICE; plane.srcDevice = surface; plane.srcPitch = pitch;
    plane.dstMemoryType = CU_MEMORYTYPE_HOST; plane.dstHost = output;
    plane.dstPitch = plane.WidthInBytes = width; plane.Height = height;
    out.value(CopyY) = copy(&plane); checked(out.value(CopyY), "JPEG copy Y");
    plane.srcY = height; plane.dstHost = output + size_t(width) * height; plane.Height = height / 2;
    out.value(CopyUV) = copy(&plane); checked(out.value(CopyUV), "JPEG copy UV");
    out.mark(Copied);
}

const char* cleanupApi(Field field) noexcept {
    switch (field) {
    case Unmap: return "cuvidUnmapVideoFrame64";
    case DestroyParser: return "cuvidDestroyVideoParser";
    case DestroyDecoder: return "cuvidDestroyDecoder";
    case DestroyLock: return "cuvidCtxLockDestroy";
    case Pop: return "cuCtxPopCurrent";
    case Release: return "cuDevicePrimaryCtxRelease";
    default: return "NVIDIA JPEG decode cleanup";
    }
}
}

extern "C" int imag2_nv_jpeg_probe(unsigned flags, int width, int height,
    const Byte* input, size_t input_len, Byte* output, size_t capacity, Report* report) noexcept {
    if (!report) return 1;
    for (auto& value : report->values) value = -999;
    report->device[0] = report->error[0] = 0;
    report->driver_version = 0;
    for (auto& value : report->details) value = -999;
    auto& v = report->values;
    v[Sequences] = v[Pictures] = v[Displays] = 0;
    try {
        require((flags == 0 || flags == 1 || flags == 4) &&
                validDecodeRequest(width, height, input, input_len, output, capacity),
                "invalid JPEG probe arguments");
        DiagnosticSink sink{*report};
        decodeJpegHybrid(width, height, flags, input, input_len, output, capacity, sink);
    } catch (const std::exception& error) {
        std::snprintf(report->error, sizeof(report->error), "%s", error.what());
        return 1;
    } catch (...) {
        std::snprintf(report->error, sizeof(report->error), "unclassified JPEG probe exception");
        return 1;
    }
    for (int field : {Unmap, DestroyParser, DestroyDecoder, DestroyLock, Pop, Release}) {
        if (v[field]) { std::snprintf(report->error, sizeof(report->error), "JPEG probe cleanup failed at field %d (%d)", field, v[field]); return 1; }
    }
    return 0;
}

// Production FFI. Returns 0 only after the complete NV12 output was copied by
// the two CUDA 2D copies (w*h full-range BT.601 Y bytes, then w*h/2 interleaved
// UV bytes) and every attempted per-image cleanup API returned success. The
// cached primary-context retain is released at explicit idle shutdown or exit.
// On any failure
// returns nonzero and writes a nonempty NUL-terminated message to error.
template<class Sink>
int productionDecode(int width, int height, const unsigned char* input, size_t input_len, unsigned char* output, size_t capacity, unsigned char* error, size_t error_cap, Sink& out) noexcept {
    if (!error || error_cap == 0) return 1;
    char* message = reinterpret_cast<char*>(error);
    message[0] = '\0';
    if (error_cap < 2) return 1; // cannot hold a nonempty NUL-terminated message
    auto set_error = [&](const char* text) noexcept { std::snprintf(message, error_cap, "%s", text); };
    if (!validDecodeRequest(width, height, input, input_len, output, capacity)) {
        set_error("invalid NVIDIA JPEG decode arguments");
        return 1;
    }
    bool failed = true;
    try {
        // Default creation flags (0) use the measured NVDECODE Hybrid path.
        decodeJpegHybrid(width, height, 0, input, input_len, output, capacity, out);
        failed = false;
    } catch (const std::exception& exception) {
        set_error(exception.what());
    } catch (...) {
        set_error("unclassified NVIDIA JPEG decode exception");
    }
    // Never offer a context associated with a failed task to future callers.
    // Active concurrent borrowers retain ownership until their cleanup ends.
    if (failed) evictDriver();
    out.mark(Cleaned);
    // decodeJpegHybrid's Finally guards have all run by now, on both normal and
    // exceptional exit. Return an error for any attempted cleanup failure while
    // preserving an existing primary error message.
    for (Field field : {Unmap, DestroyParser, DestroyDecoder, DestroyLock, Pop, Release}) {
        const int code = out.value(field);
        if (code != -999 && code != 0) {
            evictDriver();
            if (!failed)
                std::snprintf(message, error_cap, "NVIDIA JPEG decode cleanup failed: %s (status %d)", cleanupApi(field), code);
            return 1;
        }
    }
    return failed ? 1 : 0;
}

extern "C" int imag2_nv_jpeg_decode(int width, int height, const unsigned char* input, size_t input_len, unsigned char* output, size_t capacity, unsigned char* error, size_t error_cap) noexcept {
    ProductionSink sink;
    return productionDecode(width, height, input, input_len, output, capacity, error, error_cap, sink);
}

// Profiling-only entry: eight cumulative nanosecond stamps, valid on success.
// Same strict production checks, flags, status handling and cleanup; no Caps or
// device-name queries. A separate ABI leaves the old production/probe ABI intact.
extern "C" int imag2_nv_jpeg_decode_timed(int width, int height, const unsigned char* input, size_t input_len, unsigned char* output, size_t capacity, unsigned char* error, size_t error_cap, uint64_t* timings, size_t count) noexcept {
    if (!timings || count != StageCount) return 1;
    for (size_t i = 0; i < count; ++i) timings[i] = 0;
    TimingSink sink{timings};
    return productionDecode(width, height, input, input_len, output, capacity, error, error_cap, sink);
}

// Must be called with no workers running before a dynamic host unloads us.
// 2 = active borrowers, 1 = CUDA release failed, 0 = cache empty/released.
extern "C" int imag2_nv_jpeg_release_idle() noexcept {
    auto& cache = driverCache();
    std::lock_guard<std::mutex> guard(cache.mutex);
    if (!cache.idle) return 0;
    if (cache.idle.use_count() != 1) return 2;
    const int status = cache.idle->close();
    cache.idle.reset();
    return status ? 1 : 0;
}
