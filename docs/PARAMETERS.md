# 参数与接口归类

常用参数在 `crates/imag2-core/src/lib.rs` 定义。`imag2 schema` 输出工作流结构。原生参数和取值由 `crates/imag2-core/src/vips.rs` 对随包目录做校验，桌面、CLI 和预设共用。用 `imag2 vips` 列出目录，用 `imag2 vips 名称` 查看该项字段。详见 [libvips 使用指南](LIBVIPS.md)。

## 1. 工作流

输出位置和下载代理属于运行设置，均不写入工作流。`run` 省略 `--output` 时逐源同目录，默认 `--collision number`。指定 `--output` 后沿用公共目录默认 `error`。桌面默认自动编号。直接命中源路径时，只有逐源模式的 `number` 会避让并继续编号，其他策略拒绝覆盖源。安装代理、离线及 FFmpeg 选项见 [README](../README.md)。

| 字段 | 取值 | 校验位置 |
| --- | --- | --- |
| `schema_version` | 当前 `4`，打开 v1、v2、v3 时迁移 | `compile_workflow` |
| `name` | 任意文本 | — |
| `nodes[].id` | 非空、无控制字符、全局唯一 | `compile_workflow` |
| `nodes[].inputs` | 输入节点 ID 数组 | `compile_workflow` |
| `nodes[].kind` | `source` / `operation` / `export` | serde `deny_unknown_fields` |

拓扑规则：恰好一个 source（零输入）；operation 与 export 恰好一个输入；export 不能作为输入；不允许环和死节点；导出顺序按文档顺序，共享前缀拆成独立任务。

## 2. 操作参数

v3 的 `operation` 新增 `type=vips`，`encoder` 新增 `format=vips`。两者都需要 `name` 和字符串映射 `args`。显式加载器只能在分支首位。下表为原有常用操作。

| 操作 | 参数 | 范围 | raster | libvips |
| --- | --- | --- | --- | --- |
| `resize` | `width` `height` `fit` `upscale` | 1..100000；fit=`inside`/`exact`/`cover`；不放大时越界拒绝 | ✓ | ✓ |
| `crop` | `x` `y` `width` `height` | 必须完整落在当前图像内 | ✓ | ✓ |
| `rotate` | `degrees` | `90`/`180`/`270` | ✓ | ✓ |
| `flip` | `axis` | `horizontal`/`vertical` | ✓ | ✓ |
| `brightness` | `value` | -255..255 | ✓ | ✓ |
| `contrast` | `value` | -100..100，有限值 | ✓ | ✓ |
| `gamma` | `value` | 0.01..10，有限值 | ✓ | ✓ |
| `grayscale` | — | — | ✓ | ✓ |
| `blur` | `sigma` | 0.01..100，有限值 | ✓ | ✓ |
| `sharpen` | `sigma` `threshold` | 0.01..100；0..255 | ✓ | ✓ |

两条后端实现同一参数语义，按操作分别以精确像素、LSB 容差或 PSNR 验收（M2-02/03，2026-12-12）：

- **锐化语义**：逐颜色通道 USM，`d = 输入 − 高斯模糊(输入)`；`|d| > threshold` 时取 `输入 + d`，否则保持；amount 固定 1，threshold 为 8-bit LSB 的严格大于。Alpha 拆出后原样接回。
- **为什么不直接调用 `vips_sharpen`**：原生函数在 Lab L\* 上做软阈值锐化，且 sigma 上限 10。按 `x1 = threshold×100/255` 映射到高频彩图只有 20.195 dB（max error 122），与 schema v1 语义不符；因此 libvips 侧改用原生惰性图复现上面的逐通道公式，保留 libvips 执行，不回退 raster。
- **高斯对齐**：两边用同一核支撑 `n = max(3, trunc(((σ−0.8)/0.3+1)×2+1))`（偶数加 1），libvips 用 `precision=float` + 相同 `min_ampl`，最后就近舍入到 U8。`σ ≤ 0.2` 两边显式恒等，规避 image 0.25.10 的单 tap 黑行问题。
- **实测**：60 个基础对比（10 操作 × RGB/RGBA/灰度）最大误差 0；324 个 blur/sharpen 参数组合最差 RGB/RGBA 90.787 dB、灰度 86.015 dB（max error 1）；所有滤波都逐像素验证源 Alpha 不变。
- **缩放不是像素恒等操作**：`crop`/`rotate`/`flip`/恒等缩放精确相等；真实 Lanczos 缩小按实现差异保留容差（96×64→48×32 高频样本：RGB 47.684 dB、灰度 46.429 dB、黑/白底合成 RGBA 39.27 dB、Alpha 61.544 dB）。低或零 Alpha 处的隐藏 RGB 两后端本来就不可比，测试不把它当作一致声明。
- 透明缩放在两条后端都使用**预乘采样**，避免透明像素渗色；恒等缩放绕过预乘以保留隐藏 RGB。


`fit=exact` 且 `upscale=false` 时任一轴超过当前尺寸即拒绝，不做静默单轴截断。`cover` 先按最大比例放大再居中裁切，不允许放大时无法覆盖目标则拒绝。预检会逐操作推导尺寸与峰值像素，超过 `max_pixels` 在分配前拒绝。对比度与 gamma 保留 Alpha；raster 与 libvips 使用同一公式（LUT + 截断）。

## 3. 编码参数

| 格式 | 参数 | 校验 |
| --- | --- | --- |
| `jpeg` | `quality` 1..100，`background` RGB | 范围；透明用显式背景合成 |
| `jpegli`（v48） | `quality` 1..100，`background` RGB | 与 `jpeg` 相同；图先归一化为不透明 sRGB U8 RGB8，再交给懒加载的 jpegli 0.12.0 桥编码；输出仍经 libvips `jpegload` 全解码、元数据与 ICC 校验 |
| `png` | `compression`=`fast`/`default`/`best` | 枚举 |
| `webp_lossless` | — | — |
| `tiff` | — | 单页输出 |
| `jxl`（普通像素） | `quality` 1..100，`lossless` 布尔，`effort` 1..9 | 8-bit `Gray`/`GrayAlpha`/`RGB`/`RGBA` 输入，输出 `RGB`/`RGBA`；metadata 仅 `strip` |
| `jpeg_to_jxl` | `effort` 1..9 | 字节重构；禁止像素操作与 Strip |
| `jxl_to_jpeg` | — | 必须含 JPEG reconstruction，否则失败 |
| `dng_jxl` | `effort` 1..9，示例 7 | classic TIFF LinearRaw RGB，8/12/16 位未压缩条带（12 位限偶数宽）或无损 JPEG 条带/分块，8 位有损 JPEG 条带/分块走 JPEG 重构 |
| `avif` | `quality` `bit_depth` `chroma` `speed`，可选 `quantization` | NVIDIA/Intel，quality 1..100，8/10-bit `cs420` 或 `cs420_hq`，`quantization` 见 §9 |
| `heic` | `quality` `bit_depth` `chroma` `speed`，可选 `quantization` | NVIDIA/Intel 单图 HEVC，quality 1..100，8/10-bit `cs420` 或 `cs420_hq`，`quantization` 见 §9 |

