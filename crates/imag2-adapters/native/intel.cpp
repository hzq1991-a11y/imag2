// Direct Intel VPL, Windows x64. Exclusive borrowed session, fresh codec per picture.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <d3d11.h>
#include <wrl/client.h>
#include <vpl/mfxdispatcher.h>
#include <vpl/mfxvideo.h>
#include <vpl/mfxjpeg.h>
#include "transcode.h"
#include <algorithm>
#include <array>
#include <climits>
#include <cmath>
#include <cstdarg>
#include <cstdlib>
#include <iterator>
#include <memory>
#include <mutex>
#include <cstdio>
#include <cstring>
#include <cstdint>
#include <string>
#include <utility>
#include <vector>

extern "C" IMAGE_DOS_HEADER __ImageBase;

namespace {
struct Failure { const char* stage; int code = 0; };

void check(mfxStatus status, const char* stage) {
    if (status != MFX_ERR_NONE) throw Failure{stage, status};
}

// Bind against published C signatures. No VPL import library or PATH lookup.
struct Module {
    HMODULE dll = LoadLibraryExW(L"libvpl.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    Module() {
        if (!dll) throw Failure{"load System32/libvpl.dll", int(GetLastError())};
    }
    ~Module() { FreeLibrary(dll); }
    template<class T> T resolve(const char* name) const {
        auto address = GetProcAddress(dll, name);
        if (!address) throw Failure{name, int(GetLastError())};
        T fn;
        static_assert(sizeof(fn) == sizeof(address));
        std::memcpy(&fn, &address, sizeof(fn));
        return fn;
    }
};

struct Api : Module {
#define VPL(name) decltype(&::name) name = resolve<decltype(&::name)>(#name)
    VPL(MFXLoad);
    VPL(MFXUnload);
    VPL(MFXCreateConfig);
    VPL(MFXSetConfigFilterProperty);
    VPL(MFXCreateSession);
    VPL(MFXClose);
    VPL(MFXVideoENCODE_Init);
    VPL(MFXVideoENCODE_GetVideoParam);
    VPL(MFXVideoENCODE_Close);
    VPL(MFXMemory_GetSurfaceForEncode);
    VPL(MFXVideoENCODE_EncodeFrameAsync);
    VPL(MFXVideoCORE_SyncOperation);
    VPL(MFXVideoDECODE_DecodeHeader);
    VPL(MFXVideoDECODE_Init);
    VPL(MFXVideoDECODE_Close);
    VPL(MFXVideoDECODE_DecodeFrameAsync);
    VPL(MFXVideoVPP_Query);
    VPL(MFXVideoVPP_Init);
    VPL(MFXVideoVPP_GetVideoParam);
    VPL(MFXVideoVPP_RunFrameVPPAsync);
    VPL(MFXVideoVPP_Close);
    VPL(MFXMemory_GetSurfaceForVPP);
    VPL(MFXMemory_GetSurfaceForVPPOut);
#undef VPL
};

// Every pooled session borrows this Api. Initialize it before registering idle
// cleanup so the session is closed before its function pointers are destroyed.
const Api& shared_api() {
    static const Api api;
    return api;
}

// Init-time extension buffers and their backing store must survive ENCODE_Close.
struct QuantMap {
    mfxExtAV1Segmentation seg{};
    mfxExtEncoderROI roi{};
    std::vector<mfxU8> ids;
};

struct Session {
    std::unique_ptr<QuantMap> quant;
    const Api& api;
    mfxLoader loader;
    mfxSession handle = nullptr;
    bool encoding = false, decoding = false, processing = false;
    explicit Session(const Api& a) : api(a), loader(a.MFXLoad()) {
        if (!loader) throw Failure{"MFXLoad"};
    }
    void filter(const char* key, mfxU32 value) {
        auto cfg = api.MFXCreateConfig(loader);
        if (!cfg) throw Failure{"MFXCreateConfig"};
        mfxVariant v{};
        v.Version.Version = MFX_VARIANT_VERSION;
        v.Type = MFX_VARIANT_TYPE_U32;
        v.Data.U32 = value;
        check(api.MFXSetConfigFilterProperty(cfg, reinterpret_cast<const mfxU8*>(key), v), key);
    }
    void open() {
        filter("mfxImplDescription.Impl", MFX_IMPL_TYPE_HARDWARE);
        filter("mfxImplDescription.VendorID", 0x8086);
        filter("mfxImplDescription.AccelerationMode", MFX_ACCEL_MODE_VIA_D3D11);
        filter("mfxImplDescription.ApiVersion.Version", 2u << 16);
        check(api.MFXCreateSession(loader, 0, &handle), "MFXCreateSession (Intel D3D11 hardware)");
    }
    void finish() {
        // Surfaces have been released and all async operations synchronized.
        // Keep the dispatcher and hardware session only, never codec state.
        if (encoding) {
            encoding = false;
            check(api.MFXVideoENCODE_Close(handle), "MFXVideoENCODE_Close");
            quant.reset();
        }
        if (processing) {
            processing = false;
            check(api.MFXVideoVPP_Close(handle), "MFXVideoVPP_Close");
        }
        if (decoding) {
            decoding = false;
            check(api.MFXVideoDECODE_Close(handle), "MFXVideoDECODE_Close");
        }
    }
    ~Session() {
        if (encoding) api.MFXVideoENCODE_Close(handle);
        if (processing) api.MFXVideoVPP_Close(handle);
        if (decoding) api.MFXVideoDECODE_Close(handle);
        if (handle) api.MFXClose(handle);
        api.MFXUnload(loader);
    }
    void sync(mfxSyncPoint point) {
        if (!point) throw Failure{"missing sync point"};
        check(api.MFXVideoCORE_SyncOperation(handle, point, 30000), "MFXVideoCORE_SyncOperation");
    }
};

// A bounded set of idle dispatcher/hardware sessions amortizes MFXCreateSession
// when file workers run concurrently. Each borrower remains exclusive for its
// whole driver operation; the mutex only protects moving ownership. No lock
// spans a driver call. On any exception the caller destroys its entire session.
constexpr size_t MAX_IDLE_SESSIONS = 4;
struct IdlePool {
    std::mutex mutex;
    std::array<std::unique_ptr<Session>, MAX_IDLE_SESSIONS> slots{};
};
IdlePool& idle_pool() {
    static IdlePool pool;
    return pool;
}

void release_idle() noexcept {
    try {
        auto& pool = idle_pool();
        std::lock_guard<std::mutex> guard(pool.mutex);
        for (auto& slot : pool.slots) slot.reset();
    } catch (...) {
        // Destruction must stay non-throwing even if a driver reports a close failure.
    }
}

std::unique_ptr<Session> acquire_session() {
    const auto& api = shared_api();
    {
        auto& pool = idle_pool();
        std::lock_guard<std::mutex> guard(pool.mutex);
        for (auto slot = pool.slots.rbegin(); slot != pool.slots.rend(); ++slot) {
            if (*slot) return std::move(*slot);
        }
    }
    auto session = std::make_unique<Session>(api);
    session->open();
    return session;
}

void finish_session(std::unique_ptr<Session> session) {
    // Called only after surfaces have been released. If closing any component
    // fails, unique_ptr closes the entire session instead of publishing it.
    session->finish();
    // acquire_session initialized shared_api first. DLL hosts explicitly drain
    // after joining workers; EXE cleanup runs before shared_api's destructor.
    static const bool cache = reinterpret_cast<HMODULE>(&__ImageBase) != GetModuleHandleW(nullptr) ||
                              std::atexit(release_idle) == 0;
    if (cache) {
        auto& pool = idle_pool();
        std::lock_guard<std::mutex> guard(pool.mutex);
        for (auto& slot : pool.slots) {
            if (!slot) {
                slot = std::move(session);
                return;
            }
        }
    }
}

bool matches(const mfxFrameInfo& info, const mfxFrameInfo& expected) {
    return info.CropW == expected.CropW && info.CropH == expected.CropH && !info.CropX && !info.CropY &&
           info.Width >= info.CropW && info.Height >= info.CropH && info.Width <= expected.Width &&
           info.Height <= expected.Height && !((info.Width | info.Height) & 15) && info.FourCC == expected.FourCC &&
           info.BitDepthLuma == expected.BitDepthLuma && info.BitDepthChroma == expected.BitDepthChroma &&
           info.ChromaFormat == MFX_CHROMAFORMAT_YUV420 && info.Shift == expected.Shift;
}

// The runtime owns GPU allocations. Only the visible rectangle crosses the ABI.
struct Surface {
    mfxFrameSurface1* frame = nullptr;
    bool mapped = false;
    ~Surface() {
        if (mapped) frame->FrameInterface->Unmap(frame);
        if (frame && frame->FrameInterface) frame->FrameInterface->Release(frame);
    }
    void validate(const mfxFrameInfo& expected) const {
        if (!frame || !frame->FrameInterface) throw Failure{"missing VPL frame"};
        if (!matches(frame->Info, expected) || frame->Data.Corrupted)
            throw Failure{"unexpected or corrupt VPL surface"};
    }
    void transfer(const mfxU8* src, mfxU8* dst) {
        auto& info = frame->Info;
        auto& data = frame->Data;
        check(frame->FrameInterface->Map(frame, src ? MFX_MAP_WRITE : MFX_MAP_READ), "Map");
        mapped = true;
        const size_t pitch = (size_t(data.PitchHigh) << 16) | data.PitchLow;
        const size_t bytes = info.BitDepthLuma > 8 ? 2 : 1;
        const size_t uv_row = ((info.CropW + 1) & ~1) * bytes;
        const size_t span = info.Width * bytes;
        if (!data.Y || !data.UV || pitch < span || span < uv_row || ((info.Width | info.Height) & 1))
            throw Failure{"invalid VPL surface planes"};
        auto plane = [&](mfxU8* ptr, size_t row, int lines, int padded_lines, size_t sample) {
            if (src) {
                // The encoder may read the last partial block. Extend edge samples
                // across the alignment area to keep all padding deterministic.
                for (int i = 0; i < lines; ++i, ptr += pitch, src += row) {
                    std::memcpy(ptr, src, row);
                    for (size_t x = row; x < span; x += sample)
                        std::memcpy(ptr + x, src + row - sample, sample);
                }
                for (int i = lines; i < padded_lines; ++i, ptr += pitch)
                    std::memcpy(ptr, ptr - pitch, span);
            } else {
                for (int i = 0; i < lines; ++i, ptr += pitch, dst += row)
                    std::memcpy(dst, ptr, row);
            }
        };
        plane(data.Y, info.CropW * bytes, info.CropH, info.Height, bytes);
        plane(data.UV, uv_row, (info.CropH + 1) / 2, info.Height / 2, 2 * bytes);
        mapped = false;
        check(frame->FrameInterface->Unmap(frame), "Unmap");
    }
};

// GetNativeHandle borrows the texture for the lifetime of the VPL surface.
ID3D11Texture2D* texture(mfxFrameSurface1* frame) {
    mfxHDL resource{};
    mfxResourceType type{};
    auto get = frame->FrameInterface->GetNativeHandle;
    if (!get) throw Failure{"missing D3D11 surface interface"};
    check(get(frame, &resource, &type), "GetNativeHandle");
    if (type != MFX_RESOURCE_DX11_TEXTURE || !resource) throw Failure{"expected D3D11 texture"};
    auto* tex = static_cast<ID3D11Texture2D*>(resource);
    D3D11_TEXTURE2D_DESC desc{};
    tex->GetDesc(&desc);
    const auto& info = frame->Info;
    if (desc.ArraySize != 1 || desc.MipLevels != 1 || desc.SampleDesc.Count != 1 ||
        desc.Usage != D3D11_USAGE_DEFAULT || desc.Width < info.Width || desc.Height < info.Height ||
        desc.Format != (info.Shift ? DXGI_FORMAT_P010 : DXGI_FORMAT_NV12))
        throw Failure{"unexpected D3D11 surface layout"};
    return tex;
}

void crop_surface(mfxFrameSurface1* src, mfxFrameSurface1* dst, UINT x, UINT y) {
    using Microsoft::WRL::ComPtr;
    auto* from = texture(src);
    auto* to = texture(dst);
    ComPtr<ID3D11Device> device, other;
    from->GetDevice(&device);
    to->GetDevice(&other);
    if (!device || device.Get() != other.Get() || from == to) throw Failure{"invalid D3D11 copy surfaces"};
    ComPtr<ID3D11DeviceContext> context;
    device->GetImmediateContext(&context);
    if (!context) throw Failure{"missing D3D11 context"};
    // The first box copies both planes. Fill the partial encoder block with
    // the last 2x2 chroma cells, never pixels outside the requested crop.
    const auto& info = dst->Info;
    for (UINT dy = 0; dy < info.Height; ) {
        const UINT h = dy ? 2 : info.CropH;
        for (UINT dx = 0; dx < info.Width; ) {
            const UINT w = dx ? 2 : info.CropW;
            D3D11_BOX box{x + info.CropW - w, y + info.CropH - h, 0, x + info.CropW, y + info.CropH, 1};
            context->CopySubresourceRegion(to, 0, dx, dy, 0, from, 0, &box);
            dx += w;
        }
        dy += h;
    }
    context->Flush();
    const auto hr = device->GetDeviceRemovedReason();
    if (FAILED(hr)) throw Failure{"D3D11 surface copy", int(hr)};
}

template<class F> mfxStatus submit(F call) {
    for (int i = 0; i < 200; ++i) {
        auto status = call();
        if (status != MFX_WRN_DEVICE_BUSY) return status;
        Sleep(2);
    }
    throw Failure{"device busy timeout"};
}

// The request maps output pixel (u,v) to (x + xx*u + xy*v, y + yx*u + yy*v).
// VPP processes the axis-aligned rectangle those samples cover, rotates it
// clockwise and then mirrors it. This table was measured on the target adapter
// (see imag2_vpl_probe): mirroring happens after rotation and all eight maps
// are bit exact for NV12 and P010, so every orthogonal request is expressible.
struct VppGeometry {
    int angle;           // clockwise degrees: 0, 90, 180 or 270
    int mirror;          // MFX_MIRRORING_DISABLED, HORIZONTAL or VERTICAL
    int x, y;            // source rectangle origin, chroma aligned
    int width, height;   // source rectangle size before rotation
};

bool vpp_geometry(const Transcode& t, VppGeometry& g) {
    struct Row {
        int xx, xy, yx, yy, angle, mirror;
    };
    static const Row rows[] = {
        {1, 0, 0, 1, 0, MFX_MIRRORING_DISABLED},
        {-1, 0, 0, -1, 180, MFX_MIRRORING_DISABLED},
        {0, 1, -1, 0, 90, MFX_MIRRORING_DISABLED},
        {0, -1, 1, 0, 270, MFX_MIRRORING_DISABLED},
        {-1, 0, 0, 1, 0, MFX_MIRRORING_HORIZONTAL},
        {1, 0, 0, -1, 0, MFX_MIRRORING_VERTICAL},
        {0, 1, 1, 0, 90, MFX_MIRRORING_HORIZONTAL},
        {0, -1, -1, 0, 270, MFX_MIRRORING_HORIZONTAL},
    };
    for (const auto& r : rows) {
        if (r.xx != t.xx || r.xy != t.xy || r.yx != t.yx || r.yy != t.yy) continue;
        g.angle = r.angle;
        g.mirror = r.mirror;
        // The sampled rectangle is the image of the output grid: a negative
        // step starts at the far edge, so shift the origin by one per step.
        auto axis = [](int start, int u_step, int v_step, int out_w, int out_h, int& origin) {
            const int low = std::min(0, u_step * (out_w - 1)) + std::min(0, v_step * (out_h - 1));
            const int high = std::max(0, u_step * (out_w - 1)) + std::max(0, v_step * (out_h - 1));
            origin = start + low;
            return high - low + 1;
        };
        g.width = axis(t.x, t.xx, t.xy, t.out_w, t.out_h, g.x);
        g.height = axis(t.y, t.yx, t.yy, t.out_w, t.out_h, g.y);
        return true;
    }
    return false;
}

void validate_vpp_transform(const Transcode& t) {
    for (int step : {t.xx, t.xy, t.yx, t.yy})
        if (step < -1 || step > 1) throw Failure{"invalid VPL transform step"};
    if (t.xx * t.xx + t.xy * t.xy != 1 || t.yx * t.yx + t.yy * t.yy != 1 ||
        t.xx * t.yx + t.xy * t.yy != 0)
        throw Failure{"non-orthogonal VPL transform"};
    // Even origins and extents keep 4:2:0 blocks whole. A negative step starts
    // one pixel earlier, which is exactly the odd origin flip the request uses.
    auto axis = [&](int start, int u_step, int v_step, int limit) {
        if (start < 0 || start >= limit || (start & 1) != int(u_step + v_step < 0))
            throw Failure{"invalid VPL chroma origin"};
        const int last = start + u_step * (t.out_w - 1) + v_step * (t.out_h - 1);
        if (last < 0 || last >= limit) throw Failure{"VPL transform outside decoded image"};
    };
    axis(t.x, t.xx, t.xy, t.width);
    axis(t.y, t.yx, t.yy, t.height);
}

// Runs one VPP pass. The decoded surface supplies the requested rectangle and
// the returned surface holds the cropped, rotated and mirrored image at the
// top-left corner, in the same format and bit depth as the source.
void orient_surface(Session& s, mfxFrameSurface1* decoded, const Transcode& t, Surface& out) {
    if (!decoded || !decoded->FrameInterface || !decoded->Info.Width || !decoded->Info.Height)
        throw Failure{"missing decoded VPP input"};
    const auto source = decoded->Info;
    if (source.CropX || source.CropY || source.CropW != t.width || source.CropH != t.height)
        throw Failure{"decoded VPP input already cropped"};
    VppGeometry g{};
    if (!vpp_geometry(t, g)) throw Failure{"unsupported VPP geometry"};
    const bool swapped = g.angle == 90 || g.angle == 270;
    if (g.width != (swapped ? t.out_h : t.out_w) || g.height != (swapped ? t.out_w : t.out_h) ||
        ((g.x | g.y | g.width | g.height) & 1) || g.x < 0 || g.y < 0 ||
        g.x + g.width > t.width || g.y + g.height > t.height)
        throw Failure{"VPP rectangle outside decoded image"};

    mfxExtVPPRotation rotation{};
    rotation.Header = {MFX_EXTBUFF_VPP_ROTATION, sizeof(rotation)};
    rotation.Angle = mfxU16(g.angle);
    mfxExtVPPMirroring mirroring{};
    mirroring.Header = {MFX_EXTBUFF_VPP_MIRRORING, sizeof(mirroring)};
    mirroring.Type = mfxU16(g.mirror);
    mfxExtBuffer* ext[] = {&rotation.Header, &mirroring.Header};

    mfxVideoParam p{};
    p.AsyncDepth = 1;
    p.IOPattern = MFX_IOPATTERN_IN_VIDEO_MEMORY | MFX_IOPATTERN_OUT_VIDEO_MEMORY;
    p.ExtParam = ext;
    p.NumExtParam = 2;
    p.vpp.In = source;
    p.vpp.In.CropX = mfxU16(g.x);
    p.vpp.In.CropY = mfxU16(g.y);
    p.vpp.In.CropW = mfxU16(g.width);
    p.vpp.In.CropH = mfxU16(g.height);
    // VPP requires a non-zero frame rate; the decoder surface leaves it zero.
    p.vpp.In.FrameRateExtN = 30;
    p.vpp.In.FrameRateExtD = 1;
    p.vpp.In.PicStruct = MFX_PICSTRUCT_PROGRESSIVE;
    // The output is allocated by the runtime; 32-pixel alignment is what the
    // hardware pipe uses for its own surfaces.
    p.vpp.Out = p.vpp.In;
    p.vpp.Out.Width = mfxU16((t.out_w + 31) & -32);
    p.vpp.Out.Height = mfxU16((t.out_h + 31) & -32);
    p.vpp.Out.CropX = p.vpp.Out.CropY = 0;
    p.vpp.Out.CropW = mfxU16(t.out_w);
    p.vpp.Out.CropH = mfxU16(t.out_h);

    auto status = s.api.MFXVideoVPP_Init(s.handle, &p);
    s.processing = status >= 0;
    check(status, "MFXVideoVPP_Init");
    // In video memory mode the runtime takes the source rectangle from the
    // surface's own Info, not from the parameter set (a decoder surface still
    // describes the full frame). Without this the pipe rotates the whole frame
    // and rescales it into the requested output size.
    const auto original = decoded->Info;
    decoded->Info.CropX = mfxU16(g.x);
    decoded->Info.CropY = mfxU16(g.y);
    decoded->Info.CropW = mfxU16(g.width);
    decoded->Info.CropH = mfxU16(g.height);
    struct Restore {
        mfxFrameSurface1* frame;
        mfxFrameInfo info;
        ~Restore() { frame->Info = info; }
    } restore{decoded, original};
    (void)restore;
    check(s.api.MFXMemory_GetSurfaceForVPPOut(s.handle, &out.frame), "MFXMemory_GetSurfaceForVPPOut");
    const auto& info = out.frame->Info;
    if (!out.frame->FrameInterface || info.CropX || info.CropY || info.CropW != t.out_w ||
        info.CropH != t.out_h || info.Width < t.out_w || info.Height < t.out_h ||
        ((info.Width | info.Height) & 15) || info.FourCC != source.FourCC ||
        info.Shift != source.Shift || info.BitDepthLuma != source.BitDepthLuma ||
        info.BitDepthChroma != source.BitDepthChroma)
        throw Failure{"unexpected VPP output surface"};
    mfxSyncPoint sync{};
    status = submit([&] {
        return s.api.MFXVideoVPP_RunFrameVPPAsync(s.handle, decoded, out.frame, nullptr, &sync);
    });
    if (status != MFX_ERR_NONE) throw Failure{"MFXVideoVPP_RunFrameVPPAsync", status};
    s.sync(sync);
}

// Map the decoder or VPP surface only for luma statistics. A translation-only
// crop is copied into the encoder later, so use its source origin here.
void activity_map(QuantMap& q, const Transcode& t, const mfxU8* raw, mfxFrameSurface1* surface,
                  bool translated, const mfxFrameInfo& info) {
    const int w = t.out_w, h = t.out_h, bytes = t.depth == 8 ? 1 : 2;
    const bool hevc = t.dst_hevc != 0;
    const int cols = hevc ? 4 : (w + 63) / 64, rows = hevc ? 4 : (h + 63) / 64;
    const auto edge = [hevc](int i, int extent) {
        return hevc ? (i == 4 ? extent : ((extent * i / 4) & ~15)) : std::min(i * 64, extent);
    };
    std::vector<double> scores(cols * rows);
    size_t pitch = size_t(w) * bytes;
    if (surface) {
        const int left = translated ? t.x : 0, top = translated ? t.y : 0;
        if (left < 0 || top < 0 || left + w > surface->Info.CropW || top + h > surface->Info.CropH)
            throw Failure{"IQ crop outside VPL surface"};
        check(surface->FrameInterface->Map(surface, MFX_MAP_READ), "IQ Map");
        const auto& data = surface->Data;
        pitch = (size_t(data.PitchHigh) << 16) | data.PitchLow;
        if (!data.Y || pitch < size_t(left + w) * bytes) {
            surface->FrameInterface->Unmap(surface);
            throw Failure{"invalid IQ luma stride"};
        }
        raw = data.Y + top * pitch + left * bytes;
    }
    double sum = 0, squares = 0;
    for (int y = 0; y < rows; ++y) for (int x = 0; x < cols; ++x) {
        const int right = edge(x + 1, w), bottom = edge(y + 1, h);
        double a = 0;
        int count = 0;
        for (int v = edge(y, h); v < bottom; v += 8) for (int u = edge(x, w); u < right; u += 8) {
            unsigned s = 0, ss = 0, n = 0;
            for (int j = v; j < std::min(v + 8, bottom); ++j) {
                auto p = raw + j * pitch + u * bytes;
                for (int i = u; i < std::min(u + 8, right); ++i, p += bytes) {
                    unsigned val = bytes == 1 ? p[0] : ((p[1] << 8) | p[0]) >> 6;
                    s += val; ss += val * val; ++n;
                }
            }
            a += std::log1p(std::sqrt(double(n * ss - s * s)) / (n * (bytes == 1 ? 1 : 4)));
            ++count;
        }
        a /= count;
        scores[y * cols + x] = a;
        sum += a; squares += a * a;
    }
    if (surface) check(surface->FrameInterface->Unmap(surface), "IQ Unmap");
    const double mean = sum / scores.size();
    const double scale = std::sqrt(std::max(.16, squares / scores.size() - mean * mean));
    const int strength = t.quantization == IqPlus ? 2 : 1;
    if (hevc) {
        q.roi.Header = {MFX_EXTBUFF_ENCODER_ROI, sizeof(q.roi)};
        q.roi.ROIMode = MFX_ROI_MODE_QP_DELTA;
    } else {
        q.seg.Header = {MFX_EXTBUFF_AV1_SEGMENTATION, sizeof(q.seg)};
        q.seg.SegmentIdBlockSize = 64;
        q.seg.NumSegments = 7;
        for (int i = 0; i < 7; ++i) {
            q.seg.Segment[i].FeatureEnabled = MFX_AV1_SEGMENT_FEATURE_ALT_QINDEX;
            q.seg.Segment[i].AltQIndex = mfxI16((i - 3) * strength * 2);
        }
        q.ids.resize(scores.size());
        q.seg.SegmentIds = q.ids.data();
        q.seg.NumSegmentIdAlloc = mfxU32(q.ids.size());
    }
    for (int y = 0; y < rows; ++y) for (int x = 0; x < cols; ++x) {
        int index = y * cols + x;
        double z = (scores[index] - mean) / scale;
        if (!hevc) {
            q.ids[index] = mfxU8(3 + std::round(std::clamp(2 * z, -3., 3.)));
        } else if (std::abs(z) >= .50) {
            auto& r = q.roi.ROI[q.roi.NumROI++];
            r.Left = edge(x, w); r.Top = edge(y, h);
            r.Right = x == cols - 1 ? info.Width : edge(x + 1, w);
            r.Bottom = y == rows - 1 ? info.Height : edge(y + 1, h);
            r.DeltaQP = mfxI16(z < 0 ? -strength : strength);
        }
    }
}

size_t compress_image(Session& s, mfxVideoParam p, const Transcode& t, const mfxU8* input,
                      mfxBitstream& bs, mfxFrameSurface1* decoded = nullptr,
                      mfxFrameSurface1* prepared = nullptr, bool full_range = false) {
    const bool hevc = p.mfx.CodecId == MFX_CODEC_HEVC;
    if (full_range && !hevc) throw Failure{"full-range alpha requires HEVC"};
    // A prepared surface already holds the final image (VPP output); otherwise a
    // full-frame decoded surface is used as is and any crop is copied.
    const bool direct = prepared || (decoded && t.out_w == t.width && t.out_h == t.height);
    if (direct) {
        // Use the decoder's or the processor's actual allocation, which may have
        // less than 64-pixel padding.
        const auto* fixed = prepared ? prepared : decoded;
        p.mfx.FrameInfo.Width = fixed->Info.Width;
        p.mfx.FrameInfo.Height = fixed->Info.Height;
    }
    const auto info = p.mfx.FrameInfo;
    p.IOPattern = MFX_IOPATTERN_IN_VIDEO_MEMORY;
    p.mfx.CodecProfile = mfxU16(hevc ? (info.Shift ? MFX_PROFILE_HEVC_MAIN10 : MFX_PROFILE_HEVC_MAIN) : MFX_PROFILE_AV1_MAIN);
    p.mfx.TargetUsage = mfxU16(8 - t.speed);
    p.mfx.GopPicSize = p.mfx.GopRefDist = 1;
    p.mfx.RateControlMethod = MFX_RATECONTROL_CQP;
    const int loss = 100 - t.quality;
    // Intel HEVC clips QP below 10. Main10 subtracts 6 per additional bit.
    const int hevc_qp = std::max(10, 1 + (loss * 50 + 49) / 99);
    const int qp = hevc ? hevc_qp + (info.Shift ? 12 : 0) : 1 + 2 * loss;
    p.mfx.QPI = p.mfx.QPP = p.mfx.QPB = mfxU16(qp);
    mfxExtVideoSignalInfo signal{};
    signal.Header = {MFX_EXTBUFF_VIDEO_SIGNAL_INFO, sizeof(signal)};
    signal.VideoFormat = 5;
    signal.ColourDescriptionPresent = 1;
    signal.ColourPrimaries = signal.MatrixCoefficients = 1;
    signal.TransferCharacteristics = 13;
    signal.VideoFullRange = full_range ? 1 : 0;
    mfxExtAV1BitstreamParam obu{};
    obu.Header = {MFX_EXTBUFF_AV1_BITSTREAM_PARAM, sizeof(obu)};
    obu.WriteIVFHeaders = MFX_CODINGOPTION_OFF;
    mfxExtBuffer* ext[] = {&signal.Header, &obu.Header, nullptr};
    p.ExtParam = ext;
    p.NumExtParam = hevc ? 1 : 2;
    if (t.quantization != Standard) {
        s.quant = std::make_unique<QuantMap>();
        activity_map(*s.quant, t, input, prepared ? prepared : decoded, decoded && !direct, info);
        if (!hevc || s.quant->roi.NumROI)
            ext[p.NumExtParam++] = hevc ? &s.quant->roi.Header : &s.quant->seg.Header;
    }
    auto status = s.api.MFXVideoENCODE_Init(s.handle, &p);
    s.encoding = status >= 0;
    check(status, "MFXVideoENCODE_Init");
    mfxVideoParam effective{};
    QuantMap actual;
    mfxExtBuffer* readback = nullptr;
    if (s.quant && (!hevc || s.quant->roi.NumROI)) {
        actual.roi.Header = s.quant->roi.Header;
        actual.seg.Header = s.quant->seg.Header;
        actual.ids.resize(s.quant->ids.size());
        actual.seg.SegmentIds = actual.ids.data();
        actual.seg.NumSegmentIdAlloc = mfxU32(actual.ids.size());
        readback = hevc ? &actual.roi.Header : &actual.seg.Header;
        effective.NumExtParam = 1;
        effective.ExtParam = &readback;
    }
    check(s.api.MFXVideoENCODE_GetVideoParam(s.handle, &effective), "MFXVideoENCODE_GetVideoParam");
    if (full_range) {
        // Do not accept initialization alone: some drivers silently normalize
        // unsupported signal metadata. Read into a fresh zeroed extension.
        mfxExtVideoSignalInfo actual_signal{};
        actual_signal.Header = {MFX_EXTBUFF_VIDEO_SIGNAL_INFO, sizeof(actual_signal)};
        mfxExtBuffer* signal_ext[] = {&actual_signal.Header};
        mfxVideoParam signal_params{};
        signal_params.NumExtParam = 1;
        signal_params.ExtParam = signal_ext;
        check(s.api.MFXVideoENCODE_GetVideoParam(s.handle, &signal_params),
              "MFXVideoENCODE_GetVideoParam HEVC alpha full range");
        if (signal_params.NumExtParam != 1 || actual_signal.VideoFullRange != 1 ||
            actual_signal.VideoFormat != signal.VideoFormat ||
            actual_signal.ColourDescriptionPresent != signal.ColourDescriptionPresent ||
            actual_signal.ColourPrimaries != signal.ColourPrimaries ||
            actual_signal.TransferCharacteristics != signal.TransferCharacteristics ||
            actual_signal.MatrixCoefficients != signal.MatrixCoefficients)
            throw Failure{"driver did not preserve HEVC alpha full-range video signal"};
    }
    if (readback && hevc) {
        const auto& want = s.quant->roi;
        if (actual.roi.NumROI != want.NumROI || actual.roi.ROIMode != want.ROIMode)
            throw Failure{"driver changed HEVC ROI count or mode"};
        for (int i = 0; i < want.NumROI; ++i) {
            const auto& a = actual.roi.ROI[i]; const auto& b = want.ROI[i];
            if (a.Left != b.Left || a.Top != b.Top || a.Right != b.Right || a.Bottom != b.Bottom || a.DeltaQP != b.DeltaQP)
                throw Failure{"driver changed HEVC ROI"};
        }
    } else if (readback) {
        const auto& got = actual.seg;
        if (got.NumSegments != 7 || got.SegmentIdBlockSize != 64 || !got.SegmentIds ||
            got.NumSegmentIdAlloc != s.quant->ids.size() || std::memcmp(got.SegmentIds, s.quant->ids.data(), s.quant->ids.size()))
            throw Failure{"driver changed AV1 segment map"};
        for (int i = 0; i < 7; ++i) if (got.Segment[i].AltQIndex != s.quant->seg.Segment[i].AltQIndex)
            throw Failure{"driver changed AV1 segment delta"};
    }
    const auto& codec = effective.mfx;
    if (codec.CodecId != p.mfx.CodecId || codec.CodecProfile != p.mfx.CodecProfile ||
        codec.RateControlMethod != MFX_RATECONTROL_CQP || codec.QPI != qp || codec.GopPicSize != 1 ||
        !matches(codec.FrameInfo, info) || codec.FrameInfo.Width != info.Width || codec.FrameInfo.Height != info.Height)
        throw Failure{"driver changed encoding parameters"};
    Surface frame;
    auto* source = prepared ? prepared : decoded;
    if (!direct) {
        check(s.api.MFXMemory_GetSurfaceForEncode(s.handle, &frame.frame), "MFXMemory_GetSurfaceForEncode");
        frame.validate(info);
        source = frame.frame;
        if (source->Info.Width != info.Width || source->Info.Height != info.Height)
            throw Failure{"encoder surface alignment mismatch"};
        if (decoded) crop_surface(decoded, source, t.x, t.y);
        else frame.transfer(input, nullptr);
    }
    const auto capacity = bs.MaxLength;
    auto* output = bs.Data;
    mfxSyncPoint point{};
    auto encode = [&](mfxFrameSurface1* surface) {
        return submit([&] { return s.api.MFXVideoENCODE_EncodeFrameAsync(s.handle, nullptr, surface, &bs, &point); });
    };
    status = encode(source);
    if (status == MFX_ERR_MORE_DATA) status = encode(nullptr);
    check(status, "MFXVideoENCODE_EncodeFrameAsync");
    s.sync(point);
    if (bs.Data != output || !bs.DataLength || bs.DataOffset > capacity || bs.DataLength > capacity - bs.DataOffset ||
        !(bs.FrameType & MFX_FRAMETYPE_I)) throw Failure{"missing or invalid key frame"};
    if (bs.DataOffset) std::memmove(output, output + bs.DataOffset, bs.DataLength);
    return bs.DataLength;
}

void decompress_image(Session& s, mfxVideoParam p, mfxBitstream& bs, Surface& frame) {
    const auto expected = p.mfx.FrameInfo;
    p.mfx.FrameInfo = {};
    check(s.api.MFXVideoDECODE_DecodeHeader(s.handle, &bs, &p), "MFXVideoDECODE_DecodeHeader");
    auto& info = p.mfx.FrameInfo;
    info.Shift = expected.Shift;
    if (!matches(info, expected)) throw Failure{"sequence dimensions or bit depth mismatch"};
    p.IOPattern = MFX_IOPATTERN_OUT_VIDEO_MEMORY;
    auto status = s.api.MFXVideoDECODE_Init(s.handle, &p);
    s.decoding = status >= 0;
    check(status, "MFXVideoDECODE_Init");
    mfxSyncPoint point{};
    auto decode = [&](mfxBitstream* data, Surface& target) {
        return submit([&] { return s.api.MFXVideoDECODE_DecodeFrameAsync(s.handle, data, nullptr, &target.frame, &point); });
    };
    status = decode(&bs, frame);
    if (bs.DataLength) throw Failure{"unconsumed bytes after picture", status};
    if (status == MFX_ERR_MORE_DATA) status = decode(nullptr, frame);
    check(status, "MFXVideoDECODE_DecodeFrameAsync");
    s.sync(point);
    frame.validate(expected);
    Surface extra;
    status = decode(nullptr, extra);
    if (status != MFX_ERR_MORE_DATA) throw Failure{"expected end of single picture", status};
}

mfxVideoParam params(int hevc, int width, int height, int depth, int alignment) {
    mfxVideoParam p{};
    p.AsyncDepth = 1;
    p.mfx.CodecId = hevc ? MFX_CODEC_HEVC : MFX_CODEC_AV1;
    auto& info = p.mfx.FrameInfo;
    info.FourCC = depth == 10 ? MFX_FOURCC_P010 : MFX_FOURCC_NV12;
    info.ChromaFormat = MFX_CHROMAFORMAT_YUV420;
    info.BitDepthLuma = info.BitDepthChroma = mfxU16(depth);
    info.Shift = depth == 10;
    info.Width = mfxU16((width + alignment - 1) & -alignment);
    info.Height = mfxU16((height + alignment - 1) & -alignment);
    info.CropW = mfxU16(width);
    info.CropH = mfxU16(height);
    info.FrameRateExtN = 30;
    info.FrameRateExtD = 1;
    info.PicStruct = MFX_PICSTRUCT_PROGRESSIVE;
    return p;
}

enum class Mode { Decode, Encode, Transcode };

int run(Mode mode, const Transcode* request, const unsigned char* input, size_t input_len,
        unsigned char* output, size_t capacity, size_t* written, char* error, size_t error_cap,
        bool full_range = false) noexcept {
    if (written) *written = 0;
    if (error && error_cap) error[0] = 0;
    try {
        if (!request) throw Failure{"invalid VPL arguments"};
        const auto t = *request;
        if (t.quantization != Standard && (mode == Mode::Decode || (t.quantization != Iq && t.quantization != IqPlus)
            || t.out_w < 256 || t.out_h < 256)) throw Failure{"invalid VPL quantization"};
        const int width = t.width, height = t.height;
        if (full_range && (mode != Mode::Encode || t.src_hevc != 1 || t.dst_hevc != 1 ||
                           width < 256 || height < 256 || t.quality != 100 || t.quantization != Standard))
            throw Failure{"invalid HEVC alpha encoding parameters"};
        if ((t.src_hevc != 0 && t.src_hevc != 1) || (t.dst_hevc != 0 && t.dst_hevc != 1) ||
            !input || !output || !written || !input_len || !capacity || input_len > UINT32_MAX ||
            capacity > UINT32_MAX || width < 1 || height < 1 || width > 8192 || height > 8192 ||
            (t.depth != 8 && t.depth != 10)) throw Failure{"invalid VPL arguments"};
        if (mode != Mode::Decode && (((t.out_w | t.out_h) & 1) || t.quality < 1 || t.quality > 100 ||
                                     (t.speed != 1 && t.speed != 4 && t.speed != 7)))
            throw Failure{"invalid VPL encoding parameters"};
        if (mode == Mode::Transcode) {
            if (t.out_w < 256 || t.out_h < 256 || t.out_w > 8192 || t.out_h > 8192 ||
                ((t.width | t.height) & 1))
                throw Failure{"invalid VPL crop or transform"};
            validate_vpp_transform(t);
        }
        const size_t raw = (width * height + ((width + 1) & ~1) * ((height + 1) / 2)) * (t.depth == 10 ? 2 : 1);
        if ((mode == Mode::Encode && input_len != raw) || (mode == Mode::Decode && capacity < raw))
            throw Failure{"invalid VPL raw buffer size"};
        auto p = params(t.src_hevc, width, height, t.depth, 64);
        // Keep the bitstream and its storage alive through Close, even on timeout.
        std::vector<mfxU8> bytes;
        mfxBitstream bs{}, encoded{};
        encoded.Data = output;
        encoded.MaxLength = mfxU32(capacity);
        auto session = acquire_session();
        size_t length;
        if (mode == Mode::Encode) {
            length = compress_image(*session, p, t, input, encoded, nullptr, nullptr, full_range);
        } else {
            bytes.assign(input, input + input_len);
            bs.Data = bytes.data();
            bs.DataLength = bs.MaxLength = mfxU32(input_len);
            bs.DataFlag = MFX_BITSTREAM_COMPLETE_FRAME;
            Surface decoded;
            decompress_image(*session, p, bs, decoded);
            if (mode == Mode::Transcode) {
                auto dest = params(t.dst_hevc, t.out_w, t.out_h, t.depth, 16);
                if (t.xx == 1 && t.yy == 1 && !t.xy && !t.yx) {
                    // Pure translation stays on the D3D11 copy fast path.
                    length = compress_image(*session, dest, t, nullptr, encoded, decoded.frame);
                } else {
                    // Rotation and mirroring run in the video processing pipe.
                    Surface oriented;
                    orient_surface(*session, decoded.frame, t, oriented);
                    length = compress_image(*session, dest, t, nullptr, encoded, nullptr, oriented.frame);
                }
            } else {
                decoded.transfer(nullptr, output);
                length = raw;
            }
        }
        // Surfaces are released before any component is closed.
        finish_session(std::move(session));
        *written = length;
        return 0;
    } catch (const Failure& e) {
        if (error && error_cap) std::snprintf(error, error_cap, "Intel VPL %s (%d)", e.stage, e.code);
    } catch (...) {
        if (error && error_cap) std::snprintf(error, error_cap, "Intel VPL internal error");
    }
    return 1;
}

// ---------------------------------------------------------------------------
// VPP geometry capability probe.
//
// Exercises the hardware video processing pipe directly on the adapter and
// reports, for every rotation/mirror combination, whether it initializes and
// which of the eight orthogonal pixel maps it actually produces. This is the
// evidence behind the geometry table used by transcode(); no production path
// depends on it, it is only reachable through the ignored hardware test.
// ---------------------------------------------------------------------------
constexpr int probe_width = 512;
constexpr int probe_height = 288;
constexpr int probe_x = 16;
constexpr int probe_y = 8;
constexpr int probe_crop_w = 256;
constexpr int probe_crop_h = 200;

struct Matrix {
    int xx, xy, yx, yy;
    const char* name;
};

// Each row is the inverse map out(u,v) -> in(x + xx*u + xy*v, y + yx*u + yy*v)
// over the eight elements of the 2-D orthogonal group.
const Matrix matrices[] = {
    {1, 0, 0, 1, "identity"},
    {0, 1, -1, 0, "rot90cw"},
    {-1, 0, 0, -1, "rot180"},
    {0, -1, 1, 0, "rot270cw"},
    {-1, 0, 0, 1, "flipH"},
    {1, 0, 0, -1, "flipV"},
    {0, 1, 1, 0, "transpose"},
    {0, -1, -1, 0, "antitranspose"},
};

int scaled_pattern(int depth, int value) { return depth == 10 ? value * 4 : value; }

int luma_pattern(int i, int j, int depth) {
    const int v = (i * 37 + j * 101 + (i >> 1) * (j >> 1) * 7) % 220;
    return scaled_pattern(depth, 16 + v);
}

int chroma_pattern(int i, int j, int depth, int component) {
    const int v = component ? (i * 29 + j * 61) % 225 : (i * 83 + j * 17) % 225;
    return scaled_pattern(depth, 16 + v);
}

int sample_bytes(const mfxFrameInfo& info) { return info.BitDepthLuma > 8 ? 2 : 1; }

void store_sample(mfxU8* p, int value, int bytes) {
    if (bytes == 1) *p = mfxU8(value);
    else *reinterpret_cast<mfxU16*>(p) = mfxU16(value << 6);
}

int load_sample(const mfxU8* p, int bytes) {
    return bytes == 1 ? *p : int(*reinterpret_cast<const mfxU16*>(p) >> 6);
}

size_t pitch_of(const mfxFrameSurface1* frame) {
    return (size_t(frame->Data.PitchHigh) << 16) | frame->Data.PitchLow;
}

void probe_fill(mfxFrameSurface1* frame, int depth) {
    const auto& info = frame->Info;
    const int bytes = sample_bytes(info);
    const int x = info.CropX, y = info.CropY;
    if (!info.CropW || !info.CropH || ((info.CropW | info.CropH | x | y) & 1))
        throw Failure{"invalid probe crop"};
    check(frame->FrameInterface->Map(frame, MFX_MAP_WRITE), "probe input Map");
    auto& data = frame->Data;
    const size_t pitch = pitch_of(frame);
    if (!data.Y || !data.UV) throw Failure{"missing probe planes"};
    for (int j = 0; j < info.CropH; ++j)
        for (int i = 0; i < info.CropW; ++i)
            store_sample(data.Y + (y + j) * pitch + (x + i) * bytes, luma_pattern(x + i, y + j, depth),
                         bytes);
    for (int j = 0; j < info.CropH / 2; ++j)
        for (int i = 0; i < info.CropW / 2; ++i) {
            mfxU8* p = data.UV + (y / 2 + j) * pitch + (x / 2 + i) * 2 * bytes;
            store_sample(p, chroma_pattern(x / 2 + i, y / 2 + j, depth, 0), bytes);
            store_sample(p + bytes, chroma_pattern(x / 2 + i, y / 2 + j, depth, 1), bytes);
        }
    check(frame->FrameInterface->Unmap(frame), "probe input Unmap");
}

struct Mismatch {
    int count = 0;
    int u = -1, v = -1, got = 0, want = 0;
};

// Compares the whole visible output against every candidate affine map, sample
// by sample, in one pass. The source origin shifts by one for every negative
// step so that the mapped rectangle stays inside the requested crop.
void probe_compare(mfxFrameSurface1* frame, int depth, int out_w, int out_h, Mismatch* results) {
    const auto& info = frame->Info;
    const int bytes = sample_bytes(info);
    check(frame->FrameInterface->Map(frame, MFX_MAP_READ), "probe output Map");
    auto& data = frame->Data;
    const size_t pitch = pitch_of(frame);
    if (!data.Y || !data.UV) throw Failure{"missing probe output planes"};
    for (size_t i = 0; i < std::size(matrices); ++i) results[i] = Mismatch{};
    int x0[std::size(matrices)], y0[std::size(matrices)];
    for (size_t i = 0; i < std::size(matrices); ++i) {
        const auto& m = matrices[i];
        x0[i] = probe_x + (m.xx < 0 ? out_w - 1 : 0) + (m.xy < 0 ? out_h - 1 : 0);
        y0[i] = probe_y + (m.yx < 0 ? out_w - 1 : 0) + (m.yy < 0 ? out_h - 1 : 0);
    }
    auto record = [&](size_t i, int u, int v, int got, int want) {
        auto& result = results[i];
        if (got != want && !result.count++) {
            result.u = u;
            result.v = v;
            result.got = got;
            result.want = want;
        }
    };
    for (int v = 0; v < out_h; ++v)
        for (int u = 0; u < out_w; ++u) {
            const int got = load_sample(data.Y + v * pitch + u * bytes, bytes);
            for (size_t i = 0; i < std::size(matrices); ++i) {
                const auto& m = matrices[i];
                record(i, u, v, got, luma_pattern(x0[i] + m.xx * u + m.xy * v,
                                                  y0[i] + m.yx * u + m.yy * v, depth));
            }
        }
    for (int v = 0; v < out_h; v += 2)
        for (int u = 0; u < out_w; u += 2) {
            const mfxU8* p = data.UV + (v / 2) * pitch + (u / 2) * 2 * bytes;
            for (int c = 0; c < 2; ++c) {
                const int got = load_sample(p + c * bytes, bytes);
                for (size_t i = 0; i < std::size(matrices); ++i) {
                    const auto& m = matrices[i];
                    const int sx = x0[i] + m.xx * u + m.xy * v;
                    const int sy = y0[i] + m.yx * u + m.yy * v;
                    // Chroma lives on the half-resolution grid; luma samples of a
                    // 2x2 block always map to one chroma sample.
                    record(i, u, v, got, chroma_pattern(sx / 2, sy / 2, depth, c));
                }
            }
        }
    check(frame->FrameInterface->Unmap(frame), "probe output Unmap");
}

void probe_line(std::string& text, const char* format, ...) {
    char line[512];
    va_list args;
    va_start(args, format);
    std::vsnprintf(line, sizeof(line), format, args);
    va_end(args);
    text += line;
    text += '\n';
}

// One (depth, angle, mirror) case: initialize VPP on a cropped input and report
// the effective pixel map. Returns without touching the session when Init fails.
void probe_geometry(Session& s, int depth, int angle, int mirror, std::string& text) {
    const bool swapped = angle == 90 || angle == 270;
    const int crop_w = swapped ? probe_crop_h : probe_crop_w;
    const int crop_h = swapped ? probe_crop_w : probe_crop_h;
    const int out_w = probe_crop_w, out_h = probe_crop_h;

    mfxExtVPPRotation rotation{};
    rotation.Header = {MFX_EXTBUFF_VPP_ROTATION, sizeof(rotation)};
    rotation.Angle = mfxU16(angle);
    mfxExtVPPMirroring mirroring{};
    mirroring.Header = {MFX_EXTBUFF_VPP_MIRRORING, sizeof(mirroring)};
    mirroring.Type = mfxU16(mirror);
    mfxExtBuffer* ext[] = {&rotation.Header, &mirroring.Header};

    mfxVideoParam p{};
    p.AsyncDepth = 1;
    p.IOPattern = MFX_IOPATTERN_IN_VIDEO_MEMORY | MFX_IOPATTERN_OUT_VIDEO_MEMORY;
    p.NumExtParam = 2;
    p.ExtParam = ext;
    auto format = [&](mfxFrameInfo& info, int w, int h, int crop_w_, int crop_h_, int x, int y) {
        info.FourCC = depth == 10 ? MFX_FOURCC_P010 : MFX_FOURCC_NV12;
        info.ChromaFormat = MFX_CHROMAFORMAT_YUV420;
        info.BitDepthLuma = info.BitDepthChroma = mfxU16(depth);
        info.Shift = depth == 10;
        info.Width = mfxU16(w);
        info.Height = mfxU16(h);
        info.CropX = mfxU16(x);
        info.CropY = mfxU16(y);
        info.CropW = mfxU16(crop_w_);
        info.CropH = mfxU16(crop_h_);
        info.FrameRateExtN = 30;
        info.FrameRateExtD = 1;
        info.PicStruct = MFX_PICSTRUCT_PROGRESSIVE;
    };
    format(p.vpp.In, probe_width, (probe_height + 63) & -64, crop_w, crop_h, probe_x, probe_y);
    // 32-pixel output alignment matches the reference QSV filter implementation.
    format(p.vpp.Out, (out_w + 31) & -32, (out_h + 31) & -32, out_w, out_h, 0, 0);
    if (probe_x + crop_w > p.vpp.In.Width || probe_y + crop_h > p.vpp.In.Height) {
        probe_line(text, "%d-bit angle=%3d mirror=%d: crop outside input", depth, angle, mirror);
        return;
    }

    const auto query = s.api.MFXVideoVPP_Query(s.handle, &p, &p);
    if (query < 0) {
        probe_line(text, "%d-bit angle=%3d mirror=%d: query=%d", depth, angle, mirror, int(query));
        return;
    }
    const auto init = s.api.MFXVideoVPP_Init(s.handle, &p);
    if (init < 0) {
        probe_line(text, "%d-bit angle=%3d mirror=%d: query=%d init=%d", depth, angle, mirror,
                   int(query), int(init));
        return;
    }
    mfxVideoParam effective{};
    mfxExtVPPRotation effective_rotation{};
    mfxExtVPPMirroring effective_mirroring{};
    mfxExtBuffer* effective_ext[] = {&effective_rotation.Header, &effective_mirroring.Header};
    effective_rotation.Header = {MFX_EXTBUFF_VPP_ROTATION, sizeof(effective_rotation)};
    effective_mirroring.Header = {MFX_EXTBUFF_VPP_MIRRORING, sizeof(effective_mirroring)};
    effective.NumExtParam = 2;
    effective.ExtParam = effective_ext;
    const auto obtained = s.api.MFXVideoVPP_GetVideoParam(s.handle, &effective);
    probe_line(text, "%d-bit angle=%3d mirror=%d: query=%d init=%d params=%d kept=%u out=%dx%d", depth,
               angle, mirror, int(query), int(init), int(obtained), unsigned(effective.NumExtParam),
               int(effective.vpp.Out.CropW), int(effective.vpp.Out.CropH));

    // Surfaces must be released before the component is closed.
    {
        Surface in, out;
        try {
            check(s.api.MFXMemory_GetSurfaceForVPP(s.handle, &in.frame), "MFXMemory_GetSurfaceForVPP");
            check(s.api.MFXMemory_GetSurfaceForVPPOut(s.handle, &out.frame), "MFXMemory_GetSurfaceForVPPOut");
            probe_fill(in.frame, depth);
            mfxSyncPoint sync{};
            const auto status = submit([&] {
                return s.api.MFXVideoVPP_RunFrameVPPAsync(s.handle, in.frame, out.frame, nullptr, &sync);
            });
            if (status != MFX_ERR_NONE) {
                probe_line(text, "%d-bit angle=%3d mirror=%d: run=%d", depth, angle, mirror, int(status));
            } else {
                s.sync(sync);
                const int visible_w = p.vpp.Out.CropW, visible_h = p.vpp.Out.CropH;
                Mismatch results[std::size(matrices)];
                probe_compare(out.frame, depth, visible_w, visible_h, results);
                const char* match = "-";
                int best = INT_MAX, best_u = -1, best_v = -1, best_got = 0, best_want = 0;
                for (size_t i = 0; i < std::size(matrices); ++i) {
                    if (results[i].count < best) {
                        best = results[i].count;
                        best_u = results[i].u;
                        best_v = results[i].v;
                        best_got = results[i].got;
                        best_want = results[i].want;
                        match = results[i].count ? "-" : matrices[i].name;
                    }
                }
                probe_line(text,
                           "%d-bit angle=%3d mirror=%d: run=0 map=%s mismatches=%d (%d,%d) got=%d "
                           "want=%d surface=%dx%d crop=%dx%d",
                           depth, angle, mirror, match, best, best_u, best_v, best_got, best_want,
                           int(out.frame->Info.Width), int(out.frame->Info.Height),
                           int(out.frame->Info.CropW), int(out.frame->Info.CropH));
            }
        } catch (const Failure& e) {
            probe_line(text, "%d-bit angle=%3d mirror=%d: %s (%d)", depth, angle, mirror, e.stage,
                       e.code);
        }
    }
    s.api.MFXVideoVPP_Close(s.handle);
}

// Initialization capability only: no bitstream is produced and no cached
// production session is borrowed. This SDK does not declare a Y800 FourCC;
// monochrome requests therefore retain the NV12/P010 backing format.
struct AlphaProbeCase {
    mfxVideoParam requested{}, queried{}, initialized{}, effective{};
    int query = 0, init = 0, get = 0, close = 0;
    bool queried_ok = false, initialized_ok = false, got = false, closed = false;
};

bool alpha_probe_failure(int status) {
    // Unsupported combinations are measurements, not infrastructure failures.
    return status < 0 && status != MFX_ERR_UNSUPPORTED &&
           status != MFX_ERR_INVALID_VIDEO_PARAM &&
           status != MFX_ERR_INCOMPATIBLE_VIDEO_PARAM &&
           status != MFX_ERR_NOT_IMPLEMENTED;
}

bool alpha_probe_same_format(const mfxVideoParam& a, const mfxVideoParam& b) {
    const auto& x = a.mfx.FrameInfo;
    const auto& y = b.mfx.FrameInfo;
    return a.mfx.CodecId == b.mfx.CodecId && a.mfx.CodecProfile == b.mfx.CodecProfile &&
           a.IOPattern == b.IOPattern && x.ChromaFormat == y.ChromaFormat && x.FourCC == y.FourCC &&
           x.BitDepthLuma == y.BitDepthLuma && x.BitDepthChroma == y.BitDepthChroma &&
           x.Shift == y.Shift && x.Width == y.Width && x.Height == y.Height &&
           x.CropX == y.CropX && x.CropY == y.CropY && x.CropW == y.CropW && x.CropH == y.CropH;
}

void alpha_probe_case(const Api& api, decltype(&::MFXVideoENCODE_Query) query,
                      int hevc, int depth, bool mono, AlphaProbeCase& result) {
    auto& p = result.requested;
    p = params(hevc, 512, 320, depth, 64);
    p.IOPattern = MFX_IOPATTERN_IN_VIDEO_MEMORY;
    p.mfx.FrameInfo.ChromaFormat = mfxU16(mono ? MFX_CHROMAFORMAT_MONOCHROME : MFX_CHROMAFORMAT_YUV420);
    p.mfx.CodecProfile = mfxU16(hevc ? (depth == 10 ? MFX_PROFILE_HEVC_MAIN10 : MFX_PROFILE_HEVC_MAIN)
                                    : MFX_PROFILE_AV1_MAIN);
    p.mfx.TargetUsage = 4;
    p.mfx.GopPicSize = p.mfx.GopRefDist = 1;
    p.mfx.RateControlMethod = MFX_RATECONTROL_CQP;
    p.mfx.QPI = p.mfx.QPP = p.mfx.QPB = 26;
    Session session(api);
    session.open();
    auto input = p;
    result.queried = p;
    result.query = query(session.handle, &input, &result.queried);
    result.queried_ok = true;
    if (alpha_probe_failure(result.query)) throw Failure{"alpha Query", result.query};

    // Test the requested format even if Query rejected or corrected it. Feeding
    // Query's output to Init could silently test 4:2:0 instead of monochrome.
    result.initialized = p;
    result.init = api.MFXVideoENCODE_Init(session.handle, &result.initialized);
    result.initialized_ok = true;
    session.encoding = result.init >= 0;
    if (alpha_probe_failure(result.init)) throw Failure{"alpha Init", result.init};
    if (!session.encoding) return;
    result.get = api.MFXVideoENCODE_GetVideoParam(session.handle, &result.effective);
    result.got = true;
    result.close = api.MFXVideoENCODE_Close(session.handle);
    result.closed = true;
    session.encoding = false;
    if (result.get < 0) throw Failure{"alpha GetVideoParam", result.get};
    if (result.close < 0) throw Failure{"alpha Close", result.close};
}

int alpha_probe(int hevc, int depth, char* report, size_t capacity) noexcept {
    if (report && capacity) report[0] = 0;
    AlphaProbeCase cases[2]{};
    const char* error = nullptr;
    int code = 0;
    try {
        if (!report || !capacity || (hevc != 0 && hevc != 1) || (depth != 8 && depth != 10))
            throw Failure{"invalid_arguments"};
        const auto& api = shared_api();
        // A missing diagnostic symbol must not affect ordinary encoder loading.
        const auto query = api.resolve<decltype(&::MFXVideoENCODE_Query)>("MFXVideoENCODE_Query");
        alpha_probe_case(api, query, hevc, depth, true, cases[0]);
        alpha_probe_case(api, query, hevc, depth, false, cases[1]);
    } catch (const Failure& e) {
        error = e.stage;
        code = e.code;
    } catch (...) {
        error = "internal_error";
    }

    // Fixed-size ASCII JSON; null denotes a call not reached. All strings are
    // compile-time literals, including Failure stages; no driver text is copied.
    char text[4096]{};
    size_t used = 0;
    bool overflow = false;
    auto append = [&](const char* format, auto... args) {
        if (overflow) return;
        const int n = std::snprintf(text + used, sizeof(text) - used, format, args...);
        if (n < 0 || size_t(n) >= sizeof(text) - used) overflow = true;
        else used += size_t(n);
    };
    auto status = [&](const char* key, bool called, int value) {
        if (called) append("\"%s\":%d", key, value);
        else append("\"%s\":null", key);
    };
    auto format = [&](const char* key, const mfxVideoParam& p, bool valid) {
        if (!valid) { append(",\"%s\":null", key); return; }
        const auto& f = p.mfx.FrameInfo;
        append(",\"%s\":{\"chroma\":%u,\"fourcc\":%u,\"luma_bits\":%u,\"chroma_bits\":%u,"
               "\"shift\":%u,\"profile\":%u,\"width\":%u,\"height\":%u}", key,
               unsigned(f.ChromaFormat), unsigned(f.FourCC), unsigned(f.BitDepthLuma),
               unsigned(f.BitDepthChroma), unsigned(f.Shift), unsigned(p.mfx.CodecProfile),
               unsigned(f.Width), unsigned(f.Height));
    };
    append("{\"codec\":\"%s\",\"depth\":%d,\"width\":512,\"height\":320,\"y800_declared\":false,"
           "\"scope\":\"query_init_only\",\"error\":", hevc ? "hevc" : "av1", depth);
    if (error) append("\"%s\"", error);
    else append("null");
    append(",\"code\":%d,\"cases\":[", code);
    for (int i = 0; i < 2; ++i) {
        const auto& r = cases[i];
        append("%s{\"name\":\"%s\",", i ? "," : "", i ? "yuv420" : "monochrome");
        status("query", r.queried_ok, r.query);
        append(","); status("init", r.initialized_ok, r.init);
        append(","); status("get", r.got, r.get);
        append(","); status("close", r.closed, r.close);
        format("requested", r.requested, r.requested.mfx.CodecId != 0);
        format("query_effective", r.queried, r.queried_ok);
        format("init_effective", r.initialized, r.initialized_ok);
        format("effective", r.effective, r.got && r.get >= 0);
        const bool query_same = r.queried_ok && alpha_probe_same_format(r.requested, r.queried);
        const bool init_same = r.initialized_ok && alpha_probe_same_format(r.requested, r.initialized);
        const bool effective_same = r.got && r.get >= 0 && alpha_probe_same_format(r.requested, r.effective);
        const bool exact = query_same && init_same && effective_same && r.closed &&
                           r.query == 0 && r.init == 0 && r.get == 0 && r.close == 0;
        append(",\"query_format_preserved\":%s,\"init_format_preserved\":%s,"
               "\"effective_format_preserved\":%s,\"warning_free_exact_init\":%s}",
               query_same ? "true" : "false", init_same ? "true" : "false",
               effective_same ? "true" : "false", exact ? "true" : "false");
    }
    append("]}");
    if (!report || !capacity) return 1;
    if (overflow || used >= capacity) {
        constexpr char short_report[] = "{\"error\":\"report_capacity\"}";
        if (capacity >= sizeof(short_report)) std::memcpy(report, short_report, sizeof(short_report));
        else if (capacity >= 3) std::memcpy(report, "{}", 3);
        return 1;
    }
    std::memcpy(report, text, used + 1);
    return error ? 1 : 0;
}

int probe(char* report, size_t capacity) noexcept {
    std::string text;
    try {
        const auto& api = shared_api();
        Session session(api);
        session.open();
        for (int depth : {8, 10})
            for (int angle : {0, 90, 180, 270})
                for (int mirror : {MFX_MIRRORING_DISABLED, MFX_MIRRORING_HORIZONTAL,
                                   MFX_MIRRORING_VERTICAL})
                    probe_geometry(session, depth, angle, mirror, text);
    } catch (const Failure& e) {
        probe_line(text, "fatal %s (%d)", e.stage, e.code);
    } catch (...) {
        probe_line(text, "fatal internal error");
    }
    if (report && capacity) {
        const size_t used = std::min(text.size(), capacity - 1);
        std::memcpy(report, text.data(), used);
        report[used] = 0;
    }
    return 0;
}
} // namespace

