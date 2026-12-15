# 预览基准与性能验收

## v23 · WebP、PNG 和实窗列表延迟（2026-12-15）

### 桌面实窗

使用[窗口采样脚本](../scripts/thumbnail_window.py)分别测量 [v22](../out/v23-ui-y2tl9n4k/report.json) 和 [v23](../out/v23-ui-5tzz1w98/report.json) 解压版。每轮启动新进程，隔离 APPDATA 和 LOCALAPPDATA，PATH 仅含 System32。窗口固定 2000×1420、144 DPI。三轮中位数如下。

| 计时区间 | v22 毫秒 | v23 毫秒 | 耗时减少 |
|---|---:|---:|---:|
| 启动进程至 [01–08 全部显示](../out/v23-ui-5tzz1w98/run-2/first-complete.png) | 2590.14 | 2018.79 | 22.1% |
| 最后一次滚轮消息至 [09–16 全部显示](../out/v23-ui-5tzz1w98/run-2/bottom-complete.png) | 1607.53 | 1109.98 | 31.0% |

在项目根目录运行 `python -B scripts/thumbnail_window.py --exe out/v23-portable/imag2-desktop.exe --rounds 3`。对照组将 `v23-portable` 换为 `v22-portable`。脚本需要 Python 3.11+、Pillow 及本机留存的 03378 PNG 和 Q92 WebP。用同一场景交替复制 16 份，保留系统文件缓存。脚本向本次启动的窗口发送 20 次滚轮消息，间隔约 15 毫秒，滚动中已经可以开始解码。每次 PrintWindow 采样后间隔 20 毫秒，完成前后两次样本相隔约 33–35 毫秒。按照片颜色检测缩略图，再核对截图中的行号。第 16 张在[前一次采样](../out/v23-ui-5tzz1w98/run-2/bottom-previous.png)仍待处理。三轮首屏截图哈希相同，滚动完成截图也相同。

这个对照包含解码、窗口通知与绘制的共同影响。测量范围限于此布局和这一张照片的重复副本，无法据此推算屏幕刷新间隔或多场景延迟分布。

### 96 像素单图

沿用 v22 的 [thumbnail_latency](../crates/imag2-app/examples/thumbnail_latency.rs)，12 后端线程，预热一次后取五轮中位数。对比 [v22](../out/v23-check/baseline/report.json) 与 [v23](../out/v23-check/after/report.json) 的首次快速显示调用，另查每轮缓存命中像素。前两行用 5120×2880 风景图，后两行用 4096×3072 vivo DNG 的普通显影输出。RGB 误差按预热轮的 8 位码值计算，四张 Alpha 均一致。

| 输入 | v22 毫秒 | v23 毫秒 | RGB 平均绝对差 | 最大差 |
|---|---:|---:|---:|---:|
| 风景 WebP Q92 | 248.19 | 179.72 | 0.985 | 7 |
| 风景 PNG | 177.62 | 157.82 | 0 | 0 |
| 显影无损 WebP | 257.73 | 167.21 | 0.859 | 8 |
| 显影 PNG | 183.70 | 159.11 | 0 | 0 |

WebP 小图允许近似采样。另用两个解压版 CLI 和 [2048 JPEG 预设](../examples/web-images.json) 导出上述四张图，按输入格式分目录避免同名冲突。四对成品 SHA-256 逐一相等。报告为 [WebP 旧](../out/v23-check/export/v22-webp.json)、[WebP 新](../out/v23-check/export/v23-webp.json)、[PNG 旧](../out/v23-check/export/v22-png.json)、[PNG 新](../out/v23-check/export/v23-png.json)。

## v22 · 96 像素列表缩略图（2026-12-15）

Windows x64 Release，12 后端线程。运行 `cargo run --offline --release -p imag2-app --example thumbnail_latency -- NEW_OUTPUT_DIR FILE...`。每轮创建新服务，计时覆盖第一次 `render_interactive` 调用，额外核验缓存命中像素。预热一轮后计五轮，取中位数。使用正常 OS 文件缓存，未计 GPUI 调度、上传或屏幕显示。旧版基准程序 `target/release/examples/thumb-v21.exe` 使用改动前的后端。详见[基线](../out/v22-check/before/report.json)与[新结果](../out/v22-check/after/report.json)。

