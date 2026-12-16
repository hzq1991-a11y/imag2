# 组件接口核验与实现边界

## v30 Alpha 硬件输出：HEIC 双图与 AVIF 动作后不透明

硬件 AVIF/HEIC 后端按动作执行后的最终帧判断 Alpha：源 PNG 带 Alpha 时，预检只把 libvips `flatten`/`extract_band` 视为可能移除 Alpha 的动作；执行期在 `into_rgb8()` 前核对处理后的 `DynamicImage`，AVIF 残余 Alpha 一律报 `unsupported_format`，HEIC 则进入本项目规范双 item 路径。`ImageJob::hardware_backend()` 只排除 `EncoderConfig::Vips` 等专用编码器；`vips/policy.rs` 在 `convert_srgb`/`preserve_icc` 等活动策略下放行不转换工作色空间的 `flatten` 与 `extract_band`。

HEIC 透明输出由 `hardware/alpha.rs` 写私有规范标记的双 item 容器：主图和隐藏辅助图分别由独立的硬件 HEVC 会话编码，Alpha 是真实 4:2:0、全范围、straight、通用 CICP `auxC`，通过 `auxl` 指向主图；两个 item 各有 `ispe`/`pixi`/`hvcC`，主图保留 limited、EXIF/XMP 与 ICC 策略。Alpha 使用 Q100/standard（有损），独立回读 `has_alpha=true`、零警告、尺寸/位深一致，并报告原生及归一化 Alpha 误差；默认门槛为规范最大误差不超过 4/255 且 MAE 不超过 0.5/255。`readback::decode_alpha` 在调用 libheif 前对同一缓冲再次做规范布局检查并与预检布局比较，避免替换窗口；`readback::verify_alpha` 同时验证主图与 Alpha 解码。直接转码、第三方辅助图、未知/重复/错误引用和损坏 extent 明确拒绝。AVIF 保留 Alpha 的硬件输出以及“硬件主图 + 软件单色 Alpha”混合模式不提供；需要保留透明度的 AVIF 使用软件编码。软件 HEIC/AVIF 与 `flatten` 路径保持原契约。

## v19 libvips 策略扩展与路径统一

libvips 原生文件管线现与普通像素路径共用 `metadata.rs` 与 `icc.rs` 的有界读取、写回和独立验证层。活动策略（元数据或 ICC 非默认）只接受 `jpegsave` / `pngsave` / `webpsave` / `tiffsave` 和主 JPEG / PNG / WebP / 经典 TIFF 单帧输入；`vips/policy.rs` 集中判定输出、加载器、TIFF 选项与动作白名单，`vips/export.rs` 在编码后写回策略数据并校验通道，并对默认 Strip 的单图经典 TIFF 同样重写并验证目录，避免 libvips 合成的描述性标签残留；复杂 TIFF 布局在 Strip 下保留编码器目录标签并在验证说明中明确标注，旧版 strip 兼容性不变。`vips/pixels.rs` 为原生/JXL 内存交接图复用同一路径。未经色彩空间验证的动作、生成器、频域和 band 变换在彩策略活动时拒绝。路径边界统一由 `imag2_core::native_path` 处理 Windows 分隔符、UNC、扩展路径与非配对代理码元，CLI/桌面显示与文件系统边界均保留原生形式；`BatchPlan` 以 `Arc<HashSet<String>>` 共享源路径索引并按作业补充 canonical alias 检查，当前源也经 canonicalize 与原始路径双重保护，快速预览缓存键哈希原始路径字节。预览的 `PreserveIcc` 在 libvips 图内先按原工作色空间操作，完成后再转换到显示 sRGB；普通与原生路径一致，硬件和 raster 路径沿用提前转换并明确标注。

## v13 原生文件工作流

