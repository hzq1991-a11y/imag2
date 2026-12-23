"""Package prebuilt Windows x64 binaries (Python 3.11+)."""
import argparse
import hashlib
import json
from pathlib import Path
import tomllib
import zipfile


ROOT = Path(__file__).resolve().parents[1]
VIPS = 'third_party/libvips-all-8.19.0/vips-dev-8.19'
JXL = 'third_party/libjxl-0.13.0/x64-windows'
HEIF = 'third_party/heif-verify'
JPEGLI = 'third_party/jpegli-0.12.0'
LOCK = 'third_party/dependencies.lock.json'

# Freeze the accepted bin/ inventories. A glob would silently allow missing
# companion DLLs or include unrelated binaries deposited in these directories.
RUNTIMES = {
    VIPS: '''libaom libarchive-13 libbrotlicommon libbrotlidec libbrotlienc libc++
             libcairo-2 libcfitsio libcgif-0 libdicom-1 libexif-12 libexpat-1
             libffi-8 libfftw3-3 libfontconfig-1 libfreetype-6 libfribidi-0 libgio-2.0-0
             libglib-2.0-0 libgmodule-2.0-0 libgobject-2.0-0 libharfbuzz-0 libheif
             libhwy libIex-3_1 libIlmThread-3_1 libimagequant libjpeg-62 libjxl
             libjxl_cms libjxl_threads liblcms2-2 libMagickCore-7.Q16HDRI-10
             libmatio-14 libniftiio libOpenEXR-3_1 libopenjp2 libopenslide-1 libpango-1.0-0
             libpangocairo-1.0-0 libpangoft2-1.0-0 libpixman-1-0 libpng16-16
             libpoppler-166 libpoppler-glib-8 libraw_r-25 librsvg-2-2 libsharpyuv-0
              libsqlite3-0 libtiff-6 libuhdr libunwind libvips-42
             libwebp-7 libwebpdemux-2 libwebpmux-3 libxml2-16 libz1 libznz libzstd
             vips-modules-8.19/vips-jxl vips-modules-8.19/vips-magick
             vips-modules-8.19/vips-openslide vips-modules-8.19/vips-poppler''',
    # The standalone JXL API and thread runner don't use the cjxl/djxl file codecs.
    JXL: 'brotlicommon brotlidec brotlienc jxl jxl_cms jxl_threads',
    HEIF: 'heif libde265',
    # Self-built jpegli 0.12.0 bridge: a single import-free DLL loaded lazily.
    JPEGLI: 'jpegli',
}
VIPS_CONFIG = (
    'etc/fonts/fonts.conf',
    *(f'etc/fonts/conf.d/{name}.conf' for name in '''
      10-hinting-slight 10-scale-bitmap-fonts 10-sub-pixel-none 10-yes-antialias
      11-lcdfilter-default 20-unhint-small-vera 30-metric-aliases 40-nonlatin
      45-generic 45-latin 48-guessfamily 48-spacing 49-sansserif 50-user 51-local
      60-generic 60-latin 65-fonts-persian 65-nonlatin 69-unifont
      70-no-bitmaps-except-emoji 80-delicious 90-synthetic'''.split()),
    *(f'etc/ImageMagick-7/{name}.xml' for name in '''
      colors delegates log mime policy quantization-table thresholds type-apple
      type-dejavu type-ghostscript type-urw-base35-type1 type-urw-base35 type-windows type'''.split()),
    *(f'share/ImageMagick-7/{name}.xml' for name in ('english', 'francais', 'locale')),
)
EXAMPLES = '''dng-cfa-jxl dng-cfa-restore dng-jxl dng-srgb16-tiff intel-avif-10 intel-avif intel-avif-8k intel-decode intel-heic-10 intel-heic intel-jpeg jpegli-photo
              jpeg-to-jxl jxl-lossless jxl-to-jpeg nvidia-avif-10 nvidia-avif nvidia-avif-8k nvidia-avif-hq nvidia-jpeg
              nvidia-avif-iq-plus nvidia-decode nvidia-heic-10 nvidia-heic preserve-png remove-gps-png
              srgb-png web-images vips-photo-srgb vips-smartcrop-webp vips-svg-gif'''