| 格式 | v21 毫秒 | v22 毫秒 | RGB 平均绝对差 / 255 | 最大差 |
| --- | ---: | ---: | ---: | ---: |
| JPEG | 107.52 | 36.74 | 0.834 | 7 |
| TIFF | 80.21 | 42.76 | 0 | 0 |
| WebP | 279.21 | 241.35 | 0 | 0 |
| PNG | 208.85 | 171.84 | 0 | 0 |
| JXL | 184.26 | 65.99 | 1.033 | 8 |
| AVIF | 158.70 | 114.12 | 0 | 0 |
| DNG 单独显影 | 110.11 | 108.34 | 0 | 0 |

前六种使用 03378 风景图，5120×2880。JPEG Q93、TIFF、WebP Q92 由 AVIF 读回的 PNG 经 Pillow 12.3.0 转出，JXL 来自 `5k_jxl`。DNG 为 4096×3072 vivo 原片。像素误差在预热轮的 RGBA 输出上计算，Alpha 均完全一致。DNG 输入页先生成 512 像素源图的中位时间为 87 ms，之后生成 96 像素列表图需 1.46 ms，相对直接显影的 RGB 平均差 0.980。复用要求相同源文件状态、工作流和预算，且仍先执行该尺寸的内嵌图筛选与预算检查。

另取 `5k_jxl` 按名排序的前 12 张，每张五轮。60 次耗时中位数从 [177.71 ms](../out/v22-check/jxl-before/report.json) 降至 [58.56 ms](../out/v22-check/jxl-after/report.json)，12 张各自的中位数都降低。合并缩略图 RGB 平均绝对差 0.905，最大 13，Alpha 无差异。

JPEG 对仅做等比缩小的短预览按原尺寸规划，以 2/4/8 倍缩小解码，保留至少两倍目标采样。无输入 ICC 的普通 sRGB8 和硬件解码 RGB8 可省去全帧恒等色彩转换。JXL 只对匹配列表请求的定长 `jxlc`、RGB8 无 Alpha、两轴为 8 的倍数、长边至少 1536 且有 DC 进度事件的输入使用近似图。仍读取完整文件并预留全尺寸 RGB 缓冲区，跳过 AC 解码，缩至八分之一宽高后再做 ICC 和最终缩放。选中图和实际导出仍完整解码。单图样本结果不能代表全部格式变体。

## v21 · 批处理性能与中断恢复（2026-12-15）

Windows x64 Release，24 逻辑处理器，2 个文件 worker × 12 个后端线程（这是调度配置，不等于已证明 24 核饱和），正常操作系统缓存。使用 [批处理基准示例](../crates/imag2-app/examples/batch_benchmark.rs) 为每个用例启动独立进程，取三轮中位数。运行 `cargo run --offline --release -p imag2-app --example batch_benchmark -- NEW_DIR large|small|mixed|cancel [5k_jxl]`，`NEW_DIR` 必须尚不存在。汇总与逐任务数据保存在 `out/v21-bench/`（[aggregate.json](out/v21-bench/aggregate.json)），测量时二进制 SHA-256 为 `51b461002b90783415faafdeedd0ca814c46ecb694558652fbd4987462e8bf65`。

后端执行含独立验证与校验；提交只计最终无覆盖重命名；worker 累计时间存在并行重叠，不能相加当作墙钟。大图取 `5k_jxl` 中 8 张 5120×2880 JXL 缩至 1280×720 输出 Q88 JPEG；小图为 1000 张合成 160×120 Q90 JPEG 原尺寸转 JPEG。取消用例执行 8 大 + 992 小，收到首个 `Running` 后 20 ms 发出取消。

| 用例 | 导入 ms | 规划 ms | 运行墙钟 ms | 后端累计 ms | 提交累计 ms | 准入估算峰值 MiB | 进程工作集最大 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|
| large（8×5K） | 0.757 | 180.640 | 830.288 | 1452.316 | 2.370 | 1944.81 | 356.54 |
| small（1000 小图） | 66.863 | 4033.293 | 10682.283 | 16250.306 | 352.231 | 289.17 | 32.24 |
| mixed（8 大 + 64 小） | 5.021 | 431.841 | 1433.746 | 2409.189 | 23.866 | 1944.81 | 362.94 |
| cancel（8 大 + 992 小） | 67.260 | 4049.266 | 93.129 | 43.170 | 0 | 1944.81 | 55.52 |

