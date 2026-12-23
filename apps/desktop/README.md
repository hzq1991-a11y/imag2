# imag2 desktop

Windows 桌面程序使用 GUI 子系统，直接双击即可。查看命令行输出请使用 `imag2.exe`。输入解码、动作分类与输出参数的操作示例见 [libvips 指南](../../docs/LIBVIPS.md)。

GPUI Kit 0.9.1 原生桌面工作站。窗口顶部提供 **输入、动作、输出、状态、设置、关于** 六个页签，每次只显示当前页内容。图片处理、目录扫描、DLL 探测、工作流/预设及报告读写均交给后台服务线程；窗口通过 `mpsc` 接收任务事件。

## AVIF 量化

在「输出 → GPU 硬件编码 → AVIF 或 HEIC」的「量化」栏选择「标准」「IQ 空间自适应」或「IQ+ 分区量化」。v18 起两档均支持原生 NVIDIA 与 Intel（Intel 的 HEVC/AV1 使用各自的活动度图或分段）；自动或 NVIDIA 后端设置 `IMAG2_FFMPEG` 时只能选标准，显式 Intel 不受影响。两档可搭配任一 4:2:0 色度采样。用 [IQ+ 预设](../../examples/nvidia-avif-iq-plus.json) 和「精确导出」检查照片的平滑区域及细节。快速预览不模拟量化。[实窗示例](../../out/v17-ui-ri408f8_/output.png)。

## 高质量色度采样

在「输出 → GPU 硬件编码」选择 AVIF 或 HEIC，将「色度采样」设为「高质量 · 4:2:0」。彩色文字和细线受益较明显。选「精确导出」查看实际回读结果。标准档保持旧工作流行为，直接传递 NV12/P010 表面时两档都跳过重采样。可打开[随包示例](../../examples/nvidia-avif-hq.json)试用。

## 工作流文件

标题栏同时显示软件名称、运行状态与窗口按钮。第二行左侧为六个流程页签，右侧为工作流文件名、保存状态与三个文件操作按钮。长名称自动省略，悬停可查看完整路径。未命名且未修改的工作流不显示“已保存”。

- **打开工作流…** 与 CLI 和预设共用加载器，支持 BOM、4 MiB 上限、v1 和 v2 迁移到 v3 与完整 DAG 校验。加载后保留全部输出分支，可按分支下拉切换当前编辑分支。执行与保存始终包含所有分支。
- **保存** 写回当前文件：只接受打开或上次保存取得的原始字节 SHA-256 revision，保存前重新校验；文件被外部修改、删除或替换成链接/目录时拒绝为 `output_conflict`，不覆盖他人修改。**另存为…** 始终 create-new，不覆盖已有文件。
- **最近工作流** 保存最近 10 个成功打开/保存的绝对路径（`%APPDATA%\imag2\recent-workflows.json`）；记录损坏、条目失效或不可写只显示诊断，不影响打开与保存。
- **未命名工作流** 有有效修改时，关窗会自动保存一份本机草稿到 `%APPDATA%\imag2\drafts\untitled.json`。普通启动恢复，`--preset` 优先。只在正常退出时写入，参数无效、写入失败或检测到冲突时留在窗口中处理。
- **已命名工作流** 修改后关闭时，可保存、另存、放弃或取消。打开另一文件、加载库内预设仍会提示未保存的修改。判断修改时比较编译后的源、分支顺序、操作和导出设置，忽略编辑器内部节点 ID 和共享拓扑。

工作流文件不含输入图片、目标目录和调度设置；这些仍属于当前批次。

## 启动

在 workspace 根目录执行（依赖使用本地缓存）：

```powershell
cargo run --offline -p imag2-desktop
cargo run --offline -p imag2-desktop -- "C:\Photos\相册" "C:\Photos\single.jpg" --output-dir "C:\Photos\exports"
cargo run --offline -p imag2-desktop -- --preset "C:\Presets\web.json" --no-recursive "C:\Photos"
cargo run --offline -p imag2-desktop -- --jxl-library "C:\codecs\jxl.dll" --jpegli-library "C:\codecs\jpegli.dll" --vips-library "C:\codecs\libvips-42.dll" --backend-threads 4
```

