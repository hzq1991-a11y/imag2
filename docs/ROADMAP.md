# imag2 方案路线（Roadmap）

2026-12-15，v22 完成 DNG 自动显影和列表缩略图优化，v23 完成 WebP、PNG 与实窗滚动对照，v24 修正 DNG 镜像方向并加入 [RGB16 TIFF 显影预设和四机型验收](DNG-JXL.md)。v25 为预设嵌入标准 sRGB ICC。v26 完成 CLI 选择性相机字段读取、两份真实压缩 CFA 独立解压、灰块和裁切对照。后续补独立显影器及实拍色卡参考。DNG JPEG XL 归档仍限受支持的 LinearRaw。

2026-12-15，v21 完成 CLI 可恢复批次清单（M6-04）、批处理性能基准（M6-05）与端到端回归脚本（X-02）；2026-12-15 v20 完成无色彩标记受限 AVIF 单图与无内嵌 JPEG 的 DNG 源图预览。2026-12-14，M6-08 与 M3 输出页新增按需补库、HTTP 代理、可选 FFmpeg、默认逐源同目录。已完成 CLI 真下载和便携包桌面双目录转换。实测及未完成范围见 [交接](../HANDOFF.md) 和 [桌面验收](DESKTOP-ACCEPTANCE.md)。

状态：截至 2026-12-13，M1、M2-01..10、M3 导航壳、M3-01/01b 与 M3-03..08 已交付实现及相应证据；M3-02 已接入异步缩略图/拖放/选中预览与筛选，500 图两轮滚动的 UI 帧工作预算已测（2,557 帧、max 10.4705 ms，所有观测样本 <16 ms），实际屏显间隔仍未测。M3-02 余下窗口路径、M3-07 残留窗口项与 M3-09 键盘导航继续按清单验收，M3 整体尚未完成。JXL 像素编解码与 schema v2 已完成；位置元数据扩展、DNG 写入和 GPU/HEIF 继续开放，测试与范围见 [交接](../HANDOFF.md)。
关联文档：[README](../README.md)、[架构与阶段边界](ARCHITECTURE.md)、[组件契约核验](COMPONENT-CONTRACTS.md)、[参数归类](PARAMETERS.md)、[TODO](TODO.md)、[交接](../HANDOFF.md)。

本文回答三个问题：最终交付什么、按什么顺序做、每个阶段怎样算通过。工期是单人 + AI 辅助的粗估（±50%），用于排序而不是承诺。

## 1. 产品终点

imag2 是**流程优先的本地批量图像工作站**：同一份可保存的工作流，在 CLI 与桌面执行完全相同的计划；能力缺失时明确报告不可用，不以相似像素或空实现冒充成功。

v1.0 的完成定义：

1. 常用格式（JPEG/PNG/WebP/TIFF/JXL）的像素转换、几何与调色操作在 raster 与 libvips 两条后端上语义一致，元数据/ICC 策略可选择且可验证。
2. JPEG → JXL → JPEG 的**逐字节重构**在真实样本上稳定通过。
3. DNG 52546 对未压缩和无损 JPEG LinearRaw 验证全部样本，对有损 JPEG LinearRaw 验证原 JPEG 字节。
4. 至少一条硬件编码路径（NVENC 或 oneVPL）与 libheif 容器封装在真实设备上完成“编码 → 封装 → 独立解码 → 质量/像素验收”；没有设备时如实显示不可用。
5. 桌面端可完成导入、编辑操作链、预览、批处理、取消、失败重试、预设与报告；预览不阻塞 UI。
6. 发布包可离线构建、带第三方许可证、含可复现的测试与基准记录。

明确不在 v1.0 内：RAW 去马赛克/显影、视频、云同步、插件市场、移动端、多机分布式。

## 2. 架构原则（变更时必须重新论证）