- 三轮 12 个进程全部通过：3240 个成功任务与 3000 个取消任务逐条核对 ID、路径、源与目标 SHA-256、尺寸、验证记录、汇总计数及无多余输出。取消请求到批次返回中位数 **3.2201 ms**（三轮 4.1844 / 2.8650 / 3.2201 ms），取消时没有残留正式输出。
- 结论：主要耗时是后端转换、独立校验与 JXL/JPEG 编解码；千张 160×120 小图仅规划就约 4.0 秒，运行约 10.7 秒，原子提交累计约 0.35 秒并非主要瓶颈。空闲时 8 张真实 5K 图运行墙钟 0.83 s。
- 边界：小图为合成图，缓存已预热；工作集峰值不能单独证明无内存泄漏，也没有覆盖磁盘满、只读目录、网络盘与断电。每任务毫秒字段会截断小样本，因此新增 `execute_us` / `commit_us` 微秒字段供聚合。

## v20 · 同图快速显示与精确导出对照

运行 `cargo test --offline -p imag2-app --test preview_parity -- --ignored --nocapture`。同一张 1024×640 合成渐变与色块 PNG，按示例分别执行，输出显示尺寸均为 384×240。原生示例在导出前还会缩小一半。表中误差是每条路径的快速图与该路径完成编码、验证、解码的精确图之间的 RGB 绝对差，单位为 8 位码值。缓存回读必须与同模式首帧逐字节相同。

| 示例 | 平均差 | 最大差 | 首次快速 / 精确（ms） | 命中快速 / 精确（ms） |
|---|---:|---:|---:|---:|
| srgb-png | 0 | 0 | 15 / 115 | 0 / 12 |
| vips-photo-srgb | 0 | 0 | 14 / 83 | 0 / 11 |
| nvidia-avif | 0.4873 | 6 | 13 / 409 | 0 / 12 |
| intel-avif | 0.4874 | 4 | 12 / 688 | 0 / 12 |

本机 dev 单次服务调用，0 表示不足 1 ms。首次硬件精确预览包含设备探测，计时不含桌面绘制。无损两例要求零差异，有损两例要求平均差 <3、最大差 <50。阈值仅针对这张夹具。多次采样和真实照片的延迟预算待补。

## v17 · 2026-12-15 · NVIDIA AVIF 量化

Windows x64 Release，RTX 5060，驱动 610.62。运行 `python out/v17-check/check.py --full`。使用 03502、03585、03594 的 1536×1024 中心裁片和一张同尺寸合成仪表盘，交叉测量 P7 下 Q75、Q88，8、10 位，标准和 HQ 色度。每档 32 对，来自 4 个画面。共编码 264 份，选取 183 份由 NVDEC 解码到 PNG 后计算 SSIMULACRA2。用相邻标准质量档按实际字节数线性插值到候选体积，拒绝外推。分数为候选减标准，体积为相同 Q 下的平均百分比变化。

| 模式 | 同体积均分差 | 提高 | 最低至最高差 | 相同 Q 均分差 | 相同 Q 体积变化 | 执行中位数 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 标准 | 0 | — | — | 0 | 0 | 195 ms |
| IQ | +0.365 | 24/32 | −0.458 至 +1.703 | −0.017 | −0.97% | 198 ms |
| IQ+ | +0.322 | 25/32 | −0.079 至 +1.387 | +0.091 | −2.50% | 194 ms |

照片同体积平均分别 +0.487 和 +0.429，仪表盘分别 −0.003 和 +0.001 左右。IQ 在 10 位 Q88 的 8 对中只有 3 对提高。结果受题材、位深和质量档影响，默认保留标准。时间取各档 32 份 `execute_ms`，包含处理和验证，双 worker 单轮，几毫秒差异不足以说明速度优劣。

[本轮记录](../out/v17-check/20261215-101231-755470/results.json) 的 32 组标准 AVIF 和对应 PNG 均与 [v16 基线](../out/v17-check/20261215-011821-340501/results.json) SHA-256 相同。64 个 IQ/IQ+ 输出与各自同 Q 标准输出的 AVIF 和 PNG 哈希均有变化。基线命令为 `python out/v17-check/check.py --full --baseline-only --exe target/release/imag2-v16.exe`。另见 [5K 隔离解压验收](../out/v17-portable/report.json) 和 [精确预览](../out/v17-ui-ri408f8_/output.png)。