// DLL hosts must drain the idle sessions after workers exit, before FreeLibrary.
extern "C" void imag2_vpl_release_idle() noexcept { release_idle(); }

// Diagnostic-only observation for the bounded pool regression. Never changes
// ownership or participates in production routing/measurement.
extern "C" size_t imag2_vpl_idle_count() noexcept {
    try {
        auto& pool = idle_pool();
        std::lock_guard<std::mutex> guard(pool.mutex);
        return size_t(std::count_if(pool.slots.begin(), pool.slots.end(),
                                    [](const auto& slot) { return slot != nullptr; }));
    } catch (...) {
        return 0;
    }
}

extern "C" int imag2_vpl(int encode, int hevc, int width, int height, int depth, int quality, int speed,
                         int quantization,
                         const unsigned char* input, size_t input_len, unsigned char* output, size_t capacity,
                         size_t* written, char* error, size_t error_cap) {
    const Transcode t{hevc, hevc, width, height, depth, quality, speed, width, height, 0, 0, 1, 0, 0, 1, quantization};
    return run(encode ? Mode::Encode : Mode::Decode, (encode == 0 || encode == 1) ? &t : nullptr,
               input, input_len, output, capacity, written, error, error_cap);
}

extern "C" int imag2_vpl_transcode(const Transcode* t, const unsigned char* input, size_t input_len,
                                   unsigned char* output, size_t capacity, size_t* written,
                                   char* error, size_t error_cap) noexcept {
    return run(Mode::Transcode, t, input, input_len, output, capacity, written, error, error_cap);
}

