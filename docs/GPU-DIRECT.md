# NVIDIA SDK 与 Intel oneVPL 直连

2026-12-13，Windows x64 MSVC。默认 NVIDIA 路径直接加载系统驱动的 `nvcuda.dll`、`nvEncodeAPI64.dll`、`nvcuvid.dll`，不需要安装 CUDA Toolkit 或 FFmpeg。Intel 路径直接使用系统 `libvpl.dll`，仅筛选 Intel、D3D11、API 2.x 硬件实现。普通启动、组件状态查询和无关像素任务不加载这些库；首次相关任务才按格式、方向、位深独立探测，缓存成功或失败，修复环境后需重启。

## 使用

在项目根目录运行：

```powershell
.\target\debug\imag2.exe doctor --gpu
.\target\debug\imag2.exe run --workflow examples/intel-avif-10.json .\photos --output .\intel-avif --workers 1 --memory-mb 2048
.\target\debug\imag2.exe run --workflow examples/intel-decode.json .\intel-avif --output .\decoded --workers 1 --memory-mb 2048
```

Intel 预设：[AVIF 8 位](../examples/intel-avif.json)、[AVIF 10 位](../examples/intel-avif-10.json)、[HEIC 8 位](../examples/intel-heic.json)、[HEIC 10 位](../examples/intel-heic-10.json)、[硬解 PNG](../examples/intel-decode.json)。NVIDIA 预设继续有效。桌面输出后端下拉已加入 Intel，预设往返和两种预览有自动化验证，新增下拉的实际窗口点击尚未验收。v36 另有 [NVIDIA JPEG Hybrid 示例](../examples/nvidia-jpeg.json)。

v33 开发能力另含 [Intel JPEG 示例](../examples/intel-jpeg.json)，详见下节；不改变默认 Auto 的 JPEG 路由。普通 `doctor` 不主动探测 GPU；`doctor --gpu` 除既有 AVIF/HEIC 项外，分别试跑并报告 `intel-jpeg` 的 encode/decode 状态与 `nvidia-jpeg` 的仅解码状态（encode 明确为 unsupported）。状态仅代表相应探针通过，不能替代具体输入准入或完整发布验收。

`backend=auto` 保持 NVIDIA 优先的既有路由，普通格式保持 jxl → vips → raster。`backend=intel` 明确选择 oneVPL，`backend=nvidia` 明确选择 NVIDIA。编码后端按目标格式选，解码器按源格式选。失败不会换厂商、工具或软件编码器。每个组件 `available` 只表示至少一项试跑成功，具体任务仍检查所需格式、位深和方向。

Windows x64 MSVC 上，未设置 `IMAG2_FFMPEG` 时 NVIDIA 使用直连 SDK；显式设置该变量则保留旧 FFmpeg 桥接，并以该绝对路径为权威，路径无效直接失败。Intel 不受这个变量影响。非 Windows x64 MSVC 的 NVIDIA 路径仍使用 FFmpeg，Intel 明确不可用。

## v33 Intel JPEG：显式硬件路径（开发中）

v34 开发版扩展了以下硬解软编组合，并让 Intel JPEG 复用独占硬件会话；本节的旧冷调用数字保留为 v33 基线。

### v34 硬解与软件编码组合

| 输入解码 | 软件输出 | 选择方式 |
| --- | --- | --- |
| NVIDIA / Intel AVIF、HEIC（含本项目规范 Alpha） | JPEG、PNG、TIFF、WebP、普通像素 JXL | `backend=nvidia` / `intel`；普通 JXL 目标的 Auto 沿用 NVIDIA 源解码路由 |
| NVIDIA / Intel AVIF、HEIC | 显式 `vips` saver，例如 `webpsave`、`pngsave` | 显式 `backend=nvidia` / `intel`；Auto 的显式 saver 保持 libvips 原路径 |
| Intel baseline420 JPEG | PNG、TIFF、WebP、普通像素 JXL、显式 libvips saver | 显式 `backend=intel`，源为 `.jpg` / `.jpeg` / `.jpe` / `.jif` / `.jfi` / `.jfif`（大小写不敏感） |
| NVIDIA Hybrid baseline420 JPEG（v36） | JPEG（libvips 软件重编码）、PNG、TIFF、WebP、普通像素 JXL、显式 libvips saver | 显式 `backend=nvidia`，同一组 JPEG 扩展名；报告 ID `nvidia-jpeg` |

这些组合通过主机 RGB8/RGBA8 内存交接：先硬解，再执行颜色与用户动作，最后调用软件编码器，无中间 PNG 文件。10 位 HEIF 输入在此路径归一到 8 位；JXL 的 `lossless=true` 保证处理后 RGBA8 像素，包括透明像素隐藏 RGB，并不恢复源 HEVC/AV1 编码前信息或原始 10 位。WebP 若需保留隐藏 RGB，请显式选择 `webpsave` 的 `lossless=true, exact=true`。所有编码器仍受原参数、预算和独立回读契约约束。

JXL 仅 `metadata=strip`，不支持 `tag_srgb`；HEIF 的 RGB ICC 可 `preserve_icc` 或 `convert_srgb`。Intel JPEG 仍仅 Strip+Unmanaged。原生 saver 的活动策略仍限已验证的 JPEG/PNG/WebP/经典 TIFF；不能以软件编码为由绕过策略检查。显式 loader 不能替换专用源解码器，严格 JPEG↔JXL 字节重构仍走原路径。快速预览只使用所选源解码器，不加载目标 JXL 编码库或预留编码工作区；精确预览真实编码、回读。第三方 HEIF 已有的明确 libheif 兼容回读规则仍有效，实际路径看 `verification.method`。

可在原解码预设中将 `encoder` 改为 `{"format":"jxl","quality":90,"lossless":true,"effort":3}`，或 `{"format":"vips","name":"webpsave","args":{"lossless":"true","exact":"true"}}`。不需要变更 schema 或新增后端枚举。回归见 [混合编码测试](../crates/imag2-app/tests/hardware_software_encode.rs)。

### v36 NVIDIA JPEG Hybrid（CUDA+CPU）生产路径

NVIDIA 官方把 JPEG 列为 `Hybrid (CUDA + CPU)`，不是与 AV1/HEVC 相同的纯固定功能 NVDEC。v36 将已经实测的 `nvcuvid` 软件 parser + NVDECODE 路线接入独立生产后端 `nvidia-jpeg`，复用 Intel JPEG 的严格 Rust 准入：单图 baseline、8 位三分量 YCbCr 4:2:0、单个交错 scan、输入宽高 16–8192 偶数、无尾随数据、无 MPO/多图，且只允许 `metadata=strip`、`color=unmanaged`、无显式 libvips loader。EXIF 方向先按源信息应用一次，再由已有的已校验像素操作链处理。

只有显式 `backend=nvidia` 且 JPEG 源采用受支持的 JPEG 扩展名时才会选 `nvidia-jpeg`；Auto 不自动启用，普通像素输入配 JPEG 目标显式选 `nvidia` 因没有 NVIDIA 编码器而拒绝（纯软件编码请用 `auto` 或 `vips`）。该后端是 **纯解码器**：输出 JPEG 会明确报告 `NVIDIA JPEG Hybrid (CUDA+CPU) decode; libvips software JPEG encode`，输出 PNG/TIFF/WebP/JXL/libvips saver 仍由对应 libvips/libjxl 软件路径编码。输入受偶数尺寸限制；JPEG 软件输出可以经裁剪/旋转得到奇数尺寸；未实现的硬件编码不会伪造方法标记。快速预览仅保留所需硬件解码器，精确预览真实导出再回读。

生产 FFI 在 `Map` 后强制检查 `cuvidGetDecodeStatus` 返回成功；状态为 `InProgress` 时显式 `cuCtxSynchronize` 一次再查询，最终必须为 `Success`，其他错误/掩盖状态拒绝。解析回调不抛异常，资源逆序释放，驱动 API 或已尝试 cleanup 失败不声明成功。FFI 返回连续 NV12（full-range BT.601），主机复用 v35 已验证的并行 `NV12→RGB8` 整数转换。CUDA 同步无超时；取消只在原生调用前后及转换行边界响应。v37 对生产路径复用 primary context 与驱动模块；每图仍独立建立/销毁解析器与解码器，CPU 转换和软件编码边界不变。

