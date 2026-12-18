# 预览基准与性能验收

## v46 · 严格 JXL 恢复的独立内存准入（2026-12-18）

### 问题与测量口径

v45 已让严格路径使用 libjxl 内部线程，但 `JxlBackend` 对 `jpeg_to_jxl` 和 `jxl_to_jpeg` 仍共用同一估算：`像素数×96 + 源文件字节数×8 + 64MiB`。恢复只重建 JPEG 系数与字节，不需要编码器那套完整熵编码工作区；共用峰值使大图恢复在有限内存下被过度拒绝或只能单项运行。v46 只拆分恢复方向的估算，编码公式不变；不改变默认线程、默认预算、effort、质量、schema、依赖或逐字节验证。

[峰值脚本](../scripts/jxl_restore_memory.py)先用原 v45 CLI 给每张真实 JPEG 生成严格 JXL，再在 1/8/12 个内部线程上各测 3 轮，轮间交替正逆线程顺序。每个恢复进程均运行完整生产执行与有界读写验证；输出哈希与原 JPEG 完全相等。记录的是整个 CLI 进程的墙钟、CPU 秒、Windows `PeakWorkingSetSize`/`PeakPagefileUsage` 和独立的工作集/提交峰值。工作集、提交和调度预约不是同一个量，估算也不是系统强制内存上限。测量期间串行运行，未并行跑 Cargo；原始报告为[七张照片恢复峰值](../out/v46-restore-memory/results.json)，摘要脚本为[恢复内存摘要](../scripts/jxl_restore_memory_summary.py)。计时绑定 CLI SHA-256 `22b6b999255c8dd26dff93252fa341d606f2f5c9143140b0a3a20c5af26a7e23`。

语料为 7 张不同的真实照片：1 张 8742×11656、101.9MP 的 RGB progressive 4:4:4，3 张 5120×2880、14.7MP 的 RGB baseline 4:2:0，3 张 2048×1152、2.36MP 的 RGB baseline 4:2:0。每张的 1/8/12 线程各 3 轮，共 **63 次恢复全部成功且逐字节等于原 JPEG**；源图、7 个生成 JXL 与 CLI 前后哈希均未变。[v45 原大图](../out/v45-threads-final/results.json)中恢复的其他线程数据也复现了同一约 2GiB 提交量级。

### 恢复峰值与估算

下表内存单位为 MiB；提交/工作集列是该照片 9 次（3 线程配置×3 轮）中的范围。旧估算按恢复实际使用的 JXL 源字节计，新估算为 `像素数×32 + JXL 源字节数×8 + 64MiB`；“估算/最坏提交”取新估算除以该照片观测到的最大提交。

| 照片 | 尺寸 | 严格 JXL B | 提交峰值范围 | 工作集峰值范围 | 旧恢复估算 | 新恢复估算 | 估算/最坏提交 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| photo-0 progressive 4:4:4 | 8742×11656 | 41,745,098 | 1964.4–1980.4 | 760.0–762.5 | 9711.4 | 3492.1 | 1.76× |
| photo-1 baseline 4:2:0 | 5120×2880 | 3,521,696 | 259.3–268.6 | 80.3–82.9 | 1440.9 | 540.9 | 2.01× |
| photo-2 baseline 4:2:0 | 5120×2880 | 2,932,731 | 254.6–263.1 | 75.0–77.2 | 1436.4 | 536.4 | 2.04× |
| photo-3 baseline 4:2:0 | 5120×2880 | 1,404,911 | 248.8–258.3 | 69.7–72.6 | 1424.7 | 524.7 | 2.03× |
| photo-4 baseline 4:2:0 | 2048×1152 | 766,972 | 54.9–62.2 | 28.8–31.0 | 285.9 | 141.9 | 2.28× |
| photo-5 baseline 4:2:0 | 2048×1152 | 541,018 | 54.8–62.1 | 28.3–30.8 | 284.1 | 140.1 | 2.26× |
| photo-6 baseline 4:2:0 | 2048×1152 | 240,070 | 54.2–60.3 | 27.5–29.8 | 281.8 | 137.8 | 2.29× |

在 101.9MP 照片上，1/8/12 线程的恢复墙钟中位数分别为 **5.372/4.138/4.143s**，提交峰值中位数 1964.5/1973.2/1977.3 MiB；更多内部线程把峰值提交增加不超过约 18MiB，但墙钟继续下降很少，说明恢复端仍有串行重构成本。新估算把本图恢复预约从 **9711.4** 降至 **3492.1MiB**，相当于旧值的约 36%，但仍是实测最坏提交的 1.76 倍；对全部 7 张照片，估算介于最坏提交的 1.76–2.29 倍。编码方向继续使用 `像素数×96 + 8×JPEG 源字节 + 64MiB`（本图 9767.5MiB），没有因恢复结果降低。

### 有限预算准入与两项重叠

[准入/并发脚本](../scripts/jxl_restore_admission.py)、[摘要脚本](../scripts/jxl_restore_admission_summary.py)和[最终验收报告](../out/v46-restore-admission-final/results.json)对比冻结 v45 CLI（`out/v46-base/imag2-v45.exe`，SHA-256 `22b6b999255c8dd26dff93252fa341d606f2f5c9143140b0a3a20c5af26a7e23`）与最终重建 CLI（SHA-256 `56e00c7fc8a855edc8c42ed4ff0cf25a44bb1db9b69ba62a6c52a3b13cfafae8`）。使用同一份 101.9MP 原图及其严格 JXL；`--max-pixels 120000000`，单文件配置 1 worker×12 线程，批次配置 2 worker×12 线程。所有成功输出与原 JPEG 哈希相等，源、输入副本和两个 EXE 前后未变。

| 场景 | 结果 | 墙钟 s | 平均 CPU 核 | 工作集 MiB | 提交 MiB | 调度预约 MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 旧 v45，恢复，4096MiB | `budget_exceeded`（9712MiB） | 0.113 | 0.97 | 82.2 | 108.1 | 0 |
| v46，恢复，4096MiB 显式 | 成功 | 4.102 | 1.37 | 762.2 | 1977.9 | 3492.1 |
| v46，恢复，不传 `--memory-mb`（默认4096） | 成功 | 4.116 | 1.37 | 762.6 | 1980.1 | 3492.1 |
| v46，JPEG→JXL 编码，4096MiB | `budget_exceeded`（9768MiB） | 0.075 | 0.84 | 18.5 | 11.0 | 0 |
| v46，JPEG→JXL 编码，12288MiB | 成功，JXL 哈希不变 | 5.831 | 1.85 | 3281.8 | 6466.3 | 9767.5 |

两项批次各运行 3 轮，旧/新顺序交替；每轮由**一个 CLI 进程**处理两份字节相同的 101.9MP JXL。全部成功且恢复哈希正确。逐任务 `execute_us` 之和除以批次报告 `elapsed_ms` 约 0.98（旧）和 1.96（新），结合工作集翻倍、调度预约由一项变两项，证明旧版受准入限制串行、新版真正重叠两项。下表是 3 轮中位数，工作集/提交取该组最大轮值：

| 批次 | 墙钟中位数 s | 平均 CPU 核 | 工作集峰值 MiB | 提交峰值 MiB | 调度预约 MiB | 重叠比（执行和/墙钟） |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 旧 v45，2 worker×12线程，12288MiB | 8.126 | 1.37 | 762.7 | 1979.9 | 9711.4（只准入一项） | 约0.98 |
| v46，2 worker×12线程，12288MiB | 4.323 | 2.71 | 1506.8 | 3928.1 | 6984.3（两项同时准入） | 约1.96 |

即同一有限预算下，两个大图恢复任务的完整批次墙钟由 **8.126 降至 4.323s（约1.88×）**，平均 CPU 利用由 1.37 核升至 2.71 核；调度预约总量 6984.3MiB 仍低于 12288MiB，单任务提交实测仍接近 2GiB。这个结果说明「提高内线程」只解决单任务并行度，「恢复方向准确估算」才让有限预算容纳第二个任务；不声称 CPU 已满载，也不将单图预约视为硬上限。

复跑（输出目录须新建；`--jxl` 指向本次生成的 101.9MP JXL）：

```powershell
python -B scripts/jxl_restore_memory.py --out out/new-jxl-restore-memory 'Machi 馬吉 - The Herta Swimsuit (1).jpg' 'out/v35-jpeg-photos-prepared-v2/5120x2880/jpeg-inputs/00-03378-a.jpg' 'out/v35-jpeg-photos-prepared-v2/5120x2880/jpeg-inputs/01-03502-a.jpg' 'out/v35-jpeg-photos-prepared-v2/5120x2880/jpeg-inputs/02-03585-a.jpg' 'out/v35-jpeg-photos-prepared-v2/2048x1152/jpeg-inputs/00-03378-a.jpg' 'out/v35-jpeg-photos-prepared-v2/2048x1152/jpeg-inputs/01-03502-a.jpg' 'out/v35-jpeg-photos-prepared-v2/2048x1152/jpeg-inputs/02-03585-a.jpg'
python -B scripts/jxl_restore_memory_summary.py out/new-jxl-restore-memory/results.json
python -B scripts/jxl_restore_admission.py --old-exe out/v46-base/imag2-v45.exe --new-exe target/release/imag2.exe --jxl 'out/v46-restore-memory/photo-0-encode/exports/Machi 馬吉 - The Herta Swimsuit (1).jxl' --source-jpeg 'Machi 馬吉 - The Herta Swimsuit (1).jpg' --out out/new-jxl-restore-admission --rounds 3
python -B scripts/jxl_restore_admission_summary.py out/new-jxl-restore-admission/results.json
```