// Production HEVC auxiliary alpha retains NV12/P010 and never requests monochrome.
extern "C" int imag2_vpl_hevc_alpha(int width, int height, int depth, int speed,
                                    const unsigned char* input, size_t len,
                                    unsigned char* output, size_t capacity, size_t* written,
                                    char* error, size_t error_cap) noexcept {
    const Transcode t{1, 1, width, height, depth, 100, speed, width, height, 0, 0, 1, 0, 0, 1, Standard};
    return run(Mode::Encode, &t, input, len, output, capacity, written, error, error_cap, true);
}

// Diagnostic entry point for the ignored VPP capability test. Fills a
// human-readable report and never fails the process.
extern "C" int imag2_vpl_probe(char* report, size_t capacity) noexcept {
    return probe(report, capacity);
}

// Returns 0 for measured capability (including unsupported), 1 for an
// infrastructure/argument/report failure. A 4096-byte report buffer suffices.
extern "C" int imag2_vpl_alpha_probe(int hevc, int depth, char* report, size_t capacity) noexcept {
    return alpha_probe(hevc, depth, report, capacity);
}

// JPEG has full-range BT.601 NV12 samples. The caller performs RGB conversion;
// the AV1/HEVC limited-range BT.709 path is deliberately not reused here.
// Baseline interleaved 4:2:0, 8-bit only. Each call exclusively borrows a hardware
// session; JPEG codec state is initialized and closed separately for every call.
extern "C" int imag2_vpl_jpeg(int encode, int width, int height, int quality,
                              const unsigned char* input, size_t input_len,
                              unsigned char* output, size_t capacity, size_t* written,
                              char* error, size_t error_cap) noexcept {
    if (written) *written = 0;
    if (error && error_cap) error[0] = 0;
    try {
        constexpr size_t max_bytes = size_t(512) * 1024 * 1024;
        if ((encode != 0 && encode != 1) || width < 16 || height < 16 || width > 8192 || height > 8192 ||
            ((width | height) & 1) || quality < 1 || quality > 100 || !input || !output || !written ||
            !input_len || !capacity || input_len > max_bytes || capacity > max_bytes)
            throw Failure{"invalid JPEG arguments"};
        const size_t raw = size_t(width) * height * 3 / 2;
        if ((encode && input_len != raw) || (!encode && capacity < raw))
            throw Failure{"invalid JPEG NV12 buffer length"};
        const auto& api = shared_api();
        // Keep every driver-visible allocation alive until surfaces and codec
        // state are destroyed, including any exception during synchronization.
        std::vector<mfxU8> bytes;
        mfxBitstream bs{};
        auto session = acquire_session();
        auto p = params(0, width, height, 8, 16);
        p.mfx.CodecId = MFX_CODEC_JPEG;
        p.mfx.CodecProfile = MFX_PROFILE_JPEG_BASELINE;
        size_t length = 0;
        if (encode) {
            p.IOPattern = MFX_IOPATTERN_IN_VIDEO_MEMORY;
            p.mfx.Interleaved = MFX_SCANTYPE_INTERLEAVED;
            p.mfx.Quality = mfxU16(quality);
            auto status = api.MFXVideoENCODE_Init(session->handle, &p);
            session->encoding = status >= 0;
            check(status, "JPEG MFXVideoENCODE_Init");
            mfxVideoParam effective{};
            check(api.MFXVideoENCODE_GetVideoParam(session->handle, &effective), "JPEG encoder GetVideoParam");
            if (effective.mfx.CodecId != MFX_CODEC_JPEG ||
                effective.mfx.CodecProfile != MFX_PROFILE_JPEG_BASELINE ||
                effective.mfx.Interleaved != MFX_SCANTYPE_INTERLEAVED ||
                effective.mfx.Quality != quality || !matches(effective.mfx.FrameInfo, p.mfx.FrameInfo))
                throw Failure{"driver changed JPEG encoding parameters"};
            Surface frame;
            check(api.MFXMemory_GetSurfaceForEncode(session->handle, &frame.frame), "JPEG GetSurfaceForEncode");
            frame.validate(p.mfx.FrameInfo);
            frame.transfer(input, nullptr);
            bs.Data = output;
            bs.MaxLength = mfxU32(capacity);
            mfxSyncPoint point{};
            auto call = [&](mfxFrameSurface1* surface) {
                return submit([&] { return api.MFXVideoENCODE_EncodeFrameAsync(session->handle, nullptr, surface, &bs, &point); });
            };
            status = call(frame.frame);
            if (status == MFX_ERR_MORE_DATA) status = call(nullptr);
            check(status, "JPEG EncodeFrameAsync");
            session->sync(point);
            if (bs.Data != output || bs.DataLength < 4 || bs.DataOffset > capacity ||
                bs.DataLength > capacity - bs.DataOffset || output[bs.DataOffset] != 0xff ||
                output[bs.DataOffset + 1] != 0xd8 || output[bs.DataOffset + bs.DataLength - 2] != 0xff ||
                output[bs.DataOffset + bs.DataLength - 1] != 0xd9)
                throw Failure{"invalid JPEG encoded bitstream"};
            length = bs.DataLength;
            if (bs.DataOffset) std::memmove(output, output + bs.DataOffset, length);
        } else {
            bytes.assign(input, input + input_len);
            bs.Data = bytes.data();
            bs.DataLength = bs.MaxLength = mfxU32(bytes.size());
            bs.DataFlag = MFX_BITSTREAM_COMPLETE_FRAME;
            p.mfx.FrameInfo = {};
            check(api.MFXVideoDECODE_DecodeHeader(session->handle, &bs, &p), "JPEG DecodeHeader");
            if (p.mfx.CodecProfile != MFX_PROFILE_JPEG_BASELINE ||
                p.mfx.JPEGChromaFormat != MFX_CHROMAFORMAT_YUV420 ||
                p.mfx.JPEGColorFormat != MFX_JPEG_COLORFORMAT_YCbCr ||
                p.mfx.InterleavedDec != MFX_SCANTYPE_INTERLEAVED ||
                p.mfx.FrameInfo.CropW != width || p.mfx.FrameInfo.CropH != height)
                throw Failure{"JPEG requires baseline interleaved YCbCr 4:2:0 with matching dimensions"};
            auto expected = params(0, width, height, 8, 16).mfx.FrameInfo;
            // JPEG DecodeHeader can leave bit-depth fields zero (unspecified).
            p.mfx.FrameInfo.FourCC = MFX_FOURCC_NV12;
            p.mfx.FrameInfo.ChromaFormat = MFX_CHROMAFORMAT_YUV420;
            p.mfx.FrameInfo.BitDepthLuma = p.mfx.FrameInfo.BitDepthChroma = 8;
            p.mfx.FrameInfo.Shift = 0;
            if (!matches(p.mfx.FrameInfo, expected)) throw Failure{"unexpected JPEG decoder layout"};
            p.IOPattern = MFX_IOPATTERN_OUT_VIDEO_MEMORY;
            auto status = api.MFXVideoDECODE_Init(session->handle, &p);
            session->decoding = status >= 0;
            check(status, "JPEG MFXVideoDECODE_Init");
            Surface frame;
            mfxSyncPoint point{};
            auto call = [&](mfxBitstream* stream, Surface& target) {
                point = nullptr;
                return submit([&] { return api.MFXVideoDECODE_DecodeFrameAsync(session->handle, stream, nullptr, &target.frame, &point); });
            };
            status = call(&bs, frame);
            // Match decompress_image's single-picture contract: the complete
            // input must be consumed before draining a delayed first picture.
            if (bs.DataLength) throw Failure{"unconsumed bytes after JPEG picture", status};
            if (status == MFX_ERR_MORE_DATA) {
                if (frame.frame || point) throw Failure{"unexpected JPEG output while requesting data", status};
                status = call(nullptr, frame);
            }
            check(status, "JPEG DecodeFrameAsync");
            session->sync(point);
            frame.validate(expected);
            Surface extra;
            status = call(nullptr, extra);
            // A second output is rejected, but its asynchronous work must finish
            // before releasing the extra surface. Exceptions close the session
            // to abort any task that could not be synchronized.
            if (status >= 0) session->sync(point);
            if (status != MFX_ERR_MORE_DATA || extra.frame || point)
                throw Failure{"expected end of single JPEG picture", status};
            frame.transfer(nullptr, output);
            length = raw;
        }
        finish_session(std::move(session));
        *written = length;
        return 0;
    } catch (const Failure& e) {
        if (error && error_cap) std::snprintf(error, error_cap, "Intel JPEG %s (%d)", e.stage, e.code);
    } catch (...) {
        if (error && error_cap) std::snprintf(error, error_cap, "Intel JPEG internal error");
    }
    return 1;
}