1. **一条共享管道**：导入 → 校验 → 规划/能力匹配 → 命名与冲突预占 → 有界队列 → 后端执行 → 独立验证 → 临时文件原子提交 → 报告。桌面与 CLI 不各自实现流程。
2. **参数只有一个定义处**：`imag2-core` 的类型即协议；JSON Schema 由代码生成，预设/CLI/桌面共用。
3. **能力即事实**：`available` 只能来自运行时探测；DLL 存在不等于可用；未验收的功能只暴露检查接口。
4. **四种保真语义不混用**：普通有损、像素无损、JPEG 字节重构、RAW 样本一致；验收方式各自独立。
5. **失败隔离、源文件不可变、输出不覆盖**：单任务失败不拖垮批次；任何路径都不得写源文件；提交使用 create-new 语义。

## 3. 基线：M1 已完成

| 能力 | 状态 | 证据 |
| --- | --- | --- |
| 工作流 schema、DAG 编译、版本校验 | 完成 | 26 项 engine 测试（环、死节点、多导出、顺序） |
| 能力注册、显式路由、不可用报告 | 完成 | registry/planning 测试；`doctor` 真实输出 |
| 有界队列、内存准入、取消、失败隔离 | 完成 | runner 测试；混合坏文件批次 1 失败 1 成功 |
| 临时文件 + 独立验证 + 原子不覆盖提交 | 完成 | 源文件保护/冲突/取消测试 |
| Rust raster 后端（8-bit 静图，10 操作，4 编码） | 完成 | 5 项 raster 集成测试（Alpha/透明/尺寸） |
| libvips 后端（8-bit 单帧，几何/调色/模糊） | 完成 | M1 原生 RGBA 测试；当时拒绝多页/ICC/CMYK，ICC 已在 M2-04/05 开放 |
| libjxl JPEG 双向字节重构 | 完成 | 原生测试 + 端到端 SHA-256 相等 |
| DNG/TIFF 容器预检（52546 资格判断） | 完成 | 双端序/BigTIFF/越界/循环测试 |
| CLI（doctor/schema/validate/inspect-dng/run） | 完成 | 端到端与退出码测试 |
| GPUI Kit 桌面六页签工作区（输入/动作/输出/状态/设置/关于） | 完成（导航壳） | 12 项无窗口语义测试；实际窗口逐页截图 + 界面执行 1 项真实转换 |
| 文档与参数归类 | 完成 | README/ARCHITECTURE/CONTRACTS/PARAMETERS |

测试基线：`cargo test --offline --workspace` 72 通过、2 ignored；原生测试 2 通过。

## 4. 里程碑总览

| 里程碑 | 对应阶段 | 目标 | 出口条件（摘要） | 估时 |
| --- | --- | --- | --- | --- |
| M2 像素链路补全 | P2 收尾 | libvips 全操作、ICC/元数据基础、JXL 像素编解码 | 操作矩阵一致；ICC 保留/转换有金样本；重构仍字节相等 | 20–28 人日 |
| M3 桌面工作台 | P1/P5 | 预览、缩略图、完整操作编辑、预设管理、重试 | 500 图导入可用；预览不阻塞；桌面验收清单通过 | 18–26 人日 |
| M4 DNG 写入器 | P3 | 未压缩与 JPEG LinearRaw 转 52546 | 按源类型验证样本或 JPEG 码流 | 25–35 人日 |
| M5 GPU 与 HEIF | P4 | NVENC/oneVPL 单帧编码 + libheif 封装 | 真实设备编码→封装→独立解码验收；无设备明确不可用 | 30–40 人日 |
| M6 生产化 | P5 | 元数据完整策略、AVIF/HEIC、监视目录、恢复、发布 | 1000 文件长跑稳定；发布包与许可证齐全 | 26–36 人日 |
| M7 1.x 生态 | — | 后端插件、脚本化、本地化、安装包 | 第三方后端不改编排即可接入 | 20–30 人日 |