范围仅限本机 Windows x64、libjxl 0.13.0、这 7 张 RGB JPEG（1 张 progressive 4:4:4，6 张 baseline 4:2:0）、effort=7 生成的严格 JXL 和 1/8/12 内部线程；没有外推至灰度/CMYK/未测 JPEG 类型、其他 libjxl 版本或 Unix。恢复估算仍是保守调度准入值，不是实际内存额度的数学保证。本轮没有做 JPEG 解析、系数编码、JPEG 重构写出的逐阶段计时，也没有改流式内存或上游算法。

## v45 · 严格 JPEG↔JXL 内部线程与有限内存批处理（2026-12-18）

### 问题与测量口径

v44 的普通像素 JXL 已设置 parallel runner，但严格 `jpeg_to_jxl`、写出后重构校验、`jxl_to_jpeg` 和 DNG 有损 JPEG 条带复用的严格函数均未设置，`backend_threads` 对这些函数无效。v45 提取共享 runner，透传同一线程参数；每次调用独占上下文/runner，保持完整逐字节校验，不改 effort、元数据、颜色、内存估计或调度器。

[可复跑脚本](../scripts/jxl_threads_benchmark.py)与[摘要脚本](../scripts/jxl_threads_summary.py)记录生产 CLI 全流程墙钟、报告中的执行耗时、Windows `GetProcessTimes` CPU 时间及 `GetProcessMemoryInfo` 工作集/提交峰值。CPU 核数是进程 CPU 秒数除以完整墙钟，不是瞬时 CPU 峰值；工作集、提交和准入预约是三个不同量。编码耗时含写出后的完整重构比对，恢复耗时含实际输出校验；不是纯压缩函数计时。交替正序/逆序测试线程配置，每组取 3 轮中位数。所有进程串行启动，测量期间未并行跑 Cargo/其他基准。

原图为[大图指南](LARGE-IMAGES.md)中的 8742×11656、101.9MP progressive JPEG；effort=7（随包严格重构示例）、1 文件 worker、120MP/12288MiB。正式测量 CLI SHA-256 `7d6449149e5d106057bfddee70ea5492bc19b5b6de9516874e77beb952957c5d`，冻结的签名 v44 为 `30bc4843bb55dd482942834247a9beb7aa713eae018e13aa707205fe00a13fe7`，显式指定同一 libjxl 0.13.0/Vips 8.19.0。原始[正式报告](../out/v45-threads-final/results.json)共 **68 个进程、158 个任务全部成功**，原片/两个 EXE 前后哈希不变，18 次恢复全部与原 JPEG 逐字节相同。所有线程配置输出 JXL 哈希相同，仍为 v44 的 `c4710f5f153a4b45e7f39b2e9efff38b9a189aa05ba8324b08ef12271c0f8240`。最早未配置冻结版运行库的探针失败，只作脚本诊断，不计入此报告。

### 单张 101.9MP 大图

完整墙钟单位秒，内存单位 MiB；下表均为三轮中位数：

| 内部线程 | JPEG→JXL（含重构校验） | JXL→JPEG | 压缩平均 CPU 核数 | 压缩工作集峰值 | 压缩提交峰值 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 9.565 | 5.303 | 1.00 | 3280.2 | 6403.2 |
| 2 | 7.465 | 4.655 | 1.29 | 3291.9 | 6436.1 |
| 4 | 6.416 | 4.281 | 1.51 | 3292.6 | 6441.2 |
| 8 | 5.906 | 4.163 | 1.69 | 3290.0 | 6452.9 |
| 12 | 5.785 | 4.065 | 1.82 | 3280.1 | 6465.2 |
| 24 | 5.609 | 4.067 | 2.20 | 3280.6 | 6476.8 |

1→8/12/24 线程的完整压缩倍率为约 1.62×/1.65×/1.71×，12→24 只再快约 3%；恢复 12→24 无可辨收益。单次 v44 参照中，设置 1/12 线程分别为 9.566/9.439 秒、约 1.00 核，证明旧严格路径忽略线程设置；此参照各仅一轮，不单独作为新旧性能统计。

增加内部线程没有复制整个大图工作区：1→24 的提交峰值中位数只增加约 74MiB，工作集约 3.2GiB。但约 6.3GiB 的提交明显高于工作集，调度预留仍为约 9767.5MiB，不能把预算直接削到工作集。这里只能证明此样本/effort/1..24 范围，不能保证所有图或 64 线程的额外内存都如此小。

内部线程不是全部阶段的并行度。随包 libjxl 源码 `lib/jxl/encode.cc::JxlEncoderAddJPEGFrame` 直接调用 `ParseJPG` 和无 runner 参数的 `EncodeJPEGData`；JPEG 写出 `WriteJpeg` 也无 runner 参数。库的并行范围任务会利用线程池，JPEG 解析/重构信息和串行写出仍限制端到端 CPU。这里没有逐阶段计时，不能据此给每一阶段分配精确耗时，也不宣称 24 线程可跑满 24 核。

### 4GiB 预算下的 5K 批次

将同一原图等比缩至 **3840×5120**、Q95 JPEG，四份字节相同副本组成一批（不是四张独立照片）；每组 3 轮，effort=7，4096MiB。单项预约约 1892.8MiB，两项约 3785.5MiB，所以 4 文件 worker 也最多同时准入两项。完整墙钟为四项全部完成时间，不能将重叠的任务执行时间和当成墙钟。

| 文件 worker 上限 | 每任务内部线程 | 四图墙钟 s | 平均 CPU 核数 | 工作集峰值 MiB | 提交峰值 MiB |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 2.987 | 1.01 | 415.4 | 1058.3 |
| 1 | 4 | 2.382 | 1.26 | 418.2 | 1064.1 |
| 1 | 8 | 2.283 | 1.36 | 417.6 | 1066.5 |
| 1 | 12 | 2.264 | 1.34 | 417.9 | 1068.3 |
| 2 | 2 | 1.392 | 2.28 | 814.0 | 2117.6 |
| 2 | 4 | 1.295 | 2.54 | 813.7 | 2120.1 |
| 2 | 8 | 1.234 | 2.80 | 809.0 | 2109.6 |
| 2 | 12 | 1.228 | 3.05 | 815.6 | 2123.4 |
| 4 | 2 | 1.401 | 2.25 | 813.9 | 2117.0 |
| 4 | 4 | 1.288 | 2.55 | 812.5 | 2118.0 |

结论是**两层并发配合**：本机少量超大图可用 8–12 内部线程；多图在预算允许时保留 2 文件 worker，每任务 8 线程已接近此样本最佳吞吐，12 相比 8 仅约 0.5% 差异，不能据此保证 12 更快。提高文件 worker 上限不能绕过内存准入，多线程也不能消除 libjxl 串行阶段。保留现有启动自动建议 `available CPUs / workers`、上限 12，显式 1..64 仍尊重用户；没有按有限样本全局改其他编码器的默认线程，更没有据单图实测压低内存估计。后续若继续改善，应先测 JPEG 解析/编码/重构校验的阶段占比，再评流式内存或库算法，避免只堆线程。

复跑：

```powershell
python -B scripts/jxl_threads_benchmark.py 'Machi 馬吉 - The Herta Swimsuit (1).jpg' --baseline out/v45-base/imag2-v44.exe --out out/new-jxl-threads --threads 1 2 4 8 12 24 --rounds 3 --batch
python -B scripts/jxl_threads_summary.py out/new-jxl-threads/results.json
```

测量之后只补齐共享加载器的 Unix 裸 soname 系统搜索分支（Windows 路径行为不变）。最终源码回归、最终构建和冒烟报告的绑定见 [HANDOFF](../HANDOFF.md)；本节计时严格绑定上述测量 EXE，不冒充签名发布包或跨平台实测。

## v43 · Wuffs PNG 解码候选负结果（2026-12-17，未合入）

### 先确认能加速哪一段

针对“PNG 似乎最慢，考虑 google/wuffs”的反馈，核对 Wuffs v0.3.6（commit `b69ebf4606d8dbf2a67accf6ca2ce88434c5062a`）：提供 PNG 等格式的内存安全**解码器，没有 PNG 编码器**。项目已由 libvips 8.19 支持常规输入/输出；Wuffs 能尝试替代的是 PNG 输入解码与像素交接，不能直接降低写出编码耗时，也不是新增格式支持。没有新生产依赖、路由或质量参数变更。

为实测而不只比较解码器宣传数字，候选仅在主执行路径尝试解码常规 RGB/RGBA PNG：Wuffs 输出再经 libvips memory import 交现有处理和输出，仍走独立回读；其余颜色类型、不支持/损坏输入回到 libvips，`open`、预检、预览与编码器未改。冻结基线为 [v42 CLI](../out/v43-base/imag2-v42.exe)，SHA-256 `94a1b1b404cedf4cb37fb594b4314d80361241074e4664fde316d5e3a26e1d64`；被测候选 CLI 为 [归档候选](../out/v43-wuffs-negative-experiment/imag2-wuffs-candidate.exe)，SHA-256 `f06c8d0ee63ecba4993f71a06f2b5ac9575c52054924a6cae193244171bbf09d`。候选源码/许可证、原始脚本和报告留在[负结果归档](../out/v43-wuffs-negative-experiment/README.md)，均已从最终源码移除/撤回。

### 聚焦 release 探针

[探针脚本](../out/v43-wuffs-negative-experiment/pilot/run_probe.py)以独立 CLI 进程处理一项，每轮交换基线与候选顺序，取应用报告 `execute_us` 的中位数；单文件 worker、4096 MiB。有效五份报告共 **172** 个基线与候选任务：`default-t2` 40、`fast` 28、`mixed-t2` 24、`mixed-fast-t2` 40、`mixed-fast-t1` 40；全部成功。这是聚焦探针，不是全量 1200 项生产矩阵，也没有宣称不同机器或任意 PNG 上相同幅度。

下表耗时 ms，候选/基线大于 1 为回退；来源是[汇总的原始有效报告](../out/v43-wuffs-negative-experiment/pilot/probe-summary.json)，重复数见阶段标注。每个样本同阶段的基线与候选输出字节数/SHA-256 一致，并检查跨轮稳定。