输出扩展名由编码器决定，命名模板用 `{ext}` 引用。严格 JPEG 重构拒绝像素操作与非恒等元数据和色彩策略。普通 `jxl` 编码只接受 `metadata=strip`，输入可为 8-bit Gray、GrayAlpha、RGB、RGBA。JXL 编码准入按图中峰值像素数 × 104 B + 4 倍源文件大小 + 192 MiB 估算，`preserve_icc` 和 `convert_srgb` 另加 64 MiB（`tag_srgb` 在 JXL 中被拒绝）。实测 145 张 5120×2880 原图转无损 JXL，单张最高估算 1834 MiB。`--memory-mb 2048` 可逐张运行，默认 4096 MiB 可并发两张。

jpegli 库 lazy 加载：DLL 路径可由 CLI/桌面 `--jpegli-library PATH` 或环境变量 `IMAG2_JPEGLI_DLL` 显式指定，否则在运行库根目录（程序旁 `third_party/`、`%LOCALAPPDATA%\imag2\runtime` 等）查找 `jpegli-0.12.0/bin/jpegli.dll`。启动与普通 JPEG 任务不加载它，仅 jpegli 编码预检/执行或显式 doctor 探测时加载并校验桥 ABI；成功与失败都会缓存。jpegli 输出要求不透明 RGB8，灰度/CMYK 等会先尝试经 libvips `colourspace` 转 sRGB；`preserve_icc` 下灰度 ICC 会被拒绝（改用 `convert_srgb`）。内存估算在 libvips 基础上另加 8 B/像素 + 32 MiB；`intel`/`nvidia` 硬件后端目前不接受 jpegli 输出，请用 `backend=auto` 或 `vips`。

### JXL 重构的两层并发（v45）

`--workers` 是同时处理的文件数上限，实际还受共享内存准入限制；`--backend-threads` 是每个活动任务传给 libjxl 的内部线程数。v45 起，严格 `jpeg_to_jxl` 编码、压缩后的逐字节重构校验、`jxl_to_jpeg` 恢复，以及 DNG 有损 JPEG 条带的重构都透传后者。之前只有普通像素 JXL 使用内部线程池，严格路径实际上串行。

线程范围仍是 1..64；1 表示由调用线程串行执行，2..64 表示对应数量的原生 worker（调用线程等待并行范围任务）。每次编码/解码独占 runner 与上下文，结束后先销毁上下文再释放 runner；没有跨任务共享上下文。主库旁的 `jxl_threads.dll` 缺失会明确失败，不静默退单线程。Unix 使用显式主库路径时也只查同目录 runner；裸 soname 主库沿用系统加载器搜索 runner 的策略。

v47 起，桌面、CLI 与库级 `SchedulerConfig::default()` 默认每任务 **4 个内部线程**，不再按 `可用CPU数 / 文件worker数` 自动换算；文件并发默认仍为 2。例如 `--workers 6` 且不传 `--backend-threads` 时，调度配置为 6 个文件 worker、每任务 4 个内部线程（实际并发仍受共享内存和像素准入限制）。CLI 的 `--backend-threads` 与桌面启动的 `--backend-threads N` 均可显式覆盖为 1..64；libvips 的进程级线程数加载后固定，改变需重启。线程设置不能把 libjxl 的串行 JPEG 解析、重构数据处理和 JPEG 写出自动并行化，也不能保证 CPU 满载。内存估计仍为保守准入值，不是操作系统强制内存上限；实际工作集与提交内存应分别测量，不能据单张图削减预算。线程/文件数的实测点见[基准](BENCHMARKS.md)与[大图指南](LARGE-IMAGES.md)。

### v46：恢复方向的独立内存估算

严格编码仍按 `像素数×96 + JPEG源字节数×8 + 64MiB` 估算；`jxl_to_jpeg` 恢复改用 `像素数×32 + JXL源字节数×8 + 64MiB`。预检与执行使用同一阶段公式和同一源字节数；恢复的 8 倍源 JXL 字节项覆盖输入、完整重构 JPEG、回读校验等字节缓冲，不把已解码 JPEG 再额外乘一遍。101.9MP 原图的 41,745,098B 严格 JXL 恢复估算从 9711.4MiB 降到 3492.1MiB，因此提高像素上限后默认 4096MiB 即可恢复该图；同一 JPEG→JXL 编码仍估算 9767.5MiB，需要 12288MiB。7 张真实照片 63 次恢复的实测提交峰值均低于新估算（估算/最坏提交 1.76–2.29 倍），但估算只是保守调度准入值，不是硬内存上限；范围、阶段边界和有限预算下的并发结果见[基准](BENCHMARKS.md)。

## 4. 元数据与色彩策略

| 策略 | 取值 | 当前后端行为 |
| --- | --- | --- |
| `metadata` | `strip` / `preserve` / `remove_gps` | 像素路径支持 `strip` / 有界 `preserve` / 有界 `remove_gps`；libvips 原生扩展仅对 `jpegsave` / `pngsave` / `webpsave` / `tiffsave` 开放同样策略；硬件 AVIF/HEIC 支持 Strip / Preserve / RemoveGps（本项目布局的 EXIF/XMP）；普通 JXL 输出仅 `strip`；重构路径仅 `preserve`（字节内已含元数据） |
| `color` | `unmanaged` / `preserve_icc` / `tag_srgb` / `convert_srgb` | raster：前三种（`tag_srgb` 仅无 ICC 输入）；libvips：四种（含上述四个原生输出及显式 DNG 转换链）；硬件 AVIF/HEIC：三种（不含 `tag_srgb`）；JXL 像素路径：三种（不含 `tag_srgb`）；重构路径仅 `preserve_icc` |