[最终 release CLI 验收](../out/v36-nvidia-jpeg-cli-final/results.json) 的合成图分别为 PNG 解码 MAE `0.021659`、最大差 3，libvips 软件重编码 JPEG MAE `0.453280`、最大差 3（Pillow 独立读取；仅作 gross 颜色门禁）。[最终真实照片验收](../out/v36-nvidia-jpeg-photos-final/results.json) 在生产路径上以两文件 worker、4096 MiB 验证三张照片 × 2K/5K × 各自两份共 24 分支全部成功；输出 PNG 对 Pillow 源解码的最大 MAE `0.633735`，libvips 输出 JPEG 对同一源解码的最大 MAE `0.124775`；原始 5K JXL/PNG 与准备语料哈希未变。诊断探针保留原 580 字节 ABI，供既有设备证据复跑；生产验收脚本见 [NVIDIA JPEG CLI](../scripts/nvidia_jpeg_acceptance.py) 与 [真实照片](../scripts/nvidia_jpeg_photos.py)。

### v37 primary-context 复用与运行边界

分阶段实测发现 v36 每张图的模块/上下文建立与含释放、卸载的清理合计约 77–92 ms。v37 在生产 `imag2_nv_jpeg_decode` 路径复用至多一个进程内 CUDA primary context 与 `nvcuda.dll`/`nvcuvid.dll` 模块句柄，调用者短暂取得共享所有权；每图仍独立创建、验证、映射并销毁自己的 parser、decoder、surface 与 ctx lock。调用前后保存并恢复线程原 CUDA 上下文，成功返回前仍要求全部逐图清理成功；任何驱动异常或非零清理状态会驱逐进程缓存，已在进行中的调用者继续持有原资源直至清理结束，后续调用可重新建立上下文。

静态链接的 EXE 在进程退出释放缓存；动态宿主必须先 join 全部 decoder 工作者，再调用 `imag2_nv_jpeg_release_idle()` 并卸载模块。该入口返回 0 表示已释放或原本为空，2 表示仍有活动借用者，1 表示 CUDA release 失败；主机不得在仍有工作者时卸载。诊断 `imag2_nv_jpeg_probe` 保留原有的每次独立 retain/release 冷生命周期和 580 字节 ABI，不改变设备证据模式。另一个独立 ABI `imag2_nv_jpeg_decode_timed` 仅供性能测试，复用完全相同的严格生产流程并返回可选阶段时间戳，正常生产不做计时查询。

v37 最终 release 三张真实照片 2K/5K 的分阶段中位数从 `105.055–111.716 ms` 降至 `31.300–35.465 ms`（2K），从 `214.834–230.814 ms` 降至 `152.705–166.447 ms`（5K）；完整生产批次墙钟改善 `1.09–1.90×`，576/576 成功，旧/新 NVIDIA 输出哈希一致。Auto 软件仍在全部八组更快，所以普通 JPEG 继续软件路线；不新增全 GPU 像素处理、跨厂商选型、可并行复用 parser 池或高质量/高码率等同画质声明。完整方法、边界与复跑见 [基准](BENCHMARKS.md)，实现见 [原生生产模块](../crates/imag2-adapters/native/nvidia_jpeg_probe.cpp) 与 [Rust 原生封装](../crates/imag2-adapters/src/hardware/jpeg_nvidia_native.rs)。

### v42 JPEG：硬解后的全范围 BT.601 CPU 色彩桥启用 AVX2

GPU 硬解并不意味着全流程都在 GPU：NVIDIA JPEG Hybrid 没有对应硬件编码器，解码后的 NV12 必须解为 RGB 才能交 libvips 软件输出；Intel 的非直传路径以及直传成功后的独立参考也共用 full-range BT.601 NV12→RGB8，Intel RGB→NV12 硬编入口也共用反方向转换。v42 在 [JPEG 色彩桥](../crates/imag2-adapters/src/hardware/jpeg_native/color.rs) 为两个方向加入运行时分派的 AVX2：x86_64 上检测到 AVX2 时一次处理多个像素，保留标量公式的全部整数系数、舍入与钳位；没有 AVX2 或非 x86_64 保持原标量。它不改 GPU 编解码器、公开 ABI、路由、线程上限、预算或取消语义，不增加依赖；不是 CUDA/oneVPL shader，也不声称把色彩转换搬到 GPU。

最终同二进制 release 转换报告见 [标量](../out/v42-jpeg-color-scalar-final.json) 与 [AVX2](../out/v42-jpeg-color-avx2-final.json)：输出逐字节相同，5K 单线程 RGB→NV12 `24.366→14.946 ms`（1.63×）、NV12→RGB `41.938→15.501 ms`（2.71×），默认两线程为 1.60×/2.05×；2K 两线程为1.43×/2.07×。完整五轮 [NVIDIA/Intel 生产对照](../out/v42-jpeg-production-release-5rounds/results.json) 1200/1200 成功、各自旧新输出逐字节相同；显式 NVIDIA 八组墙钟 `1.0094–1.0928×`、Intel 八组 `1.0028–1.0542×`，5K JPEG 较明显而 PNG 多为小变化，纯转换倍率不能直接外推为整任务吞吐。同轮 Auto 软件仍在八组更快，默认路由不变。v40 的负结果与 v41 的表面直传边界均保留：减少跨厂商/范围转换开销仍需在显存内完成相应色彩处理并直接交硬编，本轮未把它声称为已完成。纯转换与端到端方法、表格、复跑见 [基准](BENCHMARKS.md)。

### v41 Intel JPEG：EXIF 与正交几何在 D3D11 VPP 处理，继续表面直传

v39 只把身份像素的 Intel JPEG→JPEG 解码/编码接到同一显存表面；v41 扩大为全部 EXIF 方向及偶数对齐的裁剪、90° 旋转和翻转。`hardware/jpeg.rs::execute()` 在显式 Intel、目标 JPEG、严格 JPEG 源通过准入后，先把方向映射为按 `image` 语义顺序执行的旋转/翻转，再接用户的显式操作；`hardware/yuv.rs::plan_pixels()` 复用已验收的 HEIF 正交偶数几何规则，并要求最终尺寸与既有 libvips 计划一致。任意未知、非正交、奇对齐或未验证操作仍在解码后走原有 CPU RGB8 路线，显式硬件失败不回退；Auto、NVIDIA 与其它目标不改。

[原生区域入口](../crates/imag2-adapters/native/intel.cpp) 保留 v39 原身份导出的行为，另给 Rust 封装提供带几何计划的独立入口。每图独占会话只解码一帧；若几何非恒等，同会话 D3D11 VPP 在同一显存表面链上完成方向/翻转和偶对齐裁剪，编码 `FrameInfo` 使用最终帧的宽高并同步硬编。编码后返回的是实际送入编码器的原始或 VPP 处理后的最终 NV12，不回读未变换帧；Rust 将其按 full-range BT.601 解为参考 RGB、用 `image` 完整重开输出并核对尺寸/全图 MAE。没有新增 CPU RGB 中转或 NV12 重上传，但参考仍会主机回读，不能称零回读。原身份导出的函数签名/行为不改，新增的是单独入口；没有新增依赖、后台服务或外部库。报告方法串区分原身份 `direct D3D11 NV12 surface` 与 `cropped/rotated/mirrored by oneVPL VPP`，版本为 `oneVPL JPEG HW baseline420 full-range BT.601 v4`。