| 目标压缩/阶段 | 输入、样本 | 后端线程 | 基线 | 候选 | 候选/基线 |
| --- | --- | ---: | ---: | ---: | ---: |
| JPEG→PNG 默认，5 轮 | JPEG，2K（未走 Wuffs 的参照） | 2 | 153.60 | 152.84 | 0.995× |
| JPEG→PNG 默认，5 轮 | JPEG，5K（未走 Wuffs 的参照） | 2 | 872.34 | 868.46 | 0.996× |
| PNG→PNG 默认，5 轮 | 照片 PNG，2K | 2 | 180.89 | 185.28 | 1.024× |
| PNG→PNG 默认，5 轮 | 照片 PNG，5K | 2 | 1076.51 | 1118.37 | 1.039× |
| PNG→PNG fast，7 轮 | 照片 PNG，2K | 2 | 138.81 | 144.83 | 1.043× |
| PNG→PNG fast，7 轮 | 照片 PNG，5K | 2 | 802.88 | 851.67 | 1.061× |
| PNG 默认，3 轮 | 5K RGBA 照片 | 2 | 1273.40 | 1300.30 | 1.021× |
| PNG 默认，3 轮 | 2K RGB 截图 | 2 | 27.21 | 31.57 | 1.160× |
| PNG 默认，3 轮 | 2K RGBA 截图 | 2 | 27.73 | 37.32 | 1.346× |
| PNG 默认，3 轮 | 5K RGB sigma 照片 | 2 | 1337.18 | 1364.61 | 1.021× |
| PNG fast，5 轮 | 5K RGBA 照片 | 2 | 933.13 | 955.82 | 1.024× |
| PNG fast，5 轮 | 2K RGB 截图 | 2 | 24.86 | 31.04 | 1.249× |
| PNG fast，5 轮 | 2K RGBA 截图 | 2 | 24.82 | 34.97 | 1.409× |
| PNG fast，5 轮 | 5K RGB sigma 照片 | 2 | 975.46 | 1022.48 | 1.048× |
| PNG fast，5 轮 | 5K RGBA 照片 | 1 | 954.83 | 980.71 | 1.027× |
| PNG fast，5 轮 | 2K RGB 截图 | 1 | 27.82 | 33.75 | 1.213× |
| PNG fast，5 轮 | 2K RGBA 截图 | 1 | 29.38 | 37.01 | 1.260× |
| PNG fast，5 轮 | 5K RGB sigma 照片 | 1 | 1014.45 | 1037.60 | 1.023× |

### 判读与保留边界

- **候选没有可采用的端到端收益。** 默认压缩的 PNG→PNG 2K/5K 回退 2.4%/3.9%，fast 回退 4.3%/6.1%；极容易压缩的小截图回退更大（fast 双线程约 25%/41%，单线程约 21%/26%），说明固定解码/复制交接成本不能靠“压缩比高、文件小”摊薄。JPEG→PNG 未走 Wuffs，两行约 0.5% 的变化只是噪声参照，不能作为新路径收益。
- **字节一致不等于值得接入。** 初始候选输出像素相同，但 libpng 的 `pHYs` 分辨率 2835 ppm 与导入图的 1000 ppm 不同，造成 PNG 哈希不等；将源 xres/yres 复制到导入 image 后，上述全部输出逐字节一致。最初未修复的 `probe-default.json` 保留作历史、不采用其数字。修改后仍需整文件读取、Wuffs 分配/解码、libvips memory copy、输出/独立回读；现有 libvips 集成的解码/像素交接已很快。原型还测过 Wuffs 原生 canonical BGR/BGRA 输出，Wuffs 本身比请求 swizzle 更慢，故未采用。没有加启发式只对回退较小的少数图启用，也没有把本机结果外推为 Wuffs 普遍更慢。
- **不合入。** Wuffs 只可能是输入解码选项，不能作为 PNG 更慢输出阶段的直接编码替代。候选源码/许可证与数据仅在 `out/v43-wuffs-negative-experiment/`；最终 `crates/` 与冻结 v42 逐字节相同，未保留 Wuffs 源、C++、Rust FFI 或构建依赖，默认/显式路由均不变。恢复后的强制回归与最终产物见 [交接](../HANDOFF.md)；本轮未发布。

## v42 · JPEG 全范围 BT.601 色彩交接的 AVX2 位精确加速（2026-12-17）

### 动机与实现范围

v41 的显式 Intel JPEG→JPEG 正交直传继续保留 GPU surface 路径，但 NVIDIA JPEG 硬解后的 full-range BT.601 NV12→RGB8、Intel 非直传路径及直传的独立参考解包仍由 CPU 完成；Intel 非直传 RGB→NV12 硬编也使用同一色彩桥。v37 的 NVIDIA 5K JPEG 分阶段中位数中，这段 NV12→RGB 约 27 ms，是原生编解码之外可独立优化的一项。v42 在 `crates/imag2-adapters/src/hardware/jpeg_native/color.rs` 为 `pack`（RGB→NV12）和 `unpack`（NV12→RGB）加入 x86_64 AVX2 分派，无 AVX2 时仍用冻结标量。原始整数系数、舍入、clamp、线程行带、预算、取消与公开 API 不改，输出逐字节一致；没有新依赖、路由变化或 GPU shader 声明。仅测试构建可用 `IMAG2_JPEG_COLOR_FORCE_SCALAR=1` 强制标量作同二进制对照，生产 CLI 不含该环境分支。

### 同二进制纯转换对照

最终 release 单元测试二进制交替测 `pack`/`unpack`，每模式先做一次不计时正确性调用作为预热，随后交替顺序测 5 轮取中位数；包含目标分配/清零与线程 spawn/join，不含原生编解码、探针、文件 IO 或输出比较。测试图是确定性高频合成 RGB8，解码输入由标量 pack 生成，因此也覆盖任意 NV12 的 clamp 边界。`RGB→NV12` 是打包 `pack`，`NV12→RGB` 是解包 `unpack`。

[强制标量报告](../out/v42-jpeg-color-scalar-final.json)记录 `pack_backend=scalar`、`unpack_backend=scalar`；[AVX2 报告](../out/v42-jpeg-color-avx2-final.json)记录二者为 `avx2`，两者均为 release、`avx2_feature_detected=true`、`all_output_bytes_equal=true`。下表耗时 ms，倍率为标量/AVX2，大于 1 表示 AVX2 更快：

| 尺寸 | 请求/实际线程 | RGB→NV12 标量 | RGB→NV12 AVX2 | 倍率 | NV12→RGB 标量 | NV12→RGB AVX2 | 倍率 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 512×320 | 1 / 1 | 0.206 | 0.152 | 1.35× | 0.386 | 0.205 | 1.88× |
| 512×320 | 2 / 1 | 0.207 | 0.149 | 1.39× | 0.381 | 0.206 | 1.84× |
| 512×320 | 12 / 1 | 0.206 | 0.156 | 1.32× | 0.385 | 0.205 | 1.88× |
| 2048×1152 | 1 / 1 | 3.958 | 2.405 | 1.65× | 6.950 | 2.462 | 2.82× |
| 2048×1152 | 2 / 2 | 2.479 | 1.730 | 1.43× | 4.379 | 2.116 | 2.07× |
| 2048×1152 | 12 / 4 | 1.882 | 1.469 | 1.28× | 3.178 | 2.042 | 1.56× |
| 5120×2880 | 1 / 1 | 24.366 | 14.946 | 1.63× | 41.938 | 15.501 | 2.71× |
| 5120×2880 | 2 / 2 | 14.845 | 9.252 | 1.60× | 25.897 | 12.661 | 2.05× |
| 5120×2880 | 12 / 12 | 8.469 | 7.173 | 1.18× | 15.132 | 11.345 | 1.33× |

默认后端线程配置 2 的 5K 纯转换是 RGB→NV12 `14.845→9.252 ms`（1.60×）、NV12→RGB `25.897→12.661 ms`（2.05×）；2K 同配置为 1.43×/2.07×。线程更多时内存带宽与调度占比上升，12 线程仍有收益但低于单线程；小图计时短且波动较明显，不拿小图单独外推吞吐。这里的倍率是纯转换，不是完整任务墙钟或 GPU 编解码吞吐，也不能与 v41 几何直传倍率相加。

### 最终端到端 NVIDIA/Intel 对照

[最终五轮报告](../out/v42-jpeg-production-release-5rounds/results.json)由 [jpeg_production_benchmark.py](../scripts/jpeg_production_benchmark.py) 生成：冻结 v41 CLI 为旧版、最终 v42 CLI 为当前版，真实三张准备照片、2K/5K、每尺寸 6 个合规 JPEG，目标 PNG fast 或 Q88（NVIDIA 写软件 JPEG；Intel Q88 身份路径继续走 oneVPL 表面直传（见 v41）；Auto 是当前软件参照），1/2 worker、后端 2 线程、4096 MiB、5 轮。旧 CLI SHA-256 `d18bbf3fef4bc1ade0c6ebdae81281a7f7ff426ba13305f7250d6417a350830d`，最终当前 CLI `94a1b1b404cedf4cb37fb594b4314d80361241074e4664fde316d5e3a26e1d64`。**1200/1200** 成功，EXE/输入哈希前后不变，`nvidia_baseline_current_byte_equal=true`、`intel_baseline_current_byte_equal=true`，每个构建跨轮输出字节稳定；墙钟含启动、预检、执行、独立回读、提交和退出，执行中位数是逐任务 `execute_us` 样本的中位数，双 worker 重叠不可相加。

#### NVIDIA JPEG Hybrid → 软件输出