`metadata=strip` 与 ICC 独立：清除 EXIF/XMP/IPTC 等普通元数据，ICC 按 `color` 决定。

### 普通元数据（M2-06）

raster 与 libvips 共用有界提取器、临时容器写入器和独立回读验证。保留单位是 **EXIF 的 TIFF payload、XMP XML 字节、Photoshop 8BIM 资源块或 TIFF 原始 IPTC 字节**；跨容器的 APP/chunk 包装、压缩流和偏移不要求相同。普通注释、任意 PNG 文本和未列出的私有载体不在 Preserve 承诺内。

| 载体 | EXIF | XMP | IPTC / Photoshop |
| --- | --- | --- | --- |
| JPEG | 单个 APP1 `Exif\0\0` | 单个标准 APP1 XMP | APP13 `Photoshop 3.0\0`，资源块原样保留 |
| PNG | `eXIf` | 标准 `XML:com.adobe.xmp` iTXt；压缩文本有界解压，输出未压缩 | `Raw profile type iptc/8bim` tEXt/zTXt/iTXt；解码后的原始 payload 保留，输出 tEXt hex |
| WebP | `EXIF` | `XMP ` | 没有已验收的标准槽位；输入含 IPTC/Photoshop 时预检拒绝 |
| classic TIFF | 平面 Orientation 和有限 ASCII/XP 标签；EXIF/GPS 子 IFD 暂拒绝 | tag 700 | tag 33723 / 34377 |

- **方向顺序**：解码时先应用源 Orientation，再执行用户操作。保留的主 EXIF Orientation 2..8 总是原位改成 1，即使操作链为空；Orientation=1 或缺失时不改其他字节，不添加缺失标签。Orientation=6 加 Rotate90 的输出是源旋正后再转 90°，查看器读到 1，不会重复旋转。缩略图 Orientation 和像素保持原样。
- **字节边界**：EXIF 只修改主方向的两个 SHORT 字节，不重排目录、不重定位 MakerNote，不更新拍摄尺寸、颜色说明或缩略图内容。无方向修正时 EXIF/IPTC/XMP payload 逐字节相等；这不表示所有 opaque tag 的语义都已验证。
- **保守拒绝**：XMP 非恒等或结构化/空的 Orientation、DTD；扩展 JPEG XMP、首 SOS 后的 APP1/APP13、JPEG 尾随数据；重复/损坏 metadata、无效方向；EXIF SubIFD/未知显式 IFD 指针或不能验证的预览偏移。JPEG 单个 APP 载体不足以容纳块时预检拒绝，不切段猜测。PNG 旧 raw EXIF/XMP 载体不自动迁移。
- **TIFF 子集**：允许 DocumentName/ImageDescription/Make/Model/PageName/Software/DateTime/Artist/HostComputer/Copyright 与 XP 标签原字节保留；需要子 IFD 重定位、未知描述标签或 BigTIFF 时返回 `unsupported_policy`。standalone EXIF→TIFF、TIFF 平面标签/Orientation→其他容器、原始 TIFF IPTC→JPEG 也明确拒绝，避免伪造或丢失元数据。普通 XMP/Photoshop 可在 JPEG/PNG/TIFF 间搬运，EXIF/XMP 可在 JPEG/PNG/WebP 间搬运。
- **预算**：总 decoded payload ≤ `min(16 MiB, max_input_bytes, memory_budget/16)`；PNG 文本包装/解压的 raw hex 限额最多为此值的 3 倍，decoded 总量仍按原限额。目录/marker/chunk/XML event 有工作上限；XML 深度 ≤64、单节点属性 ≤128；EXIF 深度 ≤16、目录 ≤64、tag 总数 ≤4096。超过预算返回 `budget_exceeded`，结构损坏为 `source_unreadable`，无法安全承载为 `unsupported_policy`。
- **提交验证**：像素编码先 Strip 普通元数据并独立保留 ICC，然后只重写引擎拥有的临时输出容器；独立读回 metadata 与期望 payload 比对，继续执行原有 ICC 和全像素/Alpha 验证。TIFF 会清理编码器自行生成的普通元数据。源文件指纹、取消与最终原子无覆盖提交规则不变。
- 桌面提供 Strip / Preserve / RemoveGps 独立下拉，格式切换与预设往返保留选择。可直接加载 [preserve-png 示例](../examples/preserve-png.json) 或 [remove-gps 示例](../examples/remove-gps-png.json)。

### EXIF GPS 删除（M2-07）

`metadata=remove_gps` 在保留其余普通元数据的同时删除 EXIF GPS 子目录。它不是“全位置匿名化”：XMP/IPTC/Photoshop、MakerNote、缩略图和自由文本中的位置信息不在清除承诺内，遇到不透明载体直接 `unsupported_policy`。

- **standalone EXIF**（JPEG/PNG/WebP 中的 EXIF payload）：只接受标准 TIFF/Exif/Interop/GPS 已知字段；主 TIFF IFD、Exif 或 Interop 目录中的 GPS 指针（0x8825）连同完整 GPS 子目录与外置值被移除并清零，目录内剩余 entry 原位左移、旧 next 四字节与目录尾清零，其他外置 payload 偏移与字节不变（inline padding 随 12 字节 entry 一起移动），主 Orientation 归一化为 1。目录/值与保留区共享存储、未知 LONG/IFD、循环、深度/目录/tag 预算均拒绝。
- **classic TIFF 源**：`gps_tiff.rs` 只验证 root IFD 的单个 GPS 叶（标准 0..31 字段、叶 next=0、不与 ICC/flat 值/strip/tile/JPEG 像素区间别名）；源 TIFF 解码后重新编码，只搬运既有 flat 子集，GPS 不进入输出。Exif/Interop/SubIFD、BigTIFF、多页与不透明载体仍拒绝。
- **提交验证**：输出独立回读确认无 GPS 指针、保留 payload 与规划值逐字节相等，再跑既有 ICC 与全像素/Alpha 验证。`remove_gps` 与 `preserve_icc` 相互独立。

### ICC 色彩策略

