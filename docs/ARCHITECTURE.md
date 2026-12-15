# imag2：流程与架构规格

状态：第一阶段（M1：P0–P2 核心）已完成；余项与 M2–M7 的出口条件见 [ROADMAP](ROADMAP.md)，任务拆分见 [TODO](TODO.md)。原始构想保留在 `idea0.md`、`idea1.md`；本文记录实施决策与验收边界。

## 1. 两份构想的合并取舍

`idea0.md` 定义产品全貌：GPUI Kit 桌面工作站、可保存的工作流、libvips 主后端、独立元数据策略与有界批处理。`idea1.md` 收窄特色功能：JPEG/JXL 字节重构、DNG 1.7 原始样本重压缩、Intel/NVIDIA 图像编码与统一 HEIF 容器。

采用前者的应用架构，采用后者的专用数据路径。首版不建立十几个空 crate；只按依赖方向划分六个可运行模块。libvips 是优先后端，Rust raster 后端承担无原生库环境下的基础转换和回归验证。缺失的原生组件必须明确报告不可用。

四种保真语义必须区分：普通有损编码、像素无损、JPEG 原始字节可重构、DNG RAW 样本逐值一致。不得以 RGB 图像相似代替后两者的验收。严格重构路径遇到像素操作直接拒绝，要求用户明确改用像素编码。

## 2. 一条共享应用流程

```mermaid
flowchart LR
    UI[GPUI Kit / CLI] --> Import[导入与源文件清单]
    Import --> Validate[版本 / 参数 / DAG 校验]
    Validate --> Plan[编译与后端能力匹配]
    Plan --> Reserve[输出命名和冲突预检]
    Reserve --> Queue[有界工作队列和内存预算]
    Queue --> Execute[专用后端执行]
    Execute --> Verify[解码验证 / 字节重构验证]
    Verify --> Commit[临时文件同步与原子提交]
    Commit --> Report[事件 / 报告 / 可重试失败]
```

预览、桌面批处理、CLI 使用同一个 Workflow 和执行入口；UI 不实现转换算法。`PreviewService` 提供两条显示路径：`render_interactive` 按工作流顺序转换颜色、应用操作并把最终显示缩放追加到同一原生图，直接产出小尺寸 sRGB RGBA8，不编码也不写临时文件；`render` 显式选导出分支，走原格式真实导出及独立验证后再缩小生成显示 PNG，保留 ICC 的输出在显示前转换为 sRGB。快速缓存键包含路径、源文件长度/修改时间、完整工作流与策略、分支、尺寸、调度限制和渲染器修订，显式刷新可覆盖保留时间戳的外部编辑；精确缓存键另含源内容 SHA-256、实际后端/LCMS 版本，磁盘 LRU 默认 512 MiB，目录由 OS 锁独占。桌面使用独立预览线程和有界可视行队列，generation 拒绝过期响应。细节见 [参数 §10](PARAMETERS.md#10-预览与缩略图m3-0102)。

## 3. Rust Workspace 与依赖方向

| 模块 | 职责 | 允许依赖 |
| --- | --- | --- |
| `imag2-core` | 版本化工作流、操作/编码参数、元数据和色彩策略、错误、后端契约 | serde / schemars 等基础库 |
| `imag2-engine` | DAG 编译、能力注册、输出事务、队列、取消、预算、进度和报告 | core |
| `imag2-adapters` | Rust raster、libvips、libjxl、DNG 检查、硬件与容器接口 | core；各组件库 |
| `imag2-app` | 导入、预设、共享应用服务、桌面状态模型 | core / engine / adapters |
| `imag2-cli` | 生成规格、能力检查、dry-run、执行、报告 | app |
| `imag2-desktop` | GPUI Kit 工作区、输入/操作/输出/任务交互 | app / GPUI Kit |

后端自行管理原生图像对象和生命周期。核心层仅传递源描述、已验证操作链、编码请求和结果信息，不要求把 libvips 句柄物化为 `DynamicImage`。DAG 编译保留共享拓扑，第一版按每个导出分支执行链，跨分支缓存后续增加。

## 4. 参数和接口一次归类

- **Workflow**：`schema_version`、节点 ID、输入端口、操作参数、导出参数。拒绝未知字段、重复 ID、无效边、环、孤立节点和非图像输入。节点版本由 schema 版本统一约束，未来独立节点升级通过迁移器完成。
- **图像操作**：resize、crop、quarter-turn rotate、flip、亮度、对比度、gamma、灰度、blur、sharpen。尺寸、范围和 NaN 均在执行前校验。
- **编码**：JPEG 的 quality 和 Alpha 背景，PNG 压缩，WebP 无损，TIFF；JPEG/JXL reconstruction 独立模式；AVIF/HEIC 的位深、chroma、quality、speed 和硬件要求集中定义。
- **元数据**：明确 strip / preserve / remove_gps；不支持的策略在规划时拒绝。ICC 不能假装保留或转换；未实现的色彩转换不接受请求。
- **硬件**：Auto / Software / RequireIntel / RequireNvidia。设备名称只用于展示；只有运行时实际查询后的 capability 可以参与选择。Alpha、10-bit、4:4:4 和容器能力分别验证。
- **调度**：文件并发、后端线程、内存预算、像素上限、导入上限、取消令牌。先限制资源再启动处理；单任务超预算明确失败。
- **文件输出**：目录、命名模板、冲突策略。源文件始终受保护；默认不覆盖。编码和验证均发生在目标目录下的临时文件，最后原子提交。
- **组件配置**：原生 DLL 路径、版本和能力列表属于 adapter 配置，不散落到 UI。JSON Schema 从 Rust 类型生成，CLI 和桌面共用默认值与参数模型。

## 5. 专用路径与阶段验收

| 阶段 | 交付 | 验收 |
| --- | --- | --- |
| P0 | 架构、schema、DAG、registry、安全输出、有界调度、CLI | 无原生库也能构建；错误配置在写入前拒绝 |
| P1 | 常用图片转换、几何与基础调整、桌面工作区、预设 | 像素/Alpha/尺寸检查；多文件冲突、Unicode、取消、失败隔离 |
| P2 | libvips 优先路由与 libjxl JPEG 双向重构 | 原生库运行验证；JPEG → JXL → JPEG SHA-256 完全相等 |
| P3 | DNG 52546 重写器 | 先规范和容器读取 PoC，再覆盖 IFD/SubIFD/辅助数据；RAW 样本和元数据独立验证通过才开放写入 |
| P4 | NVENC / oneVPL + libheif 插件 | 真实能力查询、单帧比特流、封装、独立解码、色彩验证；禁止静默软件回退 |
| P5 | 完整元数据/ICC、预览缓存、自动化和性能 | 独立色彩/元数据语料、内存与长批次基准、性能报告 |

DNG 与硬件编码不以空函数返回成功。未通过写入与独立解码验收的功能只提供结构化检查/能力接口，不向 UI 宣称可执行。

## 6. 构建与交付约束

Rust/MSVC，Windows x64 优先。原生库动态加载，缺失时应用仍能运行并显示组件状态。依赖锁写入 Cargo.lock。GPUI 与 CLI 独立构建，核心测试不依赖图形窗口或 GPU。第三方 DLL 后续统一放在 `third_party` 并携带版本/许可证；不把其他工作区的源码作为运行依赖。

SQLite、目录监视、插件 ABI、GPU 零拷贝、专业 RAW 显影延后，避免在第一阶段扩大依赖。预设和报告先使用版本化 JSON，后续储存实现不改变应用接口。