## v16 · 2026-12-15 · 高质量色度采样

用 [对照脚本](../out/v16-check/check.py) 在 Windows x64 Release 上测量。取 03378、03447、03712 三张 5K JXL 的 1536×1024 中心裁片，以及同尺寸的彩色小字、细线和仪表盘。固定 Q88、均衡速度，分别硬件编码、验证并用同厂商硬解到 PNG，比较 SSIMULACRA2。下表按样本计算高质量减标准的分数差，再取算术平均。体积列是相对标准的平均百分比变化。两种采样使用相同 QP，体积可不同。

| NVIDIA AVIF / HEIC 各 8、10 位 | 组数 | 分数变化 | 体积变化 |
| --- | ---: | ---: | ---: |
| 照片 | 12 | +1.224 | +0.446% |
| 彩色小字 | 4 | +17.135 | +3.502% |
| 1–3 像素细线 | 4 | +37.950 | +5.373% |
| 仪表盘 | 4 | +4.034 | −0.324% |

Intel 在仪表盘上另测 4 组，提升 3.91–4.07 分。[全部 28 组](../out/v16-check/20261215-005254-687477/results.json) 有 27 组提高，03378 的 NVIDIA HEIC 8 位下降 0.041 分。28 份标准输出和对应 PNG 均与 [v15](../out/v16-check/20261215-004538-873523/results.json) 的 SHA-256 相同。另对 NVIDIA AVIF 10 位做 [libdav1d 解码和居中双线性色度重建](../out/v16-base/bilinear.json)，6 组均提高。样本也用于原型调参，样本量有限，不能据此推断所有图片或所有看图软件的效果。[三倍放大回读](../out/v16-base/compare.png)。

[纯采样测试](../out/v16-base/bench.rs) 输入 5120×2880 随机 RGB8，12 线程、AVX2，预热 3 轮再交替测 15 轮。包含分配，NV12 中位数从 2.571 增至 5.777 ms，P010 从 4.063 增至 6.689 ms。[整批测试](../out/v16-full-ba5vpblm/comparison.json) 每批为前六张完整 5K JXL 转 NVIDIA AVIF 10 位，各测三轮，中位时间 3.102 → 3.120 秒，差异落在轮间波动范围内。总输出 20,464,253 → 20,617,246 字节。36 项成功，源文件哈希未变。

## v15 · 2026-12-14 · Windows x64 Release

24 逻辑处理器，libjxl 0.13.0、libvips 8.19.0 All。使用 `cargo run --offline --release -p imag2-app --example preview_latency -- out/preview-run.json`，可追加线程数。前 12 张 5120×2880 原图，同一测试程序链接 v14 或 v15。下表为服务耗时中位数，含解码、ICC 和显示缩放，不含 UI 防抖、上传和呈现。普通系统文件缓存。每张先生成 96 边缩略图，清空显示缓存后选中，继而应用 2048 缩放与 Gamma 1.15，再重复请求。选中图解码缓存只存一张，缩略图不会替换它。原始数据见 [v14](../out/v15-base/preview-2.json)、[v14 调至 12 线程](../out/v15-base/preview-12.json)、[v15](../out/v15-base/preview-final.json)。

| 中位耗时 | v14 默认 2 线程 | v14 手动 12 线程 | v15 默认 12 线程 |
| --- | ---: | ---: | ---: |
| 96 边缩略图 | 359.66 ms | 267.18 ms | 176.54 ms |
| 1024 边选中图 | 346.29 ms | 152.28 ms | 110.62 ms |
| 同图编辑 | 450.71 ms | 257.36 ms | 74.34 ms |
| 显示缓存命中 | 0.19 ms | 0.22 ms | 0.17 ms |

### 实际转换