JXL_LICENSES = 'brotli giflib highway libjpeg-turbo libjxl libpng libwebp sjpeg skcms zlib'
JPEGLI_LICENSES = ('LICENSE', 'LICENSE.highway', 'LICENSE.libjpeg-turbo.md', 'LICENSE.lcms')
SOURCE_NOTICES = ('lcms2-2.20/LICENSE', 'libheif-1.23.7/COPYING', 'libde265-1.1.3/COPYING',
                  'libjxl-0.13.0/PATENTS', 'vips-8.19.0/libvips/foreign/libnsgif/COPYING')
NV_HEADERS = ('dynlink_cuda.h', 'dynlink_cuviddec.h', 'dynlink_nvcuvid.h', 'nvEncodeAPI.h')

START = '''imag2 {version} · Windows x64 便携版

1. 在资源管理器中右键 ZIP，选择“全部解压”，解压到工作区外的普通用户目录（如“文档”下的新文件夹）。
2. 双击解压后的 imag2-desktop.exe，无需管理员权限。不要在 ZIP 或工作区内直接启动。请保留同级 third_party 文件夹及其目录结构。
3. 在“关于”页检测或补装缺失运行库。下载代理留空时读取环境变量，可填 http://127.0.0.1:7890 或 off 直连。勾选“仅离线”可使用本地归档。硬件编解码需要兼容的显卡和系统驱动。
4. 用“打开工作流”加载 examples 下的示例。先用照片副本测试，保留原片。命令行可在解压目录运行 .\\imag2.exe doctor。
5. 默认与每张输入图片同目录输出，重名自动编号。需要集中保存时，在“输出”页选择“自定义目录”，命令行 run 使用 --output 指定目录。
6. 输入页选择解码器，动作和输出页按分类选择 libvips 选项。详情见 docs/LIBVIPS.md。命令行执行 .\\imag2.exe vips smartcrop 可查看参数。
7. AVIF 或 HEIC 硬编码可选“色度采样 → 高质量 · 4:2:0”。用“精确导出”查看效果。可加载 examples/nvidia-avif-hq.json 试用。已有的 YUV 直通转码无需重新采样。
8. AVIF/HEIC 硬编码可在“量化”中选择 IQ 或 IQ+，原生 NVIDIA 与 Intel 均支持。自动或 NVIDIA 后端设置了 IMAG2_FFMPEG 时只允许标准量化；显式 Intel 不受该变量影响。加载 examples/nvidia-avif-iq-plus.json 可试用 10 位 IQ+。不同图片的画质和体积变化不同。
9. 硬件导出支持 Strip / Preserve / RemoveGps 常规元数据（本项目布局的 EXIF/XMP）与 Unmanaged / PreserveIcc / ConvertSrgb 色彩策略（RGB ICC）；第三方 HEIC 的普通元数据保留仍不支持（可选 Strip），其受限 RGB ICC 可用于保留或转换。TagSrgb 目前不支持硬件 AVIF/HEIC 与 JXL 像素工作流。
10. v19 为 libvips 原生 jpegsave / pngsave / webpsave / tiffsave 开放相同的元数据和 ICC 策略。活动策略只限单帧主 JPEG、PNG、WebP 或单图经典 TIFF，并限制未经色彩空间验证的动作；拒绝会在预检中报告，不会静默降级。可加载 examples/vips-photo-srgb.json 试用“缩小并转为 sRGB”。
11. DNG 普通转图请保持输入“自动识别”，加载 examples/srgb-png.json 或 examples/web-images.json。输入页快速浏览源图，动作和输出页查看工作流。导出从主 RAW 全尺寸显影，元数据选 strip，颜色选 unmanaged、tag_srgb 或 convert_srgb。tag_srgb 可为已显式转换到 sRGB 的 RGB/RGB16 像素嵌入标准 ICC，不改变样本或位深。Bayer CFA 原片请用 v27 的专用实验归档和恢复预设，标准 dng-jxl 仍仅写入 LinearRaw。
12. v21 命令行支持断点恢复。首次执行 .\\imag2.exe run --workflow examples/web-images.json --manifest batch.jsonl --output converted photos ，中断后用 .\\imag2.exe resume batch.jsonl 继续。只恢复自己生成的清单。已完成项核对 SHA-256 后跳过，原图或已完成输出变化时停止。每次 --report 请选新文件。详见 docs/RECOVERY.md。

13. v23 加快输入页的 WebP、PNG 缩略图加载。JPEG、WebP 和 JXL 小图可能使用近似解码，不能据此判断完整性或细节。可在输出页查看“精确导出”。
14. v24 修正 DNG 镜像方向。需要 16 位输出时可加载 examples/dng-srgb16-tiff.json。该预设写入无压缩 RGB16 TIFF。普通动作可能降到 8 位，请保持示例操作链。
15. v25 新增 tag_srgb 色彩策略：无嵌入 ICC 的输入可显式标记为标准 sRGB 并写入内置 ICC，不转换像素、不降低位深；已有 ICC 的输入请用 preserve_icc 或 convert_srgb。16 位示例现默认嵌入 sRGB ICC，如需无 ICC 输出请将色彩策略改回 unmanaged。JXL、硬件 AVIF/HEIC 与带有 ICC 的输入不接受该策略。

16. v26 可运行 .\\imag2.exe inspect-dng --camera photo.dng 查看相机、曝光、白平衡、黑白电平和裁切标签。缺失字段省略，异常字段见 camera.issues。此命令只读，普通显影的 strip 策略不变。
17. v27 新增 imag2 专用 CFA 无损归档（schema 4）：用 examples/dng-cfa-jxl.json 压缩无压缩 16 位 2×2 Bayer DNG，imag2 可重新输入、预览及显影；用 examples/dng-cfa-restore.json 逐字节恢复原片并核对 SHA-256。归档保留相机元数据，自动解码依赖项目随包 libjxl，外部 RAW 软件不保证兼容。请保留原片；旧 LinearRaw DNG JXL 继续可用。
18. v30 起 HEIC 支持 NVIDIA/Intel 双图硬件编码保留 Alpha，Alpha 为有损编码；详情见 docs/GPU-ALPHA.md。AVIF 硬件导出仍要求动作后的图像无 Alpha，可先用 flatten 合成背景。
19. v31/v32 修复目录遍历预算、临时文件身份检查、工作流索引保护、报告路径冲突、显式 TIFF 单页及 JPEG/WebP 原图预算。硬件导出只接受已确认尺寸语义的动作，未验证动作会在预检中提示使用软件导出。
20. v33 新增显式 Intel JPEG：加载 examples/intel-jpeg.json，普通像素输入可硬编 JPEG，baseline JPEG 可硬解至 JPEG/PNG/TIFF/WebP 无损，后三种仍由 libvips 软件编码。工作流后端写 intel，报告 ID 为 intel-jpeg；仅 Strip + Unmanaged、无显式加载器、baseline 8 位 YCbCr 4:2:0 单交错扫描 JPEG，宽高 16–8192 偶数且受驱动限制。progressive、灰度、CMYK、4:4:4、MPO、多图、奇数尺寸 JPEG 明确拒绝且不回退。HEIF 源转 JPEG 仍优先 HEIF 硬解 + 软件 JPEG，JXL/reconstruction 保留独立路径，默认 Auto 软件 JPEG 保持原有支持。RGB/NV12 全范围 BT.601 转换在 CPU，每次新建会话，512×288 冷调用约 440 ms，不承诺提速。普通 doctor 不探测 GPU，doctor --gpu 分别报告 intel-jpeg 编解码状态。
21. v33 为本项目规范双 item HEIC Alpha 加入 NVDEC/oneVPL 8/10 位双图硬解：主图 limited BT.709，辅助全范围 Y 接回 Alpha，10 位 Alpha 截位与独立 libheif 一致。第三方任意 Alpha 布局和 AVIF Alpha 仍不支持，显式 FFmpeg Alpha 兼容 CPU 路径不变。2048×1152 样本通过 cargo test --release 测量，报告 build_profile=release；后端2线程、2048 MiB、每个解码器预热1次、本机热进程3轮中位，CPU/硬解耗时比1.26–2.61，仅限此样本；计时含读取、提取与CPU转换，排除预检、探测、输出编码及验证。旧debug数据的Rust转换未优化，仅保留为历史，不代表发布性能；详见 docs/GPU-ALPHA.md。
22. v34 把硬解后软件输出扩展到 Intel JPEG 的普通像素 JXL 与显式 libvips saver；Intel JPEG 每次新建会话。v35 为 Intel JPEG 全范围 BT.601 RGB8↔NV12 转换增加偶行带并行，并完成 NVIDIA 驱动 JPEG Hybrid（CUDA+CPU）的解码验证。两者均不保证完整任务比 Auto 软件更快。
23. v36/v37 将 NVIDIA JPEG Hybrid 接入显式 backend=nvidia 的 JPEG 输入：可硬解后由 libvips 软件编码 JPEG、PNG、TIFF、WebP 无损或 JXL，不会伪装成有 NVIDIA JPEG 硬编。v37 复用进程内 CUDA primary context/驱动模块并保留逐图资源生命周期；显式 NVIDIA 是 opt-in，普通 Auto JPEG 仍走软件。NVIDIA JPEG 只支持严格 baseline 4:2:0 8 位单帧、偶数尺寸及 Strip+Unmanaged。
24. v38 为 Intel oneVPL 复用至多四个空闲独占会话，并按实际写入长度接收原生输出缓冲，不缓存逐图组件；.jpg/.jpeg/.jpe/.jif/.jfi/.jfif 只决定路由，仍执行同一严格内容校验。
25. v39/v41 为显式 Intel、合规 JPEG→JPEG 增加同会话 D3D11 表面直传：身份像素不经编码前 RGB 往返；全部 EXIF 方向及偶数对齐的裁剪、90° 旋转与翻转由同会话 VPP 完成。其他目标、缩放、调色和跨厂商组合仍走原路线，不宣称全 GPU 管线或超过 Auto。被 v40 实验否定的“仅额外硬解 JPEG 再转 CPU RGB 后硬编 AVIF/HEIC”未进入生产。
26. v42 为 NVIDIA JPEG 与 Intel 共用的 RGB8↔NV12 色彩桥增加运行时 AVX2 分派与标量回退，整数系数、舍入与钳位保持逐字节一致。纯转换 5K 单线程分别约 1.63×/2.71×，完整任务只有有限收益，默认 Auto 不变。
27. v43 对 google/wuffs 的 PNG 解码候选实测后不合入：Wuffs 没有 PNG 编码器，候选在所有实际 PNG 输入对照中均比现有 libvips 路径慢；仅保留负结果归档，生产不依赖 Wuffs。PNG 继续使用随包 libvips，发布包未包含私有 out/ 实验数据。
28. v44 改进大图像素预算与硬编尺寸报错，并修正 Intel 超大单帧 AV1 的 level 声明，使独立软件完整解码通过。约 1 亿像素的照片可能超过默认像素/内存预算：8742×11656 原图的 JXL 严格重构实测可用 --max-pixels 120000000 --memory-mb 12288。AVIF/HEIC 原尺寸超过8192时仍需显式缩放，加载 examples/nvidia-avif-8k.json 或 examples/intel-avif-8k.json；其他比例须检查最终两边都是偶数。详情与完整命令见 docs/LARGE-IMAGES.md，默认资源预算未改。
29. v45 为严格 JPEG→JXL、完整重构校验和 JXL→JPEG 恢复接入 libjxl 内部线程；v46 将 JXL→JPEG 恢复内存估算独立为 像素数×32+JXL源字节数×8+64MiB（编码仍按 像素数×96+JPEG源字节数×8+64MiB）。v47 起每任务默认 4 个内部线程，不随 --workers 变化；文件并发默认仍为 2，可显式使用 --workers 6。桌面用启动参数 --backend-threads N、CLI 用 --backend-threads 覆盖为 1..64；libvips 进程线程加载后固定，改变需重启。内存估算为保守准入值而非硬限制，线程数不能消除库内串行阶段或保证跑满 CPU。详情见 docs/LARGE-IMAGES.md。
30. v48 新增“JPEG · jpegli”输出与 jpegli 工作流编码器（quality 1..100、background RGB，与 JPEG 共用表单、元数据与 ICC 策略）；jpegli 0.12.0 DLL 随包提供，由 LazyJpegli 懒加载——启动与普通 JPEG 任务不加载，只有 jpegli 编码预检/执行或显式 doctor/deps 探测才加载并校验桥 ABI。显式库路径可用 --jpegli-library 或 IMAG2_JPEGLI_DLL。JXL、AVIF/HEIC 硬件解码输入、ICC 保留/转换与交互预览已接入。桌面设置（文件并发、内部线程、内存/像素/输入/文件数上限、下载代理与离线开关）改动后自动写到程序同目录 imag2-settings.json，重启沿用（显式 --backend-threads 优先）；工作流预设仍只保存管线字段，不写入全局设置。依赖管理与关于使用同一份检测结果，必需运行库齐全时显示绿色“运行库齐全”，不再固定提示缺失。

普通转换需要 libvips。旧工作流若指定 raster，请在副本中将 backend 改为 vips 或 auto，并在导出前检查预览。
本软件按 GNU GPL-3.0-or-later 发布；第三方组件保留各自许可证，详见 COPYING、THIRD_PARTY_NOTICES.md、SOURCE-OFFER.md 与 licenses。
原生依赖版本与来源见 third_party/dependencies.lock.json，许可文本见 third_party 各组件目录及 licenses。
'''


