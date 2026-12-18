# imag2

**流程优先的 Windows x64 原生批量图像工作站**：Rust 核心、GPUI 桌面与命令行共用同一套工作流引擎。把硬件编解码、无损归档、逐字节重构和完整 libvips 参数放进同一个可预览、可预检、可批量恢复的图形界面。

当前版本 **v47**：[下载 v47 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v47) · [完整文档](docs/) · [许可证](COPYING)

**v47 已发布 · JXL 内部多线程、恢复内存优化与默认 4 线程**：v45 为严格 JPEG↔JXL 路径接入 libjxl 内部多线程，v46 为恢复方向建立独立内存估算，v47 将每任务默认内部线程固定为 **4**，不再按 CPU/文件 worker 自动分摊；文件 worker 默认仍为 2，`--workers 6` 且不传 `--backend-threads` 时即 **6×4**，显式 `--backend-threads` 仍可 1..64。已在本机签名、独立验包（CLI/桌面默认 4、软件/硬件/桌面启动均通过）。[下载 Windows x64 便携包](https://github.com/hzq1991-a11y/imag2/releases/download/v47/imag2-v47-windows-x64.zip)，SHA-256 `419d82a435c0355f14136082ac34994e242d11a3c698f1ead22ac8c3d52069cc`；为项目本地自签名（非公共 CA），详见 [v47 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v47)、[交接](HANDOFF.md)顶部与[参数](docs/PARAMETERS.md)。

**v44 已发布 · 大图修复**：约 1 亿像素的相机 JPEG 可能先触发默认像素/内存预算，而非解码器损坏。新增可操作的尺寸/预算提示、显式 8K AVIF 缩放示例，并修正 Intel 超大单帧 AV1 自动写出未定义 level 7.x 导致独立解码失败的问题；保留独立完整验证与原有默认限制。原因、命令和边界见[大图指南](docs/LARGE-IMAGES.md)；Windows x64 便携包见 [v44 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v44)。发布包已于 2026-12-17 用 High 完整性构建上下文重编并在本机签名，交付文件为正常 Medium；这是项目专用自签名证书而非公共 CA，UAC 仍为 `asInvoker`，其他机器可能仍警告。当前校验值、签名边界与替换记录见[交接](HANDOFF.md)。

**运行权限提示**：若从限权终端或自动化宿主启动，即使 EXE 已签名，子进程仍可能只有 Low 完整性，写普通用户目录会报 `os error 5`。请关闭旧窗口，从正常 Windows 文件管理器直接运行 `imag2-desktop.exe`；不要把这类错误误判为编解码失败。诊断证据见[交接](HANDOFF.md)顶部 v44 运行期写入拒绝记录。

**v33 本机验收完成，尚未发布**：新增显式 Intel JPEG 硬件编解码，以及本项目规范双 item HEIC Alpha 的 NVIDIA/Intel 8/10 位双图硬解。格式、严格 Clippy、全工作区含 ignored 硬件测试、release 双程序构建及 CLI 验收已通过；验证与性能结论仅针对本机已测样本和配置。

**v34 开发进展**：扩展 NVIDIA/Intel HEIF 与 Intel JPEG 的硬解软编组合，可输出普通像素 JXL 或显式 libvips saver；Intel JPEG 复用独占 oneVPL 会话。本机合成图热批次执行较v33快约8–29倍，但相同样本CPU仍更快，普通Auto JPEG继续软件路线。边界与数据见 [SDK直连](docs/GPU-DIRECT.md) 和 [基准](docs/BENCHMARKS.md)。

**v35 开发进展**：Intel JPEG 全范围 BT.601 转换按偶数行带并行，保持旧版逐字节结果；5K纯转换双线程约快1.6倍，完整照片批次未显示稳定的普遍提速。NVIDIA 驱动 JPEG Hybrid（CUDA+CPU）已完成测试图及2K/5K照片实际解码与独立像素核对，目前为隔离诊断探针，尚无生产 JPEG 入口。普通Auto JPEG继续软件路线。

**v36 开发进展**：NVIDIA JPEG Hybrid（CUDA+CPU）已接入生产，工作流显式写 `"backend":"nvidia"`、输入为 `.jpg`/`.jpeg` 时，报告后端为 `nvidia-jpeg`。可硬解到 PNG、TIFF、WebP 无损、普通像素 JXL、显式 libvips saver，或硬解后由 libvips **软件重编码 JPEG**；[NVIDIA JPEG 示例](examples/nvidia-jpeg.json)同时演示 PNG 解码与软件 JPEG 重编码。NVIDIA JPEG 路径只提供解码，没有 NVIDIA JPEG 硬件编码；仍遵循严格 baseline420 8 位单帧、Strip + Unmanaged 与偶数尺寸输入限制。默认 Auto 的普通 JPEG 路线不变。实际路线见任务 `verification.method`，例如 `NVIDIA JPEG Hybrid (CUDA+CPU) decode; libvips software JPEG encode`。

**v37 开发进展**：NVIDIA JPEG Hybrid 生产路径现在复用进程内有界 CUDA primary context 与驱动模块，仍逐图创建/销毁 parser、decoder、lock 等资源，失败会驱逐缓存；三张真实照片 2K/5K 的分阶段测量和 576 项完整生产任务验证通过。完整批次墙钟较 v36 改善 **1.09–1.90×**（随尺寸/目标编码/worker 变化），旧新 NVIDIA 输出 SHA-256 一致；Auto 软件仍在所测八组全部更快，因此普通 JPEG 继续软件路线，显式 NVIDIA 仍是按需选择。生命周期、实测范围和复跑见 [SDK 直连](docs/GPU-DIRECT.md) 与 [基准](docs/BENCHMARKS.md)。公开 Release 仍为 v32，未打包或发布。

**v38 开发进展**：Intel oneVPL 空闲会话池由单槽扩展为**至多四槽的独占借用池**，仍逐图关闭编解码组件；Intel JPEG 原生输出改为按实际写入长度接收的未初始化缓冲，避免先清零最坏 JPEG 容量或整幅 NV12。同语料 720 项 release 验收通过，旧新 NVIDIA 与 v37/新 Intel 输出哈希一致；相对仅扩池版本，最终版 Intel JPEG 热执行中位数下降 **7.5–13.5%**，四组 JPEG 完整墙钟改善 **1.025–1.084×**；PNG 目标与其他差异只在噪声范围，Auto 软件路线仍更快。两家 JPEG 硬件/混合路径及桌面导入现统一识别 `.jpg/.jpeg/.jpe/.jif/.jfi/.jfif`，仍逐字节执行同一严格签名与 profile 校验。详表、范围与复跑见 [基准](docs/BENCHMARKS.md) 和 [SDK 直连](docs/GPU-DIRECT.md)；未打包或发布。

**v39 开发进展**：符合条件且无像素操作的 Intel JPEG→JPEG（无 EXIF 旋转/翻转）现在把 oneVPL 解码得到的 **D3D11 NV12 surface 直接交给同会话的 JPEG 编码器**，不再先转为 RGB、重新打包并上传 NV12；编码完成后再取回原始解码帧，用 Rust 解包作独立质量参照，并用 `image` 完整重开输出 JPEG。其他方向、带操作或带方向标签的源仍走原 RGB 路线，显式硬件失败不回退，Auto 与质量参数不改。最终 release 的 720 项同料对照（v38→v39）中，四组 Intel JPEG 热执行中位数下降 **17.6–27.0%**，完整墙钟改善 **1.021–1.212×**（5K 两组 **1.163–1.212×**，2K 双 worker 的 2.1% 接近噪声），Pillow RGB MAE 均值从 **0.040–0.059 降至 0.0090–0.0105**。输出字节有意与旧版不同，各构建内仍稳定；Auto 软件按完整墙钟仍全部更快。详表、范围与复跑见 [基准](docs/BENCHMARKS.md) 和 [SDK 直连](docs/GPU-DIRECT.md)；未打包或发布。

**v40 实验未合入**：本轮实测“同厂商硬件 JPEG 解码 → 现有 AVIF/HEIC 硬编”。576/576 任务成功，但在 2K/5K、AVIF/HEIC、NVIDIA/Intel、1/2 worker 的 16 组中，**15 组完整墙钟慢于 v39 的软件 JPEG 解码→目标硬编**（倍率 `0.847–1.126×`，唯一高于 1 的是 5K Intel HEIC 双 worker `1.126×`，未复现的个别正向子组不外推）。原因是硬件 JPEG 解码后仍要转成 RGB 再进目标编码器；没有可信的普遍收益，候选源码与数据只留作[负结果证据](out/v40-jpeg-hw-release/results.json)，已恢复 v39 实现，默认与显式路径均未改变。详见[交接](HANDOFF.md)与[基准](docs/BENCHMARKS.md)。

**v41 开发进展**：显式 Intel、JPEG→JPEG 的直传范围从身份像素扩展到**全部 EXIF 方向及偶数对齐的裁剪、90° 旋转和翻转**；这些变换在同一 oneVPL 会话的 D3D11 VPP 中完成，处理后的显存 NV12 surface 直接进硬编，省去 CPU RGB 解包、打包与重新上传。其他操作/目标/厂商仍走原路线，Auto 与质量参数不变。最终 release 432 项对照通过：八个带几何组逐任务热执行和改善 **1.044–1.612×**，完整墙钟七组 **1.036–1.376×**，余下一组 2K 双 worker 组合为 `0.988×`；其中 5K 四组墙钟 **1.237–1.376×**、执行和 **1.384–1.612×**，收益集中在大图，恒等对照差异属噪声。Pillow 参考 MAE 小幅下降但仍是有损重编码；本轮未重新比较 Auto，不把显式 Intel 的改善当作默认路由依据。详见[基准](docs/BENCHMARKS.md)与[SDK 直连](docs/GPU-DIRECT.md)；未打包或发布。

**v42 发布版**：NVIDIA JPEG 的硬解后色彩交接仍必须经过 CPU，Intel 非直传硬编也共用同一条全范围 BT.601 色彩桥。`imag2` 现为 RGB8↔NV12 增加**运行时 AVX2 分派与标量回退**，全部整数系数、舍入和钳位保持逐字节一致，不改路由、质量或新增依赖。纯转换 release 测量中，5K 单线程 RGB→NV12 为 **1.63×**、NV12→RGB 为 **2.71×**，两线程 **1.60×/2.05×**。真实照片 PNG/Q88 JPEG 的 1200 项五轮对照输出字节全部相同；显式 NVIDIA 八组完整墙钟 **1.0094–1.0928×**、Intel **1.0028–1.0542×**，5K JPEG 最明显但多数只是有限收益，PNG 小变化不能都当稳定提速；Auto 软件路线仍在所测八组更快。详见[基准](docs/BENCHMARKS.md)与[交接](HANDOFF.md)；已随 Windows x64 便携包发布，见 [v42 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v42)。

**v43 实验未合入**：针对 PNG 较慢的反馈，实现了基于 google/wuffs v0.3.6 的常规 RGB/RGBA PNG 输入解码候选，输出在修复分辨率元数据后与基线逐字节一致。但 Wuffs 只有解码器、没有 PNG 编码器，不能直接加速最慢的 PNG 写出；该完整接入在所有实际走 Wuffs 的 release 探针对照中都慢于既有 libvips 路径：默认 PNG→PNG 2K/5K 回退 2.4%/3.9%，PNG fast 回退 4.3%/6.1%，小截图 fast 回退约 25%–41%。全部五份有效报告共 172 个基线与候选任务，其中未走 Wuffs 的 JPEG→PNG 参照差异约 0.5%，不算收益。没有可信收益，故不合入；源码已恢复 v42，Wuffs 不成为生产依赖，候选与原始数据仅留作[负结果归档](out/v43-wuffs-negative-experiment/README.md)，不包含在发布包中。详见[基准](docs/BENCHMARKS.md)。

## 核心优势

### 1. AVIF / HEIC 硬件编解码：直接使用 NVIDIA 与 Intel 硬件

- **双厂商直连**：默认通过 NVIDIA NVENC/NVDEC SDK 编解码，显式 `intel` 后端通过 Intel oneVPL；直接使用系统驱动，无需安装 CUDA Toolkit 或 FFmpeg。FFmpeg 只保留为可选的兼容桥。
- **HEIC 与 AVIF 都支持**：两家硬件后端均提供 AVIF（AV1）和 HEIC（HEVC）的 8/10 位单帧硬件编码、解码与跨格式转码；HEIC 从 v30 起可通过双图硬件编码保留透明度，v33 为本项目规范双 item 文件加入 NVDEC/oneVPL 双图硬解。主图按 limited BT.709 转换，辅助图全范围 Y 直接接回 Alpha，10 位 Alpha 转 RGBA8 的截位与独立 libheif 一致。Alpha 编码仍有损，独立回读核验。AVIF 硬件导出要求动作后的图像无 Alpha，可先用 `flatten` 合成背景。实际能力以 `imag2 doctor --gpu` 的运行时探测结果为准。
- **原始 YUV 留在显存**：符合条件且位深相同的 AVIF/HEIC 转码直接传递 NV12/P010，不把中间原始帧复制回 CPU。偶数对齐裁剪、90/180/270 度旋转、水平/垂直翻转可由 NVIDIA CUDA 内核或 Intel VPP 在显存中完成。
- **标准量化之外还有 IQ / IQ+**：标准量化、空间/分段自适应量化以及自定义 Delta QP 图在两家后端均可选择；RGB8 转 YUV 时可使用 `cs420_hq` 高质量色度采样，原 YUV 直通时保留源色度。
- **不是“转出去就算成功”**：每个硬件输出都由独立构建的 libheif/libde265 重新完整解码，核对尺寸、位深与像素；跨 NVIDIA/Intel 的硬解码结果在测试语料上逐字节一致。
- **元数据与 ICC 可审计**：硬件输出支持 Strip / Preserve / RemoveGps 与 Unmanaged / PreserveIcc / ConvertSrgb；EXIF、XMP 和 RGB ICC 写回后独立逐字节读回核验。详见 [SDK 直连](docs/GPU-DIRECT.md)、[HEIC](docs/GPU-HEIC.md)、[HEIC Alpha](docs/GPU-ALPHA.md)、[AVIF](docs/GPU-AVIF.md) 和 [HEIF 输入](docs/HEIF-INPUT.md)。

适用边界：当前硬件路径面向 SDR、单帧、4:2:0、宽高为 256–8192 偶数且受设备限制的图像；AVIF 硬件导出要求无 Alpha，HEIC 支持本项目规范双图的透明度；缩放、调色和跨位深仍走 CPU RGB8。第三方 HEIF 的网格、多图、辅助图和增益图未完整开放。需要支持相应格式的显卡与驱动（NVIDIA 测试基线为驱动 610.0+）。

v33 的 **Intel JPEG** 通过输出后端 `intel` 显式选择，任务报告标识为 `intel-jpeg`：[JPEG 示例](examples/intel-jpeg.json)。普通像素输入可硬编 JPEG；baseline JPEG 可硬解后输出 JPEG、PNG、TIFF、WebP，v34增加普通像素JXL和显式libvips saver软件输出。仅支持 Strip + Unmanaged、无显式加载器、8 位 YCbCr 4:2:0 单交错扫描 JPEG，宽高须为 16–8192 的偶数且受驱动限制。progressive、灰度、CMYK、4:4:4、MPO、多图和奇数尺寸 JPEG 明确拒绝，不回退。HEIF 源转 JPEG 优先沿用 HEIF 硬解 + 软件 JPEG；JPEG↔JXL字节重构保留独立路径。默认 Auto 的软件 JPEG 路由及广泛格式支持保持不变。

**NVIDIA JPEG Hybrid** 与 Intel JPEG 使用同一套严格 JPEG 解析、EXIF 方向、像素图、预算与回读策略，但不冒充全硬件编解码器：其名称来自 NVIDIA 官方 `Hybrid (CUDA + CPU)`，不是专用固定功能 JPEG 硬件引擎。`backend=nvidia` 的 JPEG 输入可硬解后由 libvips 软件编码 JPEG，也支持奇数/裁剪后的软件 JPEG 输出；由于没有 NVIDIA JPEG 编码器，普通 PNG 像素输入配 JPEG 目标并显式选 `nvidia` 会被拒绝，需要纯软件编码时请用 `auto` 或 `vips`。普通 Auto 的 JPEG 仍不会被自动改为该混合路线。

Intel JPEG 的 RGB↔全范围 BT.601 NV12 转换在 CPU 执行，v34 起复用独占 oneVPL 会话，逐图关闭编解码组件；v38 为多 worker 提供至多四个热会话并按实际输出长度接收未初始化缓冲。v39 对无操作、方向已规范的 JPEG→JPEG 增加解码 D3D11 NV12 直传同会话硬编路径；v41 将这一显存直传扩展到全部 EXIF 方向及偶数对齐的裁剪/90° 旋转/翻转，由同会话 VPP 处理后再硬编。只有 JPEG→JPEG 且全部几何通过正交对齐准入时省去主机 RGB/NV12 往返；缩放、调色、其他 Intel JPEG 方向/操作仍用 CPU RGB8，不能宣称全 GPU 图像处理链。`.jpg/.jpeg/.jpe/.jif/.jfi/.jfif` 仅决定文件名路由，内容仍须通过同一严格签名与 baseline profile 校验，未知或可执行的伪扩展不会因此获准。HEIC Alpha 的 [release 对照](out/v33-alpha-large/decode-comparison-release.json)在同一 2048×1152 样本上测得双图硬解比 CPU 快 1.26–2.61 倍，仅限本机此样本；此前 debug 数据受未优化的 Rust 转换影响，保留为历史，不用于发布性能结论。测量范围、官方资料与格式边界见 [SDK 直连](docs/GPU-DIRECT.md) 和 [Alpha 实测](docs/GPU-ALPHA.md)。普通 `doctor` 不主动探测 GPU；`doctor --gpu` 会分别报告 `intel-jpeg` 编码与解码状态。

### 2. DNG → JPEG XL：原始样本无损压缩与可逆恢复

- **标准 DNG 1.7 路径**：`dng_jxl` 直接重写 classic TIFF DNG 的主图，使用 JPEG XL Compression=52546，不经过去马赛克、显影、旋转或色彩转换。支持 8/12/16 位 LinearRaw 子集：未压缩源和无损 JPEG 源按 RAW 码值逐样本验证，有损 JPEG 源按每段原始 JPEG 码流验证。
- **v27 实验性 CFA 无损归档**：`dng_cfa_jxl` 针对无压缩 16 位 2×2 Bayer DNG，按同色位置重排四个相位后用 JPEG XL 无损压缩；保留原始相机标签。它不修改原始传感器值，避免普通 RAW 转换带来的位深、色彩或插值损失。
- **压缩后仍能在 imag2 中用**：归档的 `.dng` 可直接再次导入，程序在内存中验证并解码回原始 DNG，再进入缩略图、预览、工作流编辑和 LibRaw 显影，无需手动解包。`dng_cfa_restore` 可逐字节恢复压缩前文件并核对 SHA-256。
- **不是只做“看起来一样”**：标准路径重新解析目录、标签、预览和主图，校验每个 RAW 样本或原始 JPEG 段；CFA 归档同时校验归档自身哈希和原片哈希，损坏或篡改会明确拒绝。实测三份标准样本整文件节省 26.68%、10.53%、67.52%；一份 25,191,896 B 的 vivo CFA 原片归档到 12,592,307 B（50.01%），恢复后与原片逐字节一致。体积收益随相机、位深和图像内容变化。
- **边界透明**：标准 DNG JXL 的 52546 兼容性依赖读取器支持 DNG 1.7；CFA JPEG XL 归档是 imag2 自有实验格式，**不保证 Adobe 或其他 RAW 软件可读取**。请保留原片，详见 [DNG-JXL 说明](docs/DNG-JXL.md)、[归档预设](examples/dng-cfa-jxl.json) 和 [恢复预设](examples/dng-cfa-restore.json)。

### 3. JPEG ↔ JPEG XL：逐字节无损重构，而不是重新编码

- **原始 JPEG 字节可逆**：严格模式把 JPEG 码流及其 reconstruction 数据无损封装进 JXL；再次解码回 JPEG 后，文件与压缩前逐字节相同，可直接用 SHA-256 核对，而不只是“视觉接近”或重新有损编码。
- **两条路径严格分开**：普通 JXL 像素路径可做真正的像素无损编码（`lossless=true`，支持 8 位 Gray/LA/RGB/RGBA、质量与 effort 参数、data ICC 和资源预算）；字节重构路径只接受合法 JPEG 与原始字节保持，遇到缩放、裁剪、色彩转换或元数据剥离会直接拒绝，不会偷偷降级成像素重编码。
- **官方 libjxl，独立校验**：使用官方 libjxl 0.13.0；没有 reconstruction 事件直接失败。正向重构与反向回读都由独立的解码器再验证，输出在提交前复核源文件和临时文件。
- **适合保留母版**：想把 JPEG 放进更节省空间的 JXL 容器、但仍要求随时恢复出**原 JPEG 文件本身**时使用字节重构；需要改像素、改元数据或做彩色处理时改用普通 JXL 像素工作流。详见 [参数与错误码](docs/PARAMETERS.md) 和 [JXL 预设](examples/jxl-lossless.json)。

### 4. 完整 libvips GUI：把 214 个原生动作和参数真正交到手上

- **不是固定滤镜菜单**：随包 libvips 8.19.0 All 在运行库中枚举出 352 项原生操作；GUI 按单文件工作流开放 **6 组 23 个解码器、16 类 214 个动作、7 组 22 个原生输出**。可以按中文名、英文名、命令名搜索，再添加到操作链并调整执行顺序。
- **每个动作都有自己的参数面板**：例如 `svgload` 的 `dpi`/`scale`、`gifload` 的 `page`/`n`、`tiffsave` 的压缩/预测器/分块/金字塔/SubIFD，以及几何、色彩、滤镜、频域、统计、矩阵、绘图和图层操作。必填项、默认值、单位和取值范围来自原生能力表；高级参数可留空让 libvips 自动选择，显式布尔 `false` 不会被吞掉，操作链可保存成带 schema 版本的 JSON 工作流。
- **预览、预检、执行使用同一工作流**：编辑参数会更新动作页/输出页预览；快速预览用于即时看效果，精确预览执行真实导出、独立解码验证后再显示，JPEG 质量、透明背景、元数据和 ICC 路径都以实际分支为准。
- **元数据与 ICC 策略不是事后猜的**：`jpegsave`、`pngsave`、`webpsave`、`tiffsave` 可独立选 Strip / Preserve / RemoveGps 和 Unmanaged / PreserveIcc / TagSrgb / ConvertSrgb。预检会核对输入布局和动作是否允许当前策略；不支持的组合返回 `unsupported_policy`，不会静默降级。详见 [libvips 使用指南](docs/LIBVIPS.md) 和 [参数与取值](docs/PARAMETERS.md)。
- **边界也写清楚**：成对文件操作、OpenSlide 切片集、任意 `vips` 选项字符串和外部进程调用不开放；其他原生输出固定 Strip + Unmanaged。Deep Zoom 和无头 RAW 输出仅提供快速预览，完整能力以运行时 `imag2 doctor` 和工程契约为准。

## 工作流与工程能力

这些特色不是孤立按钮，而是共享同一个执行引擎：

- **DAG 工作流**：一个输入可派生多个导出分支，参数化保存，旧 schema 自动迁移。
- **安全提交**：源文件指纹复核、临时文件编码、独立解码/字节验证、无覆盖原子提交；失败不污染原片或已有输出。
- **批量与恢复**：有界队列、内存准入、取消与失败隔离；CLI 支持 `--manifest` 和 `resume`，中断后继续未完成项，已完成项核对后跳过。
- **流程边界加固**：v31/v32 修复目录导入预算、Windows 临时文件身份校验、最近工作流索引保护、CLI 报告路径冲突、显式 TIFF 单页页数标记及 JPEG/WebP 加载器原图预算；硬件导出只接受已确认尺寸语义的 libvips 动作，未验证动作会提前提示使用软件导出。
- **桌面与 CLI 同源**：桌面负责浏览、编辑、预览和队列；命令行提供诊断、预检、批处理和结构化报告，适合脚本化。

## 快速开始

Windows x64 便携包解压后直接运行 `imag2-desktop.exe` 或 `imag2.exe`，无需管理员权限。请保留同级的 `third_party/`、`licenses/` 和 `examples/` 目录。

```powershell
.\imag2.exe doctor
.\imag2.exe doctor --gpu
.\imag2.exe run --workflow examples/srgb-png.json .\photos --output .\converted --report report.json
```

CFA 归档、重新显影与恢复：

```powershell
.\imag2.exe run --workflow examples/dng-cfa-jxl.json source.dng --output archived --report archive.json
.\imag2.exe run --workflow examples/srgb-png.json archived\source_imag2_cfa.dng --output rendered --report render.json
.\imag2.exe run --workflow examples/dng-cfa-restore.json archived\source_imag2_cfa.dng --output restored --report restore.json
```

更多可直接加载的工作流在 [`examples/`](examples)，包括硬件 AVIF/HEIC、DNG-JXL、JXL 无损、libvips 智能裁切和元数据/ICC 示例。桌面操作见 [`apps/desktop/README.md`](apps/desktop/README.md)。

## 从源码构建

要求 Windows x64、Rust 1.90+ 与 MSVC 构建工具。GPU 所需的头文件已随仓库提供；运行库二进制不存入 Git，可由发布包或 `imag2 deps --install` 获取。

```powershell
cargo build --release -p imag2-cli -p imag2-desktop
.\target\release\imag2.exe deps --install

# 运行测试
cargo test --workspace
```

`cargo build --offline` 仅在本地 Cargo 缓存和 vendored 依赖完整时使用。打包脚本 `scripts/package_release.py` 面向已准备好本机运行库和 Release 二进制的发布流程，具体输入路径见脚本。

## 项目结构

| 路径 | 内容 |
| --- | --- |
| `crates/imag2-core` | 工作流、参数、错误和后端契约 |
| `crates/imag2-engine` | DAG 编译、规划、调度和原子提交 |
| `crates/imag2-adapters` | libvips、libjxl、元数据、DNG 与硬件适配 |
| `crates/imag2-app` | 导入、预设、预览、缓存和共享服务 |
| `apps/cli` | 诊断、预检、批处理与报告 |
| `apps/desktop` | GPUI Kit 桌面界面 |
| `examples/`、`docs/`、`scripts/` | 预设、文档和验收脚本 |

## 许可证

本项目源代码按 **GNU GPL v3.0 或更高版本（GPL-3.0-or-later）** 发布，见 [COPYING](COPYING)。

完整 Windows 运行包包含 libvips x64 All 中的 GPL/LGPL 组件（例如 Poppler、FFTW、libimagequant、libheif 和 libde265），以及 Apache-2.0、BSD、MIT、zlib 等组件。为保持完整功能并满足兼容性，项目整体采用 GPL-3.0-or-later；第三方组件继续保留各自许可证和版权声明。详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 和 [SOURCE-OFFER.md](SOURCE-OFFER.md)。

本软件按“原样”提供，不附带任何明示或暗示担保。硬件编解码、HEVC 专利和第三方库的适用性由使用者自行评估。