| 尺寸 | 输出 | worker | v41 墙钟 ms | v42 墙钟 ms | 墙钟倍率 | v41 执行 ms | v42 执行 ms | 执行倍率 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2048×1152 | PNG | 1 | 898.9 | 886.1 | 1.0145× | 124.24 | 121.54 | 1.0222× |
| 2048×1152 | PNG | 2 | 594.2 | 582.6 | 1.0199× | 145.07 | 142.85 | 1.0155× |
| 2048×1152 | JPEG Q88 | 1 | 532.5 | 522.8 | 1.0184× | 58.75 | 57.29 | 1.0255× |
| 2048×1152 | JPEG Q88 | 2 | 411.9 | 382.8 | 1.0761× | 75.24 | 70.45 | 1.0681× |
| 5120×2880 | PNG | 1 | 4294.7 | 4207.1 | 1.0208× | 718.81 | 705.03 | 1.0196× |
| 5120×2880 | PNG | 2 | 2505.6 | 2482.2 | 1.0094× | 788.98 | 793.08 | 0.9948× |
| 5120×2880 | JPEG Q88 | 1 | 1890.3 | 1787.8 | 1.0573× | 287.20 | 262.06 | 1.0959× |
| 5120×2880 | JPEG Q88 | 2 | 1210.6 | 1107.8 | 1.0928× | 311.53 | 293.22 | 1.0625× |

#### Intel oneVPL / RGB 路径 → 软件或硬件输出

| 尺寸 | 输出 | worker | v41 墙钟 ms | v42 墙钟 ms | 墙钟倍率 | v41 执行 ms | v42 执行 ms | 执行倍率 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2048×1152 | PNG | 1 | 1235.9 | 1230.9 | 1.0041× | 116.47 | 114.97 | 1.0130× |
| 2048×1152 | PNG | 2 | 1091.5 | 1077.5 | 1.0130× | 119.62 | 118.55 | 1.0091× |
| 2048×1152 | JPEG Q88 | 1 | 845.2 | 820.3 | 1.0303× | 43.14 | 41.25 | 1.0459× |
| 2048×1152 | JPEG Q88 | 2 | 964.0 | 951.7 | 1.0130× | 50.07 | 48.13 | 1.0404× |
| 5120×2880 | PNG | 1 | 5119.4 | 5105.1 | 1.0028× | 696.41 | 693.78 | 1.0038× |
| 5120×2880 | PNG | 2 | 3308.8 | 3282.0 | 1.0082× | 697.29 | 702.62 | 0.9924× |
| 5120×2880 | JPEG Q88 | 1 | 1792.2 | 1720.6 | 1.0416× | 182.41 | 174.76 | 1.0438× |
| 5120×2880 | JPEG Q88 | 2 | 1441.5 | 1367.4 | 1.0542× | 191.94 | 175.14 | 1.0959× |

### 解读、限制和复跑

- **收益有限但可复现的是转换层。** 同二进制纯转换明确加速 1.18–2.82×（随尺寸/线程变化）；完整任务的墙钟没有同比例变化，因为原生编解码、libvips 编码、像素图操作、独立验证与进程外围仍占大头。端到端显式 NVIDIA 八组墙钟 `1.0094–1.0928×`、Intel 八组 `1.0028–1.0542×`；增益在 CPU 交接占比较高的 5K JPEG 软件重编码最明显，但 2K/PNG 的 0–2% 小变化不能全部当作稳定收益，5K PNG 双 worker 两项执行中位数约 0.7–0.8% 倒挂可能在噪声内，不挑正向子组覆盖它。全部墙钟倍率>1，也不足以宣称任何任务都提速。
- **为什么同时测两个方向。** NVIDIA JPEG 硬解后必须把 NV12 交成 RGB 给软件输出，主要受益的是 `unpack`；Intel 的 PNG/非直传硬编以及 Q88 身份直传的独立参考解包也调用它。`pack` 用在 Intel 非直传的 RGB→NV12 硬编入口，本次生产脚本的 Intel Q88 身份 JPEG 直接 surface 硬编不走 pack，因此其端到端增益不能归给 pack；pack 的实测结论来自上表同二进制纯转换。两者都只针对 JPEG full-range BT.601，不改 HEIF/AVIF 的 limited BT.709 或任何 GPU kernel。
- **默认不变。** 同轮 `auto` 软件参照的八组墙钟中位数为 `688.4/414.7/325.5/221.5/3401.6/1881.6/997.7/566.9 ms`，在上述对应配置中仍全部快于显式 NVIDIA/Intel；它是当前 exe 的参照而非旧/新对照，普通 Auto 路由继续软件。无新硬件格式能力、无跨厂商组合、无 GPU 缩放/高位深中间帧；真正减少 AVIF/HEVC 跨范围瓶颈仍需直接显存颜色转换并另立质量契约。
- **证据卫生。** 首次三轮诊断 [results.json](../out/v42-jpeg-production-release-final/results.json) 也 720/720 成功并保持字节相等，但若干旧/新进程出现数百至千毫秒级偶发停顿，末组被异常放大；它只保留说明主机噪声，不能选作最终指标。正式数字全部取自五轮复验。`out/v42-jpeg-color-release.json`、`out/v42-jpeg-color-release-v2.json` 等是未绑定最终代码/未含分派字段的调试记录，不是最终证据。

复跑纯转换：设 `IMAG2_JPEG_CONVERT_REPORT` 到不存在的新文件，`cargo test --offline --release -p imag2-adapters --lib hardware::jpeg_native::color::tests::jpeg_full601_conversion_comparison -- --ignored --nocapture`；对照标量时另设 `IMAG2_JPEG_COLOR_FORCE_SCALAR=1` 到另一新文件，随后在不设该变量的新进程中重跑 AVX2。报告用 create-new，不能覆盖已有证据。完整任务复跑（`NEW` 必须不存在）：`python scripts/jpeg_production_benchmark.py --baseline out/v42-base/imag2-v41.exe --baseline-intel out/v42-base/imag2-v41.exe --current target/release/imag2.exe --prepared out/v35-jpeg-photos-prepared-v2 --out out/NEW --rounds 5`。

## v41 · Intel JPEG EXIF/正交操作 oneVPL VPP 直传（2026-12-17）

本机 Windows x64 release，显式 Intel JPEG 目标 Q95、后端 2 线程、4096 MiB、显式 libvips，使用 v35 三张真实照片准备语料的 2K/5K 各 6 份。每尺寸测三个变体：`identity`（无方向标签、无操作，旧/新行为应相同的对照）、`exif6`（不重编码地注入 EXIF Orientation=6）、`exif6_crop_rotate_flip`（同一方向标签，加起点 `(32,48)` 的偶数对齐裁剪、Rotate90 与水平翻转）。`workers=1/2` 各三轮，旧/新进程交替，共 **432 个任务**；每批墙钟含启动、预检、执行、独立回读、提交与退出。表中 `执行和` 是该轮逐任务 `execute_ms` 之和的中位数，不是把双 worker 重叠时间当墙钟，也不是 `single_job_execute_median_ms`。数据范围仅限本机所列照片、配置与尺寸。

冻结 v39 基线为 [out/v41-base/imag2-v41base.exe](../out/v41-base/imag2-v41base.exe)，SHA-256 `506129e768103b60d8a54f1540b4a5b7ac6674e2658d19f19cc9593662d95ea1`；最终当前 CLI 为 `target/release/imag2.exe`，SHA-256 `d18bbf3fef4bc1ade0c6ebdae81281a7f7ff426ba13305f7250d6417a350830d`。**正式数据为 [最终 release 报告](../out/v41-intel-jpeg-vpp-release-final/results.json)**；输入和两 EXE 哈希前后一致，所有任务成功，每个构建/组三轮输出逐字节稳定，恒等对照旧新输出逐字节相同，两个带几何变体的旧新输出有意不同。先跑的另一份完整报告绑定较早构建、不是最终程序，仅留作历史。复跑脚本为 [intel_jpeg_vpp_benchmark.py](../scripts/intel_jpeg_vpp_benchmark.py)，摘要为 [intel_jpeg_vpp_summary.py](../scripts/intel_jpeg_vpp_summary.py)。

### 改了什么

v39 在零操作、恒等 EXIF 时把解码 D3D11 NV12 surface 直接交同会话 JPEG 硬编；一旦有方向标签或正交几何，旧路要 `unpack` 为 CPU RGB、完成操作、`pack` 回 NV12 再上传。v41 将严格准入的 EXIF 方向和显式裁剪/90° 旋转/镜像接到同一会话的 D3D11 VPP，处理后的显存表面直接硬编。条件是最终与中间几何均符合偶数对齐的正交规划，并与既有 libvips 计划尺寸一致；它不把 HEIF 的 limited BT.709 颜色规则套到 full-range BT.601 JPEG，也不引入缩放、调色或非正交处理。其他目标/源/厂商和失败情形不切换路线；Auto、质量参数、NVIDIA 硬解后软件编码均不变。编码后仍回读原始或 VPP 处理后的最终 NV12，由 Rust 解包作硬件解码参考，并用 `image` 完整重开输出 JPEG 作尺寸/MAE 校验；不是零回读或纯硬件吞吐承诺。

### 最终旧/新同轮结果

“墙钟/执行和倍率”为旧版耗时除以当前版耗时，大于 1 表示当前版更快；MAE 是 Pillow 按正确 EXIF 与显式操作生成独立参考后，对输出全图计算的最大 RGB 平均绝对误差。墙钟与执行和来自同一批记录，但覆盖范围不同。