def sha256(path: Path) -> str:
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def check_x64(path: Path) -> None:
    with path.open('rb') as stream:
        header = stream.read(64)
        stream.seek(int.from_bytes(header[60:64], 'little'))
        if not header.startswith(b'MZ') or stream.read(6) != b'PE\0\0\x64\x86':
            raise ValueError(f'Expected a Windows x64 binary: {path}')
        if path.suffix == '.exe':
            stream.seek(int.from_bytes(header[60:64], 'little') + 24 + 68)
            expected = 2 if path.name == 'imag2-desktop.exe' else 3
            if int.from_bytes(stream.read(2), 'little') != expected:
                raise ValueError(f'Incorrect Windows subsystem: {path}')


def inputs(root: Path) -> dict[str, Path]:
    files = {exe: root / 'target/release' / exe for exe in ('imag2.exe', 'imag2-desktop.exe')}
    for directory, names in RUNTIMES.items():
        for name in names.split():
            relative = f'{directory}/bin/{name}.dll'
            files[relative] = root / relative
    for name in VIPS_CONFIG:
        files[f'{VIPS}/{name}'] = root / VIPS / name
    for name in EXAMPLES.split():
        files[f'examples/{name}.json'] = root / f'examples/{name}.json'
    for relative in ('Cargo.lock', 'COPYING', 'THIRD_PARTY_NOTICES.md', 'SOURCE-OFFER.md',
                     'docs/LIBVIPS.md', 'docs/RECOVERY.md', 'docs/GPU-ALPHA.md', 'docs/LARGE-IMAGES.md', LOCK, f'{VIPS}/versions.json', f'{VIPS}/LICENSE',
                     'third_party/libvpl/LICENSE'):
        files[relative] = root / relative
    for name in JXL_LICENSES.split():
        relative = f'{JXL}/licenses/LICENSE.{name}'
        files[relative] = root / relative
    for name in JPEGLI_LICENSES:
        files[f'licenses/jpegli/{name}'] = root / JPEGLI / name
    for relative in SOURCE_NOTICES:
        files[f'licenses/{relative}'] = root / 'third_party/sources' / relative

    for member, path in files.items():
        if not path.is_file() or not path.stat().st_size or path.resolve() != path:
            raise ValueError(f'Missing, empty or linked package input: {path}')
        if member.endswith(('.exe', '.dll')):
            check_x64(path)

    lock = json.loads(files[LOCK].read_text(encoding='utf-8'))
    dependencies = {item['name']: item for item in lock['dependencies']}
    for name in ('libvips', 'Little-CMS', 'libjxl', 'libheif-verify', 'libde265', 'jpegli'):
        binary = dependencies[name]['binary']
        runtime = files['third_party/' + binary['runtime']]
        # The upstream VIPS/JXL digests identify archives, not individual DLLs.
        if 'archive' not in binary and 'sha256' in binary and sha256(runtime) != binary['sha256']:
            raise ValueError(f'Runtime SHA-256 differs from lock: {runtime}')
    return files