`--help` 打印完整参数并直接退出，不创建窗口。以 `-` 开头的路径放在 `--` 后。可直接启动构建出的 `imag2-desktop.exe`，参数相同。`--backend-threads N` 接受 1–64，默认 4；不传该参数时沿用已保存设置里的后端线程数，传了则以启动参数为准。线程值在组件加载前传入服务，并与批次调度请求一致。普通启动只注册 libjxl 与 jpegli 延迟代理，首次 JPEG/JXL 重构或 JPEG（jpegli）编码预检/执行才加载对应 DLL；未探测时组件显示不可用并注明 `not probed; loaded on first ...`。显式 `--jxl-library` / `IMAG2_JXL_DLL`、`--jpegli-library` / `IMAG2_JPEGLI_DLL` 覆盖路径始终权威，路径有误不会回退到其他 DLL。完整原生探测使用 CLI `imag2 doctor`；默认支持官方 libjxl 0.13.0 或更新的 0.x API，jpegli 使用随包的 0.12.0 桥（ABI 校验）。

## 六页操作流程

1. **输入**：点击“＋ 文件”或“＋ 目录”，通过系统原生对话框多选，也可把系统文件或目录拖入输入区。默认包含子目录，可切换为仅当前目录，拖放遵守同一递归与数量限制。导入按共享规则过滤、去重，显示新增和跳过数量；虚拟列表只给可见行异步生成 96 边缩略图，成功后显示源尺寸/格式，不支持的源显示不可用。选中一行可查看完整路径、移除或清空，并在右侧显示当前工作流的 1024 边预览、源位深/Alpha、后端版本、缓存命中/耗时。启动参数自动进入同一导入流程。至少导入一个文件后，可点击“下一步：动作”。
2. **动作**：左侧是“添加处理动作”目录——先选分类（几何与尺寸 / 颜色与明暗 / 细节与滤镜），再选具体动作，然后“添加到操作链”。十种操作全部可编辑：缩放（宽、高、缩放方式、是否放大）、裁切（X/Y/宽/高）、旋转（90°/180°/270°）、翻转（水平/垂直）、亮度、对比度、Gamma、灰度、高斯模糊、锐化（Sigma、阈值）。枚举用下拉，数值输入下方标出范围；参数非法时卡片标红、显示原因，并禁用预检与开始。卡片标题可折叠，↑ / ↓ 或拖拽标题调整顺序，移除单个或清空全部。左侧还提供应用预设库、编辑分支下拉与最近工作流；完整工作流的打开/保存见顶部文档栏。
3. **输出**：下拉选择格式，下方只显示当前格式的参数，切换格式不会丢掉已填的值。
   - DNG · JPEG XL 无损压缩可直接加载 [DNG 预设](../../examples/dng-jxl.json)。清空动作，选择目标目录，预检后开始。支持 classic TIFF 未压缩 LinearRaw RGB 8/12/16 位条带，12 位限偶数宽。保留 GPS，不生成桌面预览。详见 [限制与验收](../../docs/DNG-JXL.md)。
   - JPEG：质量 1–100、透明背景 R/G/B（libvips/libjpeg-turbo 编码）；
   - JPEG · jpegli：质量 1–100、透明背景 R/G/B（懒加载的 jpegli 0.12.0 编码，同样支持元数据/ICC 策略与独立回读校验）；
   - PNG：压缩等级（快速 / 均衡 / 高压缩）；
   - JPEG → JXL：压缩努力程度 1–9；
   - WebP 无损、TIFF、JXL → JPEG：没有额外参数。