合计约 140–195 人日（含缓冲）。M2/M3 是可独立交付的最小闭环；M4/M5 可按产品需要裁剪，但裁剪后必须在 `doctor` 与文档中保持“不可用”，不得用空实现替代。

关键路径：M2 → M4；M2 → M5；M3 可与 M2 并行（依赖 M2 的预览参数子集）。M6 依赖 M4/M5 的能力矩阵定稿。

```
M1 ✅ ─→ M2 ─→ M4 ─┐
          └─→ M5 ─┼─→ M6 ─→ M7
M3 ────────────────┘
（M3 依赖 M2 的 ICC/元数据子集；M6 依赖 M4/M5 的能力矩阵定稿）
```

## 5. 里程碑详情

### M2 像素链路补全（P2 收尾）

目标：把“能用”变成“语义可信”。两条后端对同一工作流给出一致结果；元数据与 ICC 从不假装。

范围与任务组：

- **操作补齐**：libvips `sharpen`；核对 brightness/contrast/gamma 的线性空间语义，固定为与 raster 相同的 LUT 公式并写进参数文档。
- **语义矩阵**：10 种操作 × 2 后端 × {RGB, RGBA, 灰度} × {缩放/裁切/旋转组合}，尺寸精确、像素容差分级（几何=0，调色≤1，模糊/锐化按 PSNR 阈值）。
- **ICC（2026-12-12 已完成 M2-04/05）**：JPEG APP2、PNG iCCP、TIFF 34675、WebP ICCP 有界提取与逐字节保留；libvips/LCMS 在操作前转 sRGB。两后端各 32 个容器组合通过，512 个独立参考色块 ΔE2000 中位数 0、最大 0.545060；无 LCMS 或策略/通道不兼容时明确拒绝。元数据基础已在 M2-06/07 完成，JXL 像素路径仍待完成。
- **元数据 Preserve（2026-12-12 已完成 M2-06）**：`preserve` 搬运 EXIF TIFF payload、XMP XML 与 Photoshop/IPTC 原始块，双后端共用有界容器层并在提交前独立读回；主 EXIF Orientation 归一化为 1（无操作也改），缩略图方向不动。载体矩阵与预算见 [PARAMETERS](PARAMETERS.md) §4。
- **受限 GPS 清除（2026-12-12 已完成 M2-07）**：`remove_gps` 接受严格已知 tag 的 standalone EXIF GPS leaf；原位稳定压缩目录删除 `0x8825`，清零旧目录尾、GPS 目录与外置 GPS 值，保留其余完整 entry（含 padding）及外置 payload 偏移，主 Orientation 归一化为 1。MakerNote、未知 LONG/IFD、thumbnail/image pointers、XMP/IPTC/Photoshop 即使没有 GPS 也拒绝。TIFF 仅开放 root GPS leaf 加既有 flat 标签子集到 TIFF，并检查 GPS 与 ICC/flat/像素范围别名；Exif/SubIFD/BigTIFF 仍拒绝。ICC 策略保持独立，严格 JPEG/JXL 重构仍拒绝 RemoveGps。这是受支持 GPS 载体的清除，不保证全部位置匿名化；M6-01 的策略扩展与真实语料验收继续开放。证据：[GPS 专项测试](../crates/imag2-adapters/tests/metadata/gps.rs) 5 项通过（含 native），覆盖每后端 36 种 EXIF 组合、双端序 TIFF、每后端 24 种 TIFF 坏例与 16 种无 GPS 组合；示例见 [remove-gps-png](../examples/remove-gps-png.json)。
- **JXL 像素编解码**：libjxl 增加普通像素编码（8-bit，quality/lossless/effort）与解码，使 JXL 成为通用输出格式；与重构路径严格分离。
- **错误目录**：稳定错误码（`source_unreadable`、`unsupported_operation`、`budget_exceeded`、`output_conflict`…），CLI JSON 与桌面共用。**已完成（2026-12-12）**：`ErrorKind` 17 个 code，见 [PARAMETERS](PARAMETERS.md) §8。