def nv_notices(root: Path) -> bytes:
    notices = []
    for name in NV_HEADERS:
        path = root / 'third_party/nv-codec-headers/include/ffnvcodec' / name
        notice, end, _ = path.read_bytes().partition(b'*/')
        if not notice.startswith(b'/*') or not end or b'Permission is hereby granted' not in notice:
            raise ValueError(f'Missing header license: {path}')
        notices.append(name.encode('ascii') + b'\n' + notice + end)
    return b'\n\n'.join(notices) + b'\n'


def package(root: Path, output: Path | None = None, label: str | None = None) -> tuple[Path, str]:
    root = root.resolve()
    with (root / 'Cargo.toml').open('rb') as stream:
        version = tomllib.load(stream)['workspace']['package']['version']
    if label is not None:
        if not label or any(c not in 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.-_' for c in label):
            raise ValueError('Release label must contain only ASCII letters, digits, dot, dash or underscore')
        version = label
    if output is None:
        output = root / 'out' / f'imag2-{version}-windows-x64-test.zip'
    if output.suffix.lower() != '.zip':
        raise ValueError('Output must be a .zip file')
    files = inputs(root)
    notices = nv_notices(root)
    output.parent.mkdir(parents=True, exist_ok=True)
    # Exclusive creation happens before cleanup so an existing file is never deleted.
    stream = output.open('xb')
    try:
        with stream, zipfile.ZipFile(stream, 'w', zipfile.ZIP_DEFLATED) as archive:
            archive.writestr('README.txt', START.format(version=version).replace('\n', '\r\n').encode('utf-8-sig'))
            archive.writestr('licenses/nv-codec-headers.txt', notices)
            for member, path in files.items():
                archive.write(path, member)
    except BaseException:
        output.unlink(missing_ok=True)
        raise
    return output, sha256(output)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('-o', '--output', type=Path, help='New ZIP path (default: out/imag2-VERSION-windows-x64-test.zip)')
    parser.add_argument('--label', help='Release label printed in the package README, e.g. v32')
    args = parser.parse_args()
    try:
        output, digest = package(ROOT, args.output, args.label)
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))
    print(f'ZIP: {output.absolute()}\nSHA-256: {digest}')


if __name__ == '__main__':
    main()