右侧填写目标目录（可手输或用“选择目录…”）和命名模板 `{stem}`、`{branch}`、`{ext}`、`{index}`，并实时显示首张预览；预览和引擎共用同一命名与安全校验。同名输出可选自动编号 / 跳过 / 报错。处理后端可选自动、raster、libvips（字节重构固定走 libjxl）。像素编码的“元数据策略”下拉提供 **Strip · 移除普通元数据 / Preserve · 保留普通元数据 / RemoveGps · 移除 EXIF GPS**，默认 Strip。选择 RemoveGps 时显示受限范围说明：含 XMP/IPTC/Photoshop、MakerNote 或未知指针的输入在预检拒绝，不保证清除所有位置信息。独立的“色彩策略”下拉提供不做色彩转换（移除 ICC）、保留 ICC 配置文件、标记为 sRGB（无 ICC 输入嵌入标准 ICC）、转换为 sRGB；其中转换为 sRGB 需要可用的 libvips 色彩管理，显式 Raster 不会悄悄改走其他后端。标记为 sRGB 不转换像素或位深，要求无嵌入 ICC 的 RGB 输入；已有 ICC 时请用保留或转换。切换像素格式、临时切到重构再切回来均保留原像素元数据与色彩选择；加载和保存像素预设也保留两项策略。重构固定“保留元数据 + 保留 ICC”。配置完成后点“预检”或“开始批处理”，自动切到状态页。
4. **状态**：集中显示预检结果、逐任务待处理/处理中/成功/失败/跳过/已取消、进度与报告。选择任务可查看输入/输出完整路径、后端及错误或验证方法。此页也提供预检、开始和取消。“开始批处理”总会对当前设置重新预检，然后执行可用任务。坏输入、缺失 codec 和资源超限在队列中显示拒绝原因，其他可执行任务可以继续。批次结束展示成功/失败/跳过/取消数、耗时和调度内存峰值；“保存报告 JSON…”保存完整结构化报告。选中失败项可**只重试该项**：沿用原 `job_id`、输入序号、操作链、输出路径和全部源保护，重新指纹/探测/预算检查后执行；已选后端固定，输出已被占用按 `output_conflict` 失败，不换编号。其它任务不重跑、已成功输出不动。“打开输出目录”用系统打开选中输出的父目录，“复制失败原因”写入剪贴板。报告区可“查看/复制/上一份/下一份”：原批次与每次重试的真实报告分别保留（不拼接累积耗时/峰值），窗口 JSON 预览最多 20 项，复制和保存仍是完整报告。补装 JXL DLL 后仍建议重启（`OnceLock` 会缓存加载失败）。
5. **设置**：编辑文件并发、调度内存预算、单图像素上限、单输入文件大小上限和输入文件数量上限；下一次导入/预检使用当前值。默认 2 文件并发、每任务 4 个内部线程、4096 MiB 共享预算、100,000,000 像素、512 MiB/文件、100,000 文件。**改动后自动保存**（原子写临时文件再改名）到程序同目录的 `imag2-settings.json`，重启后沿用；下载代理与“仅离线”开关也写入该文件。后端线程只读取存档里合法的 1–64 值，当前进程可用 `--backend-threads N` 覆盖；libvips 进程级加载后不可修改，需重启。设置页顶部的依赖卡片按真实检测结果显示：未检测/检测中/运行库齐全（绿色，含 libvips All、libjxl、jpegli）/齐全但有提示/缺少必需运行库并列出名称；进入设置页会静默检测一次，不覆盖状态栏。工作流预设仍只含管线字段，不含这些调度与下载设置；DLL 路径通过启动参数指定。
6. **关于**：显示产品版本、处理与安全语义、能力边界，以及共享服务实际探测出的组件可用性、版本和诊断（含 `jpegli` 行）。DNG 按需探测，具体文件是否支持以预检结果为准。进入本页自动检测一次运行库；检测与安装按钮可重复检测或补装缺失项。

输入→动作→输出→状态提供下一步/返回导航，顶部页签始终可直接切换。后台处理期间可查看其他页；编辑控件被禁用，任务完成不会抢走正在查看的页面。窗口底部持续显示批次摘要与错误，便于在其他页关注处理情况。

## 预览与缩略图

输入、动作和输出页右侧提供选中图片的工作流预览，并可在“快速 / 精确导出”之间切换。修改后快速模式等待 100 ms，精确模式等待 200 ms。带 profile 的 `PreserveIcc` 在 libvips 快速预览里也先执行用户动作再转显示 sRGB，硬件与 raster 路径仍提前转换。JXL 可额外复用一张未调色的选中帧，上限为 96 MiB 与当次调度预算 1/8 中的较小值。复用前检查内容摘要、布局和调度限制。旧请求会取消，过期响应不能盖住新图。点击“刷新”会丢弃快速显示缓存并重新校验源文件；外部修改源文件后可用它刷新。缩略图独立使用 96 边缩放、PNG/Strip 描述；快速路径直接显示像素，精确路径才真正编码。