| 尺寸 | 变体 | worker | 旧墙钟 ms | 当前墙钟 ms | 墙钟倍率 | 旧执行和 ms | 当前执行和 ms | 执行和倍率 | 旧 MAE | 当前 MAE |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2048×1152 | identity | 1 | 861.01 | 867.27 | 0.993× | 279.82 | 281.21 | 0.995× | 1.021611 | 1.021611 |
| 2048×1152 | exif6 | 1 | 957.55 | 924.44 | 1.036× | 375.34 | 342.49 | 1.096× | 1.019290 | 1.007989 |
| 2048×1152 | exif6+裁剪旋转翻转 | 1 | 946.70 | 897.95 | 1.054× | 351.32 | 307.46 | 1.143× | 1.062748 | 1.056385 |
| 2048×1152 | identity | 2 | 943.11 | 926.85 | 1.018× | 600.08 | 628.73 | 0.954× | 1.021611 | 1.021611 |
| 2048×1152 | exif6 | 2 | 958.29 | 902.08 | 1.062× | 729.16 | 675.90 | 1.079× | 1.019290 | 1.007989 |
| 2048×1152 | exif6+裁剪旋转翻转 | 2 | 941.09 | 952.81 | 0.988× | 671.75 | 643.36 | 1.044× | 1.062748 | 1.056385 |
| 5120×2880 | identity | 1 | 1868.78 | 1873.79 | 0.997× | 1188.34 | 1194.43 | 0.995× | 0.456133 | 0.456133 |
| 5120×2880 | exif6 | 1 | 2655.35 | 1992.51 | 1.333× | 1956.70 | 1303.50 | 1.501× | 0.523442 | 0.509522 |
| 5120×2880 | exif6+裁剪旋转翻转 | 1 | 2579.07 | 1874.73 | 1.376× | 1887.44 | 1171.17 | 1.612× | 0.479651 | 0.465644 |
| 5120×2880 | identity | 2 | 1499.86 | 1504.05 | 0.997× | 1536.37 | 1540.22 | 0.998× | 0.456133 | 0.456133 |
| 5120×2880 | exif6 | 2 | 1990.79 | 1609.94 | 1.237× | 2296.33 | 1658.80 | 1.384× | 0.523442 | 0.509522 |
| 5120×2880 | exif6+裁剪旋转翻转 | 2 | 1941.05 | 1503.19 | 1.291× | 2236.26 | 1534.01 | 1.458× | 0.479651 | 0.465644 |

### 结论与边界

- **几何直传明确减少执行工作。** 八个带几何组的执行和全部高于 1，范围 **1.044–1.612×**；最大收益在 5K：四组墙钟 **1.237–1.376×**、执行和 **1.384–1.612×**。这是对应任务的实测改善，不把不同组百分比相加，也不从执行和比例直接推算墙钟比例。
- **完整墙钟有混合结果。** 八个带几何组中七组墙钟为 **1.036–1.376×**；2K 双 worker 的组合操作是 **0.988×**，执行和仍为 1.044×，完整墙钟还含进程外围和并发调度开销，本轮未做细阶段归因。2K 单 worker 的墙钟倍率 `1.036×/1.054×` 以及 2K 双 worker `exif6` 的 `1.062×` 只作本次样本结果，不能保证小图或任意 worker 组合都提速。恒等对照墙钟 `0.993–1.018×`、执行和 `0.954–0.998×` 属未改路径的波动，四组方向并不一致，不挑单组当作收益。
- **颜色与保真。** 八个带几何组的 Pillow 全图最大 RGB MAE 在 current 为 2K `1.008–1.056`、5K `0.466–0.510`，略低于旧路（2K `1.019–1.063`、5K `0.480–0.523`）；最大单像素差也略有下降（2K 方向 22→13、组合 22→20；5K 方向 20→10、组合 18→14，双 worker 同值）。这是相对独立参考的误差，不是等码率/等主观画质声明；Q95 两侧相同，输出仍是有损重编码，因而既不是无损也不是自动代表任何使用场景都更好。恒等对照的 MAE 与单像素最大差完全一致。
- **非 Auto 承诺。** 这组显式 Intel 对照没有重新跑 Auto，因此不据本轮数字重排 Auto 路由；普通 Auto JPEG 仍是软件，NVIDIA JPEG 仍是混合/软件编码输出，v40 的硬件 JPEG→AVIF/HEIC 负结果原样保留。新直传只覆盖全部 EXIF 方向和偶数对齐的裁剪/90° 旋转/翻转，未覆盖缩放、调色、异尺寸显存缩放、高位深、跨厂商解码/编码或独立后端选择。

复跑命令（`NEW` 必须不存在）：`python scripts/intel_jpeg_vpp_benchmark.py --baseline out/v41-base/imag2-v41base.exe --current target/release/imag2.exe --prepared out/v35-jpeg-photos-prepared-v2 --out out/NEW --rounds 3 --workers 1 2`。脚本以 create-new 保护证据，并要求输入/EXE 不变、每构建跨轮字节稳定、恒等旧新字节相同，以及输出尺寸、直传方法串和 Pillow 颜色门禁；几何变体的旧新字节有意不同。查看表时可运行 `python scripts/intel_jpeg_vpp_summary.py out/NEW/results.json`。

## v40 未合入 · 硬件 JPEG 解码接 AVIF/HEIC 硬编的负结果（2026-12-17）

候选把严格 baseline420 JPEG 经同厂商硬件 JPEG 解码到 RGB，再由既有 NVIDIA/Intel AVIF/HEIC 硬编；冻结 v39 CLI（`24583fe251df48fd29942b94e6d51343b841201dc7114afab5004f31aa42c6e2`）为基线，[归档候选 CLI](../out/v40-negative-experiment/imag2-v40-candidate.exe)（`e1ce9181df4fc76a94f931c67e273b17fd9d13d852fba8dffdc92c5f48b1ca0e`）为实验版。相同真实三照片、2K/5K、每批6图、两文件worker档、后端2线程、4096 MiB、rounds=3，含 AVIF/HEIC ×NVIDIA/Intel 两显式后端；每新进程墙钟含启动/预检/执行/独立回读/提交/退出，热执行是逐任务 `execute_ms` 中位数。脚本为归档的 `out/v40-negative-experiment/scripts/jpeg_to_hardware_benchmark.py`，正式原始数据 [results.json](../out/v40-jpeg-hw-release/results.json)，**576/576** 成功、语料与两 EXE 前后哈希未变。下表是实验版/基线的倍率，大于1才是候选更快：

| 尺寸 | 目标 | worker | NVIDIA 墙钟 | Intel 墙钟 | NVIDIA 热执行 | Intel 热执行 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 2048×1152 | AVIF | 1 | 0.983× | 0.953× | 0.954× | 0.971× |
| 2048×1152 | AVIF | 2 | 0.949× | 0.987× | 0.900× | 0.949× |
| 2048×1152 | HEIC | 1 | 0.957× | 0.969× | 0.942× | 0.961× |
| 2048×1152 | HEIC | 2 | 0.942× | 0.987× | 0.927× | 0.983× |
| 5120×2880 | AVIF | 1 | 0.880× | 0.847× | 0.884× | 0.912× |
| 5120×2880 | AVIF | 2 | 0.861× | 0.925× | 0.859× | 0.936× |
| 5120×2880 | HEIC | 1 | 0.896× | 0.893× | 0.904× | 0.934× |
| 5120×2880 | HEIC | 2 | 0.898× | **1.126×** | 0.912× | **1.057×** |

完整墙钟总范围 `0.847–1.126×`；**15/16 组低于1**，只有5K Intel HEIC双worker正向，2K全部回退。两轮预试中曾出现的其他正向单轮子组未在正式三轮复现，不作为结论。AVIF 的288个输出由Pillow相对源软件JPEG解码做gross颜色检查，全部通过 MAE≤12，总MAE范围 `1.182–1.539`、最大像素差31；HEIC无Pillow读取器，采用生产独立libheif/libde265完整解码，非等码率画质评分。说明：实验脚本初版把稳定哈希包装记录直接与哈希表比较，使原始报告内嵌的 `byte_stability` 全为false；[stability-corrected.json](../out/v40-jpeg-hw-release/stability-corrected.json)由原始每轮 `output_hashes` 重算，16组各构建三轮均逐字节稳定、旧/新有意不同，仅取代该派生字段，未改计时。负结果与不采用决定见 [交接](../HANDOFF.md)。

## v39 · Intel JPEG 解码 D3D11 NV12 直传同会话硬编（2026-12-17）

Windows x64 release、后端 2 线程、4096 MiB、与 v38 相同的三照片准备语料和显式 libvips。每个新进程处理每尺寸 6 个 JPEG（3 张 × 2 份），导出 PNG 或 Q88 JPEG。墙钟含启动、预检、执行、独立回读、提交和退出；`execute_ms` 是每任务热执行中位数，重叠 worker 不可相加。本机对比范围为所列样本/配置；Pillow 全图 MAE 是相对源 JPEG 软件解码的颜色/保真门禁，不是等码率或主观画质评分。

### 改了什么、为什么

v38 的 Intel JPEG→JPEG 走硬解到 NV12、CPU `unpack` 为 RGB、CPU `pack` 回 NV12、上传硬编，再完整重开输出并对照硬件解码 RGB。v39 对 **JPEG 源、JPEG 目标、零像素操作、EXIF 恒等方向** 的身份像素子集，把 oneVPL 解码的 D3D11 NV12 surface 直接送入同一会话的 JPEG 硬编；只有这条路径在编码前不做主机 RGB/NV12 往返。原生输出同时返回原始解码 NV12，Rust 解包后作为旧路相同的硬件解码参照；输出仍用 `image` 完整重开并全图比较。质量参数、Auto 路由、其他格式/方向/操作和显式硬件失败不回退的规则均未改。