[脚本](../out/v15-base/bench.py) 各跑一次，含启动、规划、独立验证和提交。两版均 2 文件并发、4096 MiB，旧版显式提高预算。12 张 2048 边 Web JPEG 用时 2.250 → 2.046 s，12 张 NVIDIA AVIF 6.218 → 5.094 s，3 张无损 JXL 11.266 → 3.453 s，3 张严格 JPEG 重构 2.672 → 2.704 s。30 份文件 SHA-256 全等。短批次有波动，严格重构无明显提速。另用新版默认值实际导出全部 145 张，三批分别为 [JPEG 23.438 s](../out/v15-base/full/web-images.json)、[AVIF 62.234 s](../out/v15-base/full/nvidia-avif.json)、[无损 JXL 136.250 s](../out/v15-base/full/jxl-lossless.json)，435 项全部成功，源 SHA-256 未变。

### 硬件路径与色彩

[4K 独立基准](../out/v15-yuv/bench.rs) 对 3840×2160 随机 RGB、BT.709 limited 交替运行 15 轮。24 线程预算按图像大小实际分 16 块。NV12 打包 / 解包中位 4.974 / 6.172 → 1.647 / 2.120 ms，P010 为 5.094 / 6.950 → 2.198 / 2.088 ms。AVX2 仅加速主机色彩转换，其他平台和尾部保留标量。打包穷举所有 8 位 RGB 三元组，NV12 解包穷举 BT.601 与 BT.709 的 full 和 limited，逐字节一致。P010 解包只做抽样。