[最终 release 对照](../out/v41-intel-jpeg-vpp-release-final/results.json) 以冻结 v39 为旧版、v41 为当前版，在 2K/5K 真实照片准备语料上比恒等、仅 EXIF6、EXIF6 加裁剪/旋转/翻转，共 432/432 成功；输入与 EXE 哈希不变，每构建跨轮字节稳定，恒等旧新字节相同而几何输出有意改变。八个几何组执行和改善 `1.044–1.612×`，完整墙钟七组 `1.036–1.376×`，余下一组 2K 双 worker 组合 `0.988×`；5K 四组墙钟 `1.237–1.376×`、执行和 `1.384–1.612×`，收益主要在大图。恒等对照的差异属噪声；Pillow 独立参考 MAE 略降但仍是有损 JPEG 重编码，不宣称无损或普遍快于 Auto。详表、方法、复跑见 [基准](BENCHMARKS.md)；全部 EXIF 方向与混合回退见 [应用集成](../crates/imag2-app/tests/intel_jpeg.rs)。这仍不等同于 AVIF/HEVC 的 GPU 范围/矩阵转换或独立 decoder/encoder 偏好。

### v40 未合入：硬件 JPEG 解码后仍经 RGB 接目标硬编没有普遍收益

本轮候选把严格 baseline420 JPEG 交给同厂商硬件 JPEG 解码，再由现有 AVIF/HEIC 路径做 CPU RGB→受限 BT.709 与目标硬编。它与 v39 身份像素 JPEG→JPEG 的 NV12 表面直传不同：AVIF/HEVC 编码器需要 limited BT.709，而 JPEG 解码得到 full-range BT.601，本轮没有实现 GPU 范围/矩阵转换，也没有把解码 D3D11 surface 直接送入另一个编码器。因此加了硬件 JPEG 解码步骤只是多一次解码与 RGB 交接，仍不解码 surface 零复制。

[正式实验报告](../out/v40-jpeg-hw-release/results.json)对冻结 v39 CLI 与候选 CLI 做 576 项对照：16组中15组完整墙钟低于1（`0.847–0.987×`），唯一高于1是5K Intel HEIC 双worker `1.126×`（热执行 `1.057×`）；NVIDIA 全部回退。原始报告内嵌 `byte_stability` 有包装比较错误，[直接重算审计](../out/v40-jpeg-hw-release/stability-corrected.json)确认每个构建三轮自身稳定；不得用错误字段或挑一个正向子组宣称优化。**候选不采用，已恢复 v39 源码/测试**，被拒源码和候选二进制仅留[负结果归档](../out/v40-negative-experiment/)，不新增可用路由或格式承诺。

### v39→v41 Intel JPEG：解码 D3D11 NV12 直接交给同会话硬编

v39 最初为 Intel JPEG→JPEG 的无操作、无方向变换子集新增真正的 GPU 表面直传；v41 把范围扩到正交偶对齐几何，当前生产条件见上节。v39 的 `hardware/jpeg.rs::execute()` 只在该显式 Intel、`EncoderConfig::Jpeg`、严格 JPEG 源、`operations` 为空且 EXIF `Orientation::NoTransforms` 子集选直传；其余目标、任何像素操作、非恒等方向、PNG/像素输入和 NVIDIA 路径当时都不变。旧版 RGB 往返在其余情况仍保留，显式硬件错误不回退；背景色参数只影响普通 RGBA 合成为 RGB 的入口，符合本子集的 JPEG 本身没有 Alpha。新路径沿用已探明的尺寸、码流、内存、取消和独立回读，不改变默认 Auto、质量或压缩参数。

[原生 `imag2_vpl_jpeg_transcode`](../crates/imag2-adapters/native/intel.cpp) 在独占 oneVPL 会话中先严格 `MFXVideoDECODE_DecodeHeader/Init`、同步并核对只产生一帧，再在**同一会话**内初始化基准 JPEG 编码器，把 `decoded.frame`（D3D11 NV12）直接作为 `EncodeFrameAsync` 输入。禁用从 RGB 重新生成 NV12 的 `pack`、上传与硬件解码后的 `unpack`；编解码组件逐图关闭，任何失败销毁整个会话。编码同步后，原生层才把原始解码帧可见的行拷回主机；[Rust 封装](../crates/imag2-adapters/src/hardware/jpeg_native.rs) 用有界未初始化缓冲承接 JPEG 与 NV12，校验实际写入长度、严格解析输出，由 `image` 完整重开输出 JPEG，并用既有 full-range BT.601 `color::unpack` 把原始 NV12 解为参考 RGB 后全图比较。报告写 `oneVPL HW JPEG decode; direct D3D11 NV12 surface to oneVPL HW JPEG encode; no host RGB conversion or NV12 re-upload`，质量参考明确标为 `hardware-decoded NV12 unpacked in Rust`；验证有回读成本，不宣称纯硬件吞吐或无损。

同语料的 [v39 最终 release 正式对照](../out/v39-direct-benchmark-final/results.json) 以 v38 为旧版、v39 为当前版，720/720 成功、语料未变，两个构建各自在所有轮次内输出字节稳定；此次 Intel 旧/新输出**有意不同**，因此 `intel_baseline_current_byte_equal=false`，不能把 v38 的逐字节不变要求套到改变像素入口的版本。四组 JPEG 的 Intel 热执行中位数下降 **17.6–27.0%**：2K `54.17→42.65 ms` / `57.32→47.22 ms`，5K `246.72→180.19 ms` / `254.61→191.27 ms`；完整墙钟 2K 为 `917.47→846.66 ms`（1.084×）/ `952.43→932.73 ms`（1.021×），5K 为 `2155.68→1779.12 ms`（1.212×）/ `1681.77→1445.94 ms`（1.163×）。Pillow 相对软件源解码的全图 RGB MAE：2K 平均 `0.05909→0.01048`、最大 `0.11616→0.01569`；5K 平均 `0.04024→0.00902`、最大 `0.07192→0.01161`。这是颜色/保真检查与压缩参数不变的结果，不等同于等码率或主观画质评测。

未改的 PNG 路线本次 Intel 热执行约 `−2.0%` 到 `+2.2%`、墙钟 `0.992–1.014×`，不当作收益；同一轮未改路径的 NVIDIA 对照两版墙钟也有最高约 5.4% 的波动参考，说明不能仅凭单组小幅墙钟宣称优化，尤其 2K 双 worker 的 2.1% 改善接近噪声。Auto 软件在这八组的完整墙钟仍全部更快，所以普通 Auto JPEG 保持软件。基准脚本仅在显式传 `--allow-intel-byte-change` 时接受有意的旧/新字节差异，同时仍要求每个构建各批次逐字节稳定并保留 Pillow 颜色门禁；默认严格相等校验不变。新路径 [原生/应用集成测试](../crates/imag2-app/tests/intel_jpeg.rs) 覆盖直传选择、尺寸/质量指标、EXIF 方向改走旧路及原生失败后的会话恢复，只有本机样本与所列配置的结果可外推。

### v38 Intel JPEG：有界多槽会话与按需初始化输出

`native/intel.cpp` 将一个空闲槽改为至多四个独占槽。`acquire_session()` 只在池锁内取出或交还槽句柄，驱动调用不持锁；并发超过四路或取不到空闲时仍新建独立会话，因此不降并发、不丢弃任务。每个借用者独占一个会话，成功关闭该图的编解码组件后才 `finish_session()` 放回空闲槽；驱动失败销毁整个会话。`release_idle()` 依次清空各槽，EXE 退出仍先释放会话再卸载 dispatcher；诊断入口 `imag2_vpl_idle_count()` 只供测试确认复用与清空，不参与生产路由或计时。AV1/HEVC 与 JPEG 共用此池。

`hardware/jpeg_native.rs` 不再把 `Vec<u8>` 整块清零后交给 Intel 原生存取输出。编码的最坏容量可达 512 MiB，实际上只写入较短 JPEG，旧实现先初始化全部容量；解码则先清零完整 NV12 再覆盖。现在只预分配 `MaybeUninit<u8>`，驱动成功并返回经过范围/尾标记/完整长度检查的写入量后，才把已初始化的前缀交回 Rust。预检、取消、失败与异常路径仍丢弃未读缓冲，输入校验、内存预算、原生 ABI、输出质量和既有回读方式不变。RGB→NV12 的工作缓冲仍安全初始化；没有新增 GPU shader、缩放、跨厂商组合或质量声明。