| 色彩策略 | profile 与像素行为 | 报告 |
| --- | --- | --- |
| `unmanaged` | 不进行 ICC 转换，编码时移除 ICC；操作仍按现有 8-bit LUT 语义处理 | `ICC stripped` |
| `preserve_icc` | JPEG APP2 / PNG iCCP / WebP ICCP / TIFF 34675 提取原始 profile，输出逐字节核验；不转换像素。无 profile 不补写 | `profile bytes identical` 或 `no-profile` |
| `tag_srgb` | 仅接受无嵌入 ICC 的输入；不转换像素或位深，向输出嵌入程序内置的标准 sRGB ICC（固定为 ICC v4 RGB）。libvips 要求最终为未编码 RGB/RGB16（灰度拒绝）；raster 最终编码为 RGB(A)，灰度也会展开为 RGB。已有 ICC 拒绝 | `tag_srgb: standard sRGB profile embedded...`，或回读确认的 `tag_srgb: standard sRGB profile verified by independent readback` |
| `convert_srgb` | libvips + LCMS：读取并校验输入 profile → 方向归一化 → 转换至 8-bit sRGB → 执行操作 → 写入 sRGB profile。intent=relative colorimetric（1），BPC=false；无 profile 按 sRGB 解释 | `converted before operations`，无 profile 时另含 `assumed sRGB` |

- 像素输入仍限单帧 8-bit RGB/灰度，Alpha 独立保留，不作为色彩通道。转换后的 Grayscale 输出中性 RGB，确保 sRGB profile 与样本通道一致。
- `preserve_icc` 要求 profile 为 ICC v2/v4、结构有效且与源及输出通道相符。RGB profile + Grayscale 操作拒绝；raster 当前输出统一 RGB(A)，因此不接受 GRAY profile。libvips 可保留 GRAY profile 到兼容的 PNG/TIFF/无 Alpha JPEG；WebP、灰度+Alpha 合成 JPEG 会输出 RGB，须选择 `convert_srgb`。
- profile 上限为 `min(16 MiB, max_input_bytes, memory_budget / 8)`；PNG 解压也有界，损坏、重复、分段不全或超限的 ICC 不得被当作无 profile。ICC 副本计入任务准入估算。输出回读使用内存派生的独立文件预算，允许 JPEG→TIFF 后文件变大。
- LCMS 不仅检查 header/intent，还实际构造 RGB/GRAY→sRGB 变换以解析 TRC/LUT，防止 libvips 对无效嵌入 profile 静默回退。缺少 LCMS/`icc_transform` 返回 `backend_unavailable`，raster 请求转换返回 `unsupported_policy`。
- 策略在执行前由 `ProcessingBackend::supports` 判定，不支持即拒绝，不静默降级。金样本为 CC0 sRGB/Display P3/sGrey，见 `tests/fixtures/icc/README.md`；独立解析公式的 512 个 P3 色块测得 ΔE2000 中位数 0、最大 0.545060。
- 普通 JXL 的 `preserve_icc` 额外要求 JXL 容器的 data ICC 与 original ICC 逐字节相同（有损编码会写回量化后的 data ICC，此时返回 `unsupported_policy` 并提示改 `convert_srgb`）；`unmanaged` 与 `convert_srgb` 行为与其他格式一致。
- `tag_srgb` 是显式声明而非色彩转换：调用方保证无标签像素已经是 sRGB 编码值。空操作链只会原样复制样本并加 ICC；允许用户再执行几何/线性操作，但不能把线性、P3 或灰度数据伪装成 sRGB RGB。Vips 执行后会检查最终解释为 RGB/SRGB/RGB16 且 3 通道；硬件 AVIF/HEIC 与 JXL 像素路径固定返回 `unsupported_policy`。DNG 自动显影输出已是 8 位 sRGB，可标记；显式 `dcrawload` 工作流须保持 `strip` 并只通过 `CICP2scRGB`、`scRGB2sRGB` 完成转换。

### libvips 原生扩展策略

活动策略（`metadata != strip` 或 `color != unmanaged`）只对单文件 `jpegsave`、`pngsave`、`webpsave`、`tiffsave` 开放。输入必须是主 JPEG / PNG / WebP / 经典 TIFF 图像（单帧、无子 IFD）；显式 DNG 转换链（`dcrawload` + `CICP2scRGB` + `scRGB2sRGB`）仅在 `tag_srgb`、`metadata=strip` 下开放。编码目标必须能承载对应元数据；TIFF 还拒绝 `pyramid`、`subifd`、`bigtiff`、`properties=true`。其他原生输出、复杂 TIFF 选项或未经校验的动作返回 `unsupported_policy`。

`color != unmanaged` 时只放行不改变工作色空间的原生动作（几何缩放、旋转、裁切、反相、gamma、线性调色、模糊、卷积和直方图均衡等）；`colourspace`、band 提取、生成器、频域与统计动作需改用 `unmanaged`。`preserve_icc` 保留原始 profile 字节并核验输出通道；`tag_srgb` 只接受无 profile 输入，嵌入标准 sRGB profile，要求最终为未编码 RGB/RGB16，不改样本或位深（显式 DNG 链额外放行 `CICP2scRGB`、`scRGB2sRGB`）；`convert_srgb` 在动作前转换到 sRGB，动作后补足 sRGB 通道并绑定对应 profile。无 profile 的输入按 sRGB 解释，只有 `tag_srgb` 或 `convert_srgb` 才附加 sRGB profile。
- 历史 schema 2 新增普通 `jxl` 编码器；当前 schema 4，v1–v3 预设由 `load_workflow` 显式迁移，未知字段/未来版本继续拒绝。

## 5. 后端选择

`backend` = `auto` / `raster` / `vips` / `intel` / `nvidia`。

- `auto`：按注册顺序（jxl → vips → raster）尝试 `supports`，第一个通过者执行；选定后不因运行时错误切换后端。
- 显式后端：只有该后端的 `supports` 通过才执行，否则规划即失败。
- HEIF 路径按目标格式、否则按源格式路由：`auto` / `nvidia` 选 NVIDIA，`intel` 选 oneVPL 硬件实现。无设备或实测失败时不回退。见 [SDK 直连](GPU-DIRECT.md)。