`imag2_core::vips::catalog` 提供 23 个输入、214 个动作和 22 个输出选项。`scripts/generate_vips_catalog.py --check` 对照 All 8.19.0 的 352 个操作。`ProcessingBackend::probe_job` 在规划和快速预览中传递加载器参数。`vips/dispatch.rs` 核对实时 GType 后用 GValue 构建操作，绘图使用私有副本，蒙版先物化。`vips/export.rs` 对 FITS 和 NIfTI 先用私有目录暂存，再将内容写入引擎临时文件。非 ASCII 路径下的 NIfTI 通过该文件的副本回读，输入副本保留到延迟图求值结束。提交前按格式检查解码结果、金字塔层或 ZIP 目录与 CRC。使用范围见 [指南](LIBVIPS.md)。工作流文件显式迁移 v1、v2 至 v3。

## v11 运行库与输出位置

`dependencies::manage_with_options` 是桌面与 CLI 的共享入口。只读检测不联网，显式安装时只补缺失项。`InstallOptions` 的 `offline` 禁止联网，`proxy` 控制 HTTP CONNECT，`with_ffmpeg` 选择额外安装兼容工具。预检与批处理不会调用下载。锁定来源见[原生依赖](../third_party/README.md)。

`AppService::plan_beside_sources` 调用 `plan_batch_beside_sources`，忽略请求的公共目录。`BatchPlan.output_dir` 为空，`jobs[].output` 为实际路径。根目录快照按原始 job ID 保存，重试保留原路径、全批编号和全部输入保护。临时文件和原子提交均在对应根中完成。`AppService::plan` 保留原公共目录契约。

核验日期：2026-12-12。构想是产品输入，以下以实际规范和头文件校正实施边界。

## DNG 1.7 JPEG XL

### imag2 实验 CFA 归档 v1（schema 4）

`dng_cfa_jxl` 与 `dng_cfa_restore` 为独立显式归档用途，默认 `dng-jxl` 仍只写标准 LinearRaw。归档接受经典小端或大端 TIFF、IFD0 唯一主 RAW、未压缩单通道 16 位、2×2 Bayer、连续条带直至 EOF；按行与列奇偶位置重排为四个子象限后用 libjxl 单通道无损编码。该编码沿用 DNG CFA+52546 的实验结构，不属于 Adobe 1.7.1 第 21 页允许列表，外部软件不保证兼容。

归档保留原片前缀和非图像标签，仅替换首目录指针；私有 `Imag2CfaArchive` 标签 65026 保存原首目录指针、原文件 SHA-256 和归档自身 SHA-256（校验哈希位置为零）。自动解码读取并验证归档哈希、JPEG XL 单帧形状/位深/无额外通道，逆重排后验证原 SHA-256；任何损坏返回 `verification_failed`。解压后的完整原 DNG 字节通过内存 `dcrawload_buffer` 交给现有显影图，因此沿用方向、白平衡、裁切与色彩处理。写后执行独立解码和逐字节复核。仅支持本工具生成的标记归档与 v26 实存的两份 vivo 实验副本，不猜测其他 CFA JXL。

`inspect-dng --camera` 通过同一打开文件执行结构检查和[白名单读取](../crates/imag2-adapters/src/dng/camera.rs)，在原 JSON 上增加 `camera`。IFD0、它直接引用的 Exif 目录与唯一主 RAW 分开取值。单字段最多读取 512 B。可选字段类型、数量、文本或分母异常时省略该值并记入 `camera.issues`，结构和 I/O 错误仍返回失败。此选项不改变 `can_recompress`、工作流 schema、导出元数据策略或默认检查结果。