冻结的 v38 源码与可执行文件在 [out/v39-base](../out/v39-base/)（CLI SHA-256 `613d943d7151733de468912619deceb62ae21a1ba368b220c3670cf7ddfadede`）。最终 release CLI 为 `24583fe251df48fd29942b94e6d51343b841201dc7114afab5004f31aa42c6e2`（9,126,400 B），报告记录同一哈希；**正式报告为 [v39 最终 binary 直传对照](../out/v39-direct-benchmark-final/results.json)**。旧/当前 Intel 指向两个不同构建，因此 Intel 旧新输出**有意不同**、报告 `intel_baseline_current_byte_equal=false`；脚本仍要求每个构建在三轮各批输出字节稳定，并保留独立图像尺寸/颜色门禁。**720/720** 任务成功、语料及可执行文件哈希前后未变。先用默认字节相等校验的 [v39-direct-benchmark](../out/v39-direct-benchmark/) 无完整 `results.json`，是发现旧要求不适用于有意改变像素管线的中断试跑；[非最终 CLI 构建的完整首跑 v2](../out/v39-direct-benchmark-v2/results.json) 保留作历史。两者均不计正式数字，因为标准同时构建 CLI/桌面后的最终 CLI 哈希和性能略变（尤其 2K），与 v38 的构建哈希教训一致。

### Intel 旧新版同轮对照

| 尺寸 | 输出 | worker | v38 Intel 墙钟 ms | v39 Intel 墙钟 ms | 旧/新 | v38 热执行 ms | v39 热执行 ms | 热执行降幅 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2048×1152 | PNG | 1 | 1253.41 | 1256.07 | 0.998× | 120.12 | 117.72 | 约噪声 |
| 2048×1152 | PNG | 2 | 1089.04 | 1074.09 | 1.014× | 120.49 | 120.31 | 约噪声 |
| 2048×1152 | JPEG | 1 | 917.47 | 846.66 | 1.084× | 54.17 | 42.65 | 21.3% |
| 2048×1152 | JPEG | 2 | 952.43 | 932.73 | 1.021× | 57.32 | 47.22 | 17.6% |
| 5120×2880 | PNG | 1 | 5119.36 | 5126.08 | 0.999× | 697.42 | 704.72 | 约噪声 |
| 5120×2880 | PNG | 2 | 3308.83 | 3335.30 | 0.992× | 693.36 | 708.90 | 约噪声 |
| 5120×2880 | JPEG | 1 | 2155.68 | 1779.12 | 1.212× | 246.72 | 180.19 | 27.0% |
| 5120×2880 | JPEG | 2 | 1681.77 | 1445.94 | 1.163× | 254.61 | 191.27 | 24.9% |

四组 JPEG 的 Intel 热执行中位数均下降 **17.6–27.0%**，对应完整墙钟分别 `1.084×/1.021×/1.212×/1.163×`。2K 双 worker 的墙钟 2.1% 接近噪声；未改的 PNG 热执行约 `−2.0%` 到 `+2.2%`、墙钟 `0.992–1.014×`，同一轮未改路径的 NVIDIA 两版墙钟也有最高约 5.4% 的参考波动（报告是 v38/v39 两个构建，路径逻辑未改），因此只把反复一致的热执行下降和 5K 两组两位数的墙钟改善作为结论，不把 PNG 或全部小幅墙钟当收益。Auto 软件在这八组按完整墙钟仍全部更快，例如 5K JPEG 双 worker 为 `566.82 ms` 对 Intel `1445.94 ms`；显式 Intel 继续是按需选择，普通 Auto JPEG 保持软件。v38 中旧的 `7.5–13.5%` 来自同一 v38 未初始化输出优化轮，不能与本次直传收益相加成跨版本总倍数。

### 独立颜色/保真检查

Pillow 全图相对准备语料（源 JPEG 的软件解码 RGB）门禁与 v38 脚本口径相同，v39 对 Intel JPEG 输出计算的 MAE 分布如下；原始逐任务数据存于报告 `runs`：

| 尺寸 | v38 平均 RGB MAE | v39 平均 RGB MAE | v38 最大 | v39 最大 |
| --- | ---: | ---: | ---: | ---: |
| 2048×1152 | 0.05909 | 0.01048 | 0.11616 | 0.01569 |
| 5120×2880 | 0.04024 | 0.00902 | 0.07192 | 0.01161 |

新路线避免把解码 NV12 转 RGB 后又量化/重采样回 NV12，因此 Q88 输出对原始软件解码的差异更小；这表示与旧路不同、保真度更高，不表示无损、同码率或必然更适合所有用途。旧/新 Intel 输出字节有意不同，基准脚本只在显式 `--allow-intel-byte-change` 时放宽旧/新必须相等，默认行为不变；每个版本自身仍须跨批次逐字节稳定。报告 `verification.method` 同时记录直接 D3D11 NV12 表面、无编码前主机往返、`image` 独立完整回开及 `NV12 unpacked in Rust` 参考。

复跑：`python -B scripts/jpeg_production_benchmark.py --baseline out/v39-base/imag2-v38.exe --baseline-intel out/v39-base/imag2-v38.exe --current target/release/imag2.exe --prepared out/v35-jpeg-photos-prepared-v2 --out out/NEW --rounds 3 --allow-intel-byte-change`。`NEW` 必须不存在；仍用 `python -B scripts/jpeg_production_summary.py RESULTS.json` 生成摘要。测试见 [Intel JPEG 应用集成](../crates/imag2-app/tests/intel_jpeg.rs) 与 [原生会话测试](../crates/imag2-adapters/src/hardware/jpeg_session_tests.rs)。

## v38 · Intel JPEG 多槽会话与按需初始化输出（2026-12-17）

Windows x64 release、后端 2 线程、4096 MiB、同一显式 libvips 与 v37 三照片准备语料。每尺寸 6 个 JPEG（3 张照片 × 2 份），每个新 CLI 进程处理一批；输出 PNG 或 q88 软件重编码 JPEG。墙钟含启动、预检、执行、独立回读、提交和退出；`execute_ms` 是每任务热执行中位数，重叠 worker 不可相加。Pillow 全图比较仅作 gross 颜色错误门禁，不是等画质/码率或纯硬件吞吐对比。本轮无新依赖，Auto 的普通 JPEG 仍先走软件。

### 只扩 Intel 空闲会话槽：有保留生命周期收益，但完整墙钟不稳定

冻结 v37 为基线，只把 `native/intel.cpp` 的一条空闲槽改为至多四条独占槽，再与旧版按轮换顺序各跑三批。共 **720/720** 成功；旧新 NVIDIA、旧新 Intel 输出哈希一致，准备语料与可执行文件前后未变。报告见 [仅扩池 release 对照](../out/v38-intel-pool-benchmark/results.json)，旧 EXE SHA-256 `813e5345671c60d4a2e01f79581e7949a6a97bda4d574316a4d5876a36ed85b3`，仅扩池 EXE `62ea9694e63ab7baf42fe45cfff8292ad250d3e0fc78077f87974136605782e0`。

| 尺寸 | 输出 | worker | v37 Intel 墙钟 ms | 仅扩池 Intel 墙钟 ms | 旧/新 | v37 热执行 ms | 仅扩池热执行 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2048×1152 | PNG | 1 | 1294.66 | 1260.28 | 1.027× | 119.89 | 119.50 |
| 2048×1152 | PNG | 2 | 1116.09 | 1106.53 | 1.009× | 123.10 | 123.64 |
| 2048×1152 | JPEG | 1 | 987.11 | 959.91 | 1.028× | 60.85 | 61.50 |
| 2048×1152 | JPEG | 2 | 995.82 | 996.01 | 1.000× | 73.34 | 66.40 |
| 5120×2880 | PNG | 1 | 5134.26 | 5074.38 | 1.012× | 692.95 | 698.32 |
| 5120×2880 | PNG | 2 | 3307.84 | 3310.13 | 0.999× | 767.22 | 704.66 |
| 5120×2880 | JPEG | 1 | 2312.81 | 2322.18 | 0.996× | 273.82 | 273.91 |
| 5120×2880 | JPEG | 2 | 1859.16 | 1804.02 | 1.031× | 299.83 | 290.62 |

双 worker 的 2K JPEG 与 5K PNG/JPEG 热执行中位数分别下降 9.5%、8.1%、3.1%，但墙钟只在部分组显示 1–3% 变化，其余在噪声范围；单 worker 未见普遍改善。因而只确认“两个并发借用者实际保留两个槽、逐图组件仍关闭、输出逐字节不变”，不把四槽当吞吐保证。后续若要继续压 Intel 生命周期，需先补细阶段跟踪；不按并发数继续盲目扩槽。

### 再加上按需初始化原生输出：JPEG 编码热路径收益明确，墙钟范围有限

随后将 Intel JPEG 原生输出的整块零初始化改为 `MaybeUninit<u8>` 有界分配，原生成功返回并校验写入长度后才建立初始化前缀；输入校验/预算/取消/失败路径不变。将仅扩池二进制保存为基线，以相同 720 项方法复跑。首次候选构建的[测量结果](../out/v38-final-benchmark/results.json)保留作历史；同时构建 CLI 与桌面后的最终发布验证二进制哈希不同，遂用最终二进制在新目录完整复跑。**正式采用 [最终 v38 release 复验](../out/v38-final-benchmark-verified/results.json)**，当前 EXE SHA-256 `613d943d7151733de468912619deceb62ae21a1ba368b220c3670cf7ddfadede`。**720/720** 成功，v37/仅扩池轮/最终版的 Intel 输出按语料与目标哈希一致（最终对照直接核对 `intel_baseline_current_byte_equal=true`）；准备语料和 EXE 前后未变。最终报告中 NVIDIA 旧/当前两路实际指向同一个仅扩池 EXE，其墙钟变动 `0.14–3.03%`，提供了本次进程/调度噪声的实测参照，不把 `<3%` 的非一致波动都当成优化收益。