v34允许HEIF硬解→普通像素JXL、显式libvips saver软件编码，仍用`backend=nvidia|intel`；Auto的显式Vips saver保留原软件路线。JXL仅Strip且不支持TagSrgb，HEIF RGB ICC可保留或转换；像素在主机内存交接，10位源在此路线为RGBA8。无损JXL保证的是处理后8位像素，含隐藏RGB；WebP需要隐藏RGB逐值保留时用`webpsave(lossless=true, exact=true)`。快速预览跳过目标编码库/编码预算，精确预览执行真实导出。显式loader仍不能替换专用源解码器。详细矩阵见 [SDK直连](GPU-DIRECT.md)。

v36新增显式 `backend=nvidia` 的 NVIDIA JPEG Hybrid（CUDA+CPU）解码后端，报告 ID 为 `nvidia-jpeg`；v38 起受支持源扩展名为 `.jpg`/`.jpeg`/`.jpe`/`.jif`/`.jfi`/`.jfif`（大小写不敏感），扩展名只决定路由，内容仍须通过严格签名与 profile 校验。它只提供解码，可输出 PNG/TIFF/WebP 无损/普通像素 JXL/显式 libvips saver，或在硬解后由 libvips 软件重编码 JPEG；报告 `verification.method` 会同时标明 NVIDIA Hybrid 解码和 `libvips software JPEG encode`。与 Intel JPEG 相同，只接受 `metadata=strip`、`color=unmanaged`、无显式加载器、单图 baseline 8 位 YCbCr 4:2:0 单交错 scan、输入宽高 16–8192 偶数；progressive、灰度、CMYK/YCCK、4:4:4、MPO、多图、奇数/高位深输入拒绝，不回退。软件 JPEG 输出可经过旋转/裁剪形成奇数尺寸。普通 PNG 像素输入配 JPEG 目标并显式选 `nvidia` 没有 NVIDIA 编码路径，会预检拒绝；纯软件编码请用 `auto` 或 `vips`。普通 Auto JPEG 路由不变，不自动启用该混合路径。

### v33 显式 Intel JPEG（开发中）

`intel-jpeg` 是运行时后端 ID，工作流仍用 `backend=intel`，没有新增 `backend` 枚举。用 [intel-jpeg 示例](../examples/intel-jpeg.json)可把普通像素输入硬编为 JPEG；合规 JPEG 源也会硬解后硬编。要硬解 JPEG 至 PNG，可把示例的 `encoder` 换为 `{"format":"png","compression":"fast"}`；TIFF 用 `{"format":"tiff"}`，WebP 无损用 `{"format":"webp_lossless"}`。这三类输出的编码和像素操作仍由 libvips 完成。

v39 起，符合身份子集的 Intel JPEG→JPEG 在 GPU 的 D3D11 NV12 解码表面上直接调用同会话 JPEG 硬编；v41 将直传范围扩展到**全部 EXIF 方向和偶数对齐的正交裁剪、90° 旋转、翻转**。EXIF 方向先于用户 `operations`；同会话 oneVPL VPP 完成非恒等几何后直接硬编，要求最终尺寸与既有 libvips 计划一致，不需要先解包到 CPU RGB 再重传 NV12。缩放、调色、非正交或未通过偶对齐准入的操作以及其他目标/源继续使用原有硬解/RGB/软件输出路线；这不是独立 decoder/encoder 偏好，显式 Intel 驱动失败不静默转软件。路线仍只接受既有严格 baseline420 8 位偶数尺寸及 `metadata=strip`、`color=unmanaged`，`quality` 与背景参数含义不变。编码后才取回实际送入编码器的原始或 VPP 处理后的最终 NV12 作质量参考并完整重开输出 JPEG，因此不是零回读；带几何的输出像素/字节与旧 CPU 往返路线有意不同。报告 `verification.method` 会明确写 `direct D3D11 NV12 surface`（非恒等几何另写 `cropped/rotated/mirrored by oneVPL VPP`），并以 `NV12 unpacked in Rust` 标记参考来源；`intel-jpeg` 版本为 v4。

v34另允许JPEG硬解→`{"format":"jxl","quality":90,"lossless":true,"effort":3}`，或显式`{"format":"vips","name":"webpsave","args":{"lossless":"true","exact":"true"}}`等软件输出。JPEG源仍须采用受支持的JPEG扩展名（v38统一为`.jpg`/`.jpeg`/`.jpe`/`.jif`/`.jfi`/`.jfif`）才选这些硬解路由；Strip+Unmanaged及输入限制继续生效。

JPEG → PNG/TIFF/WebP 无损要求源扩展名属于 v38 的受支持 JPEG 别名集合才选择该硬解路由。转 JPEG 时另按内容签名检查：改名 JPEG（包括 `.png`、`.bin` 或无扩展名）仍走严格 JPEG 解析与硬解，改名 HEIF/JXL 拒绝；普通无扩展名 PNG 可作为像素输入。桌面目录导入与 raster 软件入口也接受同一别名集合；未知或可执行伪扩展不会因此获准。

仅允许 `metadata=strip` + `color=unmanaged`，无显式 libvips 加载器。JPEG `quality=1..100` 和显式 `background` RGB 参数沿用普通 JPEG 语义。JPEG 输入须为 baseline 8 位 YCbCr 4:2:0、单图、单交错 scan；输入及 JPEG 输出宽高均限 16–8192 的偶数且受驱动限制。progressive、灰度、CMYK/YCCK、4:4:4/其他采样、MPO、多图、奇数尺寸和高位深 JPEG 明确拒绝，不做软件回退。HEIF 源 → JPEG 优先已有 HEIF 硬解 + 软件 JPEG 路径，严格JPEG↔JXL重构保留独立路径；默认 `auto` 的普通软件 JPEG 保持原有广泛支持。

需要主机 RGB8 的普通路线在 CPU 执行 full-range BT.601 NV12 转换；v34 起复用独占 oneVPL 硬件会话，每图仍独立 Init/Sync/drain/Close 组件。v41 的原生直传子集由 oneVPL VPP 在显存完成正交几何与裁剪，编码前无需解包、打包或重上传，但未覆盖缩放/调色、其他厂商或其他目标。本机 API 2.17、驱动 32.0.101.9175 完成真实硬件试跑；v41 release 对 2K/5K 真实照片的显式 Intel 几何路径实测执行和改善 `1.044–1.612×`，完整墙钟混合，普通 Auto JPEG 继续软件路线，不把显式选择或单一照片收益当成默认更优。普通 `doctor` 不主动探测 GPU，`doctor --gpu` 独立报告 `intel-jpeg` encode/decode。完整边界、官方依据及探测范围见 [SDK 直连](GPU-DIRECT.md) 和 [基准](BENCHMARKS.md)。