最终发布验证二进制的 [720 项对照](../out/v38-final-benchmark-verified/results.json) 以仅扩池二进制为旧版、最终版为当前版；全部任务成功，旧新 NVIDIA 输出哈希相同（在最终报告中二者实际为同一可执行文件的噪声对照），旧新 Intel 输出也逐字节相同，并与此前 v37/仅扩池轮的哈希核对。Intel JPEG 热执行中位数：2K 从 `58.82→54.40 ms`（单 worker）与 `67.78→58.63 ms`（双 worker），5K 从 `273.11→243.78 ms` 与 `289.23→251.13 ms`，即下降 `7.5–13.5%`。对应完整墙钟 2K 为 `937.06→893.87 ms`（1.048×）与 `959.11→935.62 ms`（1.025×），5K 为 `2317.59→2137.66 ms`（1.084×）与 `1820.17→1687.44 ms`（1.079×）；PNG 目标变化仅在噪声范围，独立扩池轮的墙钟收益也不普遍，不能推广成任意任务保证。首次候选二进制报告保留于 [历史对照](../out/v38-final-benchmark/results.json)，正式数字采用最终二进制复验。完整数据、范围与复跑见 [基准](BENCHMARKS.md)。

### v34 Intel JPEG 会话复用

v35另外将JPEG full-range BT.601 CPU转换按互斥偶数行带并行，调用线程计入`--backend-threads`上限；小图保留串行，不增加整图副本。颜色系数、UV 2×2取整与v34完全一致。5K release纯转换双线程约快1.6倍；真实照片完整批次有改善也有回退，普通Auto JPEG仍使用软件。详细对照见[基准](BENCHMARKS.md)。

v34 原为至多一个空闲 oneVPL 硬件会话，v38 扩为至多四个，详见上节。每次调用独占借用，每图仍独立 Init/Sync/drain/Close 编解码组件；成功关闭才归还，任一驱动失败销毁整个会话。统一 API 生命周期保证 EXE 退出先释放空闲会话再卸载 dispatcher。并发调用各持独立会话；DLL 宿主仍须等待 worker 结束后显式 release_idle 再卸载。

本机 release 合成渐变图批处理，单 worker、2 后端线程、2048 MiB，3 轮新进程交替旧/新版，每批7张，热中位数排除每批第1张：512×320 编码 394.54→13.46 ms、解码 414.14→18.02 ms；2048×1152 编码 442.15→46.89 ms、解码 498.57→62.54 ms。新旧全部输出 SHA-256 相同。包含像素转换、编码和独立回读，排除预检、提交和进程启动；各批完整墙钟另存报告。相同样本的 Auto 软件路径仍更快，因此普通 Auto JPEG 保持软件。不是通用照片或固定硬件吞吐结论。数据与复跑见 [基准](BENCHMARKS.md)。

工作流仍写 `"backend":"intel"`，运行时后端 ID 为 `intel-jpeg`，并非新增一个工作流枚举。普通像素输入 → JPEG 使用 oneVPL 硬编；受支持的 JPEG 输入 → JPEG 使用硬解与硬编，JPEG → PNG/TIFF/WebP 无损使用硬解与 libvips 软件输出。HEIF 源 → JPEG 仍优先原有 HEIF 硬解 + 软件 JPEG，JXL 像素与 JPEG↔JXL 字节重构继续既有独立路径。`auto` 的普通 JPEG 继续走软件后端，不自动启用 Intel JPEG；选定硬件后失败不回退。

JPEG → PNG/TIFF/WebP 无损的路由要求源扩展名为 `.jpg`/`.jpeg`/`.jpe`/`.jif`/`.jfi`/`.jfif`（v38 统一；桌面导入和 raster 软件入口也接受这组别名）。转 JPEG 的像素入口会另核对内容签名：改名为 PNG、BIN 或无扩展名的 JPEG 仍须经过严格 JPEG 解析与硬解；改名的 HEIF/JXL 会被拒绝，不能绕入 JPEG 适配器。普通无扩展名 PNG 可作为显式 Intel JPEG 的像素输入。扩展名只选择路由，签名、完整 baseline420 扫描与所有预算检查并未放宽。

- 首版只允许 `metadata=strip`、`color=unmanaged`，禁止显式 libvips 加载器。像素操作仍由 libvips 执行；JPEG 背景色按现有参数显式合成透明像素。
- JPEG 输入限单图 baseline、8 位、三分量 YCbCr 4:2:0、单个交错 scan；宽高须为 16–8192 的偶数，输出 JPEG 也遵守该尺寸范围。progressive、灰度、CMYK/YCCK、4:4:4 及其他采样、MPO、多图、奇数尺寸和高位深明确拒绝。准入范围不是每种尺寸都经驱动验证的承诺；内存、像素和码流预算仍可使任务失败。普通 Auto 软件 JPEG 保持原有广泛输入支持。
- RGB8 ↔ NV12 使用 CPU 全范围 BT.601 转换，不能套用 AVIF/HEIC 的 limited BT.709。v34 起复用独占硬件会话，编解码组件仍逐图关闭；像素操作与颜色转换仍需 CPU 参与，当前没有全 GPU 像素处理链。
- [独立探测报告](../out/v33-format-probe/JPEG-PROBE.md)强制 `MFX_IMPL_TYPE_HARDWARE`、Intel vendor、D3D11，实测 API 2.17、驱动 32.0.101.9175；512×288 baseline420 色块完成实际编码/解码与独立 WIC 检查。生产接口冷调用编码 437.416 ms、解码 441.231 ms，含新会话建立。单样本不是吞吐基准，也没有证明比 CPU JPEG 快；WIC 只作该探测的夹具和独立检查器。
- [release CLI 验收](../out/v33-intel-jpeg-cli-release/results.json)：512×320、Q88 输出 9,392 B；Pillow 独立解码输出相对源图的 RGB MAE 为 0.540263、最大差 3，硬解结果相对 Pillow 的 RGB MAE 为 0.064705、最大差 3，`doctor --gpu` 的 JPEG encode/decode 均为 `verified`。每个任务使用新的 CLI 进程，单次执行编码 397 ms、解码 479 ms，排除预检探测，不作为吞吐或 CPU 速度对比。复跑：`python -B scripts/intel_jpeg_acceptance.py --exe target/release/imag2.exe --out out/new-intel-jpeg-cli`；输出须为新目录，脚本拒绝覆盖已有证据。

### 其他格式和 NVIDIA JPEG 的边界（v35 探针背景保留）

以下是当前应用能力边界，不能把 GPU 后处理或某库支持解析某容器等同于固定编解码硬件：

| 格式/方案 | 当前可作出的结论 |
| --- | --- |
| PNG | 当前仍由 CPU 解压/编码；本次未增加专用硬件或 CUDA PNG 路径。 |
| WebP | JPEG/视频编解码能力不等于 WebP 容器、码流及 Alpha 支持；当前输出仍走软件。 |
| JPEG XL | 继续使用 libjxl；JPEG2000 是另一种码流，不能作为 JXL 硬件支持证据。 |
| TIFF | TIFF 是多压缩格式容器；JPEG strips/tiles 仍需 TIFF 解析及外部量化表处理，本次未接入。nvTIFF 是独立 CUDA 依赖，不代表通用固定硬件 TIFF。 |
| NVIDIA nvJPEG | 需要额外库，当前 imag2 仍未接入；v36 使用现有驱动的 `nvcuvid` 路线，不把 nvJPEG 混同为已接入。桌面 nvJPEG 编码是 CUDA 加速；其文档的硬件编码仅针对 Jetson Thor Linux ARM64。 |
| NVDECODE JPEG | 官方列为 Hybrid（CUDA + CPU）；v35 隔离探针在 RTX 5060 上完成测试图、2K 与 5K 照片真实解码和独立 RGB 核对，v36 已将该路线接入生产 `nvidia-jpeg`（仅解码+软件编码输出）。不能写成固定硬件 NVDEC JPEG 或全硬件编解码。 |