| 尺寸 | 输出 | worker | 仅扩池 Intel 墙钟 ms | v38 Intel 墙钟 ms | 旧/新 | 仅扩池热执行 ms | v38 热执行 ms | 热执行降幅 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2048×1152 | PNG | 1 | 1236.83 | 1237.34 | 1.000× | 117.62 | 116.79 | 0.7% |
| 2048×1152 | PNG | 2 | 1100.87 | 1086.39 | 1.013× | 122.27 | 121.87 | 0.3% |
| 2048×1152 | JPEG | 1 | 937.06 | 893.87 | 1.048× | 58.82 | 54.40 | 7.5% |
| 2048×1152 | JPEG | 2 | 959.11 | 935.62 | 1.025× | 67.78 | 58.63 | 13.5% |
| 5120×2880 | PNG | 1 | 5138.92 | 5132.23 | 1.001× | 697.90 | 700.29 | −0.3% |
| 5120×2880 | PNG | 2 | 3300.32 | 3275.68 | 1.008× | 701.64 | 698.31 | 0.5% |
| 5120×2880 | JPEG | 1 | 2317.59 | 2137.66 | 1.084× | 273.11 | 243.78 | 10.7% |
| 5120×2880 | JPEG | 2 | 1820.17 | 1687.44 | 1.079× | 289.23 | 251.13 | 13.2% |

JPEG 目标要执行 Intel 硬件编码，省去的是最坏编码输出容量的前置清零（2K 容量约 18 MiB、5K 约 112 MiB，实际输出远短于容量）；PNG 目标仅硬解，只省去 NV12 随宿主输出前的清零，故四组 JPEG 热执行中位数下降 7.5–13.5%、完整墙钟均改善 1.025–1.084×；PNG 热执行及墙钟变化约在 −0.3–1.3%，不当作稳定优化。Auto 软件在最终同轮八组墙钟仍全部更快（例如 2K PNG 双 worker 410.56 ms 对 Intel 1086.39；5K JPEG 双 worker 567.36 ms 对 1687.44），因此默认 Auto JPEG 路由不改。报告保留全部逐任务墙钟、执行时间、Pillow MAE 与哈希，不把中位数或不同尺寸结果外推为通用保证。

### JPEG 扩展名与复跑

v38 统一 `.jpg/.jpeg/.jpe/.jif/.jfi/.jfif`（大小写不敏感）仅用于文件名路由，解码仍严格核对签名和完整 baseline420 profile，Auto 不因此启用硬件。最终二进制复验 `out/v38-alias-check/verified-run/report.json`：同一 512×288 源经 Intel 解码到 PNG，四个别名与 `.jpg` 对照共 5/5 成功，五份输出 SHA-256 均为 `f27e7907964ee7e6d2d0c6d3357f7cd205b17ca0a44a93a576f07d208b219c7c`；同目录 `report-nvidia.json`：`.jfif` 经 NVIDIA Hybrid 解码，报告 `nvidia-jpeg` 且输出同一 SHA-256。此前候选二进制的 `run2` 报告与别名验收前同名输出碰撞试跑保留为历史，不计入正式结果。

复跑仅扩池轮：`python -B scripts/jpeg_production_benchmark.py --baseline out/v38-base/imag2-v37.exe --baseline-intel out/v38-base/imag2-v37.exe --current out/v38-pool-only/imag2.exe --prepared out/v35-jpeg-photos-prepared-v2 --out out/new-v38-pool --rounds 3`。复跑最终轮：将 `--baseline`、`--baseline-intel` 都指向 `out/v38-pool-only/imag2.exe`，`--current` 指向最终 release EXE，并换新 `--out`。`--baseline-intel` 是 v38 新增的可选第五路；摘要仍用 `python -B scripts/jpeg_production_summary.py RESULTS.json`，Intel 旧/新表独立于既有 NVIDIA 表。所有输出目录必须不存在，脚本拒绝覆盖已有证据。

## v37 · NVIDIA JPEG 分阶段测量与 primary context 复用（2026-12-17）

Windows x64 release，RTX 5060，后端 2 线程。先保存 v36 基线，再以同一严格生产流程测量；该轮不安装依赖、不改变输出质量参数或 Auto 路由。性能结论只适用于本机样本与所列配置。

### 文件到处理后 RGB8 的解码阶段

三张准备好的真实照片 JPEG（artistpoint、leopard、Shanghai；2K/5K），每尺寸 3 张。热进程内每种后端预热，5 轮交替排名，数值为 5 轮中位数。计时含文件读取/头部检查、完整原生调用、主机全范围 BT.601 NV12→RGB8 和 libvips 像素交接；不含预检、编码、独立回读或提交。加计时入口的输出与未加计时的生产输出逐字节相同；每次完整 RGB 图像相对独立 image JPEG 软件解码的 MAE ≤ 3（仅作 gross 错误门禁）。

- [v36 冷上下文逐图生命周期报告](../out/v37-jpeg-stages-release.json) → [v37 复用报告](../out/v37-jpeg-stages-reuse-release-v2.json)。v36 每次解码仍加载模块、retain primary context、释放并卸载；v37 复用进程内一个有界 primary context，仍逐图创建/销毁 parser、decoder、surface 与 lock。

| 照片 | 尺寸 | v36 NVIDIA ms | v37 NVIDIA ms | 旧/新 |
| --- | --- | ---: | ---: | ---: |
| artistpoint | 2048×1152 | 111.716 | 35.465 | 3.15× |
| leopard | 2048×1152 | 110.699 | 32.806 | 3.37× |
| Shanghai | 2048×1152 | 105.055 | 31.300 | 3.36× |
| artistpoint | 5120×2880 | 230.814 | 156.011 | 1.48× |
| leopard | 5120×2880 | 226.110 | 166.447 | 1.36× |
| Shanghai | 5120×2880 | 214.834 | 152.705 | 1.41× |

阶段差值显示了收益来源：v36 中 `init_context_lock` 为 58.569–63.106 ms，v37 约 0.038–0.040 ms；清理阶段（v36 还包括模块卸载与 primary-context release）从 18.360–28.400 ms 降到 4.099–13.686 ms。NV12 拷回约 1–7 ms，CPU RGB 转换与 libvips 像素交接仍占显著时间；v37 未做 parser 池化、GPU 像素处理或软件回读复用。同轮 Intel 参考值有较大波动，不用于本次跨厂商快慢结论；完整生产批次见下节。

复跑分阶段：设置 `IMAG2_JPEG_PERF_INPUT` 为待测 JPEG 的系统路径分隔符列表、`IMAG2_JPEG_PERF_REPORT` 为新 JSON 路径，然后 `cargo test --offline --release -p imag2-adapters --lib jpeg_decode_stage_comparison -- --ignored --nocapture --test-threads=1`。摘要：`python -B scripts/jpeg_stage_summary.py REPORT.json`。

### 完整生产批次与 Auto 软件对照

同一准备语料，每尺寸 6 个 JPEG（3 张照片 × 2 份），每个新 CLI 进程处理 6 项。旧版 NVIDIA、当前 NVIDIA、Intel、Auto 四路顺序每轮轮换，每组 3 个新进程取**完整墙钟中位数**（含启动、预检、执行、独立回读验证、提交、退出），后端 2 线程、4096 MiB、共同显式 libvips。完整命令/逐任务数据在 [v37 实际验收报告](../out/v37-jpeg-production-release-v2/results.json)。

| 尺寸 | 输出 | 文件 worker | v36 NVIDIA ms | v37 NVIDIA ms | 旧/新 | v37 Auto 软件 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 2048×1152 | PNG | 1 | 1396.48 | 912.86 | 1.53× | 693.80 |
| 2048×1152 | PNG | 2 | 814.34 | 594.12 | 1.37× | 412.34 |
| 2048×1152 | q88 JPEG（软件重编码） | 1 | 1031.98 | 544.43 | 1.90× | 324.72 |
| 2048×1152 | q88 JPEG（软件重编码） | 2 | 613.06 | 396.44 | 1.55× | 221.23 |
| 5120×2880 | PNG | 1 | 4851.33 | 4347.10 | 1.12× | 3485.29 |
| 5120×2880 | PNG | 2 | 2692.31 | 2475.57 | 1.09× | 1915.84 |
| 5120×2880 | q88 JPEG（软件重编码） | 1 | 2369.36 | 1907.96 | 1.24× | 1018.14 |
| 5120×2880 | q88 JPEG（软件重编码） | 2 | 1401.64 | 1143.32 | 1.23× | 575.99 |

共 **576/576** 个任务成功：8 组 × 4 路 × 3 轮 × 6 项。旧/新 NVIDIA 按组核对全部输出 SHA-256 一致，准备语料与可执行文件前后哈希一致。Pillow 独立全图检查最大 RGB MAE：2K PNG `0.633735`、软件重编码 JPEG `0.124775`；5K PNG `0.458767`、软件重编码 JPEG `0.097332`。这些是颜色错误门禁，不是等画质、等码率或纯硬件吞吐比较。每进程预检探针已经暖过生产 context，因此报告中的第 1 个任务同样受益；整进程墙钟仍计入这一次初始化。逐任务热执行中位数和首任务数据保留在原始报告。

结论：复用消除了每图约 60–80 ms 的生命周期成本，整进程墙钟改善随尺寸/目标编码/worker 而变化（实测 1.09–1.90×）。2K 收益更明显；5K PNG 的软件编码与独立回读占比较大，因此墙钟改善较小。Auto 在全部八组仍然更快，默认软件 JPEG 路由不变；显式 NVIDIA 仍须按需选择，无跨厂商自动回退。首次因把旧 EXE 移动到基线目录导致缺少相邻运行库而失败，[失败目录](../out/v37-jpeg-production-release/)保留；脚本改为两侧显式绑定同一 `--vips-library` 后全部通过。首次失败不纳入结果。

复跑：`python -B scripts/jpeg_production_benchmark.py --baseline out/v37-base/imag2-v36.exe --current target/release/imag2.exe --prepared out/v35-jpeg-photos-prepared-v2 --out out/new-production-comparison --rounds 3`。目录必须新建；用 `--baseline` 指向另一旧版 EXE 可复验其他版本。摘要脚本为 `scripts/jpeg_production_summary.py`。另有一份[上下文复用摊销模型的 Symbolica 推导](../out/v37-reuse-model.txt)，仅作方向说明，不是性能验证。