快速预览对不透明普通 JXL 使用 RGB8，省去虚拟 Alpha 及浮点预乘，缩放舍入可与旧快速预览不同。原生分带动作和普通导出保留原有布局。ICC 仅缓存最近一个不超过 256 KiB、已通过 LCMS 验证的完整配置文件。逐字节匹配，仍检查图像兼容性，实际变换按原策略执行。未加入显示器 ICC 软打样或 HDR。设计参考 [QuickView](https://github.com/justnullname/QuickView/blob/main/README_zh-CN.md) 的多线程解码和 SIMD 运行时分派。

## v15 以前的历史基线

本机：Windows x64，24 个逻辑处理器；Rust 1.100.0 / debug 构建，libvips 8.19.0（原生线程 2）。测试日期：2026-12-12–13。服务原始结果分别保存在 [preview-benchmark.json](../out/preview-benchmark.json)、[desktop-benchmark-optimized.json](../out/m3-accept/desktop-benchmark-optimized.json) 与 [desktop-benchmark-interactive.json](../out/m3-accept/desktop-benchmark-interactive.json)；实际窗口滚动数据见下文 M3-02。

## M3-01 共享预览服务

复现命令（项目根目录）：

```powershell
cargo test --offline -p imag2-app --lib preview_24mp_cache_hit_benchmark -- --ignored --nocapture
```

测试先生成一张 **6000×4000、JPEG quality=90 的合成 RGB 图**（800,231 B），请求原尺寸 JPEG quality=90 导出，再生成最长边 1024 的显示预览（1024×683）。计时不包含合成源文件的构造。第一次生成后销毁预览服务，再创建服务读取持久缓存；连续采样 10 次，逐次验证命中及 RGBA 一致。

| 指标 | 本轮实测 |
| --- | ---: |
| 首次生成 | 485 ms |
| 磁盘命中中位数 | 55.43 ms |
| 磁盘命中最大值 | 56.04 ms |
| 命中门槛 | 每次 <100 ms |

命中计时覆盖 `PreviewService::render`：工作流与预算预检、源内容 SHA-256、缓存头和像素摘要验证、磁盘读取、发布前源指纹复核。服务自身不保留像素常驻缓存，因此这些数值确实经过磁盘缓存路径；操作系统文件缓存保持正常启用。计时不含桌面的 50 ms 轮询、RGBA→BGRA 转换、GPU 上传与画面呈现。

该合成图压缩后较小，结果只证明本机此语料的服务命中门槛，不代表所有 24MP 实拍图，也不表示 500 图滚动帧时间已验收。首次生成遵守真实导出语义，会执行完整原尺寸编码和验证；大图、滤镜或 TIFF 的首次延迟可能明显增加。

## M3-01b 快速显示预览与精确导出预览（5K 真实 JXL）

复现命令（项目根目录，debug 构建）：

```powershell
cargo run --offline -p imag2-app --example desktop_benchmark -- out\m3-accept 5k_jxl
```

基准取 `5k_jxl` 的 12 个 5120×2880 普通像素 JXL（语料共 145 张）。每次运行前删除两套缓存目录，因此“冷”样本确实未命中；同一进程内再请求一次得到“热”样本。精确路径用 `PreviewService::render`，快速路径用 `render_interactive`；两者的计时都不含桌面 50 ms 轮询、RGBA→BGRA、GPU 上传与窗口呈现。

| 场景 | 最短 | 中位数 | 最长 |
| --- | ---: | ---: | ---: |
| 精确 96 边首次（真实导出+验证） | 859 ms | **1,272 ms** | 1,542 ms |
| 快速 96 边首次（直接像素） | 388 ms | **454 ms** | 515 ms |
| 精确 96 边磁盘命中 | 122 ms | 270 ms | 362 ms |
| 快速 96 边内存命中 | 0.2 ms | **0.3 ms** | 0.6 ms |
| 精确 1024 边首次（前 3 张） | 3,404 ms | **4,852 ms** | 5,010 ms |
| 快速 1024 边首次（前 3 张） | 355 ms | **451 ms** | 467 ms |

快速路径相对精确路径：96 边首次约 **2.8×**，1024 边首次约 **10.8×**，热显示约 **900×**（0.3 ms 对 270 ms 磁盘命中）。快速热命中只做文件长度/修改时间复核和内存 LRU 查找，不重新读图或解码。

实际窗口（同一 5K 语料、`--preset out/jxl-accept/downscale.json`，预设先缩到 2048）：选中 1024 边首次显示 **497 ms**；切到另一张 **449 ms**；切到精确导出并在真实窗口完成校验后显示 **1,364 ms**；切回快速为 **0 ms 缓存命中**。截图在 `out/m3-accept/04-fast-preview-1s.png` 至 `08-fast-hit.png`。

快速预览的边界：不编码目标容器，因此不模拟 JPEG 质量/背景、JXL 有损细节或元数据编辑；这些仍由精确预览与真实批处理验证。快速 1024 边与 96 边冷耗时接近，说明主要成本是 5K JXL 解码，而不是缩放或传输。普通 JXL 解码仍是完整解码，未实现 QuickView 式输出抽样/渐进提前结束。

原始结果：[desktop-benchmark-interactive.json](../out/m3-accept/desktop-benchmark-interactive.json)。此前仅优化“先缩小再编码”的导出预览报告在 `desktop-benchmark-optimized.json`（96 边中位 1,245 ms）。

## M2-08 普通 JXL 像素路径（5K 真实语料）

复现命令（项目根目录，debug 构建，`--memory-mb 2048`）：

```powershell
cargo build --offline -p imag2-cli
.\target\debug\imag2.exe run --workflow .\out\jxl-accept\downscale.json .\5k_jxl\03439_sunsetofthegods_5120x2880.jxl --output .\out\jxl-accept\converted --memory-mb 2048 --report .\out\jxl-accept\downscale-report.json
.\target\debug\imag2.exe run --workflow .\out\jxl-accept\lossless.json .\5k_jxl\03439_sunsetofthegods_5120x2880.jxl --output .\out\jxl-accept\roundtrip --memory-mb 2048 --report .\out\jxl-accept\lossless-report.json
```

源文件 `03439_sunsetofthegods_5120x2880.jxl`：5120×2880、8-bit RGB、3144 B ICC、含 JPEG reconstruction 事件。像素经 libjxl 解码后直接内存交给 libvips，中间无容器编码。

| 场景 | 总耗时 | execute | 峰值内存 |
| --- | ---: | ---: | ---: |
| 解码 → 缩放 2048 内 → convert_srgb PNG（2048×1152） | 680 ms | 548 ms | 924 MB |
| 解码 → lossless JXL 重编码 5120×2880（effort 1，preserve_icc） | 1229 ms | 1016 ms | 1.63 GB |

内存准入按这两点校正为 **104 B/输出像素 + 192 MiB 固定开销**（非 `unmanaged` 色彩策略再 +64 MiB；2.36MP 编码实测 448 MB、14.7MP 实测 1.63 GB）。5120×2880 + `preserve_icc` 的估算为 **1,817,226,268 B**，v14 及以前的默认 1 GiB 预算会在 `--dry-run` 阶段报 `budget_exceeded`（exit 1）。v15 默认 4096 MiB，已覆盖该样本。验证包含独立回读全解码与逐 RGBA 样本（含 alpha=0 的隐藏 RGB）比对，`peak_memory_bytes` 为进程峰值 RSS。

## M3-02 500 图列表的 UI 帧工作测量（2026-12-13）

复现命令（项目根目录；新输出目录，不能复用已有目录）：

```powershell
cargo build --offline -p imag2-desktop
python scripts/desktop_scroll_benchmark.py --output out/scroll-run --rounds 2 --steps 600 --delta 60 --warmup-seconds 5
python -m unittest discover -s scripts -p test_desktop_scroll_benchmark.py -v
```

脚本以 `ZED_MEASUREMENTS=1` 启动单个桌面进程，将原生 stderr 直接写入普通文件句柄，不用子进程 PIPE。GPUI 0.3.12 的 `window.rs:2030–2053` 已内置 `measure("frame duration", ...)`，包住 `handle.update`、`Window::draw`、`Window::present` 和 arena 清理；Windows 路径继续调用 DirectX renderer 与 DXGI `Present(0, ...)`。这是完整的 **UI 帧生成与提交墙钟耗时**（`draw_submit_clear_ms`），包含布局、prepaint、paint、平台渲染/提交返回与清理。计时在日志打印前结束。

该指标不含此前输入分发、`on_next_frame` 回调、等待下一次 vsync、GPU 执行完成或屏幕扫描显示。它仅记录 dirty/forced 新绘制帧，复用旧 scene 的纯 Present 不记录。不能用这些数据计算真实 displayed FPS 或声称输入到屏幕的完整延迟；真实屏显间隔仍未测。这里按路线图的 **每帧 UI 工作预算 <16 ms** 验收，不把服务函数耗时或回调间隔代替帧工作。

语料沿用 `out/m3-accept/synthetic-500`：500 个独立 JPEG，6000×4000、quality=90，10 种确定性像素图案各复制 50 份，并非 500 张不同实拍照片。每次运行前后逐文件 SHA-256 比较；清单摘要 `b6ba5e4433832bd09599f87802065e09d92f379c4cbeed70562a4134de4b20cb`。计算哈希会读取输入，因此本基准不声称 OS 文件缓存冷。正常缩略图和选中预览 worker 保持启用；应用快速缓存仍为 32 MiB/96 项、桌面状态/GPU 图片仍为 64 项，第二轮也不称全部 500 图热缓存。

窗口固定为物理 2000×1400，客户端 1978×1344，DPI=144（150%）；显示器 2560×1600、系统报告 143 Hz。CPU 为 Intel Core Ultra 9 275HX（24 逻辑处理器），GPU 为 RTX 5060，驱动 32.0.16.1062；Rust 1.100.0 debug 构建，libvips 8.19.0、原生线程 2。每段发送 600 次真实 OS 滚轮输入，delta=±60、目标间隔 20 ms，按下滚/上滚重复两轮。启动与应用目录重定向至本次输出目录，避免影响用户预设。

阶段统计只作诊断。主判据使用从首次滚轮前完整日志行边界到进程正常退出后 EOF 的连续包络，纳入截图、间隙和迟到日志，不裁掉慢帧；包络的最大值是保守判据，混入额外帧后的分位数不能当作滚动分位数的保守上界。每段截图在滚轮停止后由独立子进程完成（5 s 超时），人工确认第 1/500 行和返回顶部。采集状态、阈值状态与人工覆盖确认分开；缺日志、损坏行、窗口/输入失败、异常诊断或强制退出不出通过结论。退出码 0 只表示采集完整且数值门槛通过，覆盖仍须复核截图；1 为采集无效，2 为存在 ≥16 ms 的样本。

本次通过记录：[report.json](../out/m3-scroll-final2/report.json)、[完整日志](../out/m3-scroll-final2/frames.stderr.log)、[源清单](../out/m3-scroll-final2/corpus.json)、[人工复核](../out/m3-scroll-final2/REVIEW.md)。两次下滚截图均显示第 496–500 项，两次上滚均返回第 1–5 项；500 个源前后哈希全部一致，进程正常退出码 0，日志无非测量诊断，采集总耗时 57.859 s。

| 观测范围 | 样本数 | p50 (ms) | p95 (ms) | p99 (ms) | max (ms) | ≥16 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **连续包络（主判据）** | **2,557** | **5.7715** | **6.2047** | **7.9653** | **10.4705** | **0** |
| 第一轮下滚 | 644 | 5.7257 | 6.1518 | 6.7222 | 9.5415 | 0 |
| 第一轮上滚 | 638 | 5.8064 | 6.2536 | 7.4473 | 10.4705 | 0 |
| 第二轮下滚 | 636 | 5.7780 | 6.1564 | 6.3873 | 9.3739 | 0 |
| 第二轮上滚 | 639 | 5.7730 | 6.3550 | 8.8484 | 9.0520 | 0 |

计时结论：本机这套合成语料的 UI 帧工作预算通过 **所有观测样本 <16 ms**。原始采集保留 `coverage_status=manual_required`，覆盖确认由独立人工复核文件补充；不改写报告。可执行文件 SHA-256 为 `d0ef1cac46bcf6c791b97aa6045d9e0b847840cf8540176c1c4e25135258ab82`；[采样时脚本副本](../out/m3-scroll-final2/desktop_scroll_benchmark.py) 摘要 `483f1b4c5dfac1f33a3f540e3c03c22468015860f97899f83871c65d291e475b`。之后的激活/清理加固版另做 100 输入往返冒烟（[report](../out/m3-scroll-hardened-smoke/report.json)，216 帧、max 9.0226 ms），仅验证脚本路径，不替代完整遍历证据。日志解析/严格阈值的 4 项回归检查通过。

脚本滚动循环的 160 s 限制属于协作式截止；窗口查找 15 s、单次截图 5 s、正常关闭等待 10 s。它不提供覆盖预检哈希及所有原生调用的全程硬截止，自动无人值守环境须另加外部进程监督。截图与日志没有逐输入确认序号，因此本次以正常退出和首末位置人工复核支撑验收，不承诺自动化逐输入处理确认。

## M5 v7 Intel VPP 几何转码（2026-12-14）

同一批 5K（5120×2880）与 24MP（6000×4000）语料，Intel oneVPL 硬件编解码，Q88 balanced，单 worker，后端 2 线程，2048 MiB，三轮 `execute_ms` 中位数。任务为裁剪原点 (18, 10)、宽减 32、高减 24，再顺时针旋转 90 度并垂直翻转；基线是 v5 可执行文件（Intel 当时走 RGB8），新路径报告 `direct NV12 orthogonal transform (D3D11 device memory, VPP geometry)`。八组比值中位数 **3.04×**，RGB PSNR 46.363–55.147 dB，SSIM 0.979027–0.997541，均高于脚本固定的 40 dB / 0.97 回归线。

| 方向 | 5K 8 位 | 24MP 8 位 | 5K 10 位 | 24MP 10 位 |
| --- | ---: | ---: | ---: | ---: |
| AVIF → HEIC | 1378 → 379 | 1634 → 574 | 1693 → 406 | 2091 → 934 |
| HEIC → AVIF | 1189 → 384 | 1483 → 496 | 1558 → 592 | 2269 → 692 |

数据：[基线](../out/m5-v7/intel-baseline/results.json)、[v7](../out/m5-v7/intel-final/results.json)；汇总脚本 `python -B scripts/intel_geometry_summary.py`。复现命令与 NVIDIA 的 2.73× 对照见 [SDK 直连](GPU-DIRECT.md)。这些数字只适用于本机这批带几何处理的任务，不代表缩放或调色路径。

## 仍待实测

| 项目 | 数据集与命令要求 | 状态 |
| --- | --- | --- |
| 500 张 24MP 导入 <3 s | 合成 500 JPEG 路径导入中位 36.6 ms 已通过；真实照片冷/热目录缓存、缩略图完成耗时另测 | 合成路径导入已测，真实集待测 |
| 实际屏显帧间隔 | PresentMon/ETW 按 PID 记录 displayed-frame；固定显示器/刷新率；独立于上面的 UI 工作预算 | 未测 |
| 真实照片缓存命中 | JPEG/PNG/TIFF、不同 ICC 和文件大小、10 次以上采样 | 待测 |
| 批处理与取消 | 分别记录导入/预检/执行/提交、峰值内存、取消延迟 | 待测 |

后续测试保留硬件、版本、构建 profile、命令、输入摘要与统计口径，不能用服务函数耗时代替界面帧时间。完整桌面验收见 [DESKTOP-ACCEPTANCE](DESKTOP-ACCEPTANCE.md)。