// One Intel JPEG decode followed by one encode on a decoded or VPP-processed
// D3D11 NV12 surface. The affine map and crop use the same verified orthogonal
// table as HEIF transcodes, but retain JPEG's full-range BT.601 samples and do
// not pass through RGB. Output size/quality validation remains here.
int jpeg_transcode(const Transcode* transform, int quality,
                   const unsigned char* input, size_t input_len,
                   unsigned char* output, size_t capacity,
                   unsigned char* reference, size_t reference_capacity,
                   size_t* written, char* error, size_t error_cap) noexcept {
    if (written) *written = 0;
    if (error && error_cap) error[0] = 0;
    try {
        constexpr size_t max_bytes = size_t(512) * 1024 * 1024;
        if (!transform) throw Failure{"invalid JPEG transcode arguments"};
        const auto t = *transform;
        const int width = t.width, height = t.height;
        if (t.depth != 8 || t.src_hevc != 0 || t.dst_hevc != 0 || t.quantization != Standard ||
            t.quality != quality) throw Failure{"invalid JPEG transcode transform"};
        const size_t raw = (size_t(width) * height + ((size_t(width) + 1) & ~size_t(1)) * ((size_t(height) + 1) / 2));
        const size_t out_raw = (size_t(t.out_w) * t.out_h + ((size_t(t.out_w) + 1) & ~size_t(1)) * ((size_t(t.out_h) + 1) / 2));
        if (width < 16 || height < 16 || width > 8192 || height > 8192 ||
            t.out_w < 16 || t.out_h < 16 || t.out_w > 8192 || t.out_h > 8192 ||
            ((width | height | t.out_w | t.out_h) & 1) || quality < 1 || quality > 100 || !input || !output ||
            !reference || reference_capacity != out_raw || !written || !input_len || !capacity ||
            input_len > max_bytes || capacity > max_bytes || out_raw > max_bytes)
            throw Failure{"invalid JPEG transcode arguments"};
        validate_vpp_transform(t);
        const bool identity = t.x == 0 && t.y == 0 && t.xx == 1 && t.yy == 1 &&
                              t.xy == 0 && t.yx == 0 && t.out_w == width && t.out_h == height;
        const auto& api = shared_api();
        std::vector<mfxU8> bytes(input, input + input_len);
        mfxBitstream source{};
        source.Data = bytes.data();
        source.DataLength = source.MaxLength = mfxU32(bytes.size());
        source.DataFlag = MFX_BITSTREAM_COMPLETE_FRAME;
        mfxBitstream encoded{};
        encoded.Data = output;
        encoded.MaxLength = mfxU32(capacity);
        auto session = acquire_session();
        size_t length = 0;
        {
            auto decoder = params(0, width, height, 8, 16);
            decoder.mfx.CodecId = MFX_CODEC_JPEG;
            decoder.mfx.CodecProfile = MFX_PROFILE_JPEG_BASELINE;
            decoder.mfx.FrameInfo = {};
            check(api.MFXVideoDECODE_DecodeHeader(session->handle, &source, &decoder), "JPEG DecodeHeader");
            if (decoder.mfx.CodecId != MFX_CODEC_JPEG ||
                decoder.mfx.CodecProfile != MFX_PROFILE_JPEG_BASELINE ||
                decoder.mfx.JPEGChromaFormat != MFX_CHROMAFORMAT_YUV420 ||
                decoder.mfx.JPEGColorFormat != MFX_JPEG_COLORFORMAT_YCbCr ||
                decoder.mfx.InterleavedDec != MFX_SCANTYPE_INTERLEAVED ||
                decoder.mfx.FrameInfo.CropW != width || decoder.mfx.FrameInfo.CropH != height)
                throw Failure{"JPEG transcode requires baseline interleaved YCbCr 4:2:0 with matching dimensions"};
            auto expected = params(0, width, height, 8, 16).mfx.FrameInfo;
            decoder.mfx.FrameInfo.FourCC = MFX_FOURCC_NV12;
            decoder.mfx.FrameInfo.ChromaFormat = MFX_CHROMAFORMAT_YUV420;
            decoder.mfx.FrameInfo.BitDepthLuma = decoder.mfx.FrameInfo.BitDepthChroma = 8;
            decoder.mfx.FrameInfo.Shift = 0;
            if (!matches(decoder.mfx.FrameInfo, expected)) throw Failure{"unexpected JPEG decoder layout"};
            decoder.IOPattern = MFX_IOPATTERN_OUT_VIDEO_MEMORY;
            auto status = api.MFXVideoDECODE_Init(session->handle, &decoder);
            session->decoding = status >= 0;
            check(status, "JPEG transcode MFXVideoDECODE_Init");
            Surface decoded;
            mfxSyncPoint point{};
            auto decode = [&](mfxBitstream* data, Surface& target) {
                point = nullptr;
                return submit([&] { return api.MFXVideoDECODE_DecodeFrameAsync(session->handle, data, nullptr, &target.frame, &point); });
            };
            status = decode(&source, decoded);
            if (source.DataLength) throw Failure{"JPEG transcode left compressed input unconsumed", status};
            if (status == MFX_ERR_MORE_DATA) {
                if (decoded.frame || point) throw Failure{"JPEG transcode produced unexpected early frame", status};
                status = decode(nullptr, decoded);
            }
            check(status, "JPEG transcode MFXVideoDECODE_DecodeFrameAsync");
            session->sync(point);
            decoded.validate(expected);
            Surface extra;
            status = decode(nullptr, extra);
            if (status >= 0) session->sync(point);
            if (status != MFX_ERR_MORE_DATA || extra.frame || point)
                throw Failure{"JPEG transcode expected one picture only", status};

            Surface oriented;
            mfxFrameSurface1* final_frame = decoded.frame;
            if (!identity) {
                orient_surface(*session, decoded.frame, t, oriented);
                final_frame = oriented.frame;
            }
            auto encoder = params(0, t.out_w, t.out_h, 8, 16);
            encoder.mfx.CodecId = MFX_CODEC_JPEG;
            encoder.mfx.CodecProfile = MFX_PROFILE_JPEG_BASELINE;
            encoder.IOPattern = MFX_IOPATTERN_IN_VIDEO_MEMORY;
            encoder.mfx.Interleaved = MFX_SCANTYPE_INTERLEAVED;
            encoder.mfx.Quality = mfxU16(quality);
            encoder.mfx.FrameInfo.Width = final_frame->Info.Width;
            encoder.mfx.FrameInfo.Height = final_frame->Info.Height;
            status = api.MFXVideoENCODE_Init(session->handle, &encoder);
            session->encoding = status >= 0;
            check(status, "JPEG transcode MFXVideoENCODE_Init");
            mfxVideoParam effective{};
            check(api.MFXVideoENCODE_GetVideoParam(session->handle, &effective), "JPEG transcode encoder GetVideoParam");
            if (effective.mfx.CodecId != MFX_CODEC_JPEG ||
                effective.mfx.CodecProfile != MFX_PROFILE_JPEG_BASELINE ||
                effective.mfx.Interleaved != MFX_SCANTYPE_INTERLEAVED ||
                effective.mfx.Quality != quality || !matches(effective.mfx.FrameInfo, encoder.mfx.FrameInfo) ||
                effective.mfx.FrameInfo.Width != encoder.mfx.FrameInfo.Width ||
                effective.mfx.FrameInfo.Height != encoder.mfx.FrameInfo.Height)
                throw Failure{"driver changed JPEG transcode encoding parameters"};
            mfxSyncPoint encode_point{};
            auto call = [&](mfxFrameSurface1* surface) {
                return submit([&] { return api.MFXVideoENCODE_EncodeFrameAsync(session->handle, nullptr, surface, &encoded, &encode_point); });
            };
            status = call(final_frame);
            if (status == MFX_ERR_MORE_DATA) status = call(nullptr);
            check(status, "JPEG transcode MFXVideoENCODE_EncodeFrameAsync");
            session->sync(encode_point);
            if (encoded.Data != output || encoded.DataLength < 4 || encoded.DataOffset > capacity ||
                encoded.DataLength > capacity - encoded.DataOffset || output[encoded.DataOffset] != 0xff ||
                output[encoded.DataOffset + 1] != 0xd8 ||
                output[encoded.DataOffset + encoded.DataLength - 2] != 0xff ||
                output[encoded.DataOffset + encoded.DataLength - 1] != 0xd9)
                throw Failure{"invalid JPEG transcoded bitstream"};
            length = encoded.DataLength;
            if (encoded.DataOffset) std::memmove(output, output + encoded.DataOffset, length);
            // Return the decoder's visible NV12 samples after encoding. Rust
            // unpacks these full-range BT.601 samples into the independent
            // quality reference used by the ordinary Intel JPEG path too.
            if (identity) decoded.transfer(nullptr, reference);
            else oriented.transfer(nullptr, reference);
        }
        // The decoded and encoded surfaces are released before component close.
        finish_session(std::move(session));
        *written = length;
        return 0;
    } catch (const Failure& e) {
        if (error && error_cap) std::snprintf(error, error_cap, "Intel JPEG transcode %s (%d)", e.stage, e.code);
    } catch (...) {
        if (error && error_cap) std::snprintf(error, error_cap, "Intel JPEG transcode internal error");
    }
    return 1;
}

// Preserve the original identity entry point. The region entry point receives
// the same affine map as HEIF/VPP transcode and may rotate, mirror and crop the
// decoded full-range BT.601 NV12 frame before the JPEG encoder consumes it.
extern "C" int imag2_vpl_jpeg_transcode(int width, int height, int quality,
                                        const unsigned char* input, size_t input_len,
                                        unsigned char* output, size_t capacity,
                                        unsigned char* reference, size_t reference_capacity,
                                        size_t* written, char* error, size_t error_cap) noexcept {
    const Transcode t{0, 0, width, height, 8, quality, 0, width, height, 0, 0, 1, 0, 0, 1, Standard};
    return jpeg_transcode(&t, quality, input, input_len, output, capacity,
                          reference, reference_capacity, written, error, error_cap);
}

extern "C" int imag2_vpl_jpeg_transcode_region(const Transcode* transform, int quality,
                                               const unsigned char* input, size_t input_len,
                                               unsigned char* output, size_t capacity,
                                               unsigned char* reference, size_t reference_capacity,
                                               size_t* written, char* error, size_t error_cap) noexcept {
    return jpeg_transcode(transform, quality, input, input_len, output, capacity,
                          reference, reference_capacity, written, error, error_cap);
}