[Adobe DNG 1.7.0.0 官方规范](https://helpx.adobe.com/content/dam/help/en/photoshop/pdf/DNG_Spec_1_7_0_0.pdf)打印页19–21、122规定 Compression=52546 可用于8–16 bit无符号整数或16 bit浮点、1或3个平面，PhotometricInterpretation 仅为 `{0,1,2,4,34892,51177,52527}`。**CFA=32803不在允许列表**。因此不能把 Bayer DNG 解码后的马赛克值直接重新编码成合规的52546 DNG；去马赛克得到LinearRaw又会改变原始语义。

主图像采用52546时，DNGBackwardVersion至少1.7.0.0。bare codestream和BMFF container均允许；多tile建议bare，不构成强制。`JXLDistance`与`JXLEffort`暂按编码器参数管理，不假定是该规范的必需TIFF标签。

`inspect-dng` 对 classic TIFF/BigTIFF 做有界检查。`eligible_layout` 为宽泛候选，`can_recompress` 进一步检查重定位和各段 JPEG 头。`doctor` 另测运行时库。`metadata_preservation_verified` 在只读检查阶段始终为 false。提交前回读 IFD 图、标签、辅助图和所有主图条带或分块。LinearRaw RGB 未压缩和无损 JPEG 按原始样本验收。有损 JPEG 使用 libjxl 的 BMFF 重构数据逐段恢复 JPEG，直接解码 RGB 允许差异，详见 [M4 实测](DNG-JXL.md)。

本项目的 CFA 限制以 1.7.0.0 文本为准。[Android 收录的新版 SDK](https://android.googlesource.com/platform/external/dng_sdk/+/c70baf295d047f2e623d3fe8281e9b29cb98f710/source/dng_ifd.cpp#4139) 在 `ccJXL` 分支也接受 CFA。尚未据此扩展写入范围。JXL 主图的已有 RAW 摘要按 [SDK 读取判定](https://android.googlesource.com/platform/external/dng_sdk/+/c70baf295d047f2e623d3fe8281e9b29cb98f710/source/dng_negative.cpp#4412) 和 [分块摘要算法](https://android.googlesource.com/platform/external/dng_sdk/+/c70baf295d047f2e623d3fe8281e9b29cb98f710/source/dng_jpeg_image.cpp#333) 重算。

## JPEG / JXL 字节重构

以[libjxl v0.13.0 encode.h](https://raw.githubusercontent.com/libjxl/libjxl/v0.13.0/lib/include/jxl/encode.h)、[decode.h](https://raw.githubusercontent.com/libjxl/libjxl/v0.13.0/lib/include/jxl/decode.h)和[官方roundtrip测试](https://raw.githubusercontent.com/libjxl/libjxl/v0.13.0/lib/jxl/roundtrip_test.cc)为接口依据：

- `JxlEncoderStoreJPEGMetadata(true)`、`JxlEncoderAddJPEGFrame`直接处理JPEG压缩数据；不经过RGB、不需要手写JxlBasicInfo布局。
- `JxlDecoderSubscribeEvents(JPEG_RECONSTRUCTION | FULL_IMAGE)`后使用JPEGBuffer重构；没有重构事件即拒绝，禁止像素回退。
- `JxlDecoderReleaseJPEGBuffer`返回未使用字节数。扩容、溢出和所有返回状态均需处理。
- 正向编码在提交前再重构并逐字节比对输入；反向写盘后比对重构结果。像素操作、元数据剥离与字节重构目标冲突，必须显式选择另一模式。

动态加载官方 Windows x64 运行库，最低 0.13.0 的 0.x API，编码/解码版本必须一致。下载来源：[v0.13.0 release](https://github.com/libjxl/libjxl/releases/tag/v0.13.0)；对应源码、二进制、哈希和许可证位置见 [原生依赖清单](../third_party/README.md)。普通注册与无关像素任务不加载 DLL；普通 JXL 像素请求、严格重构首次 `supports`/`probe`/`execute` 或主动 `doctor` 才加载，成功与失败都由 OnceLock 缓存。显式路径与环境覆盖权威，不回退到其他 DLL。独立新进程模块句柄测试、真实 0.13.0 重构测试与普通像素 5K 往返已通过。

## libvips / Little CMS / ICC

当前使用 [libvips 8.19.0 官方 x64 All 运行包](https://github.com/libvips/build-win64-mxe/releases/tag/v8.19.0)，配套 LCMS 2.20。Windows 按配套目录解析依赖并注册 JXL、Poppler、OpenSlide 和 Magick 模块。模块注册和实际解码分开验证。插件依赖的 `libjxl.dll` 与按需加载的独立 `jxl.dll` 分开管理。下文描述常用静图路径，原生扩展的策略见上节。

接受单帧 8-bit RGB/灰度；普通元数据支持 Strip / 有界 Preserve / 有界 RemoveGps，支持 Unmanaged / PreserveIcc / TagSrgb / ConvertSrgb（TagSrgb 要求源无 ICC 且最终为未编码 RGB/RGB16）。拒绝动画、多页、CMYK/HDR/RAW 与不透明位置载体。保持原生惰性图，完整输出解码及逐像素/Alpha 验证后提交。并发参数进程级固定。

- PreserveIcc：四容器有界读取 ICC v2/v4 原始字节，header/tag/通道校验；`vips_image_set_blob_copy` 管理所有权，saver 用 `keep=ICC`（1<<3）独立于 EXIF/XMP/IPTC Strip；输出由独立容器解析逐字节核验。无 profile 不补写并报告 `no-profile`。
- TagSrgb：只接受无嵌入 ICC 的输入；不调用 LCMS、不改样本或位深，向输出绑定程序内置的 CC0 Compact ICC Profiles 标准 sRGB（`src/srgb.icc`）。Vips 最终检查 uncoded 3 通道 RGB/SRGB/RGB16；raster 编码时展开为 RGB(A)；JXL 与硬件 AVIF/HEIC 明确拒绝。显式 `dcrawload` DNG 链路只在 `metadata=strip` 下放行 `CICP2scRGB`/`scRGB2sRGB`，最终同样检查 RGB/RGB16。已有 ICC 的输入返回 `unsupported_policy`，不得静默改标签。
- ConvertSrgb：参考 [v8.19.0 icc_transform.c](https://raw.githubusercontent.com/libvips/libvips/v8.19.0/libvips/colour/icc_transform.c)。上游遇到坏/不兼容嵌入 profile 会回退，因而先通过 LCMS `cmsOpenProfileFromMem`、intent 检查及 `cmsCreateTransform` 真正解析 TRC/LUT，再允许 `vips_icc_transform`。无效 profile 不得静默成功。
- ConvertSrgb 工作顺序：解码/方向归一化 → 转 sRGB → 所有像素操作 → sRGB profile 输出。intent=relative colorimetric，BPC=false，depth=8；无 profile 假定 sRGB。Alpha 不参与色彩变换，灰度转换后的目标输出为中性 RGB。TagSrgb 不执行前两步转换，只在最终布局通过后绑定标准 sRGB profile。
- 缺 LCMS / `icc_transform` 返回 backend_unavailable；raster 不做转换，返回 unsupported_policy。profile 与通道不符、RGB profile + Grayscale 等策略在预检拒绝，具体矩阵见 [PARAMETERS](PARAMETERS.md) §4。
- 验收：CC0 sRGB/Display P3 的两套 4×4 容器保留测试（raster/native）；512 个独立解析参考色块 P3→sRGB 的 ΔE2000 中位数 0、最大 0.545060；sRGB 色度矩阵、Alpha、操作顺序、GRAY 与坏 TRC 拒绝已测。独立 CIEDE2000 公式先与 Sharma 等公开参考值对照。

## 普通元数据 / Orientation（M2-06）

raster/libvips 共用 `metadata.rs` 容器层。直接把 libvips 的 `keep` 扩成 ALL 会重建 EXIF，并可能改变未知 payload，因此 saver 仍仅保留独立 ICC；编码完成后只对引擎临时文件注入已校验的原始 EXIF/IPTC/XMP。写入过程用磁盘临时副本和固定缓冲，保持像素及 ICC payload，随后重新打开容器逐字节比较，并继续完整像素验证。

EXIF 的 classic TIFF 结构由 `exif.rs` 校验：II/MM 双端序、Exif/GPS/Interop 与 next IFD、payload 范围和预算；普通 MakerNote 不重定位。像素已经 autorot，所以主 Orientation 2..8 始终改成 1，只改原位置的两个字节；无方向修正时块内容不变。编辑字节与其他目录/数据重叠必须失败。子图/缩略图的方向与内容保留，不声称同步更新其显示或拍摄尺寸字段。

目标组合必须有可验证的标准槽位。EXIF/XMP 支持 JPEG/PNG/WebP，XMP/Photoshop 支持 JPEG/PNG/classic TIFF；WebP 的 IPTC、standalone EXIF→TIFF 以及含 EXIF/GPS 子 IFD、未知描述标签或 BigTIFF 的输入明确拒绝 Preserve。TIFF 当前只保留平面 Orientation、已列出的 ASCII/XP 标签与 XMP/IPTC/Photoshop 原块。PNG raw hex 的包装有单独有限预算，decoded 总 payload 仍不超过 16 MiB/输入/内存派生限额。

XMP 非恒等/结构化方向或 DTD、扩展/scan 后 JPEG metadata、无法安全判读的指针布局返回 `unsupported_policy`；重复、CRC、类型/偏移/方向错误返回 `source_unreadable`，超限为 `budget_exceeded`。完整矩阵与阈值见 [PARAMETERS](PARAMETERS.md) §4。

## 普通 JXL 像素编解码（M2-08）

`EncoderConfig::Jxl { quality, lossless, effort }` 使用与严格重构完全独立的 libjxl 像素 API：解码先只读容器 header（BMFF box 边界与 jxlp 顺序、或 bare codestream 一致）预检 8-bit `Gray`/`GrayAlpha`/`RGB`/`RGBA`、单帧、非 premultiplied、无 spot/depth/extra channel，再产出 `DynamicImage` 与 data ICC；编码接收 RGBA 缓冲并独立回读临时 JXL 全解码比对。像素在进程内直接交接：有 libvips 时用 `vips_image_new_from_memory_copy` 建惰性图并复用同一操作/ICC/保存与回读验证；无 libvips 时交 raster 后端。**不使用 PNG/TIFF 中间文件**。metadata 仅 `strip`；`preserve_icc` 要求 data ICC 与 original ICC 逐字节一致（有损时通常不成立，要求 `convert_srgb`）；`tag_srgb` 明确返回 `unsupported_policy`。解码器/线程运行器按 `backend_threads` 1..64 创建，库版本必须为 0.13.0。

## EXIF GPS 删除（M2-07）

`remove_gps` 先完整验证再写入。standalone EXIF 只接受标准 TIFF/Exif/Interop/GPS 已知字段：主 TIFF IFD、Exif 或 Interop 目录内的 0x8825 entry 被移除，剩余 entry 原位左移，旧 next 四字节、目录尾与 GPS 子目录/外置值清零；其他外置 payload 偏移不变，inline padding 随 entry 移动，主 Orientation 归一化为 1。共享目录/值、未知 LONG/IFD、MakerNote、缩略图或 image pointer、XMP/IPTC/Photoshop 一律预检拒绝，且撤销前不得有部分写入。classic TIFF 源走独立 `gps_tiff.rs`：只接受 root GPS 叶，检查其目录/值不与 root 目录、全部外置值（含 ICC）、strip/tile/JPEG 像素区间别名，随后重新编码并只搬运既有 flat 子集，GPS 不进入输出。输出独立回读确认无 GPS 指针、保留 payload 与期望值相等，并继续既有 ICC 与全像素验证。不承诺清除 XMP/IPTC、自由文本或缩略图中的位置信息；该扩展仍归 M6-01。M2-07 本身未改变序列化形状（当时 schema 仍为 1）；之后的普通 JXL 编码器才把版本升到 2。

## 共享预览与 GPUI（M3-01/02）

`PreviewService` 有两条契约。`render_interactive` 复用后端的解码、操作和色彩图，直接返回 RGBA8。它不模拟目标格式压缩，列表小图可能使用 JPEG、无 Alpha WebP 缩小解码或 JXL DC 近似预览，不能作为完整性验证。普通 PNG 纯缩小预览在不需要方向变换时使用顺序读取。`render` 保留真实导出与独立验证，JPEG 质量、透明背景、元数据拒绝和操作顺序均来自原始分支，PreserveIcc 输出通过 LCMS 转为 sRGB 后显示。普通 JXL 和自动显影 DNG 的像素分支均支持两种预览。

DNG 输入页和归档分支使用独立的源图浏览路径。桌面构造无操作的 `dng_jxl` 请求并使用 `render_interactive`。`dng::source_preview` 独立检查主图信息与 JPEG 预算，优先读取内嵌图，其次快速显影。`source_info` 来自主 RAW。普通动作和输出页走工作流分支，自动识别时使用全分辨率显影。显式 `dcrawload` 和自动显影均按完整传感器准入，并在用户操作前按 IFD0 方向旋正。精确预览对 DNG 增加独立键版本 `dng-ifd0-orientation-v1`，避免命中旧镜像像素。`render` 继续拒绝 `dng_jxl`。详见[DNG 说明](DNG-JXL.md)。

服务交付 RGBA8。GPUI 0.3.12 的 `RenderImage` 要求 BGRA，桌面在预览后台线程交换 R/B，Alpha 不变。控件线程只接收 `Arc<RenderImage>`，释放淘汰图像时调用 GPUI `drop_image`。工作线程先发送完成结果，再通过容量为 1 的通知通道唤醒窗口。多个通知可以合并，轮询和唤醒沿用同一套过期检查与调度。保留 50 ms 轮询，快速和精确编辑防抖分别为 100 和 200 ms。单在途、32 待办、64 项缩略图状态的上限保持不变，主服务任务期间取消并暂停新预览。

快速缓存按路径、文件长度/修改时间、策略、分支、尺寸、调度限制与渲染器修订失效，命中不重新解码但复核文件状态；32 MiB/96 项内存 LRU，界面“刷新”调用 `refresh_interactive` 丢弃全部项。精确缓存按实际源内容 SHA-256、策略、分支、尺寸、后端/LCMS 版本、调度限制及渲染器修订失效；目录 OS 租约避免多进程独立记账，持久 LRU 默认 512 MiB。回读检查 RGBA 长度、维度与摘要，发布前复核原始源指纹；生成失败或取消不发布 UI 结果。服务与桌面测试、命中基准及界面验收边界见 [BENCHMARKS](BENCHMARKS.md) 和 [DESKTOP-ACCEPTANCE](DESKTOP-ACCEPTANCE.md)。

### 为其他格式复用快速显示（HEIF/RAW/DNG 等）

1. 后端只实现 `preview_pixels`：用 `preview::display_job(job, maximum_edge)` 把 `Resize{maximum_edge, Inside, upscale:false}` 追加到工作流末尾，解码后走该格式既有的颜色/操作图，最后 materialize RGBA8；不编码容器、不写临时文件、不做导出验证。
2. `probe` 必须能 header-only 给出尺寸、帧数、位深、Alpha 与格式。普通像素请求先按原图检查帧数、位深、`max_pixels` 和内存，再允许缩小解码。JXL 仅在符合[基准说明](BENCHMARKS.md)中 v22 条件且收到 DC 进度事件时才能提前结束。
3. 颜色：硬件与 raster 预览由 app 层把 `PreserveIcc` 改写为 `ConvertSrgb`；libvips 预览保持 `PreserveIcc`，先按原始工作色空间执行动作，再由 `finish_display` 转显示 sRGB。后端无法转换时返回 `unsupported_policy`，绝不能让带非 sRGB profile 的样本被当作 sRGB 显示。
4. 缩略图与选中图共用同一路径，只差 `maximum_edge`（96 / 1024）；桌面工作流可保留导出编码器，但快速路径不执行编码，编码器类型只用于判定“普通像素导出”。
5. 缓存与刷新沿用 `PreviewService` 的快速内存 LRU 与 `refresh_interactive`；不要在格式后端里另建缓存，否则筛选状态、磁盘缓存与刷新语义会分叉。
6. 回归至少覆盖：工作流缩放先于显示缩放、绝不放大、不产生文件、拒绝未转换 profile、真实样张与精确预览视觉对照。

## 完整工作流文档（M3-07）

`imag2_app::workflows::WorkflowFileStore` 负责完整 Workflow 文件，不复用预设库的“创建/导入”语义：`open` 复用 `load_workflow`（BOM、4 MiB、v1→v2 迁移、完整 DAG 校验）并在加载前后复核原始文件字节 SHA-256，返回 `WorkflowFile { path, workflow, revision, diagnostic }`；`save(path, workflow, None)` 原子 create-new，`save(path, workflow, Some(revision))` 仅在目标仍是普通文件且字节 revision 未变时替换，外部修改/删除/目录/符号链接/Windows junction 均返回 `output_conflict`。本进程提交由静态 Mutex 串行，跨进程仍存在最后检查与 rename 之间的极短窗口，不宣称 CAS。最近 10 项以规范路径去重持久化于 `%APPDATA%/imag2/recent-workflows.json`；记录损坏、失效条目或不可写只产生可恢复 `diagnostic`，不阻断打开/保存。

桌面把文件身份、语义脏标记和确认流程放在 `document.rs`，分支提取/合并放在 `document_graph.rs`：编辑只作用于当前导出分支，合并保留其他分支、共享前缀与 export 文档顺序，新操作使用不与原图冲突的 ID，并剪掉不再贡献任何输出的旧祖先；无语义变化时返回原文档。未保存比较使用 `compile_workflow` 后的源、分支顺序、操作与导出设置，忽略编辑器内部节点 ID 与共享拓扑。打开/加载失败、编码或策略不受支持时保持当前文档不变。验收：app `tests/workflows.rs` 12 项、桌面 `document_graph` 5 项与 `document` 4 项；实际窗口冒烟见 [桌面清单](DESKTOP-ACCEPTANCE.md)。

## NVENC / oneVPL / libheif

v17 的同步 C ABI 在两家普通帧入口的 `speed` 后增加 `int quantization`，在 `Transcode` 末尾追加同一字段。Rust 与 C++ 都静态断言结构大小为 64 B。0 为标准，1 为 IQ，2 为 IQ+。解码、Intel 和 HEVC 输出只接受 0。两种非标准模式只用于原生 NVIDIA AV1 输出，按位深和模式探测。应用与原生模块需一起重编译。详见 [SDK 直连](GPU-DIRECT.md)。

[libheif v1.20.2插件头](https://raw.githubusercontent.com/strukturag/libheif/v1.20.2/libheif/api/libheif/heif_plugin.h)为encoder ABI 3，[v1.23.5](https://raw.githubusercontent.com/strukturag/libheif/v1.23.5/libheif/api/libheif/heif_plugin.h)为ABI 4。插件头文件与运行库必须固定配套版本。公开`heif_context_encode_image`接收`heif_image`，没有验证过可直接接受任意GPU位流的通用mux函数。

已交付的 [SDK 直连路径](GPU-DIRECT.md) 使用 NVIDIA NVENC/NVDEC 或 Intel oneVPL 硬件会话，Rust 将 AV1 OBU、HEVC Annex B 与受限单图容器互转。HEIC 提交前独立加载 libheif 1.23.7 与 libde265 1.1.3 做严格读回，拒绝解码警告、尺寸或位深不符，缺库只禁用 HEIC 编码。显式 FFmpeg 兼容桥仍使用私有单帧 MP4 提取 HEVC。详见 [本地构建与许可](../third_party/README.md)。

未来若改走通用 libheif 编码插件，可通过 `heif_register_encoder_plugin` 桥接。

- HEVC回调每次返回一个不带Annex B start code的NAL，含VPS/SPS/PPS，libheif据此生成hvcC。不能把整个access unit当一枚NAL。见[hevc_enc.cc](https://raw.githubusercontent.com/strukturag/libheif/v1.21.2/libheif/codecs/hevc_enc.cc)。
- AV1输出OBU，去除IVF头，与实际sequence header建立一致av1C；独立可解码图像项遵守[AVIF规范](https://aomediacodec.github.io/av1-avif/v1.2.0.html#image-item)。`still_picture/reduced_still_picture_header`不是所有合法AVIF强制标志。
- NVENC能力查询、输入surface、参数集、EOS排空和颜色信息见[SDK13指南](https://docs.nvidia.com/video-technologies/video-codec-sdk/13.0/nvenc-video-encoder-api-prog-guide/index.html)。Intel使用[oneVPL dispatcher](https://raw.githubusercontent.com/intel/libvpl/v2.15.0/api/vpl/mfxdispatcher.h)与[ENCODE Query/Init/EncodeFrameAsync](https://raw.githubusercontent.com/intel/libvpl/v2.15.0/api/vpl/mfxvideo.h)，必须检查Query修正后的实际参数。

运行时由共享 GPU 适配器、Rust 缓冲区边界与小型 C ABI 原生模块接入，不调用 libheif encoder plugin。原有公开类型化接口保留，当前执行路径不宣称已经实现所有通用接口。AVIF 输出由独立 libvips/libheif 解码。两个厂商各自的 8/10 位编码、解码有独立试跑结果。组件 `available` 表示至少一项已验证，每个任务仍检查所需方向和位深，不按 GPU 名称宣告能力，也不静默回退软件。原生调用前后响应取消，进行中的驱动调用不能强制中断。

AVIF 输入与暂存输出共用有界解析器，核对 `ispe`、`pixi`、`av1C`、`nclx` 与 AV1 序列头的尺寸、位深、4:2:0、范围和颜色。输入接受 1/13/1 或 1/13/6。v20 另接受[无附件且双方一致为 2/2/2 的单图](GPU-AVIF.md)，保留矩阵编号 2 到 RGB 转换处，按 BT.601 和 sRGB 解释，禁止直通。输出只接受申请的位深和 1/13/1 limited。10 位输出额外验证 `heifload` 的 10 位标记和未编码的 RGB16 布局，再归一到 8 位做全帧回读。普通 libvips 文件入口仍只接受 U8。

v7 对符合[显存处理条件](GPU-DIRECT.md)的同位深转码，Rust 在提交前复核码流和色度位置，通过 `Transcode` 传递源和目标参数及整数坐标变换。原生层独立检查边界、色度相位和设备布局。整帧直接传递解码表面；NVIDIA 用 CUDA 内核、Intel 用同一会话内的 VPP（输入裁剪矩形加旋转/镜像扩展缓冲）在设备上产出编码表面，编码同步完成前保持源映射或表面有效。每个并发调用独占资源，成功后可归还一个 CUDA primary 引用或 oneVPL 会话。其他像素处理按矩阵与范围转到 RGB8。选定设备路径后失败直接报错。单次转码调用涵盖硬解到硬编，取消在调用前后检查。`doctor --gpu` 的同格式整帧与几何联合探测单独报告，不改变独立编解码的 `available` 语义。

HEIC 输入有两条容器路径：自家输出继续走严格解析，第三方单图 HEIF 走 `hardware/heif.rs` 的通用 ISOBMFF 解析，只在单个 `hvc1` 主条目、单 extent、HEVC 4:2:0 8/10 位、nclx 1/13/{1,6} 时放行，其余布局明确拒绝。硬件解码要求单帧单 IDR，超出时回退 libheif CPU 解码，读回仍由独立解码器复核。范围见 [HEIF 输入](HEIF-INPUT.md)。

v8 的契约变化只有两条。其一，`irot`/`imir` 按 `ipma` 关联顺序解析成 `Layout::orientation`，后端必须区分**编码几何**（`Layout::info`，给 SPS、设备解码缓冲与码流复核）与**显示几何**（`Layout::display_info()`，给 `256..8192` 偶数约束、用户操作、内存预估、报告与预览）；方向以普通 `Rotate`/`Flip` 表达，`Region::plan` 自行把它排在用户操作之前，调用方不要把方向再拼进 `job.operations`，否则会应用两次。其二，驱动报 `ProcessingFailed` 时仅对通用解析得到的文件回退 libheif，自家输出仍直接失败——这是驱动能力的边界，不是容错开关。

v9 把 `Layout::orientation` 换成 `Layout::transforms`：`ipma` 里的 `irot`/`imir`/`clap` 按关联顺序排成一条 `Rotate`/`Flip`/`Crop` 链，`display_info()` 折叠整条链，`Region::plan` 把它整体排在用户操作之前。两个后果必须遵守。其一，`clap` 的矩形在解析期就按当前画面解开并做边界校验，后端不要再把位置相对偏移换算一次；显示几何因此可能小于编码几何，用编码几何校验注入后的操作序列（`check_job` 即如此），内存预留在显示尺寸之外补回整张编码帧。其二，只接受分子被分母整除、且圆心落在像素边界上的光圈；libheif 会把半像素光圈取整，我们报 `unsupported`，否则两个读取器会对同一文件给出不同像素。