官方依据：[Intel media engine](https://www.intel.com/content/www/us/en/docs/oneapi/optimization-guide-gpu/2024-0/media-engine-hardware.html)、[nvJPEG](https://docs.nvidia.com/cuda/nvjpeg/index.html.md)、[NVDECODE 编程指南](https://docs.nvidia.com/video-technologies/video-codec-sdk/13.1/nvdec-video-decoder-api-prog-guide/index.html)、[nvImageCodec 扩展列表](https://raw.githubusercontent.com/NVIDIA/nvImageCodec/main/README.md)。nvImageCodec 将硬件 JPEG、CUDA JPEG/JPEG2000/TIFF 和 CPU 扩展分列，PNG/WebP 位于 OpenCV CPU 扩展；泛化的格式支持表不能替代具体后端实测。本次探测没有安装新 NVIDIA 组件。

v35探针使用已有系统`nvcuda.dll`/`nvcuvid.dll`及仓库SDK头，不安装nvJPEG。Default、PreferCUDA、PreferCUVID分别走parser→Create→Decode→Map→Copy→cleanup并对独立软件JPEG解码核对。三种偏好成功不证明内部执行引擎切换，caps中的NVDEC数量也不证明JPEG由专用单元执行。大照片Map后状态仍可能为InProgress；此时显式`cuCtxSynchronize`一次，再要求Success，错误/掩盖状态不放行。该同步没有超时保证。

诊断测试`collect_nvidia_jpeg_hybrid_probe`默认记录不可用状态而不强迫本机有NVIDIA；设置`IMAG2_NVIDIA_JPEG_REQUIRE_ALL=1`才要求所有尝试完成解码及像素核对。`IMAG2_NVIDIA_JPEG_INPUT`用系统路径分隔符追加JPEG，`IMAG2_NVIDIA_JPEG_REPORT`必须指向新JSON文件。[v35最终release报告](../out/v35-nvidia-jpeg-release-all.json)为三照片×2K/5K及独立测试图×3偏好，共21/21成功，独立RGB MAE0.281562–0.656662，CUDA driver API版本13030。每次重建上下文的冷调用耗时不作CPU吞吐比较。v36 的生产适配器使用更严格的解码状态与 cleanup 校验，诊断探针继续保留用于功能证据与回归；是否自动采用该路线仍不由探针成功决定。

## v33 规范双 item HEIC Alpha 硬解（开发中）

本项目 canonical 双 item HEIC 的彩色主图与 Alpha 辅助图现在分别经 NVDEC 或 oneVPL 硬解，覆盖 8/10 位。主图限定 limited BT.709，辅助图限定全范围 HEVC，直接取原始 Y 接回 straight Alpha；10 位 Alpha 到 RGBA8 使用与独立 libheif 一致的截位。第三方任意 Alpha 布局仍拒绝，AVIF Alpha 仍不支持；显式 FFmpeg Alpha 兼容路径继续 CPU 回读，行为不变。此路径需要主机 YUV/RGBA 转换，不是保留 Alpha 的显存直通转码。

[2048×1152 release 三轮对照](../out/v33-alpha-large/decode-comparison-release.json)来自 `cargo test --release`，报告记录 `build_profile=release`；后端 2 线程、2048 MiB，每个解码器预热 1 次，在本机热进程中测量。四组均与独立 libheif 的 RGBA8 Alpha 逐字节相同，RGB 最大差 1；硬解中位数 38.04–55.30 ms，CPU 69.82–119.54 ms，各组 CPU/硬解耗时比为 1.26、1.88、1.98、2.61。计时含文件读取、受限提取和 CPU YUV/RGBA 转换，排除预检、探测、输出编码及验证。只说明本机此样本较快，不推广到其他图像或驱动。[此前 debug 报告](../out/v33-alpha-large/decode-comparison.json)保留为历史：调试构建中的 Rust 转换未优化，不能当作发布性能。逐组数值见 [Alpha 文档](GPU-ALPHA.md)。

## v18 量化扩展与硬件元数据

`quantization` 从 NVIDIA AV1 扩展到两厂商的 AVIF 与 HEIC。原生 NVIDIA 的 HEVC IQ 使用空间 AQ 4，IQ+ 使用 32×32 CTB 的 Delta QP 图；Intel HEVC 用 4×4 ROI 的 `MFX_ROI_MODE_QP_DELTA` 图（IQ/IQ+ 强度分别为 ±1/±2，只在归一化活动度 `|z|≥0.5` 的区域提交），Intel AV1 用 64×64 的七档分段量化（IQ/IQ+ 的 `AltQIndex` 步长为 2/4）。所有模式仍复用既有质量映射、P1/P4/P7、HQ 与显存直通；IQ 与 IQ+ 均关闭时域滤波。`IMAG2_FFMPEG` 下 `auto`/`nvidia` 拒绝非标准模式，显式 `intel` 不受影响。后端版本为 v10，报告中的量化核验字符串分别为 `IQ spatial AQ strength 4`、`IQ+ 64x64 delta QP map`、`IQ+ 32x32 delta QP map`、`IQ AV1 segmentation`、`IQ+ AV1 segmentation`、`IQ HEVC ROI`、`IQ+ HEVC ROI`。

硬件导出的 AVIF/HEIC 现在支持 `metadata=strip|preserve|remove_gps` 与 `color=unmanaged|preserve_icc|convert_srgb`（后两档独立）。写回由 [bmff.rs](../crates/imag2-adapters/src/hardware/bmff.rs) 重建规范 `meta` 前缀，把 EXIF/XMP 作为主图像项的 `cdsc` 附件、把 RGB ICC 写成 `colr` 的 `prof` 属性，并重新计算 `iloc` 偏移；写后由 `bmff::read` 严格解析并逐字节比较，同时执行独立完整解码与像素比对。`remove_gps` 复用有界 EXIF 编辑器，源存在 XMP/IPTC/Photoshop 时按策略拒绝；非本项目布局的 HEIF 源不允许保留元数据，只允许 Strip。硬件解码到 PNG/JPEG 时通过 `vips.execute_with_metadata` 应用同一策略；本项目输出的已带元数据/ICC 的 AVIF/HEIC 可直接再次导入，第三方 HEIC 的受限 RGB ICC 可用于 `preserve_icc`/`convert_srgb`。新增 `hardware_v18_quantization_metadata_matrix` 覆盖两厂商 × 两格式 × 三档量化 × 4 种位深/色度组合 ×（保留元数据+保留 ICC / Strip+sRGB）共 96 组，`bmff` 单元测试覆盖可选载荷往返与损坏拒绝。

## v17 原生 NVIDIA AV1 量化

`standard` 延续原有 CONSTQP。`iq` 开启空间 AQ，强度 4。`iq_plus` 单独启用 `NV_ENC_QP_MAP_DELTA`，不叠加 AQ。均保留 P1/P4/P7 和 HQ，IQ 两档关闭时域滤波。模式和位深分别缓存探测结果。SDK 没有当前 RC 配置的读取接口，探测以同一混合纹理图的标准码流为对照，要求输出不同并通过独立解码和色块检查。单张均匀图片仍可能得到全零偏移。

IQ+ 在目标 Y 平面按 8×8 计算 `n × sum(Y²) − sum(Y)²`。P010 右移 6 位取完整 10 位，标准差除以 4 换到 8 位单位。边缘小块只统计可见像素。每个 64×64 超块取各小块 `log(1 + 标准差)` 的均值。用全图超块均值和标准差归一化，分母下限 0.4，截断到 ±1.5 后乘 5 取整。较平坦块通常得到负偏移，纹理强的块通常得到正偏移。偏移图依光栅顺序每超块一字节，生命周期覆盖 EOS、同步锁定码流和编码器释放。

主机输入直接读取已打包的 YUV。显存直通使用[驱动 JIT 内核](../crates/imag2-adapters/native/variance_ptx.h)读取最终方向、裁剪和 pitch 下的亮度，只回传每个 8×8 块的一个 32 位统计量。两条路径共用后续偏移计算。每小块预算 8 B，每超块 5 B。IQ 两档选中直通后若驱动失败，任务报错。标准档保留第三方 HEIF 的既有回退。`cargo test --offline -p imag2-adapters --lib cuda_iq -- --ignored` 验证两种位深的整帧、裁剪、裁剪加旋转，包括非整块边缘，各档与主机重排参考逐字节一致。见 [画质对照](BENCHMARKS.md)。

## v16 高质量色度采样

在 AVIF、HEIC 硬编码输出中选择「色度采样 → 高质量 · 4:2:0」，或加载 [NVIDIA 10 位示例](../examples/nvidia-avif-hq.json)。默认 `cs420` 沿用原有路径。`cs420_hq` 生效于 RGB8 到 NV12/P010 的转换。直接传递 YUV 表面时保留原色度，报告注明 `no chroma resampling`。切换到「精确导出」才会模拟实际压缩。新选项需要 v16 及以后版本。

[标量实现](../crates/imag2-adapters/src/hardware/yuv/hq.rs) 对每个 2×2 像素块按 RGB 最大最小通道差赋予 1–1.6 的权重，求共享色度。用偏移平方近似光响应，按四个像素各自的亮度目标补偿，再执行一次有界牛顿修正，减轻 RGB 裁切造成的误差。这一近似仅用于局部补偿，保留原 ICC 策略、BT.709 矩阵、sRGB 传递标志及有限范围。4:2:0 仍会丢失部分细小彩色结构，建议保留原图。

参考 [NVIDIA NPP](https://docs.nvidia.com/cuda/npp/index.html.md) 的颜色格式转换接口、[Highway](https://github.com/google/highway/blob/783beece/hwy/ops/generic_ops-inl.h) 的交错通道处理和 [SharpYUV](https://raw.githubusercontent.com/webmproject/libwebp/main/sharpyuv/sharpyuv.h) 对上采样方式的说明。当前输入是主机内存中的 RGB8，直接在 CPU 分块处理并交给硬件编码器。复用已有 AVX2 读写，一次处理两行、每行八像素，非 AVX2 设备和行尾走标量。无新增动态库、整图中间缓存或 GPU 往返。[画质与速度数据](BENCHMARKS.md)。

## 实现和边界

- [原生 NVIDIA 模块](../crates/imag2-adapters/native/nvidia.cpp) 用 CUDA primary context、同步 NVENC 单关键帧和 CUVID parser/NVDEC 解码。每次调用独立持有资源并恢复调用线程原 CUDA 上下文；只加载所需方向的驱动 DLL。采用 nv-codec-headers **n13.1.15.0**，对应 Video Codec SDK 13.1.15，要求 NVIDIA 驱动 **610.0+**。
- [原生 Intel 模块](../crates/imag2-adapters/native/intel.cpp) 用 oneVPL 会话及运行时分配的 GPU surface；Map/Unmap 在主机侧复制，`EncodeFrameAsync`/`DecodeFrameAsync` 后同步并验证可见尺寸、位深、布局及编码实际参数。采用 libvpl **2.17.0** 头文件，本机 dispatcher **2.16.0.0**。不编译或重分发显卡驱动。两套头文件许可为 MIT，归档与 SHA-256 见[依赖锁](../third_party/dependencies.lock.json)。
- [像素转换](../crates/imag2-adapters/src/hardware/yuv.rs) 在 CPU 完成 RGB8 → NV12/P010、2×2 平均色度和解码后的 YUV → RGB8。编码统一 BT.709 limited，AVIF 解码兼容已验证的 BT.709/BT.601、full/limited。P010 为小端、高 10 位有效。v5 对大图按偶数行分带，含调用线程在内最多使用 `backend_threads` 个线程。小图和探测样本单线程执行。
- [码流与容器](../crates/imag2-adapters/src/hardware/stream.rs) 直接接 AV1 低开销 OBU 或 HEVC Annex B，校验序列头后由 Rust 写单图 AVIF/HEIC。AV1 去除 temporal delimiter/padding；HEVC 提取 VPS/SPS/PPS 和一个 IDR，移除 SEI。解码时从已复核的压缩数据恢复驱动所需的头。原生提取限制 512 MiB；Intel 的额外可写码流副本计入预算。
- 输出为 SDR、4:2:0，宽高为 256–8192 的偶数且受设备限制；AVIF 在动作执行后仍须不透明，HEIC 另外支持本项目的规范双 item 透明输出（彩色主图 + 独立全范围 HEVC Alpha，Alpha 有损且误差单独报告）。v18 起本项目输出的 AVIF/HEIC 支持 Strip/Preserve/RemoveGps（EXIF/XMP）与三种色彩策略（RGB ICC）；第三方 HEIF 源的普通元数据保留仍不支持，解析器支持其受限 RGB ICC。AVIF 输入布局限制见[AVIF 文档](GPU-AVIF.md)；HEIC 输入与透明支持范围见[HEIC 文档](GPU-HEIC.md)，手机网格、第三方附加图、增益图等未开放。
- AV1 质量映射为 `QP=1+2*(100-quality)`。NVIDIA HEVC 为 `1+round((100-quality)*50/99)`；Intel HEVC 的基准 QP 最低为 10，Main10 的 API 值再加 12 抵消运行时的位深校正。Fast/Balanced/Quality 对应 NVIDIA P1/P4/P7、Intel TargetUsage 7/4/1。相同 quality 不是相同码率或相同画质。
- 编码提交前仍由 libheif 独立整帧解码；HEIC 使用隔离的 libheif 1.23.7 + libde265 1.1.3。引擎继续源指纹复核、输出验证和无覆盖原子提交。快速预览跳过编码与读回，但 HEIF 源必须使用所选硬件解码器。精确预览执行真实导出并验证。
- SDK 调用为同步单帧，取消在转换行边界和调用前后响应。正在进行的驱动调用不能强制中断。oneVPL 的 busy 重试有界，SyncOperation 最多等待 30 s。NVIDIA 的同步驱动调用没有进程级硬超时。

## v6 显存转码与几何处理（2026-12-14）

继续使用已有工作流和 schema 2。源和输出均为受支持的单图 AVIF/HEIC、同位深、偶数宽高、nclx 1/13/1 limited、无显式色度位置时，以下操作可保持 NV12 或 P010。源格式的容器限制仍然有效。每步裁剪的 x、y、宽、高均须为偶数。

| 场景 | NVIDIA | Intel |
| --- | --- | --- |
| 整帧 | 直接将 NVDEC 映射注册给 NVENC | 在同一 oneVPL 会话内传递解码表面 |
| 连续对齐裁剪 | CUDA 内核 | 同设备 D3D11 `CopySubresourceRegion`，对齐区重复边缘 2×2 单元 |
| 旋转 90/180/270 度、水平或垂直翻转，可混合裁剪 | CUDA 内核 | 合成后仍有旋转或镜像时走 RGB8 |
| 缩放、调色、跨位深或非对齐裁剪 | RGB8 | RGB8 |

[Rust 坐标规划](../crates/imag2-adapters/src/hardware/yuv.rs) 将操作链合成为从输出到源的正交整数映射。原生层校验四角边界与色度相位。[CUDA PTX](../crates/imag2-adapters/native/geometry_ptx.h) 由驱动加载，分别移动 Y 样本与 UV 对，使用设备实际行距。变换只需一张目标表面。Intel 裁剪要求单切片、单 mip、同设备的 NV12/P010 纹理。两条路径均不向主机复制中间原始帧。压缩码流、容器和独立读回仍使用主机资源，几何操作会在显存内写入新表面，重编码仍有损。

报告 `verification.method` 含 `direct NV12` 或 `direct P010`，同时标出 `CUDA device memory` 或 `D3D11 device memory`。预检后实际提交的码流会重新解析。驱动失败不重试 RGB。取消在这次联合原生调用前后检查，驱动执行中不能中断。快速预览仍走 RGB8，精确预览跟随真实导出，后端版本 v6 使旧精确缓存失效。

### 几何转码实测

RTX 5060，Windows x64 dev，Q88 balanced，单 worker，后端 2 线程，2048 MiB。输入为 5K 实拍和 24MP 合成图的 NVIDIA 编码副本。裁剪原点 (18, 10)，宽减 32、高减 24，再顺时针旋转 90 度并垂直翻转。下表是 [v5 RGB8](../out/m5-v6/v5/results.json) → [v6 CUDA](../out/m5-v6/final/results.json) 三轮 `execute_ms` 中位数，包含封装和独立验证，排除预检、排队和提交。八组比值中位数 **2.73×**。此数据仅适用于本机这组带几何处理的任务。

| 方向 | 5K 8 位 | 24MP 8 位 | 5K 10 位 | 24MP 10 位 |
| --- | ---: | ---: | ---: | ---: |
| AVIF → HEIC | 887 → 387 | 1306 → 476 | 1393 → 511 | 2135 → 702 |
| HEIC → AVIF | 913 → 396 | 1359 → 521 | 1350 → 456 | 2109 → 653 |

[脚本](../scripts/gpu_geometry.py) 将首轮输出再次硬解，与输入的硬解 RGB8 经 Pillow 独立几何变换的结果比对。全图 PSNR 45.817–57.161 dB，逐通道 8×8 非重叠块 SSIM 0.977892–0.998345，全部达到这批样本的回归线 40 dB 和 0.97。与 v5 相比 PSNR 最多下降 0.101 dB，未做等码率对照。另有 10 组 8/10 位裁剪加旋转或翻转测试，以 CPU 独立重排解码后的原始 YUV 平面，再用相同 NVENC 参数编码，输出 AVIF 文件逐字节一致。

```powershell
python -B scripts/gpu_geometry.py out/geometry-old --baseline --exe out/m5-v6/imag2-v5.exe --rounds 3
python -B scripts/gpu_geometry.py out/geometry-new --rounds 3
```

[主动诊断](../out/m5-v6/roundtrip/doctor.json) 16 项独立编解码、8 组同格式整帧和几何联合探测通过。联合探测在 `doctor --gpu` 生成色块，分别测试整帧及裁剪（NVIDIA 再旋转），独立解码后检查位置和颜色。另有 [16 组无操作转码](../out/m5-v6/whole/results.json)、[16 份输出和 32 次跨厂商硬解](../out/m5-v6/roundtrip/results.json) 及 [Intel 贴边裁剪、并发与错误恢复测试](../out/m5-v6/intel-test/test.py)。fmt、严格 Clippy、双程序构建及全量离线 367 项通过，显式 FFmpeg 桥另跑 9 项通过。

### 驱动内缩放的探测（2026-12-14，未接入）

NVENC API 13.1 没有把输入分辨率与编码分辨率分开的缩放路径。把 `NV_ENC_PIC_PARAMS::inputWidth/inputHeight` 设成源尺寸、`encodeWidth/encodeHeight` 设成目标尺寸，并按源尺寸注册解码表面后，驱动按目标尺寸读取表面左上角：1024×576 编到 512×288 与 CPU Lanczos 的 PSNR 只有 **10.70 dB**，是裁剪而不是缩放；目标 410×230 在入口校验即被拒绝（源内边界检查按目标尺寸计算，属于预期行为）。

因此显存缩放必须自写重采样内核，不能靠编码器代劳。v6 继续把 `resize` 留在 RGB8/CPU 的 Lanczos 路径：只要任务里出现缩放，整条链就不进显存转码，画质口径不变。是否值得为缩放写一个 CUDA/VPP 重采样器、以及需要多高的画质门槛，留到后续任务单独评估。

## v7 Intel VPP 几何与第三方 HEIF 输入（2026-12-14）

Intel 的旋转与翻转从 RGB8 主机处理改为同一 oneVPL 会话内的 VPP：把解码 surface 的裁剪矩形、`mfxExtVPPRotation` 与 `mfxExtVPPMirroring` 合成后写入新建的输出 surface，再交给编码器。矩阵语义与 CUDA 内核一致：输出 (u, v) 取源 (x + u·xx + v·yx, y + u·xy + v·yy)。8 种正交变换 × 8/10 位在 NV12/P010 上与主机重排逐样本相等（16/16，无容差）。

VPP 的三个实现约束已写进 [intel.cpp](../crates/imag2-adapters/native/intel.cpp)：解码 surface 的 `FrameRateExtN/D` 必须非零，否则 Init 返回 -15；video memory 模式下 VPP 从 surface 自身的 `Info.Crop*` 取源矩形，不读 `mfxVideoParam`；`MFXVideoVPP_GetVideoParam` 回填 `kept = 2` 才能确认两个扩展缓冲没有被丢弃。镜像作用在旋转之后，8 个矩阵全部可表达，非法矩阵在入口显式拒绝。

| 场景 | v6 | v7 |
| --- | --- | --- |
| Intel 旋转 90/180/270 度、翻转 + 裁剪 | RGB8 主机 | VPP 显存 |
| NVIDIA 几何 | CUDA 内核 | 不变 |

`doctor --gpu` 的联合探测现在对两家厂商都做裁剪加旋转，Intel 走 VPP，四项 `same-codec device frame + geometry` 均为 passed。

### Intel 实测

同一批 5K 与 24MP 输入，Intel oneVPL 硬件编解码，Q88 balanced，单 worker，后端 2 线程，2048 MiB，8 组三轮 `execute_ms` 中位数。基线是 [v5 可执行文件](../out/m5-v6/imag2-v5.exe)（Intel 旋转当时走 RGB8），新路径报告 `direct NV12 orthogonal transform (D3D11 device memory, VPP geometry)`。

| 方向 | 5K 8 位 | 24MP 8 位 | 5K 10 位 | 24MP 10 位 |
| --- | ---: | ---: | ---: | ---: |
| AVIF → HEIC | 1378 → 379 | 1634 → 574 | 1693 → 406 | 2091 → 934 |
| HEIC → AVIF | 1189 → 384 | 1483 → 496 | 1558 → 592 | 2269 → 692 |

八组比值中位数 **3.04×**。画质回归线与 NVIDIA 相同（PSNR ≥ 40 dB、SSIM ≥ 0.97），实测 46.363–55.147 dB 与 0.979027–0.997541。数据在 [基线](../out/m5-v7/intel-baseline/results.json) 与 [v7](../out/m5-v7/intel-final/results.json)。

```powershell
python -B scripts/gpu_geometry.py out/m5-v7/intel-baseline --vendor intel --baseline --exe out/m5-v6/imag2-v5.exe --rounds 3
python -B scripts/gpu_geometry.py out/m5-v7/intel-final --vendor intel --rounds 3
python -B scripts/intel_geometry_summary.py
```

后端版本升到 v7：Intel 的几何输出从 RGB8 变成显存路径，旧精确预览缓存必须失效。第三方 HEIF 单图输入的解析范围见 [HEIF 输入](HEIF-INPUT.md)。

## v8 方向属性与驱动下限（2026-12-14）

容器里的 `irot`/`imir` 不再被拒绝：通用解析把属性按 `ipma` 关联顺序折成普通 `Rotate`/`Flip`，插进操作序列最前面，于是显存直连路径不需要第二套几何语义——CUDA 内核与 oneVPL VPP 照旧读同一份 `Region`，只是矩阵前面多了方向项。验证报告相应写成 `direct NV12/P010 container orientation and orthogonal transform`。

v9 的 `clap` 走同一条链：干净光圈在解析期就解成 `Crop`，`Region` 的起点因此多一次平移、宽高换成光圈尺寸，直连路径照旧由内核或 VPP 裁到该矩形；只有 `clap` 时报告仍写 `direct NV12/P010`，与旋转组合时写完整串。两家 8/10 位 5 组实测 45.67–52.03 dB，见 [HEIF 输入](HEIF-INPUT.md)。

由此带来的几何分工：`Layout.info` 始终是编码几何（`ispe`/`hvcC`/SPS 与设备解码缓冲），`Layout::display_info()` 是交换宽高后的显示几何，供 `256..8192` 偶数约束、用户操作合成、内存预估、报告与预览使用。libheif 回读置 `ignore_transforms`，避免方向被应用两次。

| 样本（512×384 libheif 写出，仅追加属性） | 后端 | RGB PSNR |
| --- | --- | ---: |
| `rot90` 8 位 | NVIDIA CUDA | 45.74 dB |
| `rot270+mirror-h` 8 位 | NVIDIA CUDA | 46.33 dB |
| `rot90` 10 位 | NVIDIA CUDA | 50.90 dB |
| `rot90` 8 位 | Intel VPP | 46.42 dB |
| `rot270+mirror-v` 10 位 | Intel VPP | 51.32 dB |

10 个变体与 pillow-heif/libheif 独立解码逐像素最大差 1。另一处驱动行为：NVDEC 在 192×144 以下直接 `cuvidCreateDecoder failed (status 1)`，与码流合法性无关（64×64、96×64、128×96、160×120 全部失败，192×144 起正常）。第三方文件遇到 `ProcessingFailed` 回退 libheif，自家输出仍把驱动失败当错误上抛，RGB 转码路径不会被驱动失败触发。

数据与脚本：[尺寸探测](../out/m5-v8/size_probe.py)、[变体比对](../out/m5-v8/compare.py)、[显存样本](../out/m5-v8/device_check.py)；解析范围见 [HEIF 输入](HEIF-INPUT.md)。

## v5 中间帧与硬件资源复用（历史基线）

直接选择现有预设即可。源和目标同位深、源宽高为偶数、nclx 1/13/1 limited、无显式色度位置、无操作或仅含偶数 x/y/宽/高的裁剪时，直接传递解码后的 NV12 或 P010。连续裁剪合成一次，在原主机缓冲内移动 Y 行和 UV 行。报告 `verification.method` 包含 `direct NV12` 或 `direct P010`，有裁剪时另标 `aligned crop`。10 位保留到编码器输入，重编码本身有损，仍有主机和显存之间的复制。

位深改变、奇数偏移、全范围、矩阵 6、缩放或调色等情况走 RGB8 操作图，显式 FFmpeg 桥保留原路径。快速预览仍按 RGB8 显示。解码前重新解析实际码流并复核色度位置，维持预算、线程限制和独立读回。后端版本升为 v5，使旧版精确预览缓存失效。

每个厂商保留至多一份空闲资源，由调用独占取用。NVIDIA 复用 GPU 0 的 primary context 引用，每帧独立创建编解码器并恢复调用线程上下文。Intel 复用 dispatcher 和硬件会话，每帧重新初始化编解码组件，同步后释放表面并检查组件 Close。调用失败丢弃该份资源。驱动在进程空闲时可能继续占用资源，正常 EXE 退出自动释放。独立编译成 DLL 时，宿主需在工作线程结束后、卸载前调用 `imag2_nv_release_idle()` 和 `imag2_vpl_release_idle()`。独立复核见 [CUDA 并发](../out/m5-cuda/context_test.py)、[CUDA 退出](../out/m5-cuda/exit_test.cpp) 和 [Intel 并发](../out/m5-yuv/vpl_check.py)。

### 大图转码对照（2026-12-13）

同一组 v4 NVIDIA 编码的 5K 与 24MP 素材，在两个厂商上做 AVIF ↔ HEIC。下表为 [v4](../out/m5-yuv/v4/results.json) → [v5](../out/m5-yuv/final/results.json) 的 `execute_ms` 三轮中位数。均为 Windows x64 **dev 未优化构建**，Q88 balanced，单 worker，后端 2 线程，2048 MiB。计入传输、封装和独立验证，不含预检探测、排队与提交。每组比值为 3.36–6.51×，16 个比值中位数 5.02×。结果仅适用于本机和该测试配置。

| 厂商与方向 | 5K 8 位 | 24MP 8 位 | 5K 10 位 | 24MP 10 位 |
| --- | ---: | ---: | ---: | ---: |
| NVIDIA AVIF → HEIC | 1279 → 345 | 1849 → 445 | 2377 → 511 | 3598 → 663 |
| NVIDIA HEIC → AVIF | 1325 → 394 | 1910 → 503 | 2353 → 484 | 3610 → 696 |
| Intel AVIF → HEIC | 1959 → 347 | 2613 → 466 | 3110 → 524 | 4359 → 1163 |
| Intel HEIC → AVIF | 2028 → 391 | 2693 → 473 | 3067 → 471 | 4238 → 1069 |

每组首轮输出再次硬解，以转码输入的解码 RGB8 为参考，RGB PSNR 变化 −0.152 至 +0.092 dB。此指标受 8 位显示量化影响。原始 P010 有效低位另有逐样本单测。[普通图往返](../out/m5-yuv/final-roundtrip/results.json) 中 16 组双厂商硬解 RGB 全等。复现用 [gpu_transcode.py](../scripts/gpu_transcode.py)，参数 `--corpus` 指向已有 `gpu_roundtrip.py` 输出。两个目标目录均须为新目录。

```powershell
python scripts/gpu_transcode.py out/compare-v4 --exe out/m5-yuv/imag2-v4.exe --rgb-baseline
python scripts/gpu_transcode.py out/compare-v5
```

## v4 本机验收基线

设备：RTX 5060 / 610.62；Intel Graphics / 32.0.101.8737；oneVPL dispatcher 2.16.0.0。正式 CLI [doctor 报告](../out/m5-direct-final/doctor.json) 的两个厂商 × 两种格式 × 两种位深 × 两个方向共 **16/16 verified**。

离线质量门：`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、CLI 与桌面构建通过；`cargo test --offline --workspace --all-targets -- --include-ignored --quiet` **330 passed / 0 failed / 0 ignored**（不重复计入隔离子进程）。显式 FFmpeg 桥接另外 **6/6** 应用测试通过。

应用测试包含 514×320 渐变、Unicode 路径、两种预览与缓存、跨格式转码、透明/奇数编码拒绝、内存预算、源保护、Pillow full-range BT.601 样本。原生测试另覆盖奇数 AV1 解码、并发、CUDA 上下文恢复、截断/多帧/错误尺寸位深/短缓冲区。它们的独立脚本在 `out/nv-direct/`、`out/vpl-tests/`；应用级证据以正式 CLI 和 Cargo 验收为准。

用[可复跑脚本](../scripts/gpu_roundtrip.py) 对真实 5120×2880 JXL 与合成 6000×4000 JPEG 验收。脚本重新生成同源 sRGB PNG，保存逐任务报告和源哈希，再以两个厂商分别硬解同一文件，比较 RGB 像素。命令：

```powershell
python scripts/gpu_roundtrip.py out/m5-direct-new
```

需要 Python、NumPy、Pillow，输出目录必须不存在，且需取消 `IMAG2_FFMPEG` 环境覆盖。最终[结果](../out/m5-direct-final/results.json)：16 份输出编码、32 次同厂商/跨厂商硬解全部通过；16 组跨厂商解码 RGB **逐字节一致**，源 SHA-256 未变。下表每格为 **文件字节 / RGB PSNR dB**，Q88 balanced：

| 编码路径 | 5K JXL | 24MP 合成 JPEG |
| --- | ---: | ---: |
| NVIDIA AVIF 8 | 299,614 / 45.821 | 143,500 / 48.107 |
| NVIDIA AVIF 10 | 493,217 / 47.333 | 171,747 / 50.446 |
| NVIDIA HEIC 8 | 2,649,815 / 48.149 | 356,802 / 49.538 |
| NVIDIA HEIC 10 | 2,317,386 / 49.967 | 363,691 / 52.598 |
| Intel AVIF 8 | 516,385 / 46.074 | 164,751 / 48.478 |
| Intel AVIF 10 | 889,102 / 47.879 | 207,855 / 50.841 |
| Intel HEIC 8 | 1,864,881 / 47.363 | 305,993 / 49.413 |
| Intel HEIC 10 | 1,670,557 / 49.022 | 329,719 / 52.095 |

正式报告中的编码执行 1.219–2.329 s、同厂商解码至 PNG 0.772–2.369 s，包含 CPU 处理、主机/GPU 复制及独立验证，不能当纯 GPU 吞吐。新的色度转换与旧 FFmpeg/swscale 不同，旧报告中的 PSNR/SSIM 仅保留为历史，不据此宣称本轮质量提升。新脚本计算全分辨率 RGB MSE/PSNR，尚未计算本轮 SSIM，也未做等码率或 CPU 性能对照。

后续仍需扩展第三方 HEIC 布局、桌面下拉点击验收、DXGI/oneVPL 完整设备与能力枚举、高位深 RGB 操作、GPU 缩放和 Intel 旋转翻转。