## v36 · NVIDIA JPEG Hybrid 生产验收（2026-12-17）

v36 本身不是吞吐对照：当时 NVIDIA JPEG 生产接口每次调用仍独立加载模块和上下文；v37 已改为有界 primary-context 复用，见上节。以下只记录本机 RTX 5060、Windows x64 release 的正确性与验收范围，不把单次报告耗时当作加速结论。

- [CLI 验收](../out/v36-nvidia-jpeg-cli-final/results.json)：`examples/nvidia-jpeg.json` 在同一新进程中对 512×320 源 JPEG 输出 PNG 与软件重编码 JPEG。两者均报告 `backend=nvidia-jpeg`；PNG 方法含 `NVIDIA JPEG Hybrid (CUDA+CPU) decode`，JPEG 方法还含 `libvips software JPEG encode`。Pillow 独立读取相对源 JPEG 的 RGB：PNG MAE `0.021659`、最大差 3；JPEG MAE `0.453280`、最大差 3。`doctor --gpu` 报告 NVIDIA JPEG `available=true`、`decode: verified`、`encode: unsupported`。报告单任务 `execute_ms` 为 PNG 99 ms、JPEG 96 ms，排除预检与首次探测，仅作可审计单次记录。
- [真实照片验收](../out/v36-nvidia-jpeg-photos-final/results.json)：v35 准备语料中的 artistpoint、leopard、Shanghai 三张真实照片，各生成 2K/5K JPEG 与相同两份副本，组成两个目录（每目录 6 个 JPEG）。使用同生产工作流、2 文件 worker、4096 MiB，共 24 个分支（12 个 PNG、12 个软件重编码 JPEG）全部成功；所有输出报告后端为 `nvidia-jpeg` 且不含 Intel 标记。Pillow 独立全图比较相对准备语料 JPEG 的软件解码：PNG 输出最大 RGB MAE `0.633735`；libvips 输出 JPEG 最大 MAE `0.124775`。这些是 gross 颜色错误门禁，不代表等画质压缩效率。2K 逐任务 `execute_ms` 范围 PNG 182–229 ms、JPEG 78–157 ms；5K PNG 611–879 ms、JPEG 317–416 ms，计入了各分支的转换、编码与独立回读，worker 时间可重叠，不求和当墙钟，也不作为 Auto 软件路径性能结论。
- 复跑：`python -B scripts/nvidia_jpeg_acceptance.py --exe target/release/imag2.exe --out out/new-nvidia-cli`；真实照片：`python -B scripts/nvidia_jpeg_photos.py --exe target/release/imag2.exe --prepared out/v35-jpeg-photos-prepared-v2 --out out/new-nvidia-photos --workers 2 --memory-mb 4096`。输出目录必须新建；脚本记录并确认源/准备语料/可执行文件未改动，拒绝已有证据覆盖。

## v35 · JPEG 并行颜色转换与真实照片（2026-12-17）

Windows x64 release，JPEG full-range BT.601整数矩阵和UV 2×2盒式取整保持v34语义。[纯转换报告](../out/v35-jpeg-convert-release.json)包含目标分配/清零、线程启动/汇合，排除硬件、IO及计时外逐字节核对；每配置预热1次、交替顺序5轮，中位数如下。

| 尺寸 | 请求/实际worker | RGB→NV12 ms | NV12→RGB ms |
| --- | --- | ---: | ---: |
| 512×320 | 1/1 | 0.271 | 0.506 |
| 2048×1152 | 1/1 | 3.981 | 7.130 |
| 2048×1152 | 2/2 | 2.600 | 4.528 |
| 2048×1152 | 12/4 | 1.933 | 3.338 |
| 5120×2880 | 1/1 | 24.241 | 42.882 |
| 5120×2880 | 2/2 | 15.164 | 26.843 |
| 5120×2880 | 12/12 | 9.634 | 17.268 |

复跑：设置`IMAG2_JPEG_CONVERT_REPORT`为新JSON路径后，运行`cargo test --offline --release -p imag2-adapters --lib jpeg_full601_conversion_comparison -- --ignored --nocapture --test-threads=1`。小于1Mi像素保持串行；线程数包括调用线程，受行数及每worker至少512Ki像素限制，无额外整图副本。测试另外用非整带尺寸、饱和边界、伪随机RGB/任意NV12对照冻结标量公式。

真实照片取artistpoint、leopard、Shanghai三张不同原5K JXL，经软件libjxl导出后检查真实5120×2880尺寸，生成2K/5K干净RGB PNG及Pillow baseline420 Q88 JPEG，每张2份共6任务/批。所有源与EXE记录SHA-256；元数据剥离。Intel新旧及Auto软件每组3个新进程，三者顺序轮换，后端2线程、4096MiB，保留OS缓存，统计全部任务，不剔除首张。下表为每批**进程完整墙钟中位数**，含启动/预检/提交/退出，单位ms；引擎运行时间和逐项execute p50/p95另存[1/2worker报告](../out/v35-jpeg-photos-release-v2/results.json)及[4worker报告](../out/v35-jpeg-photos-release-w4/results.json)。

| 尺寸 | 文件worker | 任务 | v34 Intel ms | v35 Intel ms | v35 Auto软件 ms |
| --- | ---: | --- | ---: | ---: | ---: |
| 2048×1152 | 1 | PNG→JPEG | 1161.12 | 1153.70 | 467.01 |
| 2048×1152 | 1 | JPEG→PNG | 1326.56 | 1318.36 | 721.82 |
| 2048×1152 | 2 | PNG→JPEG | 1065.74 | 1017.02 | 293.93 |
| 2048×1152 | 2 | JPEG→PNG | 1130.82 | 1136.23 | 429.61 |
| 2048×1152 | 4 | PNG→JPEG | 1363.41 | 1382.19 | 221.76 |
| 2048×1152 | 4 | JPEG→PNG | 1433.62 | 1403.91 | 326.86 |
| 5120×2880 | 1 | PNG→JPEG | 4794.76 | 5186.33 | 2302.04 |
| 5120×2880 | 1 | JPEG→PNG | 5449.83 | 5344.85 | 3791.32 |
| 5120×2880 | 2 | PNG→JPEG | 2458.16 | 2463.58 | 1272.40 |
| 5120×2880 | 2 | JPEG→PNG | 2978.64 | 3240.02 | 2102.62 |
| 5120×2880 | 4 | PNG→JPEG | 2412.14 | 2747.23 | 823.75 |
| 5120×2880 | 4 | JPEG→PNG | 2810.17 | 2780.08 | 1316.64 |

共648任务成功，新旧Intel在版本/轮次/worker配置间所有输出文件逐字节哈希相同，源与EXE未变。Pillow独立抽样RGB MAE范围0.2611–3.6345，仅用于明显色彩错误门禁，不能作为等画质编码器比较。转换本身有收益，但整批墙钟没有稳定的普遍提速，部分配置回退；不根据这组结果改Auto。2K的Intel 4worker墙钟反而劣于2worker，与单槽idle池下并发冷会话开销相容，但本轮没有分阶段跟踪，不把原因当作已证明。单项执行有重叠，不能相加当墙钟。

复跑[脚本](../scripts/intel_jpeg_photos.py)：`python -B scripts/intel_jpeg_photos.py --baseline out/v35-base/imag2-v34.exe --current target/release/imag2.exe --prepared out/v35-jpeg-photos-prepared-v2 --out out/new-photo-comparison --workers 1 2 4 --rounds 3 --memory-mb 4096`。目录须新建。首次发现历史PNG名称含5K而真实只有2048×1152，尺寸门禁正确拒绝；另一次Pillow JPEG没有`n_frames`属性导致脚本失败，已按单帧兼容修正。失败目录保留，不纳入结果。

## v34 · Intel JPEG 会话复用（2026-12-17）

Windows x64 release，Intel oneVPL 硬件，后端2线程，单worker，2048 MiB，同一libvips All 8.19。每种尺寸/方向/版本启动3个新进程，每批7张同源合成RGB渐变，旧/新版交替先后；CPU Auto另作参照。执行热中位数来自各批第2–7张，共18个样本，使用微秒字段聚合。计时包含转换、编码和独立完整回读，排除规划、提交、进程启动/退出；各批完整墙钟、首张与逐张执行数字均保存在[报告](../out/v34-jpeg-session-release-verified/results.json)。

| 尺寸 | 任务 | v33 每次新会话 ms | v34 复用 ms | 旧/新 | Auto软件 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| 512×320 | PNG→JPEG Q88 | 394.540 | 13.460 | 29.31× | 9.165 |
| 512×320 | JPEG→PNG | 414.144 | 18.019 | 22.98× | 14.407 |
| 2048×1152 | PNG→JPEG Q88 | 442.152 | 46.895 | 9.43× | 26.521 |
| 2048×1152 | JPEG→PNG | 498.569 | 62.539 | 7.97× | 43.489 |

新旧硬件路径每个输出SHA-256一致、输入未变，共252个成功任务（含CPU参照）。这些是合成图的端到端执行耗时，不能当作纯编码硬件吞吐；不同JPEG软件编码器、色度插值和质量映射也不能直接等画质比较。主要结论是反复建立硬件会话的成本已大幅降低；这组样本仍适合Auto软件路线。首次探针可暖会话池，进程冷启动成本不能从热中位数推算。

复跑：`python -B scripts/intel_jpeg_sessions.py --baseline out/v34-base/imag2-v33.exe --current target/release/imag2.exe --out out/new-session-comparison`。输出必须为新目录；脚本用绝对路径让移动后的旧EXE与新EXE加载相同libvips，并记录可执行文件SHA-256。最初缺少显式libvips的失败证据保留在 `out/v34-jpeg-session-release/`，不纳入性能结果。专项会话测试另覆盖JPEG与AV1/HEVC 8/10位交替、原生解码失败后恢复、双worker变尺寸并发；不以测试耗时作为基准。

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