v35的JPEG颜色转换遵守`--backend-threads`：按偶数行带拆分，调用线程计入总数，上限64，并受图像行数及每worker至少512Ki像素限制；小于1Mi像素维持串行。不新增整图中间缓存，保留行级取消和原整数取整。该参数是每任务转换worker上限，不保证每次都启满或端到端更快。v36起同一转换供 NVIDIA JPEG Hybrid 的 `NV12→RGB8` 使用；v37已另复用有界 primary context，v38 的 Intel 热执行收益不能归给该转换，Auto软件仍更快。

v42 对同一 full-range BT.601 JPEG 色彩桥的 RGB→NV12 与 NV12→RGB 启用运行时 AVX2 加速，输出与冻结标量逐字节相同；不新增用户参数，没有 AVX2 的 CPU 或非 x86_64 自动走标量，`--backend-threads` 的行带/线程上限与取消继续生效。纯转换在 2K/5K 默认两线程为 1.43–2.07×，但完整任务还含原生编解码/输出编码/验证，实测显式路径墙钟仅小幅改善；它不改变 HEIF/AVIF limited BT.709 GPU 路线，也不表示色彩转换已移到 GPU。范围、数据和复跑见 [基准](BENCHMARKS.md)。

## 6. 调度与批量

| 字段 | 默认 | 约束 |
| --- | --- | --- |
| `file_workers` | 2 | 1..64 |
| `backend_threads` | 4（桌面、CLI、库默认；不随 `file_workers` 变化） | 1..64。CLI `--backend-threads` 或桌面启动参数可显式覆盖；libvips 进程级固定，改变需重启 |
| `memory_budget_mb` | 4096 | >0，≤1 TiB。所有并发任务共享估算预算，单项超限拒绝，合计超限排队。实际进程占用还包括缓存、界面和驱动等 |
| `max_pixels` | 100,000,000 | 输入与每个中间结果的峰值 |
| `max_input_bytes` | 536,870,912 | 单文件上限 |
| `max_files` | 100,000 | 批次上限 |

约 1 亿像素的原图（例如 8742×11656 = 101,896,752）会超过默认像素上限。桌面设置“像素上限”或 CLI `--max-pixels 120000000`，内存预算仍独立生效；严格 JPEG→JXL 本图估算 9768 MiB，可显式使用 `--memory-mb 12288`。缩小输出不会免除原图准入；AVIF/HEIC 还要求最终偶数尺寸 256–8192。新报错给出实际尺寸、像素数与设置入口，不自动放宽预算或缩图。Intel 超过 35,651,584 像素的本地单关键帧 AV1 若自动写出未定义 level 7.x，会在封装前规范化为 Maximum parameters（31），不改压缩图像数据；输出仍独立完整解码。详见[大图指南](LARGE-IMAGES.md)及两家[显式缩放示例](../examples/nvidia-avif-8k.json)。

`collision` = `error` / `skip` / `number`；源文件（含硬链接与大小写变体）永远受保护。输出先写目标目录内的临时文件，独立验证后 `persist_noclobber` 原子提交；取消或失败自动清理。

## 7. 命令行参数

`dng_jxl` 固定 `backend=auto`、`metadata=preserve`、`color=preserve_icc` 和空操作链，由 `dng-jxl` 独立处理。`effort` 只改变压缩耗时和体积。`inspect-dng INPUT` 不加载 libjxl。`verify-dng SOURCE OUTPUT` 对照原片回读 52546 输出。未压缩和 SOF3 验证 RAW 码值，SOF0 验证原 JPEG 字节，直接解码 RGB 可能有差异。完整 [支持矩阵、资源估算和示例](DNG-JXL.md)。

`--vips-library` / `--jxl-library`（或 `IMAG2_VIPS_DLL` / `IMAG2_JXL_DLL`）是权威覆盖：指定但加载失败直接报不可用，不静默换库。`--dry-run` 只读预检，不创建目录。`--report` 目标已存在时拒绝，避免覆盖历史报告。

## 8. 稳定错误码（M2-01）

`imag2-core::ErrorKind` 是唯一目录。规划的 `preflight_error`、事件/报告的 `error` 都输出 `{ "code": "snake_case", "message": "诊断详情" }`；桌面显示同一 `code: message`。全局 CLI 失败在 stderr 输出一个此形状的 JSON 对象，退出码 2；执行或 `--dry-run` 含失败任务退出码 1，取消仍为 130。诊断文字可改进，调用方应按 code 判断。

| code | 含义与边界 |
| --- | --- |
| `invalid_request` | 工作流、拓扑、命名、参数或计划不合法 |
| `source_unreadable` | 源不存在、不能读取、已识别图像的头或数据损坏 |
| `unsupported_operation` | 可用后端不支持请求的像素操作 |
| `unsupported_policy` | 元数据或色彩策略不支持，含 remove_gps 遇到的不透明载体与未知指针布局 |
| `unsupported_format` | 输入/输出格式、位深、帧布局或重构数据不支持 |
| `budget_exceeded` | 文件数、输入字节、像素、内存/分配或解析预算超限 |
| `output_conflict` | 规划或原子提交时目标已经存在；报告/预设也不覆盖 |
| `backend_unavailable` | 未注册/未加载后端、显式后端不匹配、原生库不可用 |
| `verification_failed` | 输出缺失/为空、无有效验证记录、尺寸/像素/字节/元数据核验失败 |
| `processing_failed` | 编解码或内部处理失败且不属于更具体类别 |
| `source_changed` | 读取期间或预检后源指纹变化，拒绝执行/提交 |
| `source_protected` | 输出路径或别名指向源，拒绝写入 |
| `cancelled` | 用户取消；状态为 cancelled |
| `io` | 未归于源读取/验证/冲突的文件系统或系统 I/O 错误 |
| `json` | JSON 编解码失败；预设加载校验仍可归 invalid_request |
| `backend_panic` | 后端预检或执行 panic，隔离到单任务 |
| `collision_skip` | 按 skip 策略跳过已有目标；状态为 skipped，不计失败 |