“快速”是默认模式：按工作流顺序转换颜色、应用操作，把最终缩放放进同一原生图后直接返回显示像素。它不编码容器、不写临时文件、不验证导出，也不模拟 JPEG 质量/背景或元数据策略，因此界面明确标注“快速显示预览（未模拟压缩）”。切换选中图或再次命中时从 32 MiB 内存 LRU 直接显示。“精确导出”执行实际导出和验证，JPEG 质量/背景及元数据策略均生效，再缩小并转换为显示 sRGB；首次生成会明显更慢，带 profile 的 PreserveIcc 显示需要 LCMS。严格重构、RAW/HEIF 等未开放预览会在预览区显示错误，不阻止其他批次任务。此显示未实现显示器 profile 软打样。

精确预览默认缓存目录 `%LOCALAPPDATA%/imag2/preview-cache`，容量 512 MiB；服务 API 可配置目录与容量，桌面本轮使用默认值。缓存目录同一时刻只有一个服务持有（独立第二实例预览会报告目录占用），内存保留最多 64 项缩略图、32 MiB 快速显示像素和一张大图，待办最多 32 个。主任务开始时取消当前预览并暂停新调度，完成后恢复；原生调用按安全点响应取消。测试语料/耗时见 [BENCHMARKS](../../docs/BENCHMARKS.md)，实际窗口待办见 [DESKTOP-ACCEPTANCE](../../docs/DESKTOP-ACCEPTANCE.md)。

## 取消、预设与编码语义

- 处理中在状态页点击“取消”，立即设置共享取消令牌；正在执行的后端在安全检查点停止。已提交的成功输出保留。取消完成以最终任务报告为准。
- 预设库在 `%APPDATA%\imag2\presets` 内管理单链预设（新建/重命名/删除/导入/导出/加载）；完整多分支工作流走顶部“打开工作流 / 保存 / 另存为”。两者都不包含输入路径、目标目录或调度设置。打开失败或当前界面不支持的编码/策略会明确拒绝，保留当前编辑状态。加载后保留原输出分支 ID，使 `{branch}` 的含义稳定。
- 普通像素编码的普通元数据可选 **Strip / Preserve / RemoveGps**，色彩可选 **Unmanaged / PreserveIcc / TagSrgb / ConvertSrgb**，两项独立；格式切换及预设加载、保存保留选择。RemoveGps 预设可加载，源布局是否满足安全子集由共享预检判断；不支持时显示 `unsupported_policy`，不静默改成 Strip。libvips 原生输出的 `jpegsave` / `pngsave` / `webpsave` / `tiffsave` 也可选择两项策略；活动策略要求单帧主 JPEG/PNG/WebP/经典 TIFF 输入、单图 TIFF 且动作不改变工作色空间，具体限制在预检中报告。TagSrgb 仅用于无 ICC 输入，要求最终未编码 RGB/RGB16；已有 ICC、灰度和不支持的后端会在预检或执行期拒绝。其他原生输出仍固定 Strip + Unmanaged。ICC 转换需要 libvips + LCMS，raster 明确拒绝。RGB profile + 灰度操作等通道不兼容组合在共享预检中拒绝，原因显示在队列。
- JPEG/JXL 重构固定使用 **Preserve / PreserveIcc**，仍拒绝 Strip、RemoveGps 等非恒等策略。存在任意像素操作时显示错误，并禁用预检和开始；移除操作或切换像素编码后继续。
- JXL → JPEG 需要包含 JPEG reconstruction 数据的 JXL；普通像素 JXL 不保证可还原 JPEG。
- Auto 后端遵循共享注册表的能力匹配；显式 Raster/libvips 不可用或不支持请求时明确失败。
- 预检、进度和最终报告的任务错误统一显示 `snake_case 错误码: message`；导入/预设/保存等服务错误同样附带稳定分类码。

RemoveGps 的 standalone EXIF 子集会原位稳定压缩目录移除 GPS 指针，清零旧尾、GPS 目录和外置 GPS 值；其余 entry 连同 padding 保留，外置 payload 偏移不变，主 Orientation 归一化为 1。TIFF 仅开放 root GPS leaf 与既有 flat 标签子集到 TIFF，验证 GPS 与 ICC/flat/像素范围没有别名；Exif/SubIFD/BigTIFF 仍拒绝。MakerNote、未知 LONG/IFD、thumbnail/image pointers、XMP/IPTC/Photoshop 即使没有 GPS 也不在支持范围内。该策略不保证清除所有位置信息，ICC 仍由独立色彩策略控制。可加载 [清除 EXIF GPS 的 PNG 预设](../../examples/remove-gps-png.json)；完整矩阵见 [参数说明](../../docs/PARAMETERS.md) §4。