出口条件：

1. `cargo test --offline --workspace` 全绿；新增操作矩阵测试通过。
2. ICC 金样本：sRGB 与 Display P3 JPEG 经 preserve 后 profile 字节一致；convert_srgb 后 ΔE2000 中位数 < 2（测试容差可放宽到 3）。
3. `remove_gps` 在受支持子集中删除 GPS 引用并擦除已识别的 GPS 存储，保留其余字段、像素与独立 ICC 语义；不支持的布局在预检返回 `unsupported_policy`，不改源、不创建输出，不静默降级。
4. JPEG → JXL → JPEG 的 SHA-256 基线不回归。
5. 参数文档与 `doctor` 能力描述同步。

主要风险：libvips 色彩管理依赖 lcms 是否随发行版编译；不同版本的 ICC 行为差异。缓解：能力探测 + 仅在有 lcms 时宣告可用；金样本锁定版本。

### M3 桌面工作台（P1/P5 桌面部分）

目标：从“能批处理”到“愿意每天用”。

范围：

- **预览服务（2026-12-12 已完成 M3-01/01b）**：精确预览先真实导出/验证再生成 sRGB 显示图，源内容/完整工作流/分支/尺寸/后端与 LCMS 版本/调度限制参与磁盘 LRU 键；默认 512 MiB、目录 OS 租约、并发去重、取消/源变化/坏缓存恢复。快速预览直接解码/操作/缩放返回 RGBA，32 MiB 内存 LRU，5K JXL 1024 边首次约 451 ms、热命中 0.3 ms。口径见 [BENCHMARKS](BENCHMARKS.md)。
- **输入区（M3-02 已接入）**：虚拟化可视行异步缩略图、选中工作流预览、拖放递归导入、状态筛选与源信息。M3-07 后桌面 56 项无窗口测试；500 图两轮实际滚动的 UI 帧生成与提交工作已测（2,557 帧、max 10.4705 ms，全部 <16 ms），实际屏显间隔未测；拖放与编辑后刷新继续按窗口清单验收。
- **操作区**：补齐 crop/brightness/contrast/gamma/blur/sharpen 的卡片与参数校验；拖拽排序；非法参数就地提示且禁止预检。
- **输出区**：命名模板实时预览、冲突策略、元数据/ICC 选择器（M2 能力到位后启用）、按编码动态显示参数。
- **流程**：预检结果可编辑后重跑；失败任务单项重试；打开输出目录；批次报告查看与导出。
- **预设**：应用数据目录内的预设库（新建/重命名/删除/导入导出），保留文件对话框作为兼容路径。
- **可访问性**：键盘导航、焦点顺序、控件标签；中文界面文案统一。

出口条件：

1. 500 张 24MP JPEG 导入 < 3 s，滚动列表帧时间 < 16 ms（本机基准，记录在 `docs/BENCHMARKS.md`）。当前已完成 GPUI 全部 draw/present/清理的 UI 工作测量；实际屏显间隔仍须独立测量，不能由该工作预算推出。
2. 预览缓存命中时打开选中图 < 100 ms；缓存键变化（改操作/改尺寸）必然失效。
3. 桌面验收清单（`docs/DESKTOP-ACCEPTANCE.md`）逐项通过并留记录。
4. 无窗口单元测试覆盖预设编辑、命令行、缓存键、状态机迁移。

主要风险：GPUI 版本 API 变动、缩略图解码占用 CPU 影响批处理。缓解：预览线程池独立限额；版本锁定 `=0.9.1`，升级单独立项。

### M4 DNG 写入器（P3，限定子集已交付）

2026-12-13 已完成 [DNG 1.7 无损条带重写及真实相机验收](DNG-JXL.md)。在原 8/16 位范围上增加偶数宽 12 位、单条带自动分段和 Sigma sd Quattro 配置文件的固定位置保留。后续扩展须补新机型实测和拒绝测试。