类别在错误产生处显式赋值，不解析 message。自动匹配仍按 jxl → vips → raster 选第一个支持者；全部拒绝时，后端不可用 < 格式不支持 < 操作不支持 < 策略不支持 < 其他具体错误，保留全部后端原因。显式后端不匹配只能返回 backend_unavailable。自动 JPEG↔JXL 严格重构会优先保留专用 jxl 后端拒绝码，避免缺 DLL 的 backend_unavailable 被无关像素后端的格式/策略拒绝覆盖。执行阶段不切换后端。

旧报告 code 迁移映射：`invalid` → `invalid_request`、`unavailable` → `backend_unavailable`、`processing` → `processing_failed`；`io`/`json`/`cancelled`/`backend_panic`/`collision_skip` 名称保持。原来的粗分类现在可能细化为表中其他 code，旧报告无法仅凭文字可靠补分类。报告原有 code/message 形状不变；错误码细分本身不改变工作流 schema，当前预设版本仍以 §1 的 schema 4 为准，旧版本显式迁移。

## 9. NVIDIA / Intel AVIF 与 HEIC 硬件编解码

v18 在 schema 3 的 AVIF 和 HEIC 编码器中都支持可选 `quantization`，覆盖原生 NVIDIA 与 Intel。缺省或 `standard` 表示标准，保存时省略；`iq` 和 `iq_plus` 为非标准模式。NVIDIA 的 IQ 开启空间 AQ 4，IQ+ 使用分区 Delta QP 图；Intel 的 HEVC 使用 4×4 ROI Delta QP 图，AV1 使用 64×64 七档分段量化。HEVC 与 AV1 的块大小、强度分别实现，不把 AV1 的 64×64 图套到 HEVC。非标准模式需选到原生后端：`auto` 或 `nvidia` 在设置 `IMAG2_FFMPEG` 时预检拒绝，显式 `intel` 不受该变量影响。量化与 `chroma=cs420`/`cs420_hq` 独立，显存 YUV 直通也会应用量化；默认标准模式保持旧工作流行为。[v17 的 NVIDIA AVIF IQ+ 示例](../examples/nvidia-avif-iq-plus.json) 仍可使用，HEIC/Intel 可复用现有示例并添加 `"quantization": "iq"` 或 `"iq_plus"`。

`imag2 doctor --gpu` 按厂商、格式、位深和方向独立实测 NVENC/NVDEC 与 oneVPL 硬件会话。`encoder.format` 可选 `avif` 或 `heic`，使用 `bit_depth=8` 或 `10`、`chroma=cs420`（标准）或 `chroma=cs420_hq`（高质量），桌面默认 8 位标准。高质量档用于 RGB8 转 YUV，直接传递已有 YUV 表面时跳过重采样。请使用精确导出预览查看效果。HEIC 支持本项目规范双 item 透明输出：主图与全范围独立 HEVC Alpha 分别硬件编码，Alpha 固定 Q100/standard、4:2:0、straight，有损误差单独报告并由 libheif 完整回读；AVIF 在动作执行后仍须无 Alpha，不提供硬件主图 + 软件 Alpha 混合模式。透明源图也可先用 libvips `flatten` 合并背景并移除 Alpha（或 `extract_band` 去除 Alpha），预检接受可能移除 Alpha 的动作，执行期在编码前核对最终帧；AVIF 保留 Alpha 明确拒绝。输出宽高均为 256–8192 的偶数。普通元数据支持 `strip`、`preserve` 与受限 `remove_gps`（EXIF/XMP 独立读回；无 XMP/IPTC/Photoshop 才可使用 RemoveGps），色彩支持 `unmanaged`、`preserve_icc`（RGB ICC 逐字节核验）与 `convert_srgb`（libvips/LCMS）；第三方 HEIC 源仍只允许 Strip 输出元数据，其受限 RGB ICC 可保留或转换（第三方 AVIF 带 ICC 仍不支持）。SDK 转码在源和目标位深相同、源宽高为偶数、nclx 1/13/1 limited、无显式色度位置时，可在设备内传递 NV12/P010；`convert_srgb` 遇到源 ICC 时不走像素不变的直通。两家均支持整帧和连续裁剪，每步裁剪的 x、y、宽、高都须为偶数。合成变换含 90/180/270 度旋转、水平或垂直翻转与对齐裁剪时，NVIDIA 用 CUDA 内核，Intel 用同一会话内的 VPP。报告 `verification.method` 会标出 `direct NV12` 或 `direct P010`，以及 `CUDA device memory`、`D3D11 device memory` 或 `D3D11 device memory, VPP geometry`，并标出 IQ/IQ+ 方式及元数据/ICC 核验结果。缩放、调色、跨位深等仍走 RGB8，大图转换并行度受 `backend_threads` 限制。输入限制见 [AVIF 验收](GPU-AVIF.md)、[HEIC 验收](GPU-HEIC.md) 与 [HEIF 输入](HEIF-INPUT.md)。默认 NVIDIA 直连驱动 API；显式 `IMAG2_FFMPEG` 选择兼容桥。Intel 使用系统 oneVPL，显式选 `backend=intel`。质量映射、SDK 版本、取消边界与实测见 [SDK 直连](GPU-DIRECT.md)。当前工作流使用 schema 4，`cs420_hq` 需要 v16 或更新版本，HEIC/Intel 量化与硬件元数据/ICC 需要 v18 或更新版本。

v33 为本项目 canonical 双 item HEIC 加入 NVDEC/oneVPL 8/10 位双图硬解：主图 limited BT.709，辅助图 full-range Y → straight Alpha，10 位 Alpha 转 RGBA8 截位与独立 libheif 一致。第三方任意 Alpha 布局和 AVIF Alpha 仍拒绝；显式 FFmpeg Alpha 兼容路径继续 CPU 回读。2048×1152 的 release 四组对照中，CPU/硬解中位耗时比为 1.26–2.61，仅限本机此样本；使用 `cargo test --release`，报告 `build_profile=release`，后端 2 线程、2048 MiB、每个解码器预热 1 次后在本机热进程测 3 轮，含文件读取与 CPU 转换，排除预检、探测、输出编码及验证。此前 debug 的 Rust 转换未优化，保留为历史，不代表发布性能。带 Alpha 的设备内直通不在此能力内。数据与准入见 [Alpha 文档](GPU-ALPHA.md)。