## 验证

```powershell
cargo check --offline -p imag2-desktop --tests
cargo test --offline -p imag2-desktop
cargo clippy --offline -p imag2-desktop --all-targets -- -D warnings
rustfmt --edition 2024 --check apps/desktop/src/main.rs apps/desktop/src/controls.rs apps/desktop/src/forms.rs apps/desktop/src/queue.rs apps/desktop/src/library.rs apps/desktop/src/document.rs apps/desktop/src/document_graph.rs apps/desktop/src/tests.rs apps/desktop/src/form_tests.rs apps/desktop/src/retry_tests.rs
```

无窗口测试覆盖六页导航顺序、空输入下一步门禁、预检/执行切换到状态、导入/加载/保存保持当前页、资源数值边界、后端线程启动参数、命令行 Unicode 路径及预设编辑安全语义；工作流文档测试覆盖语义脏标记（切换分支、恢复参数、修改源/分支 ID/顺序/导出设置）、共享前缀隔离、唯一操作 ID、未改往返与打开失败保留。元数据/色彩矩阵现为 **4 种像素格式 × 3 种元数据策略 × 4 种色彩策略**，覆盖预设加载保存往返、临时重构后恢复像素策略，以及严格重构拒绝 RemoveGps 等非法策略。表单测试覆盖十种操作与六种编码的参数往返、非法值与未知选项拒绝、操作排序与命名预览向量。

本轮桌面合计 **56 项测试通过**（含真实 worker 通道的单项重试集成测试），新增预览 generation/取消、快速/精确请求区分、32 待办去重与选中优先、离屏裁剪、64 项失败缓存、BGRA/Alpha、无操作缩略图工作流、Unicode 拖放递归参数、输入状态筛选、预设库 helper、队列重试门禁与工作流文档状态；严格 clippy 与 fmt 通过。全工作区计数以 [根 README 的实测记录](../../README.md#实测记录本机2026-12-12) 为准。实际窗口截图在 `out/m3-accept/`（真实 5K JXL 缩略图、快速/精确切换、预设库面板）、`out/m3-followup/`（预设库增删改、单项重试）与 `out/m3-document/`（工作流打开、未保存提示、关闭保护）；完整交互、真实拖放与 500 图滚动验收见 [桌面清单](../../docs/DESKTOP-ACCEPTANCE.md)。

之前实际窗口验收（`out/ui-acceptance/`）：完整窗口截图 `01-input.png`、`02-actions.png`、`04-output.png`；在输出页确认格式下拉显示 JPEG 参数（质量 88、背景 255/255/255）、命名预览 `source_web.jpg` 与“自动编号”说明。动作下拉的展开/选择交互仍需在有图形会话时人工复核——本轮自动化点击在受限桌面环境里被系统阻止，只有单次页签切换成功。

## 扩展新操作与新编码（后续接入大量 libvips 选项时照此办理）

界面不写死任何参数：**目录、下拉、表单全部由 `forms.rs` 的静态表驱动**，新增能力只改三处。

- 新操作：`OperationKind` 增加变体并写 `key`/`label`/`description`/`category`/`default_operation`/`fields`/`read`；`fields` 返回按显示顺序排列的 `FieldSpec`（`::number` 文本输入、`::choice` 下拉，`Choice` 提供 `value` 与中文 `label`）。同时按引擎扩展配方补 `core::Operation`、后端实现、尺寸推导与 parity 测试。分类下拉会自动列出该操作；参数卡片、折叠、排序、校验、预设往返全部自动可用。
- 新输出格式：`OutputFormat` 增加变体并写 `key`/`label`/`description`/`reconstruction`/`extension`/`from_encoder`/`fields`/`default_values`/`read`。格式下拉自动出现；**每个格式的输入内容独立保留**（`BTreeMap<OutputFormat, FormEditor>`），来回切换不丢参数。
- 联动规则：只有跨字段依赖（如“缩放方式 = cover 时才允许裁切偏移”）才写显式逻辑，放在 `main.rs` 的渲染分支或 `read` 里；单选/多选统一用 `controls.rs` 的搜索式下拉，超过 7 项的列表自动可搜索。
- 校验失败只在对应卡片标红并给出中文原因，不阻断浏览其他页；`can_process` 会阻止带错误参数的预检与执行。
- 改完跑本页“验证”三条命令，并至少人工看一眼新表单的数值边界提示。