目标：在**规范允许且能验证**的子集内实现 52546 重压缩，而不是“能写文件”。

2026-12-14 已扩展至 [JPEG 条带和分块](DNG-JXL.md)，实测 iPhone 12 Pro 和 Adobe 转换的 Canon 5D III。无损 JPEG 验证 RAW 码值。有损 JPEG 验证 JPEG 码流可逆，直接读取 RGB 可能有差异。以下为首版未压缩输入的历史验收范围。

1. **合成样本构造器**：测试内生成未压缩 LinearRaw DNG（8/16-bit、单 strip/多 strip、双端序、含 Exif/GPS/预览 IFD），作为回归基线；tile 布局只用于解析器测试，不进入写入范围。
2. **容器写入框架**：TIFF/DNG 标签写入器、偏移重算、IFD/SubIFD/Exif/GPS 复制规则；未知标签默认保留。
3. **透传重写**：不改压缩，仅重排/复制图像数据，验证像素字节完全一致；先证明“写容器不破坏数据”。
4. **52546 编码**采用 `JxlEncoderSetFrameLossless`，写入主图压缩标记和版本，重建 StripOffsets/ByteCounts 和 SampleFormat，保留 WhiteLevel/BlackLevel 与色彩矩阵。仅支持 strip 布局，tile 输入在预检拒绝。
5. **元数据与预览**：复制原 IFD 的元数据标签；预览 IFD 要么原样保留（偏移重写），要么明确丢弃并记录策略；不得留下悬空偏移。
6. **独立验证**：libjxl 解码输出条带，与原条带逐样本比较；另写一个只读校验器检查标签一致性与偏移合法性。
7. **能力开关**：仅当以上测试全部通过，`doctor` 与桌面才把 `dng_jxl` 标为可用；CFA（32803）与压缩/浮点等不支持子集在预检拒绝。

出口条件：

1. 合成样本 8-bit 与 16-bit 各至少 3 种布局（单 strip/多 strip、双端序）往返后像素完全一致；tile 输入被预检明确拒绝。
2. 至少 1 个真实相机 DNG（用户提供或公开样本）通过；没有真实样本时发布说明必须写明“仅合成样本验证”。
3. 输出通过 libjxl 条带级解码校验与标签/偏移校验；若本机存在支持 52546 的查看器（如新版本 darktable），补充一次人工打开验证，但不作为唯一验收。
4. 源文件字节不变；失败时不留下半成品。
5. 文档列出支持矩阵与已知限制（CFA 不支持、MakerNotes 不保证）。

主要风险：DNG 规范细节（预览、OpcodeList、MakerNotes）与真实相机差异。缓解：先透传、后压缩；未知标签保留；能力开关默认关闭；保留“仅预检”模式。

### M5 GPU 与 HEIF（P4）

目标：真实设备上的单帧编码与容器封装，端到端可验证。

已交付 [NVIDIA SDK 与 Intel oneVPL 直连](GPU-DIRECT.md) AVIF/HEIC 8/10 位编解码，16 项能力实测通过。Rust 封装、libheif 独立读回、桌面后端选择与预览已接入；显式 FFmpeg 兼容桥保留。2026-12-14 的 v6 增加同位深 NV12/P010 设备表面传递、双厂商裁剪和 CUDA 旋转翻转，8 组联合探测通过；v7 把 Intel 几何搬进 oneVPL VPP，并开放第三方单图 HEIC；v8 支持 `irot`/`imir` 方向属性并让驱动下限以下的小图回退 libheif；v9 支持干净光圈 `clap`（整像素才接受，半像素明确拒绝），见 [HEIF 输入](HEIF-INPUT.md)。RGB 处理仍为 8 位。后续包括 GPU 缩放、grid 拼块与多图、完整 DXGI/oneVPL 设备枚举、端到端高位深、通用 libheif 编码插件和实际窗口点击。

范围：