## 10. 预览与缩略图（M3-01/02）

`imag2-app::PreviewService` 是阻塞后台接口，桌面使用独立线程调用，UI 不解码图片。`PreviewRequest` 显式指定源、完整工作流、导出分支 ID、最长边与当前调度限制。`render_interactive` 返回直接显示的快速预览，`render` 返回真实导出并验证后的精确预览。接受普通 JPEG/PNG/WebP/TIFF/JXL 像素分支及上述 NVIDIA/Intel AVIF 和 HEIC 子集。`dng_jxl` 支持[源图快速显示](DNG-JXL.md)，优先读取相机 JPEG，无合适候选时尝试 LibRaw 显影。DNG 普通像素导出支持精确预览，要求自动识别、`metadata=strip` 和 `color=unmanaged|tag_srgb|convert_srgb`。DNG 归档及严格重构不提供精确导出预览。

使用 [DNG 16 位 TIFF 预设](../examples/dng-srgb16-tiff.json)也可进行快速和精确预览。预设通过显式 `dcrawload(bitdepth=16)` 和 `scRGB2sRGB(depth=16)` 保留 16 位，`tiffsave` 位深参数留空，清除元数据并以 `tag_srgb` 嵌入标准 sRGB ICC。显示图保持 8 位。详见[方向和精度回归](DNG-JXL.md)。

| 参数/资源 | 默认或范围 | 行为 |
| --- | --- | --- |
| `maximum_edge` | 1..4096，桌面大图 1024 / DNG 源图 512 / 缩略图 96 | 保持比例，不放大 |
| `PreviewConfig.directory` | `%LOCALAPPDATA%/imag2/preview-cache`；无环境变量时用系统临时目录 | API 可指定专用目录；不要与源/输出混用 |
| `capacity_bytes` | 512 MiB，必须 >0，API 可配 | 已提交预览文件的磁盘 LRU；超大单项只返回图像、不缓存 |
| 目录所有权 | 每目录一个服务 | OS 文件锁，克隆服务共享；第二个独立实例返回 `output_conflict` |
| 服务生成 | 精确预览同时一个，重复请求合并 | 每请求继续遵守源/像素/内存预算；精确路径不永久保留像素缓存 |
| 快速缓存 | 32 MiB / 最多 96 项内存 LRU | 键含规范化路径、文件长度与修改时间、完整工作流、分支、最长边、调度限制和渲染器修订 |
| 快速刷新 | `refresh_interactive` 或界面“刷新” | 丢弃全部快速显示项后重解码，覆盖保留大小/时间戳的外部编辑 |
| 桌面队列/内存 | 32 待办、64 项缩略图状态 | 只为可见行申请，含失败状态；选中大图优先，淘汰释放 GPU 图片 |
| 桌面失效 | 快速编辑防抖 100 ms，精确 200 ms，预览完成主动唤醒，保留 50 ms 轮询 | 取消旧请求、递增 generation，旧响应不能覆盖新图 |

**列表缩略图**在普通 libvips 工作流只有一次与显示边长相同的正方形 `Inside` 缩放、禁止放大、边长不超过 256 且未选 `PreserveIcc` 时，可以使用专门的读取方式。JPEG 与无 Alpha 的 WebP 在长边达到目标的 4、8、16 倍时分别按 1/2、1/4、1/8 解码，短边不足一个采样块时保留原图。PNG 在无需方向变换时使用顺序读取。原始像素和内存上限仍适用。快速小图的 RGB 可能与完整解码后缩小的结果有差异。

**快速预览**先按工作流顺序转换颜色并应用全部操作，再把最终“最长边”缩放追加到同一原生图，直接生成小尺寸 sRGB RGBA8；它不编码容器、不写临时文件、不读回验证，也不模拟目标格式的压缩损失/元数据编辑，因此不能作为导出成功证据。libvips 路径的带 profile `PreserveIcc` 先在原始工作色空间执行用户动作，最后才转换到显示用 sRGB；普通与原生图均按此顺序，带 profile 的硬件或 raster 预览仍按显示需要提前转换。需要可证明的非 sRGB 处理而本机没有 libvips/LCMS 时返回明确错误。`Unmanaged` 与 `TagSrgb` 按 sRGB 显示。

**精确预览**用原分支的实际编码/质量/背景/元数据/ICC/操作顺序和后端完成导出及独立验证，再对该导出结果生成缩小的显示 PNG。`PreserveIcc` 的带 profile 输出在全部原操作之后转为显示 sRGB；`ConvertSrgb` 仍在原操作之前转换；`Unmanaged`、`TagSrgb` 或无 profile 输出按 sRGB 显示。屏幕预览不代表显示器 profile 校样。

快速键覆盖规范化路径、源文件长度/修改时间、完整工作流（含编码与两项策略）、分支、最长边、调度限制和渲染器修订；命中不重新解码，但会再次核对文件状态，状态变化即拒绝已解码结果。显式刷新是唯一放弃这些键的方式。精确缓存键覆盖源内容 SHA-256、完整工作流、分支、最长边、实际后端和 LCMS/组件版本、调度限制及渲染器修订。精确缓存命中仍做当前预检与发布前源指纹复核；较低预算或不同固定线程数不会复用旧结果。缓存文件为有界 JSON 头与 RGBA8，回读检查尺寸、长度、像素摘要；损坏项删除后重新生成。LRU 热度落在文件时间戳，重启恢复；删除只触及缓存自有的 64 位十六进制摘要文件名。

精确预览初次生成会做完整导出，私有临时目录不计入已提交缓存容量，正常结束/失败自动清理。取消在安全点生效，原生编解码中的调用可能延迟响应。主批次任务开始时桌面取消当前预览并暂停新调度。列表缩略图使用独立 96 边缩放、PNG/Strip 描述；快速路径不真正编码 PNG，精确路径才按描述导出。ICC 可转换时缩略图按显示 sRGB 处理，否则明确标注 Unmanaged。预览区只显示拒绝原因，不影响其他批次任务。性能证据与未完成窗口项见 [BENCHMARKS](BENCHMARKS.md) 和 [DESKTOP-ACCEPTANCE](DESKTOP-ACCEPTANCE.md)。