- **设备探测**：`doctor --gpu` 输出 DXGI 适配器、NVENC 可用性（`nvEncodeAPI64.dll` 版本/会话）、oneVPL 实现列表；结果进入能力模型，不按 GPU 名称猜测。
- **像素转换**：CPU 实现 RGBA8→NV12、RGBA16→P010，含 stride/奇偶尺寸测试；GPU 零拷贝后置。
- **NVENC**：加载 `nvEncodeAPI64.dll`，`NvEncodeAPICreateInstance` → `NvEncOpenEncodeSessionEx` → caps → `NvEncInitializeEncoder` → `NvEncEncodePicture` → `NvEncLockBitstream`；HEVC 单帧。
- **oneVPL**：`MFXLoad`/`MFXEnumImplementations`/`MFXCreateSession`/`MFXVideoENCODE_Query/Init/EncodeFrameAsync/SyncOperation`；HEVC/AV1 单帧。
- **libheif**：固定一个官方 Windows 发行版与插件 ABI（v3 或 v4，二选一写死并记录）；实现 encoder plugin 回调；HEVC 每包一枚 NAL（无起始码，VPS/SPS/PPS 齐备），AV1 走 OBU（无 IVF、单个 sequence header）。
- **独立解码**：用 libheif 解码输出的 HEIC/AVIF；无损路径要求像素完全一致，有损路径记录 PSNR/SSIM 阈值与码率。
- **路由与 UI**：`BackendPreference::{Intel,Nvidia}` 仅在能力可用时可选；失败不静默回退软件。

出口条件：

1. 有 NVIDIA 设备的机器：NVENC HEVC → libheif 封装 → 独立解码 → 质量达标；测试记录设备/驱动/版本。
2. 有 Intel iGPU 的机器：oneVPL 路径同样通过（若本机不支持则标记 skipped 并保留接口测试）。
3. 无设备/无 DLL 时：`doctor` 明确不可用，CLI 返回 `backend_unavailable`，桌面禁用对应选项。
4. 位流/容器单测：NV12/P010 stride、HEVC NAL 拆分、AV1 OBU、HEIC 元数据。

主要风险：设备与驱动不可控、libheif ABI 变动、容器色彩标记。缓解：能力探测前置；ABI 固定并 vendored 头文件；色彩字段显式写入并在解码端核对。

### M6 生产化（P5）

目标：把实验室能力变成可交付软件。

范围：

- **元数据策略扩展（M6-01 继续开放）**：M2-07 已完成受限 EXIF/TIFF GPS 编辑与主方向归一化；后续仍需 XMP/IPTC 位置数据策略、MakerNote 与 thumbnail 布局的安全支持及独立真实语料验证。每次扩展均需证明别名安全与保留字段保真，未验收的布局继续拒绝，不以现有 GPS 子集声称全部位置匿名化。
- **格式补齐**：AVIF/HEIC 的软件编码路径（libheif/libavif，取决于可用编码器）；10/12-bit 管线评估。
- **自动化**：监视目录（防抖、稳定文件判定）、可恢复批次清单（中断后重试未完成项）、JSONL 审计日志。
- **性能**：24 线程基准（导入、规划、执行、提交分离计时）、内存峰值与预算校验、长批次稳定性。
- **质量**：解析器变异测试（DNG/TIFF/JPEG 头）、取消延迟、路径 Unicode/长路径、磁盘满/只读目录。
- **发布**：离线构建脚本、依赖 vendoring（可选）、zip 包（exe + DLL + licenses + 版本信息）、GitHub Actions（windows-latest）。

出口条件：

1. 1000 文件混合批次（含坏文件、取消、磁盘满模拟）无泄漏、无覆盖、报告完整。
2. 基准记录可复现（硬件、命令、结果），内存峰值 < 配置预算。
3. 发布包在干净机器（仅 VC++ 运行库）可启动，`doctor` 与最小转换通过。
4. 第三方许可证清单与实际 DLL 一致。

### M7 1.x 生态

- 后端插件 ABI（动态库声明能力，不重编主程序）；插件签名/版本校验。
- 任务脚本化：CLI 读取多工作流批处理清单；稳定 JSON 事件流。
- 本地化（中/英）、深色主题、安装包（MSIX 或 Inno Setup）。
- 兼容承诺：schema vN 至少支持 N-1 迁移。

## 6. 质量门与测试策略

| 层级 | 内容 | 触发 |
| --- | --- | --- |
| 单元 | core 校验、engine DAG/预算、adapter 参数与容器解析 | 每次提交 |
| 集成 | raster 像素/Alpha、app 端到端、DNG 合成样本 | 每次提交 |
| 原生 | libvips/libjxl/GPU/HEIF，`#[ignore]` 按能力运行 | 发布前 + 有设备时 |
| 端到端 | CLI 全流程 + SHA-256 基线 + 混合失败批次 | 每次发布 |
| 桌面 | 无窗口语义测试 + 人工验收清单 | 每个桌面里程碑 |
| 性能 | 导入/预览/批处理基准，记录硬件 | 每个里程碑 |

提交门（建议 CI）：`cargo fmt --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace`、文档链接检查。

## 7. 兼容与版本策略

- `SCHEMA_VERSION` 为整数；**任何序列化形状变化都递增**（新增枚举变体、字段、默认值变化）。当前为 2（M2-09 因新增普通 `jxl` 编码器而升级，v1 金样本由 `core::workflow_migration` 显式迁移）。
- 应用加载时支持当前版本与上一版本，通过显式迁移函数升级；迁移测试使用每版金样本工作流。
- 未知字段继续拒绝（`deny_unknown_fields`），避免静默丢参数。
- 能力 ID、错误码、后端 ID 视为公开接口，改名需迁移表。

## 8. 依赖与许可证

| 组件 | 版本基线 | 许可证 | 交付方式 |
| --- | --- | --- | --- |
| libjxl | 0.13.0 | BSD-3-Clause | 官方 DLL，`third_party/libjxl-0.13.0/x64-windows/bin`；首次相关请求动态加载 |
| libvips | 8.19.0（官方 x64 All） | 核心 LGPL-2.1+ | 配套源码和哈希见 `third_party/dependencies.lock.json`。All 版传递依赖需单独审查许可 |
| libheif | 1.23.x（计划） | LGPL-3.0 | 动态 DLL + 插件 |
| NVIDIA codec headers | n13.1.15.0 / SDK 13.1.15 | MIT | 仅头文件/动态加载，驱动 610.0+，不重分发驱动 DLL |
| oneVPL headers | 2.17.0 | MIT | 系统 dispatcher 动态加载，本机 2.16.0.0 |
| lcms2 | 2.20 | MIT | 随 libvips 的独立 DLL；源码已下载，符号校验按 ICC 能力检查初始化 |
| GPUI Kit | 0.9.1 | Apache-2.0 | crates.io |

LGPL 组件保持动态链接、允许替换；发布包附 `THIRD_PARTY_LICENSES.md` 与源码获取说明。

## 9. 非目标与延后项

- RAW 去马赛克、相机厂商 MakerNotes 编辑、HDR 色调映射（延后到 2.x）。
- 视频帧、GIF 动画编辑（当前明确拒绝多帧）。
- 云同步、协作、插件市场。
- macOS/Linux 首发（代码可移植，但验收只在 Windows x64）。

## 10. 本文件的维护

- 每个里程碑启动时把范围拆成 [TODO](TODO.md) 的可勾选项；结束时回填“实际工期/偏差原因”。
- 出口条件变化必须同时更新 [ARCHITECTURE](ARCHITECTURE.md) 的阶段表与 [HANDOFF](../HANDOFF.md) 的当前状态。
- 任何“能力可用”的宣告必须先有对应出口条件的证据链接。
