# imag2 交接文档（HANDOFF）

## 2026-12-18 · v47 默认每任务 4 内部线程、签名打包与 GitHub 发布（已发布，当前）

用户要求「直接每个内部4线程，我自己再搞6worker就可以了。构建、打包、签名。」本轮把每任务默认 `backend_threads` 固定为 4，不再按 CPU/文件 worker 自动分摊；文件 worker 默认仍为 2，但 `--workers 6` 且不传 `--backend-threads` 时为 **6 文件 worker × 每任务 4 内部线程**，显式 CLI/桌面 `--backend-threads` 仍可 1..64。编码质量、内存估算、默认预算与文件 worker 默认值未改。

- **实现。** `crates/imag2-core/src/lib.rs` 的 `SchedulerConfig::default().backend_threads` 改 4 并删除 `recommended_threads`。CLI 的 `backend_threads` 改为带 `default_value_t = SchedulerConfig::default().backend_threads` 的非可选 usize，doctor 报告也取默认值，新增默认/显式 workers 单测。桌面启动不再用 CPU 自动覆盖 `Startup::default()` 的 4，帮助与设置说明同步；两个延迟示例改走默认。libvips 的线程数是进程级固定值，因此所有测试夹具中硬编码的 `VipsBackend::load(None, 2)` 统一取 `SchedulerConfig::default().backend_threads`（或 `threads` 变量）。未改生产编解码、内存预算公式或质量参数。
- **文档与脚本。** [参数](docs/PARAMETERS.md)、[大图指南](docs/LARGE-IMAGES.md)、[桌面说明](apps/desktop/README.md) 改默认 4 和显式覆盖说明；`scripts/package_release.py` 打包 README 新增 v47 条目，说明 `--workers 6` 不改变每任务默认 4、libvips 进程级固定与估算非硬上限。v47 修改的既有文本共 14 份另有 `out/v47-base/` 改前副本和卫生基线；测试夹具改动 13 份，最终卫生一并检查。
- **门禁与改动原因。** 最终 `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部通过（0 failed/0 ignored；含 adapter lib 201 passed、CLI/桌面默认4、硬件与集成套件）。先前回归只暴露测试夹具从2改到4时与 libvips 进程级已固定线程不一致（`scheduler backend_threads=4 differs...`/`libvips concurrency was fixed...`），已统一修复，不是生产回归。`python -B scripts/test_package_release.py` 5 tests OK；打包/验包脚本 `py_compile` 通过。卫生报告见 `out/v47-base/health-after.json`。
- **最终构建与签名。** `cargo build --release --offline -p imag2-cli -p imag2-desktop` 成功。在正常完整性暂存区 `C:\Users\Administrator\Documents\imag2-v47-release` 用本地 imag2 代码签名证书（SHA-1 `E2D8473C35B110440550199C5287E7E73D449BF4`）和 DigiCert 时间戳经 `signtool verify /pa /v` 验证两 EXE 无警告/错误，再回填 `target/release` 并设 Medium。最终 **CLI `imag2.exe` 9,156,336 B，SHA-256 `A303C090F804FAAF93C7EF66340CDAD2029CA6705D0118C0CF762A79F689F78E`**；**desktop `imag2-desktop.exe` 31,839,984 B，SHA-256 `9AD470A2EC99374B73F4B079936BB87DB021E3BF68E39ECD5B5A8322C42F23B3`**。`Get-AuthenticodeSignature` 两者 Valid；签名时间 `2026-12-18 09:31:21`。私钥不可导出；与 v44 相同，这是本机 CurrentUser 信任的本地自签名，不是公共 CA。
- **ZIP 与独立验包。** `out/release-v47/imag2-v47-windows-x64.zip`，**35,572,717 B、174 条目、SHA-256 `419d82a435c0355f14136082ac34994e242d11a3c698f1ead22ac8c3d52069cc`**，Medium；包含最终签名 EXE、更新 README 及 v46 等已有文档/运行库。在正常完整性独立目录 `C:\Users\Administrator\Documents\imag2-v47-release\verify` 解压验包 exit0：doctor、软件、NVIDIA、NVIDIA decode、Intel、Intel decode、桌面存活5秒全部通过；`out/release-v47/verification.json` 中 `software_succeeded=1`、`bytes=35572717`、`entries=174`，`doctor` 显示 libvips `concurrency=4 process-wide`、两家 JPEG `backend threads 4`；包内 EXE 哈希等于最终签名构建且 Authenticode Valid。[公钥证书](out/release-v47/imag2-v47-local-code-signing.cer) 1,114 B、SHA-256 `EF1504DA7DB82C3A075BE6D3CD6D9FC1CFFB5CB07C8EFF6E91B946C2D64A2125`。最终签名 CLI/桌面 `--help` 实测默认 `--backend-threads 4`，CLI `--workers` 默认仍为 2。
- **GitHub 发布。** 发布提交 `f577966785ed31a422bc32fb81cedf605bd4b3b2`（tree `53bf475be8e0e419cc6f865630d740d038664146`，328 个文件逐 blob 与本地已审 tree 一致）已推送 `main`，轻量标签 `v47` 指向同一提交；[v47 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v47) id `487295871` 于 `2026-12-18T02:22:57Z` 正式公开（非 draft、非 prerelease、latest）。ZIP 资产 id `898915673`（35,572,717 B）和证书资产 id `898932176`（1,114 B）的 GitHub 服务端 digest 与本地一致；匿名下载回读 `out/release-v47/online-download-check.zip` 及 `.cer` 大小、SHA-256 均一致。证据见[GitHub 发布记录](out/release-v47/github-release.json)与[发布源码核验](out/release-v47/release-source-verification.json)。Release 标签/资产保持在这个发布提交；之后只追加文档记录提交，不改资产或标签，v44 正式包未动。**重新 `cargo build` 会覆盖签名，不要在交付后重编。**

## 2026-12-18 · v46 严格 JXL 恢复方向独立内存准入（本地开发，未发布，当前）

v45 已打通 libjxl 内部线程，但严格恢复仍与编码共用 `像素数×96 + 源字节数×8 + 64MiB` 的保守准入，101.9MP 恢复要预约 9711.4MiB，实际提交峰值却约 2GiB；有限预算下仍只能容纳一个大图恢复任务。本轮只为恢复方向建立独立估算并让规划与执行同口径，编码、质量、effort、线程默认、schema、依赖和完整逐字节校验都未改。中文交接和 TODO 同轮更新，未开子智能体。

- **实现。** [jxl.rs](crates/imag2-adapters/src/jxl.rs) 用 `StrictWorkspace::{Encode,Restore}` 取代共用估算：编码仍为 `像素数×96 + JPEG源字节数×8 + 64MiB`，恢复改为 `像素数×32 + JXL源字节数×8 + 64MiB`，带 checked 溢出检查。`JxlBackend::estimate_memory` 按方向选估算；编码执行检查与恢复重构后的执行检查都用规划和执行的同一阶段、同一源字节数（8×JXL 源字节覆盖输入、完整重构 JPEG 和回读缓冲，不再额外加一份已解码 JPEG）。新增分离公式、溢出和 ignored 真 libjxl 恢复边界测试。
- **多图峰值。** [恢复脚本](scripts/jxl_restore_memory.py)、[摘要](scripts/jxl_restore_memory_summary.py)、[报告](out/v46-restore-memory/results.json)：7张不同真实照片（101.9MP progressive RGB 4:4:4 一张，14.7MP/2.36MP baseline RGB 4:2:0 各三张），每张1/8/12内部线程各3轮，共 **63次恢复全部逐字节等于原JPEG**，源图/生成JXL/CLI前后未变。101.9MP 原图JXL 41,745,098B、原JPEG 49,095,241B；提交峰值 1964.4–1980.4MiB，工作集760.0–762.5MiB；1/8/12内部线程墙钟中位 5.372/4.138/4.143s。新估恢复 **3492.1MiB**（旧9711.4），7张估算/实测最坏提交为1.76–2.29倍；编码估9767.5MiB不变。细表/边界见[基准](docs/BENCHMARKS.md)、[参数](docs/PARAMETERS.md)、[大图指南](docs/LARGE-IMAGES.md)。
- **有限预算和并发。** [验收脚本](scripts/jxl_restore_admission.py)、[摘要](scripts/jxl_restore_admission_summary.py)、[最终报告](out/v46-restore-admission-final/results.json)：冻结v45 CLI对101.9MP恢复在4096MiB下仍拒绝（9712MiB）；v46同预算显式或默认4096均可恢复（墙钟4.102/4.116s，平均约1.37核，工作集约762MiB，提交约1978/1980MiB，**调度预约3492.1MiB**），输出精确等于原JPEG。编码在4096MiB仍被拒（9768MiB），12288MiB下5.831s成功且JXL哈希仍为 `c4710f5f153a4b45e7f39b2e9efff38b9a189aa05ba8324b08ef12271c0f8240`，证明没有误改编码准入。两份字节相同的大图JXL、2文件worker×12内部线程、12288MiB，各3轮交替：旧v45只准入一项，墙钟中位 **8.126s**、1.37核、预约9711.4MiB、任务重叠约0.98；v46同时准入两项，**4.323s**、2.71核、预约6984.3MiB、重叠约1.96，约 **1.88×** 批次加速，工作集约762.7→1506.8MiB、提交约1979.9→3928.1MiB，全部输出逐字节正确。这是保守恢复估算修正带来的有限预算收益，不声称24核满载。
- **最终门禁与构建。** `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部通过（0 failed/0 ignored；adapter套件201 passed，先前jxl聚焦14 passed含native恢复边界）；最终 `cargo build --release --offline -p imag2-cli -p imag2-desktop` 完成。CLI **9,147,904 B**、SHA-256 `56e00c7fc8a855edc8c42ed4ff0cf25a44bb1db9b69ba62a6c52a3b13cfafae8`；desktop **31,832,064 B**、SHA-256 `2cc6556f5fcfd39026cc1f8e7446fd6d719e3e0f94a86ee2417e8d8c2652a592`。在上面最终构建上重新跑完整准入/并发验收（不是用预构建或v45数据代替），报告 `old_exe=22b6b999255c8dd26dff93252fa341d606f2f5c9143140b0a3a20c5af26a7e23`、`new_exe=56e00c7fc8a855edc8c42ed4ff0cf25a44bb1db9b69ba62a6c52a3b13cfafae8`，所有输出精确、源和EXE前后未变。
- **卫生/范围。** 改后6份既有文本（源码、HANDOFF、TODO、三份文档）与4份新增Python脚本分别做同范围 `texpolish health`，结果为0问题/0排除，报告 `out/v46-base/health-{before,after,added}.json`，脚本 `py_compile` 通过。只本地源码/测试/脚本/文档与候选构建，无打包/签名/推送/Release；既有正式v44签名副本未动，`target/release`候选未签名，未做真实桌面交互或Unix实机。后续仍需分阶段计时JPEG解析、系数编码、JPEG重构写出，再评流式/上游算法；本轮仅改恢复内存准入，不把估计当硬上限。

## 2026-12-18 · v45 严格 JPEG↔JXL 内部多线程与内存实测（本地开发，未发布，当前）

用户指出严格 JXL 重构耗内存大，仅增加文件并发会在有限预算下闲置 CPU，要求评估 libjxl 内部线程。本轮确认 v44 普通像素 JXL 已有 runner，但严格函数完全未设置 `SetParallelRunner`。先冻结源码、已签名 v44 CLI 和改前 9 文件卫生报告至 `out/v45-base/`，再接入生产，未改依赖/schema/质量/预算默认值。一个子智能体提取共享 runner，另一个只读复核；主会话负责严格路径、调用者、基准与集成。

- **实现。** `jxl/threads.rs` 从像素模块提取原 ThreadApi/Runner，严格 `jxl.rs::Api` 新增 encoder/decoder `SetParallelRunner`，JxlBackend 用独立 OnceLock 懒加载线程库，严格路径不依赖恰好0.13.0的像素结构 ABI。`encode_jpeg(jpeg,effort,limit,threads,cancel)`、`reconstruct_jpeg(jxl,limit,threads,cancel)` 透传 `limits.backend_threads`，覆盖压缩、临时文件完整重构校验、反向恢复，以及 `dng/writer.rs`、`dng/verify.rs` 的 JPEG 条带调用。每次调用独占 runner/context，声明顺序保证 context 先释放，decoder 借用的 output Vec 最后释放；1线程映射0 worker、2..64对应原生worker。缺线程库明确报错，不静默串行。Windows 仅主库同目录 runner；复核发现并修正 Unix 裸 soname 原本能由加载器找到主库、却被 canonicalize 限制的问题，裸名 runner 沿用系统搜索，显式路径仍只同目录（Unix未实机验证）。
- **正式性能证据。** [线程基准](scripts/jxl_threads_benchmark.py)、[摘要](scripts/jxl_threads_summary.py)、[68组报告](out/v45-threads-final/results.json)，共 **68 个 CLI 进程、158 个任务全部成功**。101.9MP 原图每组3轮，内部1/2/4/8/12/24线程完整压缩+重构校验墙钟中位数 **9.565/7.465/6.416/5.906/5.785/5.609s**，恢复 **5.303/4.655/4.281/4.163/4.065/4.067s**；18次恢复全部等于原JPEG SHA-256，所有线程的JXL仍为原v44 `c4710f5f153a4b45e7f39b2e9efff38b9a189aa05ba8324b08ef12271c0f8240`。1→24线程工作集峰值中位数约3280–3293MiB、提交6403→6477MiB，调度预约9767.5MiB未降低；24线程平均约2.20核，受库内串行JPEG解析/重构写出限制，不能宣称满24核。
- **有限预算结果与决定。** 同图缩为3840×5120 Q95 JPEG的四份字节相同副本，4096MiB、3轮；单项预约1892.8MiB，最多同时两项。w1/t1、w1/t8、w2/t2、w2/t4、w2/t8、w2/t12墙钟 **2.987/2.283/1.392/1.295/1.234/1.228s**，w4/t2/t4约1.401/1.288s，未越过预算两项限制。建议少量超大图8–12内部线程、多图在预算允许下2文件worker×8线程起步；保留原前端CPU/workers、上限12的自动建议，尊重显式1..64，不按单图把全局默认改24，不把RSS当提交内存削准入。细表/边界见[基准](docs/BENCHMARKS.md)、[参数](docs/PARAMETERS.md)、[大图指南](docs/LARGE-IMAGES.md)。
- **计时绑定。** 正式测量 CLI `7d6449149e5d106057bfddee70ea5492bc19b5b6de9516874e77beb952957c5d`；冻结签名 v44 `30bc4843bb55dd482942834247a9beb7aa713eae018e13aa707205fe00a13fe7`，参照设置1/12线程单次9.566/9.439s且均约1核，确认旧严格路径线程设置无效，单次不作为正式统计。原图/EXE前后哈希相同。测量后只补 Unix 裸名分支（Windows行为不变）并格式化，最终构建另做真实大图8/12线程冒烟，不将不同二进制的计时混称相同。最初脚本忘了给冻结EXE显式运行库，已修脚本，失败探针不计正式报告。
- **最终门禁与构建。** `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部通过，0 failed / 0 ignored，含新建并发1/2/4/12线程精确重构/失败隔离测试、原生runner数量检查、普通像素JXL、DNG和NVIDIA/Intel硬件回归。最终 `cargo build --release --offline -p imag2-cli -p imag2-desktop` 完成；因旧High构建的链接目标无法被Low覆盖，沿用已授权High上下文重链。CLI **9,147,904 B**、SHA-256 `22b6b999255c8dd26dff93252fa341d606f2f5c9143140b0a3a20c5af26a7e23`，desktop **31,832,064 B**、`4741c4749955aaedf81af53c872bf54ca81ea77745b60c545cb14f3a44e1efd0`。最终CLI的[4项真实大图冒烟](out/v45-final-smoke/results.json)全部成功：8/12线程完整压缩5.944/5.775s、恢复4.121/4.082s，JXL输出仍同v44，原JPEG精确恢复，源/EXE前后哈希不变。原有9文件按改前同范围与新增3文件分别做最终文本卫生检查，0问题/0排除，见 `out/v45-base/health-{before,after,added}.json`；两个Python脚本语法检查通过。未做真实桌面点击或Unix实机测试。
- **交付范围。** 仅本地源码/测试/脚本/文档与候选构建，无打包/签名/推送/Release。重新构建会覆盖target下签名，桌面既有v44签名副本和公开资产未动。此前Low令牌写目录问题仍是独立待办，本轮不改成强制UAC。未来继续优化应先分阶段测JPEG解析、系数编码和JPEG重构校验；流式内存与更多独立照片/effort/设备尚未验证，不直接削估计或移除完整重构校验。

## 2026-12-17 · v44 运行期写入拒绝诊断 · Low 启动令牌，不是编码或目录 ACL（当前）

用户反馈新版转换仍报 `io: 无法写入 …\图片\新建文件夹：拒绝访问。 (os error 5)`，临时路径为 `.imag2-*.jxl`。未开子智能体。检查目标目录、进程令牌并用同一 101.9MP 原图复现，确认问题在启动权限而非大图编解码、输出目录 ACL 或磁盘占用。

- **目录正常。** `C:\Users\Administrator\图片\新建文件夹` 无 Deny ACE，当前 Administrator 有继承的 FullControl；Defender Controlled Folder Access 关闭且无相关拦截事件。用 `runas /trustlevel:0x20000` 产生的普通权限限制令牌创建临时探针成功并删除，记录在[普通令牌写入探针](out/diagnose-write-v44/normal-token-write-result.txt)。
- **精确复现 Low 启动问题。** DSH 默认终端进程为 Low Mandatory Level（S-1-16-4096）。从该 Low 上下文运行最终 v44 `target/release/imag2.exe`（文件本身是签名 Medium），即使 `--max-pixels 120000000 --memory-mb 12288` 已通过，也在约 20ms 内、编码开始前的 `tempfile_in` 阶段以完全相同的 `io`/os error5 临时文件错误失败；文件完整性标签不会提升子进程令牌。见[Low 令牌报告](out/diagnose-write-v44/low-token-report.json)。
- **正常权限成功并已交付结果。** 同一签名 v44 包内 CLI 在普通限制令牌下实际转换了原图字节相同的副本，`examples/jpeg-to-jxl.json`、120MP/12288MiB、1 worker/2 后端线程，`succeeded`、backend `jxl`、libjxl 完整重构比对通过；输出 `C:\Users\Administrator\图片\新建文件夹\Machi 馬吉 - The Herta Swimsuit (1)_output.jxl`，**41,745,098 B、SHA-256 `c4710f5f153a4b45e7f39b2e9efff38b9a189aa05ba8324b08ef12271c0f8240`**。见[普通令牌成功报告](out/diagnose-write-v44/medium-token-report.json)和[诊断绑定](out/diagnose-write-v44/diagnosis.json)。
- **当前给用户的可运行副本。** 保持 GitHub 与本地正式 ZIP 原样，另把已验签 v44 解压至桌面正常目录 `C:\Users\Administrator\Desktop\imag2-v44-signed`；`imag2.exe`/`imag2-desktop.exe` 均为有效签名、普通 Medium 交付标签。用户应关闭旧窗口（桌面另有旧 v42 目录）后，从正常 Windows 文件管理器直接双击此新目录的 `imag2-desktop.exe`，不要经 DSH 的 Low 终端/文件打开入口启动。不要用 DSH 工具把该桌面副本拉回 Low 进程。
- **改进方向。** 现有 `output_error` 对所有 PermissionDenied 都提示“选择有写入权限的目录”，即使目录本身可写但进程只有 Low 令牌，提示会误导。应由 desktop/CLI 在启动或输出错误处检测 Low 完整性，明确告知从正常权限启动，或提供显式 UAC/正常权限重启；本轮只诊断并交付实际输出，未改生产源码/版本/包，避免把运行环境问题冒充编码修复。

## 2026-12-17 · v44 发布包高完整性重编、本机签名与 GitHub 资产替换（当前）

按用户追加要求核对构建权限并完成修正，未开子智能体。确认此前 v44 的 `target/release`、正式 ZIP 及低权限解压副本继承了 DSH 工作区的 Low 完整性标签，且两个自编 EXE 均无 Authenticode 签名；不是原图或编解码功能回退。本轮不改应用源码、依赖、默认值或 v44 标签，只重编、签名、重打包并以同一文件名替换已经授权的 Release 资产。

- **High 上下文重编。** 用 DSH `danger-full-access` 的 High Mandatory Level（S-1-16-12288，管理员组启用）进程，在项目目录执行 `cargo clean --release -p imag2-cli -p imag2-desktop` 和 `cargo build --release --offline -p imag2-cli -p imag2-desktop`，实际重新编译并链接 CLI/桌面，71 秒 exit 0。High 构建的未签名哈希保存在[发布绑定记录](out/release-v44-high/high-integrity-release.json)；这不是拿旧二进制只补签名。
- **正常完整性交付与本机签名。** 在 `C:\Users\Administrator\Documents\imag2-v44-high-release` 正常 Medium 完整性暂存区签名，再回填 `target/release` 并把两个 EXE 显式设为 Medium；签名前确认原始构建为 Low。生成专用于本项目的 RSA-3072/SHA-256、不可导出私钥的代码签名证书 `CN=imag2 Local Release Signing, O=imag2, C=CN`（SHA-1 指纹 `E2D8473C35B110440550199C5287E7E73D449BF4`，2026-12-17 至 2031-12-17），只在本机 CurrentUser Root 信任其公钥。用 Windows SDK `signtool` 以 `/fd SHA256 /tr http://timestamp.digicert.com /td SHA256` 签两个 EXE，并 `verify /pa /v`；均 `Valid`、有 DigiCert 时间戳、无警告/错误。私钥不进入仓库、包或日志；公钥在[证书](out/release-v44-high/imag2-local-code-signing.cer)及 Release。
- **最终本地资产。** 新 CLI 9,152,752 B，SHA-256 `30bc4843bb55dd482942834247a9beb7aa713eae018e13aa707205fe00a13fe7`；desktop 31,835,888 B，SHA-256 `473186bb76a77462b7c09c99d1f0e952fba49f10e476f5be35866bc73729693c`。两者和 ZIP 均为 Medium；`out/release-v44/imag2-v44-windows-x64.zip` 现为 **35,566,157 B、174 条目、SHA-256 `3798641f018e6b1bc23352fd0de5a42cf5713a979f505bf07b4f24b5982ede4a`**。以前 `acd706add4d0e56769a0b4929952e2b268a5cd1383983c4ba5202f9bc554d51f` 的 35,552,919 B Low/未签名包归档为[旧版 ZIP](out/release-v44/archive/imag2-v44-windows-x64.low-integrity-unsigned.zip)，旧 Release 元数据也保留在 `out/release-v44/archive/`，不冒充最终资产。
- **独立验包与真实图验收。** 在正常完整性独立目录解压新 ZIP：包内两个 EXE 与新签名构建逐字节相同、Authenticode `Valid`、Medium 标签；`doctor`、软件 sRGB PNG、NVIDIA/Intel HEIC Alpha 独立解码与透明值检查、桌面存活 5 秒全部通过，见[验包报告](out/release-v44-high/verification.json)。用包内新 CLI 再跑原 101.9MP JPEG 的全部 11 项：7 项准入按预期拒绝，JXL 重构及逐字节恢复、两家 6144×8192 AVIF 成功，输入与 EXE 前后未变，见[真实大图报告](out/release-v44-high/large-jpeg-results.json)。
- **GitHub 资产替换。** 保持原公开 [v44 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v44)（id `486551364`，仍非草稿/预发布）和原标签指向 `46c3904a74d1ce92c4c2df38980e44a079618cf6`。仅在验证新包上传成功后删除旧 ZIP 资产 `896343573`，把新 ZIP 资产 `896394904` 命名为原 `imag2-v44-windows-x64.zip`；另上传公钥 `imag2-v44-local-code-signing.cer`（资产 `896396626`，1,114 B，SHA-256 `ef1504da7db82c3a075be6d3cd6d9fc1cffb5cb07c8eff6e91b946c2d64a2125`）。Release 正文同步修订并记录旧/新校验值。匿名下载新 ZIP 与证书分别与本地逐字节一致；最终元数据、服务端 digest 和在线回读见[新发布记录](out/release-v44/github-release.json)及[替换绑定](out/release-v44-high/github-replacement.json)。源码/文档同步与远端核验见[此核验记录](out/release-v44-high/remote-source-verification.json)。
- **边界。** 这是本机专用自签名证书，不是公共 CA 或可信的云端构建证明；其他机器可能仍显示未知发布者或 SmartScreen 提示，只有本机 CurrentUser Root 已信任。只有两个 imag2 EXE 签名，第三方 DLL 与 ZIP 本身未签名。UAC 清单仍是 `asInvoker`，没有改成 `requireAdministrator`；High 是构建上下文，交付文件为 Medium，GUI 默认不会自动提权。以后重新 `cargo build` 会覆盖签名，发布前必须重新签名并重新打包；若要在所有用户机器上消除警告，需要公共信任的代码签名/可验证发布流水线。

## 2026-12-17 · v44 大图修复与发布 · 101.9MP JPEG 的预算提示与 Intel 大图 AV1 level（应用修复已发布；初版资产已由上节替换）

按用户要求独自调查 `Machi 馬吉 - The Herta Swimsuit (1).jpg` 在多条路径失败的问题，无子智能体。原图 49,095,241 B、8742×11656（101,896,752 像素）、8 位 progressive RGB JPEG、3144 B ICC，SHA-256 `2f85c5f8f15d5ce5280481c834a50356507d5dd63d0d3f5f95aade21f6dc644b`；Pillow 独立完整解码正常。基线源码及 CLI 在 `out/v44-base/`。未增加依赖、schema 或改变默认预算、路由、质量；完成 Windows x64 便携包、源码同步与公开 v44 Release。

- **分层根因。** 默认 100,000,000 像素先拦下 JXL 和两家 AVIF（包括先缩小的工作流）；提高到120MP后，JXL 又被保守内存估计约9768MiB大于4096MiB拦下。显式120MP/12288MiB后原尺寸严格重构成功，约9.75秒，反向恢复约5.19秒且SHA-256与原片完全相同。AVIF 原尺寸则两轴均超过当前256–8192偶数输出范围，需要显式缩小；这与输入预算独立。
- **发现并修复真正的后续错误。** 缩到6144×8192后 NVIDIA 成功；Intel 编码调用成功但独立 libheif/libaom 完整回读失败。合成NV12同尺寸可复现，FFmpeg/libaom精确原因：`Value 23 of seq_level_idx[0] is not yet defined`。oneVPL 自动选择未定义 level7.3，而5033万像素超过已定义Level6.x的35,651,584上限。[AV1 Annex A](https://raw.githubusercontent.com/AOMediaCodec/av1-spec/master/annex.a.levels.md)提供31（Maximum parameters）供超大静态图像使用。`hardware/stream.rs::intel_large_av1_level` 仅处理本地Intel AV1编码/显存转码输出、像素数大于35,651,584、受限Main单关键帧/general单operating point头且原level为20–23；先解析验证再仅改5个level位，保留tier与其余全部字节，再由mux生成一致av1C。`hardware/native.rs` 两个出口共用；小图直接跳过、NVIDIA/HEVC及外部输入不改，没有绕过完整回读。
- **可用性改进。** `SchedulerConfig::pixel_shortfall` 为libvips/JXL/引擎提供实际宽高、帧像素总数、当前上限、桌面设置与CLI `--max-pixels`入口；硬编尺寸报错给出源及处理后尺寸，提示资源预算不改变硬编范围。新增 `examples/nvidia-avif-8k.json`、`examples/intel-avif-8k.json`（明确sRGB转换、inside缩到8192方框、本图为6144×8192），加入发布清单。其他比例仍可能出现奇数边，按原准入拒绝，不自动裁切。原JPEG为progressive，不能走当前严格baseline420 JPEG硬解后端；本轮AVIF走软件JPEG/ICC/缩放→所选硬件AV1。
- **最终真实原图验收。** `python -B scripts/large_jpeg_acceptance.py 'Machi 馬吉 - The Herta Swimsuit (1).jpg' --out out/v44-large-jpeg-verified`：[结果](out/v44-large-jpeg-verified/results.json)全部11项符合预期（7项明确准入拒绝、4项成功），检查失败无成品、成功输出哈希、显式后端、源/EXE前后哈希。JXL **41,745,098 B**（比原JPEG小14.971%），还原 **49,095,241 B**且逐字节相同；NVIDIA/Intel AVIF分别 **3,418,953/4,656,120 B**，均6144×8192，生产独立全解码和Pillow再次全解码通过，执行约2639/2785ms。单轮耗时仅诊断，未做等画质或性能结论。初跑 `out/v44-large-jpeg-final/` 的Intel失败保留作历史，不冒充最终通过报告；合成失败流在 `out/v44-intel-large-before/`，修复后诊断在 `out/v44-intel-large-after/`。
- **回归与二进制。** 新增budget/尺寸/奇数边单测、level位唯一改变/20–23范围/损坏拒绝/幂等/av1C同步/小图不变单测，以及ignored `intel_large_portrait_avif_has_independent_full_decode`，合成50MP NV12/P010覆盖8/10位、主机输入硬编和D3D11 surface转码，两种都独立软件全解码。最终release双程序构建完成：CLI **9,144,832 B**，SHA-256 `a4dfded2bb1e067dd370e7843c5c05bceb45893bde56d8aa41e7035c18a049a0`；desktop **31,827,968 B**，SHA-256 `5d9a037690423b8337961fff760b6eaad391f44442da50f05942e332925c48f6`。最终 `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部通过，0 failed / 0 ignored；打包器5项单测通过。修改的17份文本按10份原范围前后检查及其余7份检查，0编码问题/0排除，报告在 `out/v44-diagnosis/health-{before,after,added}.json`。最终源码差异已对冻结基线自审；未做真实桌面点击。
- **v44 初版发布包与 GitHub（历史记录，资产已被上节替换）。** `python -B scripts/package_release.py --label v44 --output out/release-v44/imag2-v44-windows-x64.zip` 当时生成 **35,552,919 B、174 条目**、SHA-256 `acd706add4d0e56769a0b4929952e2b268a5cd1383983c4ba5202f9bc554d51f` 的包（后来确认是 Low 完整性且未签名）；随包新增 `docs/LARGE-IMAGES.md`、两家8K示例和更新的 README.txt v44 使用说明，不含 `out/`、`target/`、原图或实验数据。独立解压旧 `out/release-v44-final-verify/`：包内 CLI/desktop 与当时构建逐字节一致；doctor 识别 libvips 8.19.0、libjxl 0.13.0；软件 sRGB PNG 成功；NVIDIA/Intel HEIC Alpha 编码、独立完整解码与透明值检查通过；桌面前台存活5秒。包内旧 CLI 对真实101.9MP样张通过全部11项验收。旧证据见 [旧最终验包](out/release-v44-final-verify/verification.json)、[旧包内CLI真实图](out/release-v44-final-verify/large-jpeg/results.json) 和 [旧绑定汇总](out/release-v44/final-verification.json)；当前验证只认上节新签名资产。
- **GitHub 同步与公开下载。** 源码/测试/脚本/示例/文档共18文件（496新增/17删除）提交 `46c3904a74d1ce92c4c2df38980e44a079618cf6`（tree `abc2b34053871c06162c202e706e793a6f162c95`）推送 [imag2 main](https://github.com/hzq1991-a11y/imag2)，轻量标签 `v44` 指向该提交。公开 [v44 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v44)（id `486551364`，`2026-12-17T15:01:00Z`）已发布，资产为 `imag2-v44-windows-x64.zip`；GitHub 服务端 digest 与本地一致。匿名下载回读 `out/release-v44/online-download-check.zip` 大小与 SHA-256 完全一致；元数据见 [发布记录](out/release-v44/github-release.json) 与 [远端提交核验](out/release-v44/remote-source-verification.json)。发布后仅追加本文档和TODO的记录提交，不改 v44 标签、资产或程序。Git 传输在本机 schannel 报 `SEC_E_NO_CREDENTIALS`，改用 `-c http.sslBackend=openssl` 推成功；凭据只存在临时进程环境，未写入仓库、包或日志。
- **后续边界。** 使用方法与可复跑命令见[大图指南](docs/LARGE-IMAGES.md)。本轮不改变100MP/4096MiB默认，不削减尚无依据的JXL内存估计。若要让原尺寸AVIF硬编成功，需要另行实现标准网格/分块容器及多tile预算、ICC/变换与独立读取器契约；不能直接把8192常量调大。Maximum parameters也受外部读取器尺寸/资源能力限制。本机此驱动验证不能外推所有设备。软件高位深、GPU跨格式颜色转换等既有未完成项保持。

## 2026-12-17 · v42 正式发布 · Windows x64 便携包与源码推送（已发布）

按用户授权确认今日有益改动落盘并发布。相对公共 `main` 的 v32 快照，工作区保留了 v33–v42 的源码、回归测试、示例与可复跑脚本；v43 Wuffs 负结果仅保留在忽略的 `out/`，不进入源码提交或发布包。未开子智能体，未将 GitHub 凭据写入文件、命令产物或包内。

- **最终构建。** 从与 v42 验收相同的工作区使用 `cargo build --release --offline -p imag2-cli -p imag2-desktop` 编译。CLI **9,138,688 B**、SHA-256 `5a1ec47c0a7af073b0084f386e7534a478ce4453fd0853df8a1ea425b805fccf`；desktop **31,826,432 B**、SHA-256 `822dfe390fb0086a2584aa6fda73444f36108c124048e74d8f9f31e31804695b`。`cargo fmt --all --check`、严格离线全工作区 Clippy、含 ignored 的全量串行回归 **0 failed / 0 ignored** 已通过；README/HANDOFF/TODO/BENCHMARKS 与 v43 归档说明 UTF-8 卫生复检 0 问题。
- **发布包。** `python -B scripts/package_release.py --label v42 --output out/release-v42/imag2-v42-windows-x64.zip` 生成 **35,545,112 B、171 条目**的便携包，SHA-256 `4a68ef4243b9ba32b644ca38a4fe37d28638afe21f6a77077745966b0af82129`。发布说明补到 v42，`EXAMPLES` 补上已公开的 `nvidia-jpeg`，与 `intel-jpeg` 一并随包；未包含 `out/`、`target/`、DNG/RAW 样本或 v43 候选。打包器 5 项单测通过。
- **隔离验包。** `python -B scripts/verify_release.py out/release-v42/imag2-v42-windows-x64.zip out/release-v42-verify` 把 ZIP 解压到独立目录，逐字节核对包内 CLI/desktop 与最终构建相同；`doctor` 识别 libvips 8.19.0、libjxl 0.13.0，软件 sRGB 转换 1 项成功，NVIDIA 与 Intel HEIC Alpha 编码/独立完整解码及透明通道检查通过，桌面程序启动 5 秒保持运行。证据见 [验包报告](out/release-v42-verify/verification.json)。发布包未签名，以 ZIP SHA-256 校验。
- **GitHub。** 源码、测试、文档、示例和复跑脚本从实际落盘的 v33–v42 差异整理后以 **v33–v42 共 58 个文件变更、9,781 行新增/109 行删除**提交并推送到 [hzq1991-a11y/imag2](https://github.com/hzq1991-a11y/imag2) 的 `main`。最终功能发布提交 `76e7f7dd05eb687a29e0660d3df04348967d493a`（tree `829ed76a3e37cad514092b99e0e3d00d6af31a44`），推送后复核远端 main/tree 与本地提交一致；`v42` 标签指向同一提交。其后只追加文档记录提交保存实际校验元数据，不改运行代码、发布包或标签。公开 [v42 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v42)（id `486376772`，2026-12-17T13:00:22Z）仅 1 个正式版本、1 个资产 `imag2-v42-windows-x64.zip`；匿名从公开下载地址取回至 `out/release-v42/online-download-check.zip`，大小 35,545,112 B、SHA-256 与服务端 digest 及本地 ZIP 完全一致。`out/github-publish/github-release.json` 记录发布元数据；未上传任何草稿/实验归档或凭据。

## 2026-12-17 · v43 未合入实验 · google/wuffs PNG 解码候选负结果（未发布）

用户反馈 PNG 似乎是较慢格式，建议考虑 [google/wuffs](https://github.com/google/wuffs)。先核对能力边界：Wuffs v0.3.6（commit `b69ebf4606d8dbf2a67accf6ca2ce88434c5062a`）是内存安全的解码库，**没有 PNG 编码器**，因此不能直接加速 PNG 写出，也不是项目既有 libvips 格式支持以外的必要能力。未开子智能体，未改生产依赖、schema、路由、质量或输出；完整实现候选并完成同料 release 测量后，因所有实际走该候选的 PNG 输入对照都慢于基线，**决定不合入**。v43 候选不在后续 v42 发布包内；公开版本与发布记录见文首。

- **原型与边界。** 冻结 v42 源码/CLI 在 [out/v43-base](out/v43-base/)。候选仅在主执行路径尝试解码常规 RGB/RGBA PNG：Wuffs 解出紧致 RGB/RGBA，经 libvips memory import 交给现有输出、元数据策略与独立回读；其他颜色类型、畸形/不支持输入回到 libvips，`open`、预检、预览和编码器未改。Wuffs 的 canonical BGR/BGRA 输出在本机比请求 swizzle 更慢，未采用。被拒绝候选源码、许可证、C++/Rust FFI/构建改动与探针在 [v43 负结果归档](out/v43-wuffs-negative-experiment/README.md)，候选 CLI SHA-256 `f06c8d0ee63ecba4993f71a06f2b5ac9575c52054924a6cae193244171bbf09d`；归档不是最终程序。
- **字节一致的门票。** 初始输出像素相同但 PNG 哈希不同，定位为 libpng `pHYs` 2835 ppm 对导入 image 默认 1000 ppm；将源图 xres/yres 复制到导入 image 后，有效对照的全部输出与基线 SHA-256 相同并跨轮稳定。最初未修复的报告只作历史，不采用。结论不因哈希一致而改变：整文件读取、Wuffs 解码分配、libvips memory copy、现有输出/回读都需计入，libvips 集成路径已很快。
- **实测与拒绝依据。** 五份有效 release 聚焦探针共 **172** 个基线与候选任务（独立 CLI、单文件 worker、每轮交替换序；后端线程 2，另测 fast 线程 1），全部成功、每个样本候选/基线输出哈希一致。默认 PNG→PNG 2K/5K 的 `execute_us` 中位数 `180.89→185.28 ms`（+2.43%）、`1076.51→1118.37 ms`（+3.89%）；PNG fast `138.81→144.83 ms`（+4.33%）、`802.88→851.67 ms`（+6.08%）。极容易压缩的 2K RGB/RGBA 截图 fast 双线程 `24.86→31.04 ms`（+24.86%）、`24.82→34.97 ms`（+40.90%），单线程也回退约 21%/26%；RGBA/高细节大图约回退 2%–5%。未走 Wuffs 的 JPEG→PNG 参照约 ±0.5%，只是噪声。范围是所列 MSVC release、libvips 8.19、RGB/RGBA 常规输入与样本，不泛化为 Wuffs 普遍较慢。详表、口径与五份报告见 [基准](docs/BENCHMARKS.md) 与[归档汇总](out/v43-wuffs-negative-experiment/pilot/probe-summary.json)。
- **恢复与构建。** 所有候选编辑逐项撤回，`crates/` 与冻结 v42 基线逐文件 SHA-256 比较 **0 差异**；新增 Wuffs vendor、C++/Rust 模块与构建依赖均从生产源码移除，仅保留归档。恢复后 touch 确保 Cargo 实际重编译，按项目标准 `cargo build --release --offline -p imag2-cli -p imag2-desktop` 重建；CLI **9,138,688 B**、SHA-256 `5a1ec47c0a7af073b0084f386e7534a478ce4453fd0853df8a1ea425b805fccf`，desktop **31,826,432 B**、SHA-256 `822dfe390fb0086a2584aa6fda73444f36108c124048e74d8f9f31e31804695b`。大小与 v42 最终产物相同，但 SHA-256 不同；它们是相同源码的重新构建，不冒充冻结 v42 EXE；正式负结果只绑定归档候选与冻结 v42 基线。
- **最终门禁与影响。** `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings` 通过；恢复后全量 `cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 已通过，0 failed / 0 ignored（含 NVIDIA/Intel 硬件回归）。重建 CLI 对 `out/gui-acceptance/input.png` 的 PNG fast 冒烟输出与冻结 v42 同为 `e934ae571b2ae13345f74f99167cd125d20ed988922edb7d0c196886e024dcdd`，见 [冒烟报告](out/v43-final-smoke/restored.json)。已更新 [README](README.md)、[基准](docs/BENCHMARKS.md)、[TODO](docs/TODO.md) 与本交接；中文说明及归档说明 5 文件按同范围 `texpolish health` 复检，0 问题、0 排除，见 [卫生报告](out/v43-docs-health.json)。下一步若专攻 PNG 写出，应另选有独立端到端收益、许可证和压缩/metadata 契约的编码器实测，不能把仅有解码器的 Wuffs 当成 PNG 编码替代；本次不建议换默认。

## 2026-12-17 · v42 本机验收 · NVIDIA/Intel JPEG 色彩桥 AVX2 位精确加速（未发布）

本轮继续审查“充分利用 NVIDIA/Intel 编解码”的实际瓶颈。v41 的 GPU 表面直传只覆盖显式 Intel JPEG→JPEG 的正交几何；NVIDIA JPEG 全程没有硬件编码器，其解码后的全范围 BT.601 NV12→RGB8 仍由 CPU 完成，Intel 非直传路径及直传后的独立参考也使用同一转换，RGB→NV12 则是 Intel 硬编之前仍走 CPU 的入口。v37 分阶段记录中，5K NVIDIA JPEG 的 CPU `NV12→RGB8` 中位数约 27 ms；v35 已按偶数行带并行，但每 lane 仍是标量。v42 在这一共同瓶颈加入运行时分派的 AVX2 位精确实现。未开子智能体，未加依赖、ABI/schema 或路由变化，未改质量/舍入/默认 Auto；公开 Release 仍为 v32，未打包、推送或发布。冻结的 v41 源码与 CLI 在 [out/v42-base](out/v42-base/)，旧 CLI SHA-256 `d18bbf3fef4bc1ade0c6ebdae81281a7f7ff426ba13305f7250d6417a350830d`。

- **实现与回退。** [hardware/jpeg_native/color.rs](crates/imag2-adapters/src/hardware/jpeg_native/color.rs) 对 `pack`/`unpack` 增加 x86_64 AVX2 路径：NV12→RGB8 每 8 像素保留原 `91881/22554/46802/116130` 系数、符号、加 32768 后算术右移及 clamp；RGB8→NV12 保留原 Y 权重和 2×2 求和的 UV 系数、加 131072 后右移及 clamp。AVX2 一次处理 8 个 RGB 像素（UV 四组）并用打包/字节重排写回，未使用近似浮点或饱和算术替代中间整数计算。`is_x86_feature_detected!("avx2")` 通过后才执行目标特性代码，无 AVX2 或非 x86_64 保持原标量，未改线程带划分、预算、取消及公开 API。测试构建支持 `IMAG2_JPEG_COLOR_FORCE_SCALAR=1` 作同二进制标量对照，该环境分支由 `cfg(test)` 排除，生产 CLI 不读取它。没有新版本串或显式用户开关。
- **位精确与回归。** 既有 `full601_bands_are_byte_identical_to_frozen_scalar_at_edges_and_random_values` 对 16×16、18×22、1030×1034、2050×1026 的纯色/随机 RGB 与任意含钳位 NV12，在线程请求 0/1/2/7/`usize::MAX` 下逐字节比较冻结标量；新增 AVX2 后全部通过。最终 `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings` 和 `cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部通过，0 failed / 0 ignored，含全部 NVIDIA/Intel 硬件回归。最终 `cargo build --offline --release -p imag2-cli -p imag2-desktop` 成功；CLI 9,138,688 B、SHA-256 `94a1b1b404cedf4cb37fb594b4314d80361241074e4664fde316d5e3a26e1d64`，desktop 31,826,432 B、SHA-256 `925359c14ac8acd238aacc9cbf075872dc5932701017b4919e60e65aa15619e8`。未做桌面真实窗口点击。
- **纯转换实测。** 最终 release 单元测试二进制用强制标量对照 AVX2，记录 [标量](out/v42-jpeg-color-scalar-final.json) 与 [AVX2](out/v42-jpeg-color-avx2-final.json)；报告确认 `avx2_feature_detected=true`、后端分别为 `scalar`/`avx2`，所有输出字节相等。每尺寸各模式预热 1 次、交替 5 轮，中位数含目标分配/清零与线程 spawn/join，不含原生编解码、文件 IO 或比较：5K 单线程 RGB→NV12 `24.366→14.946 ms`（1.63×）、NV12→RGB `41.938→15.501 ms`（2.71×）；5K 两线程 `14.845→9.252 ms`（1.60×）、`25.897→12.661 ms`（2.05×）。2K 单线程为 `3.958→2.405 ms`（1.65×）、`6.950→2.462 ms`（2.82×），两线程 `2.479→1.730 ms`（1.43×）、`4.379→2.116 ms`（2.07×）。线程更多时内存带宽/调度占比增大，5K 请求 12 线程仍有 `1.18×/1.33×`；不把纯转换倍率外推为整任务倍率，也不把这些收益与 v41 几何收益相加。
- **完整生产验收。** [jpeg_production_benchmark.py](scripts/jpeg_production_benchmark.py) 以冻结 v41 CLI 为基线、最终 v42 CLI 为当前版，对比既有 NVIDIA/Intel 显式路由和 Auto 软件参照：三张真实照片、2K/5K、每尺寸 6 个合规 JPEG、目标 PNG fast 或 Q88 软件 JPEG、1/2 文件 worker、后端 2 线程、4096 MiB、5 轮。最终 [五轮报告](out/v42-jpeg-production-release-5rounds/results.json) **1200/1200 成功**，输入/EXE 哈希前后不变，`nvidia_baseline_current_byte_equal=true`、`intel_baseline_current_byte_equal=true`，每个构建跨轮输出稳定。同轮 Auto 软件仍在八组按墙钟更快，显式硬件保持 opt-in，不据本轮改默认。八个 NVIDIA 组墙钟改善 `1.0094–1.0928×`，八个 Intel 组 `1.0028–1.0542×`；逐任务执行中位数除两组 PNG 双 worker 约 `0.993–0.995×` 的小幅倒挂外均高于旧版。增益在 CPU 交接占比更高的 5K JPEG 软件重编码最清楚：NVIDIA 5K JPEG 的 w1/w2 墙钟 `1.057×/1.093×`、执行中位数 `1.096×/1.063×`，Intel 同一目标的 w1/w2 墙钟 `1.042×/1.054×`、执行中位数 `1.044×/1.096×`。PNG 目标多数变化约 0–2%，可能是小收益或噪声；这是端到端实测的有限改善，不能泛化到所有任务。三张照片、所列尺寸/配置之外不保证。先跑的三轮诊断 [报告](out/v42-jpeg-production-release-final/results.json) 虽 720/720 成功且字节相等，但记录到偶发数百至千毫秒级主机停顿，末组被异常放大；保留作历史，正式数字只用更稳定的五轮复验，不挑单组删除异常。
- **路径含义与下一步。** NVIDIA 仍为 Hybrid/CUDA+CPU 解码→软件输出，本轮只使必经的 CPU 色彩交接更快；Intel 的显式直传仍绕过编码前 RGB 往返，本轮加速其余 CPU 路径与该路线完成后的参考解包，没有把 CPU 转换改称 GPU shader。pack 的完整收益在非直传的 RGB→NV12 硬编入口，纯转换表已测；本次生产脚本的 Intel Q88 身份 JPEG 直接 surface 硬编不走该 pack，不应把 Intel 端到端增益误归给它。未来真正的新硬件能力仍是将解码显存帧上的范围/矩阵/采样转换直接交给 AVIF/HEVC 硬编，需独立颜色/格式契约；GPU 缩放、高位深中间帧、独立 decoder/encoder 偏好和跨厂商组合仍未实现。已更新 [README](README.md)、[基准](docs/BENCHMARKS.md)、[SDK直连](docs/GPU-DIRECT.md)、[参数](docs/PARAMETERS.md)、[TODO](docs/TODO.md) 与本交接，中文说明按同范围 `texpolish health` 复检。

## 2026-12-17 · v41 本机验收 · Intel JPEG 方向/正交操作走 oneVPL 表面直传（未发布）

本轮继续按 NVIDIA/Intel 硬件编解码与硬解软编的主线推进。v39 只覆盖零操作、恒等 EXIF 的 Intel JPEG→JPEG；带手机方向标签、裁剪、旋转或翻转的常见照片仍退回解码 NV12→CPU RGB→CPU `pack`→上传硬编。v41 将这些**偶数对齐的正交几何操作放到同一 oneVPL 会话的 D3D11 VPP**，直接把处理后的显存 NV12 surface 送入 JPEG 硬编，填上这部分解码表面直传的缺口。未开子智能体，未加依赖，未改 schema、Auto、质量参数或 NVIDIA 路由；公开 Release 仍为 v32，未打包、推送或发布。冻结的 v39 源码和基线 CLI 保存在 [out/v41-base](out/v41-base/)，CLI SHA-256 `506129e768103b60d8a54f1540b4a5b7ac6674e2658d19f19cc9593662d95ea1`。

- **生产路由。** [hardware/jpeg.rs](crates/imag2-adapters/src/hardware/jpeg.rs) 仅对显式 Intel、JPEG 源→JPEG 目标、通过既有严格基线 JPEG 准入的源启用。先按 EXIF 方向映射到与 `image` 应用顺序一致的旋转/翻转，再接用户 `operations`；[hardware/yuv.rs](crates/imag2-adapters/src/hardware/yuv.rs) 的新 `Region::plan_pixels(size, operations)` 只接受宽高 2–8192 偶数、裁剪偶对齐的 90/180/270 旋转与水平/垂直翻转，并要求最终几何与既有 libvips 计划一致。它复用 HEIF 已验收的表面几何规则，JPEG full-range BT.601 与 HEIF limited BT.709 不混用。缩放、调色、非正交操作、奇对齐结果、其他目标/源/厂商仍走原路径；显式 Intel 失败不回退，Auto 的普通 JPEG 继续软件，NVIDIA JPEG 仍硬解后由目标软件编码。
- **原生直传。** [native/intel.cpp](crates/imag2-adapters/native/intel.cpp) 保留 v39 的 `imag2_vpl_jpeg_transcode` 入口及其身份行为，新增区域入口供 Rust 封装调用。每图独占会话先严格解码一帧；非恒等几何用同会话 D3D11 VPP 完成旋转/镜像与偶对齐裁剪，编码 `FrameInfo` 采用最终 surface 的宽高，再同步编码。编码后只回读**实际供给编码器的原始或 VPP 处理后的 NV12**作为参考，不回传原未变换帧。原始入口 ABI 未改，新增的是独立原生入口；仍逐图关闭组件、失败清理整个会话，成功关闭组件后归还，内存/码流/像素/取消/无覆盖边界沿用。
- **独立验证。** [hardware/jpeg_native.rs](crates/imag2-adapters/src/hardware/jpeg_native.rs) 新增 `transcode_rgb8_region`，有界接收 JPEG 与处理后参考 NV12，校验实际写入长度；[hardware/jpeg.rs](crates/imag2-adapters/src/hardware/jpeg.rs) 将参考按 full-range BT.601 解为 RGB，用 `image` 完整重开输出并比较尺寸/全图 MAE，报告方法区分原身份 `direct D3D11 NV12 surface` 与新增 `cropped/rotated/mirrored by oneVPL VPP`。版本串升为 `oneVPL JPEG HW baseline420 full-range BT.601 v4`。身份路径仍逐字节不变；带几何的结果有意不同于旧 CPU-RGB 路径，不称作无损或同码率画质。
- **实机回归。** [intel_jpeg.rs](crates/imag2-app/tests/intel_jpeg.rs) 的实机用例覆盖全部 8 种 EXIF 方向、纯偶对齐裁剪、方向加裁剪/旋转/翻转的显式链、最终尺寸与 `image` 参考 MAE、报告直传标记、源字节不变，以及含灰度操作的混合链回退旧 RGB 硬解/编码；[jpeg.rs](crates/imag2-adapters/src/hardware/jpeg.rs) 单测锁定 8 种方向到操作的顺序，`yuv.rs` 原有几何表回归继续通过。最终 `cargo fmt --all`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部通过，0 failed / 0 ignored（含 NVIDIA/Intel 全部实机用例）。最终 `cargo build --offline --release -p imag2-cli -p imag2-desktop` 成功；CLI 9,131,008 B、SHA-256 `d18bbf3fef4bc1ade0c6ebdae81281a7f7ff426ba13305f7250d6417a350830d`，desktop 31,819,264 B、SHA-256 `615aac752391a73226f3c11b5d8524f1e73881cdb332e245117e6cd41296867f`。未做桌面真实窗口点击。
- **最终 release 对照。** [intel_jpeg_vpp_benchmark.py](scripts/intel_jpeg_vpp_benchmark.py) 用冻结 v41-base CLI 和最终 v41 CLI，对三张 v35 真实照片准备语料、2K/5K、每尺寸两份，分别测恒等对照、仅 EXIF=6、EXIF=6 加显式偶裁剪/旋转/翻转，显式 Intel JPEG Q95、1/2 worker、三轮；[最终报告](out/v41-intel-jpeg-vpp-release-final/results.json) **432/432 成功**，输入与两 EXE 哈希前后不变，每构建/组跨轮字节稳定，恒等对照旧新输出逐字节相同。八个带几何组逐任务热执行和改善 **1.044–1.612×**；完整墙钟七组为 `1.036–1.376×`，余下一组 2K 双 worker 组合为 `0.988×`，混合而非普遍保证。5K 四组墙钟 **1.237–1.376×**、执行和 **1.384–1.612×**；2K w1 墙钟 `1.036×/1.054×`，2K w2 `1.062×/0.988×`，小尺寸/多 worker 仍受调度噪声影响。恒等对照墙钟 `0.993–1.018×`、执行和 `0.954–0.998×` 属未改路径波动，不作为收益；不改 Auto。Pillow 独立参考 MAE 小幅下降（2K 约 `1.019→1.008`/`1.063→1.056`，5K `0.523→0.510`/`0.480→0.466`），仍是 Q95 有损重编码，不是等画质或主观结论。先跑的 `out/v41-intel-jpeg-vpp-release` 是非最终二进制历史，不采用其数字；正式数字只认最终报告与 `d18b…` CLI。
- **边界与继续方向。** 新直传只适用于 Intel JPEG→JPEG 且全部方向/操作为已验证的正交偶对齐几何；仍是显式选择，不表示超过 Auto。NVIDIA 无 JPEG 硬编，已有硬解到 CPU RGB 后软件输出保持不变；v40 的硬件 JPEG→RGB→AVIF/HEVC 负结果仍有效。下一步若要为 NVIDIA/Intel 的 AVIF/HEVC 转换减负，重点应是相同显存帧内完成必要的范围/矩阵/采样转换并直接交目标编码器，再单独验证颜色契约；而不是再加一次硬解或简单把 `backend` 拆成两半。GPU 缩放、高位深中间帧、独立 decoder/encoder 偏好与跨厂商组合仍未实现。已更新 [README](README.md)、[基准](docs/BENCHMARKS.md)、[SDK 直连](docs/GPU-DIRECT.md)、[参数](docs/PARAMETERS.md)、[TODO](docs/TODO.md) 与本交接；中文说明按同范围 `texpolish health` 复检。

## 2026-12-17 · v40 未合入实验 · 硬件 JPEG 解码接 AVIF/HEIC 硬编的负结果

本轮按“继续推进、继续考虑 NVIDIA/Intel 编解码能力”的要求，先实现并完整测量了一个候选：把严格 baseline JPEG 先交给同厂商硬件 JPEG 解码，再走现有 AVIF/HEIC 硬编。候选全部回归通过，但完整 release 对照显示它对既有的显式硬件路径几乎全是回退，也会改变当前由目标编码器选出的 GPU 软件 JPEG 输入路径；因此**没有合入 v40**。最终把 5 个修改源码/测试逐文件恢复为 v39 基线（SHA-256 与冻结副本相同），未保留新依赖、工作流字段或行为变化；不把实验分支当成已交付优化。未开子智能体，未打包、推送或发布。

- **候选与归档。** 原型让 `Gpu` 与两个 JPEG 后端共享实例，准入门槛沿用严格 baseline420、完整解析、偶尺寸16–8192、内存/取消和 Strip+Unmanaged/ICC 检查；仅无显式 libvips loader 的匹配 JPEG 使用同厂商硬件 JPEG 解码得到 RGB，再交由目标 AVIF/HEIC 硬编。非严格 JPEG 保留原软件输入，显式硬件失败不回退；没有实现 GPU 跨范围/矩阵转换或解码 surface 直接进 AVIF/HEVC 编码器。被拒绝的候选源码、测试与 CLI 可重建，存于 [out/v40-negative-experiment](out/v40-negative-experiment/)（候选 CLI SHA-256 `e1ce9181df4fc76a94f931c67e273b17fd9d13d852fba8dffdc92c5f48b1ca0e`），不是最终程序。最终 `target/release/imag2.exe` 从恢复后的 v39 源码强制重新编译，9,126,400 B、SHA-256 `506129e768103b60d8a54f1540b4a5b7ac6674e2658d19f19cc9593662d95ea1`；desktop 31,814,144 B、SHA-256 `5fc0bba1483a90d95b4fe5e8363fe756898e8016129abf430d6d6b8c1cb6b0ab`。恢复源时间戳较旧时 cargo 一度复用了候选产物，已清理/touch 并看到四个包实际重新 Compiling；不把旧候选哈希冒充最终构建。
- **release 负结果。** [正式实验报告](out/v40-jpeg-hw-release/results.json) 以冻结 v39 `out/v40-base/imag2-v39.exe`（`24583fe251df48fd29942b94e6d51343b841201dc7114afab5004f31aa42c6e2`）为基线、候选 CLI 为当前版：三照片准备语料 ×2K/5K × AVIF/HEIC ×1/2 worker × NVIDIA/Intel ×3轮，共 **576/576** 成功，源/可执行文件前后哈希未变。对墙钟和逐任务热执行中位数，**15/16 组均慢于原有“软件 JPEG 解码 → 目标硬编”**；完整墙钟倍率范围 `0.847–1.126×`，唯一超过1的是 5K Intel HEIC 双 worker `1.126×`（热执行 `1.057×`）；其余为 `0.847–0.987×`。NVIDIA 八组 `0.861–0.983×`，Intel 除该组外 `0.847–0.987×`；热执行总范围 `0.859–1.057×`。2K 全部低于1，单轮曾出现的个别正向子组未在正式三轮复现，不能挑来宣称普遍提速。详表见 [基准](docs/BENCHMARKS.md)。
- **证据可信度与原因边界。** AVIF 的 288 个 Pillow 全图颜色样本全部过 MAE≤12 门禁，总范围 `1.182–1.539`、最大像素差31；HEIC 由生产独立 libheif/libde265 完整解码验收。实验脚本初版把包装记录与哈希表直接比较，导致原始报告内嵌 `byte_stability` 全为 false；[修正审计](out/v40-jpeg-hw-release/stability-corrected.json) 从每轮 `output_hashes` 直接重算，16组内每个构建的三轮均逐字节稳定、旧/新有意不同，只有该派生字段 supersedes 原报告的 `byte_stability`；原始计时未改。两厂商的硬件 JPEG 解码都要在编码前输出/转换 RGB，而原 libvips 软件解码与目标转换已很快；AVIF/HEIC 压缩阶段占主导，加一次硬件解码与交接反而是额外成本。这是与结果一致的机制解释，本轮未加细阶段计时，不冒充已逐阶段归因。
- **最终恢复门禁。** 恢复后强制重编译，`cargo fmt --all --check` 与 `cargo clippy --offline --workspace --all-targets -- -D warnings` 通过；重编译后的 debug 产物执行 `cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部 suite exit 0、**0 failed / 0 ignored**，含两厂商硬件回归。最终 release 双程序哈希来自重编译后的实际文件并已再次与实际文件核对；本轮修改的 README/HANDOFF/TODO/BENCHMARKS/GPU-DIRECT 以 `texpolish health` 做同范围 UTF-8 卫生复检（结果见最终回报）。源码差异仅这五份说明文档，运行时代码/测试与冻结 v39 逐字节相同。
- **后续边界。** 下一位继续者不要仅凭“同厂商就更快”重新接线：真正可能改变结论的是把 JPEG 解码结果的颜色空间/范围/采样在显存中转换并直接送入 AVIF/HEVC 编码器，避免 CPU RGB 往返；它需要独立颜色、surface 格式和跨组件会话契约及实测。当前 v39 的身份像素 Intel JPEG→JPEG D3D11 NV12 直传保留；硬解软编矩阵也保持。v39 的正式基准与 `24583…` CLI 属于上一轮冻结二进制；本轮最终 `5061…` 是相同源码的重新构建，不能说是逐字节相同的发布件，正式本轮实验数据只绑定归档候选与冻结基线。

## 2026-12-17 · v39 本机验收 · Intel JPEG 解码 D3D11 NV12 直传同会话硬编（未发布）

本轮继续推进增强软件：在已实测吞吐和硬解软编矩阵里，选了一个无需新依赖、可验证的性能/保真点。未开子智能体，未改 Auto、质量参数、RGB 转换或跨厂商路由；公开 Release 仍为 v32，未打包、推送或发布。修改前完整源码/EXE 留在 [out/v39-base](out/v39-base/)（含 v38 CLI/桌面）。

- **实现范围。** [hardware/jpeg.rs](crates/imag2-adapters/src/hardware/jpeg.rs) 仅在显式 Intel、目标 JPEG、源经既有严格 JPEG 解析、`operations` 为空、EXIF `Orientation::NoTransforms` 时从 `execute()` 选择直传；其他目标、像素操作、非恒等方向、PNG/任意像素源仍走原 RGB 路线，显式硬件失败不回退，Auto 与 Q/background 等输出参数未变。该路线把解码得到的 D3D11 NV12 `Surface` 直接送入同一 oneVPL 会话的 JPEG 硬编，省去编码前的 CPU NV12→RGB `unpack`、RGB→NV12 `pack` 和 NV12 上传；没有改变严格 baseline8 4:2:0 单图/偶尺寸16–8192、Strip+Unmanaged、内存/像素/码流/取消检查。`intel-jpeg` 版本串升为 v3，状态文字说明身份 JPEG→JPEG 直传、其他路线仍 RGB。
- **原生与独立验证。** [native/intel.cpp](crates/imag2-adapters/native/intel.cpp) 新增 `imag2_vpl_jpeg_transcode(width,height,quality,input,input_len,output,capacity,reference,reference_capacity,written,error,error_cap)`：同会话 DecodeHeader/Init、同步并核对只有一帧，同会话编码器 `IN_VIDEO_MEMORY` 接收 `decoded.frame`，精确检查 effective 参数、同步编码、验证偏移/JPEG 起止；随后才 `decoded.transfer(nullptr,reference)` 取回原始可见 NV12，失败销毁整个会话、成功关闭两组件后才归还。此检查参考仍需主机回读，不宣称零回读。 [hardware/jpeg_native.rs](crates/imag2-adapters/src/hardware/jpeg_native.rs) 新增 `transcode_rgb8`：有界未初始化缓冲同时承接 JPEG 与 NV12，成功校验写入长度后用已初始化前缀建立 Vec；`hardware/jpeg.rs` 用既有 full601 `color::unpack` 解参考 RGB、`image` 完整重开输出、尺寸/全图 MAE 记录，方法串明确 `direct D3D11 NV12 surface`、`no host RGB conversion or NV12 re-upload`、`hardware-decoded NV12 unpacked in Rust`。没有新依赖，原有 ABI 未改（只新增内部 C ABI 入口）。
- **实机回归。** [jpeg_session_tests.rs](crates/imag2-adapters/src/hardware/jpeg_session_tests.rs) 的 ignored `intel_jpeg_transcodes_without_rgb_roundtrip` 检查原生长度/marker/独立解码、解码参考 NV12 长度、解码器头失败后下一次输出与参考逐字节恢复；[intel_jpeg.rs](crates/imag2-app/tests/intel_jpeg.rs) 的 ignored `intel_jpeg_direct_transcode_is_identity_only_and_keeps_geometry` 检查完整应用报告直传方法、尺寸/MAE、源字节不变、带 EXIF Orientation=6 的源自动走旧硬解→RGB→硬编且输出320×512。全工作区含 ignored 串行回归通过。未做桌面真实窗口点击。
- **最终 release 对照。** [v39-direct-benchmark-final/results.json](out/v39-direct-benchmark-final/results.json) 用冻结 v38 `out/v39-base/imag2-v38.exe`（SHA-256 `613d943d7151733de468912619deceb62ae21a1ba368b220c3670cf7ddfadede`）为旧版、最终 v39 CLI 为当前版，三照片×2K/5K×PNG/Q88 JPEG×1/2 worker×3轮×五路共 **720/720** 成功，语料/EXE前后哈希未变，每个构建各批次输出字节稳定。Intel 旧/新输出**有意不同**，报告 `intel_baseline_current_byte_equal=false`，不能沿用 v38 的旧新逐字节相等要求。[jpeg_production_benchmark.py](scripts/jpeg_production_benchmark.py) 新增 `--allow-intel-byte-change` 仅用于这种有意改变像素管线；默认仍严格相等。报告记录最终 CLI SHA-256 `24583fe251df48fd29942b94e6d51343b841201dc7114afab5004f31aa42c6e2`。
- **性能/颜色证据。** 四组 Intel JPEG 热执行中位数：2K w1 `54.17→42.65 ms`（-21.3%），w2 `57.32→47.22 ms`（-17.6%）；5K w1 `246.72→180.19 ms`（-27.0%），w2 `254.61→191.27 ms`（-24.9%）。对应完整墙钟 `917.47→846.66 ms`（1.084×）、`952.43→932.73 ms`（1.021×）、`2155.68→1779.12 ms`（1.212×）、`1681.77→1445.94 ms`（1.163×）；2K w2 的 2.1% 接近噪声，不夸大。未改 PNG 路径 Intel 热执行约 −2.0% 到 +2.2%、墙钟0.992–1.014×，同一轮未改 NVIDIA 两版墙钟也有最高约5.4%波动，故不宣称 PNG 收益。Pillow 相对源软件解码 RGB MAE：2K 平均 `0.05909→0.01048`、最大 `0.11616→0.01569`；5K 平均 `0.04024→0.00902`、最大 `0.07192→0.01161`。直传避免 RGB 往返再量化，保真度更高、字节有意不同于旧路；这是颜色/保真指标，不是同码率/主观画质结论。Auto 软件八组完整墙钟仍全部更快（如5K JPEG双worker `566.82 ms` 对 Intel `1445.94 ms`），普通 Auto 维持软件。首轮被旧字节相等断言中止的 `out/v39-direct-benchmark` 与非最终 CLI 的完整 `out/v39-direct-benchmark-v2` 仅留作历史，不计正式数字。
- **门禁与交付。** `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部通过，0 failed / 0 ignored。最终 `cargo build --offline --release -p imag2-cli -p imag2-desktop` 成功；CLI 9,126,400 B、SHA-256 `24583fe251df48fd29942b94e6d51343b841201dc7114afab5004f31aa42c6e2`；desktop 31,814,144 B、SHA-256 `28d7176927c0d9cadc2b58db55b393513b673eb0f738abd0fa00acb613431274`。正式基准仅用该最终 CLI。已更新 [README](README.md)、[基准](docs/BENCHMARKS.md)、[SDK直连](docs/GPU-DIRECT.md)、[参数](docs/PARAMETERS.md)、[TODO](docs/TODO.md) 与本交接，中文文档按同范围 `texpolish health` 复检。
- **边界/后续。** 只新增身份像素 JPEG→JPEG 的 D3D11 表面直传，不改其他格式、软编目标、旋转/裁剪/缩放/调色、跨厂商或独立 decoder/encoder 偏好；原始 NV12 仍回读作独立质量参考，不宣称全 GPU 图像处理或零复制端到端。JPEG→PNG 已走硬解到 RGB+软件编码，其他厂商/HEVC/AV1 的后续重大方向仍是独立选码器与显式跨厂商组合（另立格式/颜色/预算/质量契约），或 GPU 缩放/高位深中间帧；不再无依据扩会话池。后续压该直传路径应先测原生解码/编码、回读、Rust unpack 与独立重开各自占比，不用单一中位数外推通用保证。

## 2026-12-17 · v38 本机验收 · Intel 有界多槽会话、按需初始化输出与 JPEG 文件名别名（未发布）

本轮继续 NVIDIA/Intel 硬件编解码管线的性能与格式支持。未开子智能体，未加依赖，未改默认 Auto JPEG、质量参数、原生 ABI 或跨厂商选型；公开 Release 仍为 v32，未打包、推送或发布。修改前 v37 完整源码/EXE 留在 [out/v38-base](out/v38-base/)，仅扩池中间 EXE 留在 [out/v38-pool-only](out/v38-pool-only/)。

- **Intel 最多四个空闲会话。** [native/intel.cpp](crates/imag2-adapters/native/intel.cpp) 将单 `atomic<Session*>` 空闲槽改为带 mutex 的 `std::array<std::unique_ptr<Session>, 4>`；`acquire_session()` 只在锁内取出/交还槽句柄，取不到或并发超四路仍新建，不降并发；驱动调用不持池锁。每个借用者仍独占会话，每图仍独立初始化/同步/关闭编解码组件，整次成功才 `finish_session()` 归还，失败销毁整个会话。`release_idle()` 清空四槽，EXE 退出顺序保持先释放后卸载 dispatcher；新增纯诊断 `imag2_vpl_idle_count()`，不参与生产路由/计时。AV1/HEVC/JPEG 共用该池。原 3 项会话回归保留，新增 ignored `intel_jpeg_pool_retains_two_warm_sessions_then_releases_all`，release 实机确认两个并发借用者实际保留两个槽、显式释放归零、再建一新槽及二次释放幂等，1.30 s 通过。
- **原生输出不再先清零整块容量。** [hardware/jpeg_native.rs](crates/imag2-adapters/src/hardware/jpeg_native.rs) 用 `Vec<MaybeUninit<u8>>` 有界 `try_reserve_exact` 代替 `Vec<u8>` 零填充；`imag2_vpl_jpeg` 成功返回并经范围/尾标记/完整 NV12 长度校验后，才以实际 `written` 长度建立已初始化 `Vec<u8>`。失败、取消和无效输出继续丢弃未读内存；输入 RGB→NV12 的 `pack` 缓冲仍保留原安全初始化。编码前避免清零最坏容量（该容量上限 512 MiB，5K 当前约 112 MiB，实际 JPEG 短得多），解码前避免清零完整 NV12；未改原生调用、校验、质量和回读。
- **v37→仅扩池的 720 项对照。** [报告](out/v38-intel-pool-benchmark/results.json)，旧 v37 EXE SHA-256 `813e5345671c60d4a2e01f79581e7949a6a97bda4d574316a4d5876a36ed85b3`，仅扩池 EXE `62ea9694e63ab7baf42fe45cfff8292ad250d3e0fc78077f87974136605782e0`。全部成功，旧新 NVIDIA/Intel 输出哈希一致，语料未变；Intel 完整墙钟变化 0.996–1.031×，双 worker 的 2K JPEG、5K PNG/JPEG 热执行中位数降 9.5%/8.1%/3.1% 但其余及墙钟混合，只能确认多槽确实保留并兼容，不能保证普遍吞吐收益。
- **最终版对仅扩池版的 720 项复验。** [正式最终报告](out/v38-final-benchmark-verified/results.json)；先前候选构建的 [首轮最终测量](out/v38-final-benchmark/results.json) 保留作历史，因为同时构建 CLI/桌面后的最终 EXE 哈希不同，正式数字采用最终二进制的完整新跑。最终 `720/720` 成功，`intel_baseline_current_byte_equal=true`、`nvidia_baseline_current_byte_equal=true`、`corpus_unmodified=true`，旧新 EXE/语料前后哈希稳定。四组 Intel JPEG 热执行中位数下降 7.5–13.5%（2K 58.82→54.40 / 67.78→58.63 ms，5K 273.11→243.78 / 289.23→251.13 ms），完整墙钟改善 1.025–1.084×（2K 937.06→893.87 / 959.11→935.62 ms，5K 2317.59→2137.66 / 1820.17→1687.44 ms）。四组 PNG 墙钟 0.9996–1.013×、热执行 −0.3–0.7% 左右，不作稳定收益。最终报告里 NVIDIA 旧/当前两路指向同一仅扩池 EXE，墙钟漂移 0.14–3.03%，是噪声参照；Auto 软件在八组仍全部更快，普通 Auto JPEG 保持软件。完整表在 [基准](docs/BENCHMARKS.md)，摘要 `scripts/jpeg_production_summary.py`。
- **统一 JPEG 文件名别名。** `imag2-core` 新增 `is_jpeg_filename(&Path)`，大小写不敏感接纳 `.jpg/.jpeg/.jpe/.jif/.jfi/.jfif`；[硬件路由](crates/imag2-core/src/lib.rs)、[JPEG 后端](crates/imag2-adapters/src/hardware/jpeg.rs)、[桌面目录导入](crates/imag2-app/src/lib.rs)与 [raster 入口](crates/imag2-adapters/src/raster.rs)共用。扩展名仍只选路由，自动路由/严格签名/完整 baseline8-bit 4:2:0 单交错 scan/EXIF/预算/Strip+Unmanaged 限制未放宽；无关扩展或伪造 HEIF/JXL 仍拒绝。新增 core 路由单测和 app 导入单测。最终 release CLI 实际处理同一 512×288 源：`out/v38-alias-check/verified-run/report.json` 中 Intel 的 `.jpg` 对照与四个别名 5/5 成功、全部 `intel-jpeg`，五份输出 SHA-256 均 `f27e7907964ee7e6d2d0c6d3357f7cd205b17ca0a44a93a576f07d208b219c7c`；[NVIDIA 对照](out/v38-alias-check/verified-run/report-nvidia.json) `.jfif` 1/1 成功、报告 `nvidia-jpeg`、同 SHA-256。此前的 `run2` 候选报告、首轮同名输出碰撞失败仅留作历史，不计正式结果。
- **性能脚本扩展。** [jpeg_production_benchmark.py](scripts/jpeg_production_benchmark.py) 新增可选 `--baseline-intel`，带此参数时为旧 NVIDIA/旧 Intel/当前 NVIDIA/当前 Intel/Auto 五路并轮换，核对 `intel_baseline_current_byte_equal`；不带时保留 v37 原四路。完整命令：`python -B scripts/jpeg_production_benchmark.py --baseline out/v38-pool-only/imag2.exe --baseline-intel out/v38-pool-only/imag2.exe --current target/release/imag2.exe --prepared out/v35-jpeg-photos-prepared-v2 --out out/NEW --rounds 3`（新目录）。摘要脚本增加 Intel 旧/新表；输出/可执行文件/语料 create-new 保护与 Pillow gross 颜色门禁沿用。
- **最终门禁。** `cargo fmt --all --check` 通过；`cargo clippy --offline --workspace --all-targets -- -D warnings` 通过；`cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部 suites exit 0，0 failed、0 ignored，含新多槽实机测试及原硬件回归。`cargo build --offline --release -p imag2-cli -p imag2-desktop` 成功。最终 CLI 9,112,064 B，SHA-256 `613d943d7151733de468912619deceb62ae21a1ba368b220c3670cf7ddfadede`；desktop 31,796,736 B，SHA-256 `b7cf191869bd589145acc27c443f9bb32b2550fb7873ed427f50186f427dd548`。最终基准与别名报告均由该 CLI 运行；`--gpu` 设备证据和既有 HEIF/NVIDIA JPEG 路径未改，本轮不重复宣称新硬件能力。没有桌面真实窗口点击验收。
- **边界/后续。** 多槽只缓存会话外壳、不缓存逐图编解码状态；继续压 Intel 应先补会话初始化/颜色转换/编码/回读细阶段，不按线程数继续扩槽。NVIDIA 逐图 parser/decoder/surface 有界复用、独立 decoder/encoder 或跨厂商组合仍未实现；AVIF Alpha、第三方 HEIF 网格/多图/辅助图、GPU 缩放、高位深软件中间帧仍不在本轮范围。共同限制是既有硬件路径的严格子集；没有把 CPU fallback 或软件输出冒充硬件。已更新 [README](README.md)、[基准](docs/BENCHMARKS.md)、[SDK 直连](docs/GPU-DIRECT.md)、[参数](docs/PARAMETERS.md)、[TODO](docs/TODO.md) 与本交接；原始报告和所有复跑路径为可审计证据。

## 2026-12-17 · v37 本机验收 · NVIDIA JPEG 分阶段测量与 primary-context 复用（未发布）

本轮按“继续推进、继续考虑 NVIDIA/Intel 编解码并确认硬解软编”的要求，先复核现有路线：NVIDIA JPEG / NVIDIA HEIF / Intel JPEG / Intel HEIF 已有“硬件或混合前端解码到 RGB，再由目标软件或硬件编码器处理”的生产路径；NVIDIA JPEG 的 libvips 软件 JPEG 重编码已可用，NVIDIA 无对应硬件 JPEG 编码，显式 `nvidia` 不回退为软件或换厂商。Auto 的 JPEG 默认软件路线保持不变。未用子智能体、未加依赖、未改质量参数或路由；公开 Release 仍为 v32，未打包/推送/发布。完整源代码基线及旧可执行文件保存在 [out/v37-base](out/v37-base/)（含 `imag2-v36.exe`）。

- **分阶段归因。** `native/nvidia_jpeg_probe.cpp` 把严格生产解码体抽成共享的 `productionDecode<Sink>`；普通生产用零计时标记 sink，只有一个单独的诊断/测试 ABI `imag2_nv_jpeg_decode_timed` 读取累计纳秒时间戳，不把正常路径计时当作生产行为。计时段含文件读取/头部检查、完整原生调用、主机全范围 NV12→RGB8 和 libvips 像素交接；不计预检、编码、独立回读或提交。加计时输出与普通生产 RGB 逐字节相同。真实照片三张 × 2K/5K × 5 轮中位数显示：v36 NVIDIA 合计从 2K `105.055–111.716 ms`、5K `214.834–230.814 ms`；其中 `init_context_lock` 为 58.569–63.106 ms，冷清理（含模块卸载和 primary-context release）18.360–28.400 ms。证据见 [v36 阶段报告](out/v37-jpeg-stages-release.json) 与 [v37 最终复用报告](out/v37-jpeg-stages-reuse-release-v2.json)。同轮 Intel 5K 有较大波动，不能据此下跨厂商快慢结论。
- **已实现的优化。** 生产路径现在复用至多一个进程内 CUDA primary context 与 `nvcuda.dll`/`nvcuvid.dll` 模块句柄；每图仍独立创建、验证、映射并销毁自己的 parser、decoder、surface 与 CUDA ctx lock，不为并发数盲目加池。调用前后保存/恢复线程原上下文。任何驱动异常或已尝试的非零 cleanup 会驱逐缓存；已经取得共享所有权的调用者继续持有原资源直至结束，之后新调用可重建上下文。动态宿主须先 join 全部 worker 再调用 `imag2_nv_jpeg_release_idle()`：0=已释放或原本为空，2=仍有活动借用者，1=release 失败；静态链接 EXE 退出时释放。原 `imag2_nv_jpeg_probe` 保持独立的冷 retain/release 生命周期与 580 字节 ABI，原生产入口和诊断 ABI 均未变。实现见 [原生模块](crates/imag2-adapters/native/nvidia_jpeg_probe.cpp) 与 [Rust 原生封装](crates/imag2-adapters/src/hardware/jpeg_nvidia_native.rs)。
- **复用结果。** v37 分阶段中位数为 2K `31.300–35.465 ms`、5K `152.705–166.447 ms`；`init_context_lock` 降至约 0.038–0.040 ms，逐图 cleanup 4.099–13.686 ms。仅按表中总耗时比，2K 为 3.15–3.37×，5K 为 1.36–1.48×；这是分阶段计时，不等于完整任务墙钟加速。仍逐图建立 parser/decoder，CPU 转换/交接与软件编码边界未改。
- **完整生产验收。** release 三张照片 × 2K/5K × PNG / q88 JPEG（软件重编码）× 文件 worker 1/2，对旧 v36 NVIDIA、新 NVIDIA、Intel、Auto 四路，3 轮各用新进程处理 6 项，共 **576/576 成功**；旧新 NVIDIA 每组全部输出 SHA-256 一致，准备语料与可执行文件哈希前后一致。完整墙钟中位数改善 1.09–1.90×：2K PNG 1/2 worker 1.53×/1.37×，2K JPEG 1.90×/1.55×，5K PNG 1.12×/1.09×，5K JPEG 1.24×/1.23×。Auto 软件在全部八组仍更快（如 2K PNG 双 worker 412.34 vs 594.12 ms；5K JPEG 双 worker 575.99 vs 1143.32 ms），所以不把显式 NVIDIA 改成默认。Pillow 独立全图检查最大 RGB MAE：2K PNG `0.633735`、软重编码 JPEG `0.124775`；5K PNG `0.458767`、JPEG `0.097332`，是 gross 颜色错误门禁，不是等画质/等码率或纯硬件吞吐对比。报告与精确数据见 [完整结果](out/v37-jpeg-production-release-v2/results.json) 和 [基准文档](docs/BENCHMARKS.md)；摘要脚本为 `scripts/jpeg_production_summary.py`，阶段摘要为 `scripts/jpeg_stage_summary.py`。
- **CLI 与设备证据。** 最终 release CLI 验收通过：[结果](out/v37-nvidia-jpeg-cli-release/results.json) 解码 MAE `0.021659`，libvips 软件重编码 JPEG MAE `0.453280`；doctor 显示 `available`、`decode verified`、`encode unsupported`。最终 `target/release/imag2.exe` 9,110,528 字节，SHA-256 `813e5345671c60d4a2e01f79581e7949a6a97bda4d574316a4d5876a36ed85b3`；`imag2-desktop.exe` 31,794,176 字节，SHA-256 `223a00770742c919a5b2341d3b247c9b52254f974a119abb7f1bfa7672000360`。本轮没有做桌面真实窗口点击验收。
- **测试与注意事项。** 三线程共享上下文/一个损坏流拒绝后其余继续/显式释放与重建专项通过；NVIDIA JPEG 应用集成 2/2（预览、硬解软编、旋转裁剪、预算、取消、无覆盖和源不变）通过；最终 `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings` 通过；`cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全量串行回归 exit 0、0 failed（含 ignored；新阶段基准默认小图无报告写入）。性能脚本必须显式分别给 baseline/current/auto 绑定同一 `--vips-library`；第一次运行将基线 EXE 搬离相邻 DLL 因而失败，[失败目录](out/v37-jpeg-production-release/)保留但不计入结果。每进程预检已经实际解码并暖过缓存，报告第一项不冷；整进程墙钟仍包含一次初始化。即使固定阶段已明显加速，Auto 软件仍更快，不能把 NVIDIA 说成默认优选。
- **文档与后续。** 已更新 [README](README.md)、[基准](docs/BENCHMARKS.md)、[SDK 直连](docs/GPU-DIRECT.md) 与 [TODO](docs/TODO.md)；[复用摊销模型的 Symbolica 计算](out/v37-reuse-model.txt)仅作方向说明，不是性能证明。后续若继续压 NVIDIA JPEG 热路径，先实测逐图 parser/decoder/surface 有界复用与 CPU 转换/回读成本，再考虑 nvJPEG 的硬件 backend（须单独依赖/强制实证，不能冒充固定 NVDEC）；Intel 多 worker 仍缺细阶段证据，跨厂商 decoder/encoder 组合及 GPU 缩放/高位深软件中间帧另立契约。当前已实现并验收的是同任务显式硬解后软编，不能扩展为任意解码器/编码器独立选择。

## 2026-12-17 · v36 本机验收 · NVIDIA JPEG Hybrid 生产接入（未发布）

本轮按用户“继续”推进，把 v35 已验证的 NVIDIA JPEG Hybrid（CUDA+CPU）探针接入独立生产后端，完成严格硬解、EXIF/预算/预览/失败恢复、libvips 软件输出和实机回归。公开 Release 仍 v32，未打包/推送/发布；修改前完整源码和 v35 可执行文件位于 `out/v36-base/`（含 crates、apps、scripts、docs、examples、README/HANDOFF 和 `imag2-v35.exe`）。本项目无 Git 元数据，最终差异应对比该基线。

- **路由与边界**：`crates/imag2-core/src/lib.rs` 的 `ImageJob::hardware_backend` 保留 Intel 原逻辑；新增仅当 `backend=nvidia`、源扩展名 `.jpg/.jpeg`、目标属于 JPEG/PNG/TIFF/WebP 无损/JXL/显式 libvips saver 时返回 `nvidia-jpeg`。目标 AVIF/HEIC 仍优先原有 NVIDIA 硬件编解码后端，Auto 永不选新 JPEG 后端，JPEG↔JXL 重构中间层保持原独立路径。普通像素源 + JPEG 目标 + 显式 `nvidia` 没有可用编码器，规划明确失败，不误标/不回退；纯软件编码请用 `auto`/`vips`。新增 [NVIDIA JPEG 示例](examples/nvidia-jpeg.json)，同时输出 PNG 解码分支和 JPEG 软件重编码分支。
- **通用 JPEG 后端**：`crates/imag2-adapters/src/hardware/jpeg.rs` 原 `IntelJpeg` 泛化为 `JpegBackend { vendor: Intel|Nvidia }`，构造函数 `intel/nvidia`，`id()` 分别为 `intel-jpeg`/`nvidia-jpeg`。共用严格 baseline4208 位 YCbCr420 单交错 scan 解析、EXIF、预算、像素操作和回读；`validate` 对 NVIDIA 只接受 JPEG 源并拒绝显式 libvips loader/非 Strip+Unmanaged。Intel 编码/探测/输出语义和版本串保持；NVIDIA 无硬件编码探针，`require(true)` 会明确 Unavailable。NVIDIA 输出全部由软件编码器落盘，目标 JPEG 的 `verification.method` 为 `NVIDIA JPEG Hybrid (CUDA+CPU) decode; libvips software JPEG encode; ...`；PNG/TIFF/WebP/JXL 等同样保留硬解后软编路线。NVIDIA 版本串 `NVIDIA JPEG Hybrid (CUDA+CPU) baseline420 full-range BT.601 v1`。
- **原生与封装**：`native/nvidia_jpeg_probe.cpp` 抽取共享 `decodeJpegHybrid<Sink>`，原诊断 `imag2_nv_jpeg_probe` 的 580B 报告 ABI、三 flags、字段和旧语义不变。新生产 FFI `extern "C" int imag2_nv_jpeg_decode(int width,int height,const unsigned char* input,size_t input_len,unsigned char* output,size_t capacity,unsigned char* error,size_t error_cap) noexcept` 严格检查指针/16..8192 偶数/input≤512MiB/capacity；只允许单 sequence/picture/display 并显式 EOS；Map 后必须 `GetDecodeStatus` API=0，InProgress 时只调用一次 `cuCtxSynchronize`（无超时承诺）再查 API=0 且最终 `Success`，其他状态拒绝；两次 pitch 校验的 2D 拷贝到连续 NV12；RAII 逆序清理，任何已尝试驱动/cleanup 失败不返回成功。生产 `Sink` 不写设备名/Caps/报告，只保留状态计数；诊断仍保留 Caps 证据模式。新 Rust `hardware/jpeg_nvidia_native.rs` 做尺寸/预算/边界检查，复用 `jpeg_native::color::unpack` 的已验证 full601 `NV12→RGB8`，错误缓冲区 512B；非 Windows x64 MSVC 明确不可用。`hardware.rs`/`lib.rs` 注册第二个 JPEG 后端和组件状态（doctor --gpu 的 `nvidia-jpeg`）。
- **示例/脚本与预览**：`preview/interactive.rs` 对 `nvidia-jpeg` 的 JPEG 目标在快速预览中只保留硬解、把目标换成 PNG fast，避免每次预览都软编 JPEG；`preview.rs` 的精确导出回读对 `nvidia-jpeg` 映射 Auto，避免把 libvips 软编 JPEG（可能奇数/4:4:4）硬塞回严格输入准入。脚本 `scripts/nvidia_jpeg_acceptance.py` 验证示例两分支/Pillow 色彩/doctor，`scripts/nvidia_jpeg_photos.py` 用 v35 准备的三照片×2K/5K×两份在最终 release 生产路径逐全图核对（只设 gross 颜色门禁，不冒充等画质或性能对照）。
- **实机验收（最终 release）**：`out/v36-nvidia-jpeg-cli-final/results.json`，Q95 源图→PNG 硬解相对 Pillow 源解码 RGB MAE 0.021659/max3，PNG+JPEG 两分支报告 `nvidia-jpeg`，JPEG 方法含 `libvips software JPEG encode`，同一报告 `decode_execute_ms=99`、`reencode_execute_ms=96`；`doctor --gpu` 为 `available=true, decode: verified, encode: unsupported`。`out/v36-nvidia-jpeg-photos-final/results.json`：三张真实照片、两个尺寸、各两份、2 workers、4096MiB，共 **24/24** 分支成功；输出 PNG 对准备语料软件解码最大 MAE 0.633735，输出 libvips JPEG 最大 MAE 0.124775；源与准备语料/EXE 哈希未变。2K `execute_ms` 范围 PNG 182–229ms、JPEG 78–157ms；5K PNG 611–879ms、JPEG 317–416ms（单任务包含转换/编码/回读，worker重叠不可相加，不能当吞吐结论）。最终 CLI SHA256 `92538091a7548ef34e1e723849b6717fcf26152b41e4cd5245e702868328bdcd`，desktop `02f178e66651539f4e2cb6d0c80f987921fd84d8ce4dccd0db7abb6f000e15f1`，均由最终文件重新计算。
- **单元/集成/损坏恢复**：新增 `crates/imag2-app/tests/nvidia_jpeg.rs`：非 ignored 轮询缺 vips 时策略/loader 先拒绝且无输出，progressive 变更识别为 UnsupportedFormat，PNG 源显式 Nvidia+JPEG 目标预检失败不误标；ignored 实机覆盖解码 MAE≤3、软编 JPEG 双路由字符串与 MAE≤8、旋转+翻转+奇数裁剪 151×177 输出、快速和精确预览、像素/内存预算、取消、重复冲突、源/输出不变。`jpeg_nvidia_native.rs` 增 ignored 截断损坏流（保留 EOI）必须拒绝再独立解码与原结果逐字节一致（验证原生失败清理恢复，实际运行通过）。`hardware_software_encode.rs` 的 Intel+NVIDIA JPEG→JXL/WebP/EXIF/预览 shared 实机测试通过；lazy startup 与新后端守卫通过。诊断回归报告 `out/v36-nvidia-jpeg-probe-regression-final.json`（最终全工作区测试生成）。
- **回归中发现的预览回归**：首次全工作区测试在 `hardware_action_geometry::explicit_jpeg_shrink_preserves_source_admission_and_output_geometry` 失败：原工作流是 JPEG 源→NVIDIA HEIC 目标+显式 jpegload shrink；快速预览替换目标为 PNG 后被新路由误选 `nvidia-jpeg`，该后端拒绝显式 loader。已在 `preview/interactive.rs` 对“由非 nvidia-jpeg 的硬件导出目标替换成 PNG 后新识别为 nvidia-jpeg”的情况重置 backend Auto（`decoder == nvidia-jpeg && !nvidia_jpeg_export`），随后定向测试通过；该修复已纳入最终 release 重新验收。首次 `nvidia_jpeg.rs` 测试曾错误期待 PNG→JPEG 在显式 nvidia 下软件成功，已按“显式扩展后端不静默换软件”更正为预检拒绝。
- **最终门禁**：`cargo fmt --all --check` 通过；`cargo clippy --offline --workspace --all-targets -- -D warnings` 通过；`cargo test --offline --workspace -- --include-ignored --test-threads=1` **全部通过，0 failed / 0 ignored**（含所有先前 ignored 实机测试、新 NVIDIA 测试、诊断探针与预览回归修复定向）。最终源重新构建 `cargo build --offline --release -p imag2-cli -p imag2-desktop` 成功，并以最终 EXE 重跑 CLI 与真实照片脚本。最终两个程序的 SHA256 用 Python 对最终文件逐字节计算并核对：CLI `92538091a7548ef34e1e723849b6717fcf26152b41e4cd5245e702868328bdcd`，desktop `02f178e66651539f4e2cb6d0c80f987921fd84d8ce4dccd0db7abb6f000e15f1`。`texpolish health` 对 README/HANDOFF/docs 五篇修改文档（六文件）扫描为0问题、0排除；最终 release 验收证据在 `out/v36-nvidia-jpeg-cli-final/` 与 `out/v36-nvidia-jpeg-photos-final/`。
- **未做/下一步**：未实现 NVIDIA JPEG 解码会话/上下文复用或吞吐基准；当前每次调用独立 LoadLibrary/retain/push/cleanup，不能宣称比 Auto 软件快，因此保留显式选择、不改 Auto。未实现跨厂商/独立 decoder-encoder 偏好、Intel→NVIDIA 或反向组合、GPU 缩放/高位深中间帧；Intel 多 worker 的分阶段性能/会话池仍是后续项。未进行桌面实窗鼠标点击验收（仅有库级快速/精确预览自动化）。公开版本/打包/发布不变。

## 2026-12-17 · v35 本机验收 · JPEG并行转换、真实照片与NVIDIA Hybrid（未发布）

本轮继续用户的NVIDIA/Intel利用与硬解软编任务，完成v34列出的照片基准、JPEG转换并行和NVIDIA JPEG实测。公开Release仍v32，无新依赖、未打包/推送/发布。项目无Git元数据；修改前副本与v34基线EXE位于`out/v35-base/`。

- **Intel生产优化**：`hardware/jpeg_native/color.rs`把JPEG full-range BT.601 RGB8↔NV12按互斥偶数行带处理，保持v34整数系数、UV 2×2求和取整及裁切完全一致；不混用HEIF limited709。`encode_rgb8`/`decode_rgb8`新增`threads`参数，`jpeg.rs`探针传`self.threads`、任务传`limits.backend_threads`。调用线程计入总worker，clamp1..64并受行数/每worker512Ki像素限制，小于1Mi像素串行。保留每行与最终取消，spawn失败/worker失败或panic都join已启动线程，不增加整图副本。缓存版本v2保留，因为像素/输出语义不变。
- **纯转换release证据**：`out/v35-jpeg-convert-release.json`，三个尺寸、1/2/12请求线程、预热1+交替5轮。5K pack/unpack单线程24.241/42.882ms、双线程15.164/26.843ms、12线程9.634/17.268ms。含目标分配清零与spawn/join，排除native/IO/计时外逐字节验证；不能当成完整任务提速。新增冻结标量、饱和/随机、任意NV12、非整带尺寸、取消/非法输入/线程上限测试。
- **真实照片648任务**：`scripts/intel_jpeg_photos.py`使用artistpoint、leopard、Shanghai三张原5K JXL，经软件libjxl导出并检查真实尺寸，生成2K/5K RGB PNG与Pillow baseline420 Q88 JPEG，各2份。新旧Intel与Auto×1/2/4文件worker×两个方向×3轮；后端2线程、4096MiB、每批6任务，全部成功，新旧Intel在版本/轮次/worker及两个独立报告间输出SHA256全同，源/EXE未变。报告`out/v35-jpeg-photos-release-v2/results.json`、`out/v35-jpeg-photos-release-w4/results.json`，摘要复核脚本`out/v35_summary.py`。Pillow独立抽样MAE0.2611–3.6345仅作gross颜色错误门禁，不是等画质比较。
- **性能结论**：纯转换有效，但完整进程墙钟无普遍稳定提速。例5K单worker编码4794.76→5186.33ms、解码5449.83→5344.85ms；双worker编码2458.16→2463.58ms、解码2978.64→3240.02ms。Auto相应2302.04/3791.32/1272.40/2102.62ms仍更快，普通Auto JPEG不变。2K四worker劣于双worker，不能以增加并发替代阶段跟踪；单槽idle池冷会话开销是待验证假设。完整墙钟含启动/预检/提交/退出；report elapsed与execute p50/p95分别保留，不能累计重叠单项时间当墙钟。
- **NVIDIA隔离探针**：新增`native/nvidia_jpeg_probe.cpp`与`hardware/jpeg_nvidia_probe_tests.rs`，build.rs编译注册、hardware.rs仅cfg(test)引用，无生产JPEG路由。系统nvcuda/nvcuvid动态加载；记录驱动版本、caps、parser/回调/Create/Decode/Map/状态/Copy及全部cleanup，ABI 580B两侧断言。Default/PreferCUDA/PreferCUVID小图及2K/5K照片实解、full601转换后与独立image JPEG全图RGB核对；官方名称为Hybrid(CUDA+CPU)，不宣称专用NVDEC JPEG，三flags成功不证明引擎切换。
- **诊断修复与证据**：初始照片探针把Map后的InProgress当失败；详细状态证明真实照片为1→显式cuCtxSynchronize成功→2，测试图为2→2。现在只在InProgress时同步一次并重查，仍拒错误/掩盖状态；同步无超时保证。旧失败报告保留，修复后的debug报告`out/v35-nvidia-jpeg-photos-detailed.json`为9/9 verified。默认诊断无设备也写报告，`IMAG2_NVIDIA_JPEG_REQUIRE_ALL=1`才要求每项成功，原REQUIRE=1只要求至少一项。所有报告create_new，不能覆盖。
- **异常与复跑**：第一次编译链接缺probe符号，确认build.rs注册及源码落盘后重新构建通过，未进一步确定缓存/注册时序原因。照片准备曾发现旧PNG文件名有5K但实际2K，门禁正确拦截，失败目录`out/v35-jpeg-photos-prepared/`保留；最终语料为`out/v35-jpeg-photos-prepared-v2/`。首轮照片脚本因Pillow JPEG无n_frames属性失败，已使用getattr默认1修复；失败目录`out/v35-jpeg-photos-release/`保留不计入结果。复跑和全部数字见`docs/BENCHMARKS.md`。
- **门禁与后续**：fmt、严格工作区Clippy、全工作区全部含ignored测试已通过，0失败/0忽略，release双程序已构建。下一步为NVIDIA JPEG生产接入：共用严格parser/EXIF/预算、软编出口/预览/失败恢复；上下文生命周期优化后再比较吞吐。当前独立decoder/encoder偏好或跨厂商未实现，JPEG源→硬件HEIF仍由目标后端软件解码；高位深中间帧、GPU缩放继续单独立契约。未做本轮桌面实窗点击。
- **最终release复检**：`out/v35-nvidia-jpeg-release-all.json`，三照片×2K/5K及独立测试图×3种偏好，REQUIRE_ALL=1下21/21全部通过，零像素核对失败，独立RGB MAE0.281562–0.656662；CUDA driver API 13030。`out/v35-intel-jpeg-cli-release/results.json`：Q88 512×320输出9392B，Pillow编码MAE0.540263/max3、解码MAE0.064705/max3，doctor双方向verified。最终CLI SHA256 `ba1a7b975bb82636b6e7fbb85ab48ba7e3679e39f830ef083a86a09b22e28520`，desktop `da2709fad7a242529d5c222db37ab7c5f08206a1d2e82f485bdd703c5b1b66c7`。照片性能报告记录的是该轮基准EXE哈希；此后重建仅补全隔离诊断/报告字段，最终CLI另验通过，不能把基准hash冒充最终hash。中文六文档按相同范围health复检。

## 2026-12-17 · v34 本机验收 · 硬解软编扩展与 Intel JPEG 会话复用（未发布）

本轮按用户要求继续考虑NVIDIA/Intel利用和硬解软编，完成源码、实机回归和release基准；下列状态取代v33顶部的会话复用待办。公开Release仍v32，未打包/推送/发布。

- **已确认原能力并补缺口**：HEIF→JPEG/PNG/TIFF/WebP及Intel JPEG→PNG/TIFF/WebP原已支持硬解软编。新增两家HEIF及Intel JPEG硬解→普通像素JXL、显式libvips saver。`core::ImageJob::hardware_backend()`允许显式厂商的Vips saver源路由，Auto显式saver保留原软件路线；严格重构继续早退。`hardware/gpu.rs`、`hardware/jpeg.rs`复用`JxlBackend::encode_pixels`内存入口，无中间PNG。HEIF RGB ICC可Preserve/Convert，JXL仅Strip/拒Tag，Intel JPEG仍Strip+Unmanaged。10位HEIF在软件像素链归一8位，lossless只保证处理后RGBA8；WebP隐藏RGB须lossless+exact。
- **快速预览修复**：`preview/interactive.rs`对硬解源的软件JXL/Vips目标临时改PNG描述符，保留源硬解，跳过编码库/编码预算；精确预览真实导出再软件回读。新增缺libjxl和仅够decode预算回归，fast成功/exact明确失败。GPU版本v14，IntelJPEG版本v2使旧缓存失效。
- **Intel JPEG会话复用**：`native/intel.cpp`统一`shared_api()`，`acquire_session()`独占取单槽idle；JPEG和原AV1/HEVC共用硬件session，仍逐图Init/Sync/drain/Close组件，`finish_session()`成功关闭后才归还、异常销毁。API先初始化后注册atexit，保证EXE清理顺序；DLL宿主仍须join全部worker→release_idle→FreeLibrary。码流与驱动可见缓冲区仍存活到Close后。专项实机覆盖AV1/HEVC×8/10与JPEG交替、原生DecodeHeader失败恢复、双worker并发变尺寸和颜色。
- **应用回归**：`crates/imag2-app/tests/hardware_software_encode.rs` 5项全部实跑通过，覆盖两厂商8/10位HEIF和Intel JPEG→JXL/WebP、容器方向/EXIF只应用一次、用户旋转翻转和151×177奇数裁剪、独立重开、快速/精确预览、缓存、内存/像素/输入字节预算、取消与源不变。HEIC Alpha含隐藏RGB全RGBA逐值、P3 ICC保留和sRGB转换均验证。JXL回读复用libjxl不同调用，WebP用image crate，不宣称另一个独立JXL实现。
- **release性能**：`scripts/intel_jpeg_sessions.py`，报告`out/v34-jpeg-session-release-verified/results.json`：单worker/后端2线程/2048MiB，同一libvips All，每组3个新进程交替旧/新，每批7张合成渐变，热中位数排除首张。512×320 encode 394.540→13.460ms、decode 414.144→18.019ms；2048×1152 encode 442.152→46.895ms、decode 498.569→62.539ms，旧/新7.97–29.31倍。含转换/编码/独立回读，排除预检/提交/启动；wall与全部单项另存。252项成功（含CPU参照），新旧硬件输出SHA256全同、源不变。CPU同组9.165/14.407/26.521/43.489ms仍更快，普通Auto JPEG不变。仅合成样本；首次缺库基准失败保留在`out/v34-jpeg-session-release/`，不纳入结论。
- **最终验证**：fmt检查、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored`全部通过，0失败/0忽略；最终CLI/桌面release构建成功，CLI SHA256 `520de90f79fc55aafb4bd40dc5cac0e06faef0ea40d6ba1555a458692ed3a1b1`、desktop `4396bcd8f54f10b5512cedcdb9f01d8a11c2b216b19861f57b297f59a607f213`。无新依赖。原修改前副本及旧EXE在`out/v34-base/`，C++原件在其`native/intel.cpp`。文档同步README/GPU-DIRECT/PARAMETERS/BENCHMARKS/TODO。
- **后续方向与边界**：优先真实照片/更大图/多worker和JPEG full601转换并行；NVIDIA现有nvcuvid JPEG枚举可做Hybrid诊断，但尚无生产入口，本轮未安装nvJPEG或宣称RTX具有专用JPEG单元。backend仍为每任务厂商偏好，未支持独立decoder/encoder或跨厂商；Intel JPEG→硬件AVIF/HEIC仍走目标后端的软件JPEG解码。GPU缩放与高位深软件帧需另立质量/预算契约。未做本轮桌面实窗点击验收。
- **最终CLI与编码复检**：最终release `scripts/intel_jpeg_acceptance.py`通过，报告`out/v34-intel-jpeg-cli-release/results.json`：512×320/Q88、9392B，Pillow编码MAE0.540263/max3，硬解对Pillow MAE0.064705/max3，doctor JPEG encode/decode均verified。执行encode14/decode20ms（独立新CLI，但预检探针已暖会话；不含启动/预检，不作为吞吐基准）。六份中文Markdown同范围前后health为0问题/0排除。全部构建测试已结束，无常驻服务。

## 2026-12-17 · v33 本机验收 · Intel JPEG 与 HEIC Alpha 硬解（未发布）

已从昨日关机暂停点继续，完成 Intel JPEG 生产闭环及 HEIC Alpha 发布配置性能复测。**以下状态取代下方 12-16 暂停点的待修事项。** 尚未打包、推送或发布；最新公开 Release 仍为 v32。

- **新增 `intel-jpeg` 后端已可用**：工作流仍选择 `backend=intel`，普通像素→JPEG 硬编，baseline JPEG→JPEG 硬解+硬编，JPEG→PNG/TIFF/WebP lossless 硬解+libvips 编码。JPEG 使用 CPU 全范围 BT.601 RGB↔NV12 转换，不能套 HEIF 的 limited BT.709；每次调用建立独立 Intel hardware/D3D11 oneVPL 会话。仅 Strip+Unmanaged、无显式 loader、单交错 scan 的 baseline8 YCbCr420；输入/输出 JPEG 为偶尺寸16..8192，受实际设备/512MiB码流和内存预算限制。progressive、444、CMYK/灰度、MPO、多图、奇尺寸等明确拒绝，无软件回退。Auto 普通 JPEG 继续软件路线，HEIF 源→JPEG优先既有 HEIF 后端；JXL 像素用 Auto，字节重构仍走独立路径。
- **本轮修复边界**：JPEG 内容改名 PNG/BIN 后仍经严格解析和硬解，HEIF/JXL 改名不能绕入；无扩展普通 PNG 可显式 Intel JPEG。所有输出均预检操作中间像素峰值，新增 `probe_job` 使用用户实际预算，避免先硬解再发现超限。精确预览对导出 PNG 的显示阶段改用普通像素后端；快速预览跳过 JPEG 编码但保留所需硬解，同时维持既有 HEIF 导出+显式 jpegload/shrink 的预览语义。示例迁移测试允许当前 schema4 的普通示例，保留 schema3 的迁移校验及 CFA schema4 约束。
- **原生安全收尾**：`native/intel.cpp::imag2_vpl_jpeg` 解码要求输入耗尽、第二次 null drain 必须 MORE_DATA 且无额外 surface/sync；实际本机 WIC/JPEG 集成均接受。Surface.validate 已含 Corrupted 检查。异常时 Session Close 中止未完成任务，driver-visible buffers 生存到 Close 后；不再把所有失败说成已 drain。`jpeg_native.rs` 将内存/容量失败归为 BudgetExceeded、非Windows归为Unavailable、驱动与非法返回归为Processing。新增纯单测不需硬件/大分配。
- **JPEG 实际验收**：`intel_jpeg` 应用集成覆盖 PNG→JPEG、JPEG→旋转PNG/JPEG、EXIF方向6仅应用一次且先于用户动作、Vips resize、快速/精确预览、透明背景、444和改名拒绝、像素/内存预算、取消、无覆盖及源不变。新脚本 `scripts/intel_jpeg_acceptance.py` 使用新目录保护证据，release CLI 报告 `out/v33-intel-jpeg-cli-release/results.json`：512×320/Q88，9392 B；Pillow RGB MAE0.540263/max3；硬解对Pillow MAE0.064705/max3；`doctor --gpu` 的 encode/decode 均 verified。单独 CLI 进程执行编码397ms/解码479ms（排除预检），不是CPU吞吐比较。既有独立 C++/WIC 探针报告仍在 `out/v33-format-probe/`。
- **更正昨日性能结论**：昨日 `out/v33-alpha-large/decode-comparison.json` 来自 debug 构建，Rust转换未优化，不能作为发布性能。新 `out/v33-alpha-large/decode-comparison-release.json` 记录 `build_profile=release`，同一2048×1152输入、后端2线程/2048MiB，warmup1+交替3轮，热进程、含读取/有界提取/CPU颜色转换，不含预检/探针/编码/输出验证。NVIDIA8：硬55.30/CPU69.82ms（1.26×）；Intel8：38.04/71.64（1.88×）；NVIDIA10：54.13/107.34（1.98×）；Intel10：45.85/119.54（2.61×）。全部RGB最大差1、Alpha逐字节一致。只适用于本机此样本，不推广到任意图片/驱动。两份证据均保留，公开文档已按release更正。
- **构建与文档**：`target/release/imag2.exe`（9,074,688 B）与 `imag2-desktop.exe`（31,758,336 B）已新建成功；CLI SHA256 `33ea0e54f4741d14af5f1a5fb99aeda4b42850675f9fce4891f0d0cf4d93e386`。新增 `examples/intel-jpeg.json` 并纳入便携包清单；README、GPU-DIRECT、GPU-ALPHA、GPU-HEIC、PARAMETERS 与包内说明已同步。中文文件按 text-encoding-hygiene 前后 health，0问题/0排除；打包清单5项回归通过。未重新做桌面实窗点击验收。
- **最终门禁全部通过**：`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored` 均退出0；完整最后一轮全部0失败/0忽略，包含新JPEG及既有NVIDIA/Intel硬件回归。release双程序构建、JPEG CLI+doctor验收、打包清单5项回归均通过。文档与交接最终编码复检通过。构建/测试均已结束，未启动常驻服务。
- **后续优先级**：①测真实照片/更大图与批处理端到端耗时，评估 JPEG session复用和颜色转换并行；不要自动把 Auto JPEG 切到硬件。②NVIDIA JPEG 优先显式 nvJPEG hardware backend / 现有 NVDECODE Hybrid 实机验证，未安装新依赖，不按RTX型号猜专用单元。③若推进GPU缩放，另立重采样质量契约；现有 resize 保留 CPU RGB。PNG/WebP/JXL/TIFF 的独立格式限制与官方来源见 GPU-DIRECT，AVIF Alpha 继续不实现。打包与对外发布留待明确任务。

## 2026-12-16 · v33 开发中 · 关机暂停点（未发布）

用户本轮要求更充分利用 NVIDIA / Intel 编解码，并增加更多图片格式；23:55 因用户要关机而暂停。源码已保存，最新发布仍为 v32。**JPEG 尚未完成集成验收，当前源码不能当作已完成版本发布。** 项目根没有 Git 元数据，修改前副本在 `out/v33-hardware-base/`；不要覆盖用户原图。

最后落盘补充（23:56）：`jpeg.rs::require(false)` 探针已改为独立WIC四象限中心RGB max≤3 + 全图MAE≤3.0，打印实际MAE/全图max/中心max，避免不同色度上采样只在中线边缘产生的大差值误杀；**改后尚未实机重测，下一轮先运行Intel JPEG集成测试**。两名子智能体均已停止命令和编辑，无后台任务。`jpeg_native.rs` FFI注释关于drain也需更正：失败时Session关闭中止任务，并非所有失败都已同步drain。

- **HEIC Alpha 双图硬解已实现和定向验证**：`hardware/alpha.rs::extract` 从同一有界缓冲重验规范布局、`same_layout`、两份独立 hvcC/IDR 后提取；`native.rs::Vendor::decode_alpha` 用所选厂商顺序硬解两图，主图走既有 YUV→RGB，Alpha 只取全范围 Y，P010→RGBA8 按 libheif 截位（高字节），不改变隐藏 RGB。保留显式 FFmpeg 的 CPU Alpha 兼容路线，原生失败不回退。`gpu.rs` 独立按位深缓存解码探针，使用冻结码流，不要求编码器成功；首次探针仍依赖 libheif 独立校准。后端修订 v13，压缩副本与解码预算计入。
- HEIC 验证：双厂商×8/10 解码对照、`alpha::extract` 预算/取消/同长度元数据替换/损坏回归、`heic_alpha` 4 项应用回归（增加跨厂商 RGBA 全等和实际路线断言）通过；JPEG 接入前 fmt、严格全工作区 Clippy、CLI debug build 通过。正式 CLI 证据 `out/v33-heic-alpha-cli/results.json` 四组合成功，报告明确 NVDEC / oneVPL 双图硬解。
- **性能没有提升，不得宣传提速**：`out/v33-alpha-large/decode-comparison.json`，2048×1152、2 后端线程、每种解码 warmup1+交替3轮，包含读取/提取/CPU颜色转换，不含预检和输出编码。8 位软件中位 67.59/67.71 ms，NVIDIA/Intel 硬解 140.30/126.64 ms；10 位软件 109.06/113.52 ms，硬解 150.46/140.34 ms。全图 RGB max=1、Alpha 差异0。后续优先会话复用/减少重建与传输，再扩大尺寸/真实照片；不能仅凭利用GPU就默认更快。复跑测试 `heic_alpha_decode_comparison`，输入环境变量 `IMAG2_ALPHA_DECODE_INPUT` 用分号分隔两文件，`IMAG2_ALPHA_DECODE_REPORT` 必须指向新文件；生成器 `scripts/alpha_decode_inputs.py` 拒绝已有输出目录。
- **Intel JPEG 实机支持已证明并接入初版源码**：强制 Intel hardware + D3D11/API2，独立 Query/Init/实际encode/decode/sync及 WIC 交叉验证全部成功；系统/显存两种模式均成功，512×288 Q95 编码3198 B，中心RGB max1；硬解中心YUV误差0。原生生产 FFI 另测成功，冷会话编码437.416 ms、解码441.231 ms，不代表吞吐或CPU加速。报告 `out/v33-format-probe/JPEG-PROBE.md`、`intel-jpeg-report.json`，驱动32.0.101.9175、dispatcher2.17.0.0。
- JPEG 新文件：`hardware/jpeg.rs`（独立 IntelJpeg 后端）、`hardware/jpeg_native.rs`（全范围BT.601 NV12转换，不能复用HEIF limited709）、`hardware/jpeg-baseline-420.jpg`（独立WIC基线夹具）、`crates/imag2-app/tests/intel_jpeg.rs`，原生接口在 `native/intel.cpp` 末尾 `imag2_vpl_jpeg`。`core::ImageJob::hardware_backend`、adapters注册、桌面Intel标签已修改。仅显式 Intel 使用 JPEG 新路径，Auto 普通 JPEG 不变；HEIF 输入→JPEG仍优先原HEIF后端。首版仅 Strip+Unmanaged；baseline8 YCbCr420 单交错scan、偶尺寸16..8192，拒 progressive/444/CMYK/灰度/MPO/多图/显式loader/HEIF与JXL输入，不软件回退；JPEG背景显式合成。16..8192为准入界限，非每尺寸均已实测。
- **JPEG 当前阻断与续做**：应用集成已证明 PNG→JPEG 编码成功（512×320渐变，独立RGB MAE0.572833/max4），但解码探针把不同色度上采样造成的边缘差异误当失败：`Intel JPEG decode probe differs from independent software decode`。子智能体 hardware-review 正准备改成有效的中心色块+全图合理指标，关机时要求停止并回报保存状态；下一轮先读 `jpeg.rs::require(false)` 确认最后落盘情况。不得通过单纯取消检查来放行。随后跑 `cargo test --offline -p imag2-app --test intel_jpeg -- --ignored --nocapture --test-threads=1`，修复后继续预览/取消/预算/444拒绝/背景/无覆盖验收。`jpeg.rs` 的 Vips 几何预检已复用 `check_hardware_geometry/native_dimensions`，需回归。测试路由字符串已对齐 `oneVPL HW JPEG encode/decode`。
- JPEG 原生复审：`Surface::validate` 已检查 Corrupted，surface在session.finish前析构，码流缓冲存活到Close后。待补：原生解码核对剩余bitstream并做第二次null drain拒额外帧（Rust parser已拒concat/第二scan）；`jpeg_native.rs` 当前很多driver/allocation失败都用 `Error::Invalid`，应改为 Processing/Unavailable/BudgetExceeded 等正确错误码。另需纯单测、非Windows编译语义、首次懒加载回归、`doctor --gpu` JPEG方向状态，文档、示例与打包清单未同步。
- **更多格式路线**：本机未发现 nvJPEG DLL / CUDA Toolkit，未安装新组件。NVIDIA nvJPEG dedicated硬解需强制backend实测RTX5060，desktop JPEG encode是CUDA路径；NVDECODE官方也列JPEG为Hybrid(CUDA+CPU)，现有SDK头可扩展，但不能称固定NVDEC JPEG。PNG/WebP/JXL未提供现成固定编解码路径，TIFF是多压缩容器，可另评JPEG条带或独立nvTIFF CUDA依赖。官方URL与依赖盘点在上述JPEG-PROBE报告；不要将JPEG2000混同JXL。
- **关机前状态**：本会话所有后台构建/测试均已结束；无常驻服务。最终源码尚未跑 fmt/Clippy/全工作区含ignored门禁，未生成新Release/打包/推送。下一轮先完成JPEG阻断，再审最终差异和执行全部门禁，然后更新 GPU-ALPHA/GPU-DIRECT/PARAMETERS/README 等公开文档及示例。

## 2026-12-15 · v32 · 报告、工作流索引与加载器流程复审

- CLI 的 `--report` 原来只检查文件是否存在：报告与计划图片同名或父路径为普通文件时，会先提交图片，再报保存错误且不输出最终 JSON。现在普通执行、创建清单和恢复执行均在任务开始前核对报告与输入/输出的规范路径及祖先关系；报告晚期写入失败时，标准输出仍保留完整批次结果，目标文件依旧无覆盖保存。新增 CLI 进程回归在旧实现上复现失败，修复后通过。清单可能已在报告预检前创建，继续方法见 [RECOVERY](docs/RECOVERY.md)。
- 修复 `WorkflowFileStore` 可把用户工作流存入内部最近文件索引、之后打开其他工作流便被路径数组覆盖的问题。保存/打开拒绝保留索引路径及别名；旧版本已误存的有效工作流（包括 BOM）也不再被重写，返回可恢复诊断而不阻断其他文档。保留普通损坏 recent 索引的恢复行为；新增序列回归验证旧文档逐字节保留。
- 补齐 libvips `subsample`、`bandfold`、显式 factor 的 `bandunfold` 尺寸计算；硬件输出仅允许已确认尺寸语义的动作，未验证动作预检返回 `unsupported_format`，避免执行后才发现尺寸不符。该约束会收紧部分原先未经确认但可能可运行的硬件动作，软件路径不套用该准入名单。
- 显式加载多页 TIFF 的单页时，核对 page、n、page-height 与实际高度后，在私有 header 上归一化 n-pages，避免执行期重新读到整文件总页数并误拒绝。n=-1 的多页条带不被冒充为单页；源文件不修改。
- JPEG shrink 与 WebP scale 共同检查未缩小原图像素并计入保守内存估算；原图几何只读 header，不套用 Raster 后端的位深/动画策略。WebP 1024² 经 scale=0.5 后仍不能绕过 max_pixels=300000。
- 验证通过：`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored`，全部 0 失败、0 忽略。新增硬件 2 项覆盖 NVIDIA/Intel 实际导出和快速/精确预览，补验 WebP 默认预算导出 512×512 成功、原图内存计费以及未验证几何动作在预检拒绝；工作流文件 14 项、CLI 8 项集成加 1 项晚期报告冲突单测均通过。三份更新 Markdown 的编码检查通过。
- 原文件备份位于 `out/v32-audit-base/`；新增硬件回归见 [hardware_loader_edges.rs](crates/imag2-app/tests/hardware_loader_edges.rs)。此前网络盘、断电、文件身份校验后的并发替换以及桌面关闭实窗验收仍未覆盖；此次 journal/桌面异常路径复审没有新增可确认缺陷。
- 已生成并发布 v32：`out/imag2-v32-windows-x64.zip`，35,129,674 B、169 项、SHA-256 `965e7f9ed9bde358226a3cdb3e4bec99da55dcceb12e2907b2cd2b2ddc0659e5`；隔离解压验证见 `out/v32-portable-check-3/verification.json`（软件 sRGB PNG、NVIDIA/Intel HEIC Alpha 编解码、桌面启动 5 秒）。公开仓库 `main` 与标签 `v32` 指向提交 `20c0d51a67f55f3cb92c24b2cef07e612833a66b`，[Release v32](https://github.com/hzq1991-a11y/imag2/releases/tag/v32) 已上传同名资产；源码树 286 个公开文件，不含 `HANDOFF.md`、`out/`、`target/` 和用户原片。

## 2026-12-15 · v31 · 处理流程边界审查与修复

本轮针对处理流程的状态、资源边界和硬件路由做了代码审查与修复，尚未生成新的发布包。

- 修复目录导入遍历预算只在出队时计数的问题：现在初始路径、所有目录条目、被过滤的 `.imag2-*` 临时文件和非递归目录均在发现时计入上限，避免宽目录先无限制增长待处理队列。新增边界回归覆盖恰好 1000 条与超限输入。
- 修复硬件 HEIC/AVIF 的 libvips 几何预检遗漏：resize、libvips rot、extract_area、embed 等动作现在与执行期共用尺寸和中间峰值估算；无法可靠预测的 affine、similarity、rotate、rot45、text 硬件输出明确拒绝，避免预检通过后才报告尺寸不一致。显式 `jpegload(shrink=...)` 参与实际解码尺寸预检，同时保留原始 JPEG 像素准入预算；HEIF/JXL 仍禁止通过另一个 libvips loader 绕过专用解析器。
- 修复 HEIC Alpha 回读使用输入 `max_input_bytes` 的错误预算：Alpha 辅助图和最终 BMFF 回读统一使用内存预算的一半作为生成输出上限，允许压缩很小而编码结果更大的合法输出，同时仍保留 `max_pixels` 限制。
- 修复 Windows 临时文件被后端以同长度文件替换后仍可能提交错误内容：提交前用 Win32 文件卷序列号和 file index 核对路径与持有句柄身份；Unix 继续核对 dev/ino。新增普通批次与恢复批次回归，替换被报告为 `verification_failed` 且不留下目标输出。
- 修复快速预览对显式 Raster + `PreserveIcc` 无条件改成 Raster 不支持的 `ConvertSrgb`；无 ICC 输入现在快速/精确预览一致，有未转换 ICC 时明确拒绝并要求显示转换。桌面关闭守卫也等待独立预设库 worker 的写入完成，覆盖关闭、放弃修改和文档切换路径。
- 验证：`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored` 全部通过，0 失败、0 忽略；其中引擎 40 项通过，新增 [hardware_action_geometry.rs](crates/imag2-app/tests/hardware_action_geometry.rs) 3 项实机回归覆盖两厂商、快速/精确预览和实际导出。目录预算的两项新增测试在修复前失败、修复后通过；Alpha 输出预算夹具使用 16×16 透明 PNG 经显式 256×256 放大，断言输出确实大于输入。
- 原文件备份在 `out/v31-audit-base/`，本轮以 `git diff --no-index` 对照检查，无 Git 元数据和新增依赖。桌面关闭保护已做守卫状态单测，尚未做本轮实窗点击；未承诺封闭外部写者在文件身份检查之后的所有竞争窗口，网络盘、断电与更广泛的 loader/内容相关几何仍留待后续。最新发布包仍为 v27。

## 2026-12-15 · v30 · HEIC 保留透明度的硬件双图接入

本轮完成 HEIC Alpha 硬件生产接入与独立验证，尚未生成新的发布包；最新已打包版本仍为 v27。

- 用户口径：继续 HEIC Alpha 双图硬件编码生产接入；放弃 AVIF Alpha 硬编，也不做“硬件主图 + 软件单色 Alpha”混合模式。AVIF 仍在动作执行后要求无 Alpha；`flatten`/`extract_band` 消除 Alpha 后仍可硬编，行为不变。需要保留透明度的 AVIF 使用软件编码。
- 新增 [alpha.rs](crates/imag2-adapters/src/hardware/alpha.rs)：写带私有规范标记的双 item HEIC，`pitm=1` 主图、隐藏 `item=2` Alpha、`auxl 2→1`、通用 CICP `auxC`、真实三分量 4:2:0 + full-range VUI、各自 `ispe`/`pixi`/`hvcC`，保持 straight Alpha 不写 `prem`。`heic.rs`、`stream.rs`、`hevc.rs` 只对本项目严格规范的双图进入 Alpha 路径，第三方辅助图仍拒绝；主图 limited、Alpha full-range，EXIF/XMP/ICC 策略按主图与附件处理。
- [native/nvidia.cpp](crates/imag2-adapters/native/nvidia.cpp)、[native/intel.cpp](crates/imag2-adapters/native/intel.cpp) 与 [native.rs](crates/imag2-adapters/src/hardware/native.rs) 增加独立 HEVC Alpha 硬件会话（8/10 位，全范围 4:2:0，Q100/standard，Input Y 直通）。[gpu.rs](crates/imag2-adapters/src/hardware/gpu.rs) 将主图与 Alpha 分开编码后原子封装；Alpha 有损，尤其 10 位端点可能偏离码值 0/最大码值。预算包含第二个会话、Alpha 输入副本和容器；编码、封装或回读失败不发布目标半成品。直接转码遇到源 Alpha 拒绝；快速预览、精确导出与 HEIC 源重输入走 RGBA 路径。
- [readback.rs](crates/imag2-adapters/src/hardware/readback.rs) 用 libheif/libde265 完整解码并核验 `has_alpha=true`、零警告、尺寸/位深；Alpha 误差在 8/10 位分别以 `v` 与 `4v+v/64` 为参考，默认门槛为归一化最大误差不超过 4/255、MAE 不超过 0.5/255，报告端点误差并明确不宣称无损。传给 libheif 的同一缓冲区在解码前用 `alpha::inspect_bytes` 再查规范布局，并与预检 `same_layout` 比较，避免预检后替换为非规范文件。
- 新增 [heic_alpha.rs](crates/imag2-app/tests/heic_alpha.rs) 4 项 ignored 硬件集成回归，覆盖 NVIDIA/Intel × 8/10 位、低主图质量下独立 Alpha 质量、裁剪/旋转/翻转后的平面对齐、透明 PNG 与 HEIC 重输入、快速/精确预览、元数据/ICC 策略、AVIF Alpha 拒绝、`flatten` 保留、预算、确定取消和无覆盖提交；`hardware::alpha` 5 项单元测试覆盖规范布局、8/10 位与附件组合、IDR 字节保持、预算和损坏/突变拒绝。既有 `nvidia_avif` 往返回归已更新为 HEIC Alpha 成功、AVIF Alpha 拒绝。
- 正式 CLI 验收 [results.json](out/v30-heic-alpha-cli-verified/results.json)（512×320 彩色透明 PNG，NVIDIA/Intel × 8/10 位）全部成功：大小 9,445–14,698 B，RGBA8 Alpha 最大误差 0/1/1/1，MAE 0/0.001953125/0.004425048828125/0.011016845703125（8 位码值），编码 87–172 ms；独立 libvips 重开全 RGBA 逐像素一致。脚本 [heic_alpha_acceptance.py](scripts/heic_alpha_acceptance.py) 会拒绝已有输出目录。
- 文档更新：[GPU-ALPHA](docs/GPU-ALPHA.md)（规范依据、生产契约、门槛与限制，未读完整 ISO/MIAF 正文，不宣称完整合规）、[GPU-HEIC](docs/GPU-HEIC.md)、[GPU-AVIF](docs/GPU-AVIF.md)、[GPU-DIRECT](docs/GPU-DIRECT.md)、[COMPONENT-CONTRACTS](docs/COMPONENT-CONTRACTS.md)、[PARAMETERS](docs/PARAMETERS.md)、[TODO](docs/TODO.md)。
- 边界：只支持本项目规范标记的同尺寸、单帧 SDR HEIC；手机网格、第三方 Alpha、HDR、动画、完整 MIAF 品牌/档次审计与其他读取器仍未承诺。Alpha 编码有损，不是无损 Alpha 保存路径；需要逐值保留透明度时继续使用软件无损/所选软件路径。
- 验证：`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored` 全部通过（0 失败，包含新增 Alpha 硬件回归）；修改的 8 份 Markdown 经 `texpolish health` 检查无编码问题。

## 2026-12-15 · v28 · 透明 PNG 经 libvips flatten 后硬件 AVIF/HEIC

本轮源码修复与实机回归，尚未生成新的发布包；最新已打包版本仍为 v27。

- 根因是硬件 AVIF/HEIC 的 Alpha 判定读取源图 `ImageInfo.has_alpha`，发生在 libvips 动作执行之前；同时 `ImageJob::hardware_backend()` 把任何含 `Operation::Vips` 的作业排除出专用硬件后端。现改为：`hardware_backend()` 只排除 `EncoderConfig::Vips` 等专用编码器；预检仅在未出现 `flatten`/`extract_band` 时拒绝源 Alpha；执行期在 `DynamicImage::into_rgb8()` 前调用 `require_opaque()`，残余 Alpha 不会静默丢弃。`vips/policy.rs` 在 `convert_srgb`/`preserve_icc` 策略下放行不转换工作色空间的 `flatten`/`extract_band`。
- 实测透明 PNG（514×320，含全透明、渐变和全不透明区）经 `flatten(background=255,255,255)` 后：NVIDIA AVIF 8 位与 Intel HEIC 8 位均成功，独立回读 `decoded-avif/alpha_gpu_decoded.png`、`decoded-heic/alpha_intel8_decoded.png` 为 RGB（无 Alpha），透明区为白色背景、不透明区与源色误差在 4 码值内。输出哈希 `e2f537a025575436d6f36b4cd100c4c37d95734046f222f8eba8627d9dbcb345`（AVIF）与 `42d7e28aeab3584474c0ef160dc0cebcd9bcbd6fe5c529398c622ba8e322de44`（HEIC）；未加 `flatten` 的对照返回 `unsupported_format`。[报告](out/v28-alpha-check/report-nvidia.json)、[HEIC 报告](out/v28-alpha-check/report-intel.json)、[拒绝报告](out/v28-alpha-check/report-reject.json)。
- 新增单元回归：`hardware_route_accepts_libvips_operations_before_encoding`、`flatten_defers_alpha_rejection_to_the_processed_pixels`、`final_alpha_is_still_rejected_before_encoding`、`flatten_is_allowed_with_the_srgb_color_policy`；硬件集成回归 `flatten_alpha_png_before_hardware_avif_and_heic` 通过（覆盖 AVIF/HEIC 编码及快速/精确预览，预览无残余 Alpha）。已运行 `cargo fmt --all --check`、严格离线 Clippy、`cargo test --offline -p imag2-core -p imag2-adapters --lib` 与全工作区 `cargo test --offline --workspace --all-targets --quiet -- --include-ignored`（500 通过、0 失败、0 忽略）。
- 边界：硬件后端仍不写 AVIF/HEIF Alpha 辅助图；需要保留透明度的输出继续使用软件编码。后续若要做硬件原生 Alpha，需扩展容器封装（alpha aux item + 第二个硬件编码会话）而非仅改通道检查。
- 后续设计已记入 [TODO](docs/TODO.md)：先验证两家硬件能否为全分辨率 alpha 生成可独立解码的辅助码流，再扩展两 item 的 BMFF 封装、解析与 alpha 独立回读。alpha 的有损误差必须单独测量和报告；不能因通过硬件主图验证就认为 Alpha 已正确保留。当前 GPU RGB 接口、封装器及 HEIF 解析器都按单主图实现，unknown/multiple auxiliary 仍拒绝。

## v29 探索 · Alpha 驱动请求与实际码流验证（产品尚未接入）

- 新增可复跑脚本 [gpu_alpha_probe.py](scripts/gpu_alpha_probe.py)，在显式指定的新输出目录生成合成灰度阶梯/棋盘输入，经现有工作流跑 NVIDIA/Intel × AVIF/HEIC × 8/10 位，另行调用同厂商硬件解码工作流。报告 [results.json](out/v29-alpha-probe-20261215/results.json)：8/8 成功；MAE 0–0.081、最大误差 0–2、无 RGB 通道偏色；编码 29–66 ms、解码 27–39 ms。输入 PNG SHA-256 `c83ead53df786e5acfe7e526a45aefdba06f6b21e963ae79b64cd214d6e8030b`。这不是独立软件解码器的 alpha 验证。
- 已新增两家原生 Query/Init 探针和 NVENC 原始编码探针，入口由 Rust ignored 测试调用，产品不使用。NVIDIA 四项 `monoCap=0` 但 `initStatus=0`；Intel monochrome 四项 Query=-3、Init=-15，4:2:0 对照均成功且参数未被修正。[驱动报告](out/v29-alpha-native-init.json)。
- NVIDIA 实际编码后由 FFmpeg `trace_headers` 与软件解码核验：AV1 8/10 位均 `mono_chrome=0`，HEVC 均 `chroma_format_idc=1`，全范围标志为 1。直接 Y 平面比较，AV1 8/10 位最大误差 1/2，HEVC 8/10 位 0/2，均以各自原生位深计。初始化接受不代表驱动实现了单色。[完整证据、限制及复跑](docs/GPU-ALPHA.md)、[原始检查报告](out/v29-alpha-raw-checked/inspection.json)。
- 当前 NVENC AV1 输出不满足 AVIF Alpha 必需的 `mono_chrome=1`。后续优先评估硬件主图 + 软件单色 Alpha 的显式混合模式；HEIC 单独核实辅助图规范并做 libheif 兼容实验。生产封装、预检、解码及验证仍不接受 Alpha，最新发布包仍为 v27。任务拆分见 [TODO](docs/TODO.md)。
- 验证：fmt、全工作区严格离线 Clippy、全工作区含 ignored 测试均通过（500 项顶层测试；另有 2 次隔离子进程重复测试），包含新增两项驱动诊断及原有 flatten 硬件回归。诊断通过表示结果成功采集，不表示单色/Alpha 能力已通过。未构建新发布包。
- HEIC 隔离原型已成功：两图像 item、隐藏辅助图、`auxl=2→1`、正确 `auxC`，如实保留三分量 4:2:0 属性。libheif 1.23.7 严格回读 8/10 位均识别 Alpha、零警告；8 位与参考逐值相同，10 位原生最大误差 2（MAE 0.06480712890625）、RGBA8 最大误差 1。三路独立对照排除封装差异，10 位棋盘端点仍有 1 码值损失。使用[统一整数参考报告](out/v29-heic-alpha-experiment/integer-reference-verified/report.json)与[三路对照](out/v29-heic-alpha-experiment/integer-reference-comparison/comparison.json)，旧浮点参考报告仅作历史。脚本 `scripts/heic_alpha_mux_probe.py --out out/v29-heic-alpha-experiment/新目录` 拒绝已有目录；仅兼容实验，生产和规范门槛仍待完成。

## 2026-12-15 · v27 · CFA 无损归档与自动重新输入

公开源码：[hzq1991-a11y/imag2](https://github.com/hzq1991-a11y/imag2)（`main`，标签 `v27`）。公开版按 **GPL-3.0-or-later** 发布：项目源码与完整 Windows 运行包同时包含 GPL/LGPL 组件（如 Poppler、FFTW、libimagequant、libheif、libde265），而 Apache-2.0 依赖（如 GPUI）与 GPLv3 兼容、不与 GPLv2-only 兼容；因此选择能保留完整功能的最稳妥兼容形式。新增 `COPYING`、`THIRD_PARTY_NOTICES.md`、`SOURCE-OFFER.md`，公开源码不含 `HANDOFF.md`、用户原片、`out/`、`target/`、运行库二进制和第三方源码归档。

GitHub Release：[imag2 v27](https://github.com/hzq1991-a11y/imag2/releases/tag/v27)，资产 `imag2-v27-windows-x64.zip` 34,211,189 B、168 项、无 DNG 原片，SHA-256 `c865c6d54e586ca09522239abca578c3806fea16144bc03467c656f6f50ab2ef`。资产包含 `COPYING`、`THIRD_PARTY_NOTICES.md`、`SOURCE-OFFER.md`；包内 README 已移除“仅供本地测试/请勿分发”。代码签名、干净机验收、CI 和完整传递依赖许可证审计仍未完成。

公开源码树已单独验证 `cargo build --offline --release -p imag2-cli -p imag2-desktop` 通过；首次构建发现根目录 `flux-operator.svg` 是桌面 `include_bytes!` 资源，已补入仓库并更新 `v27` 标签。公开仓库的 `main` 与 `v27` 标签均已推送。

[Windows x64 本地测试包](out/imag2-v27-windows-x64-test.zip) 34,196,175 B，165 项，解压检查通过，SHA-256 `acb7f022918b68000f40b804d0359186751880175913f04d00afcb35838b84ae`。隔离解压到 `out/v27-portable/`，包内无 DNG 原片。干净机和传递依赖许可审计仍待办；外部 Adobe DNG 工具兼容未验证。

- 归档预设 [dng-cfa-jxl.json](examples/dng-cfa-jxl.json) 将 `IMG_20250412_122548.dng` 从 25,191,896 B 压到 12,592,307 B（50.01%），归档 SHA-256 `875926e3866acbe7413464988b0012c9ee5d4c516e54007f942e287ad2d8a447`；恢复预设 [dng-cfa-restore.json](examples/dng-cfa-restore.json) 逐字节还原，SHA-256 `327c78e2858cd3e9226fd107c1058914a6bc2e776a120a8efc0b2ffdd0980322`。归档与恢复为显式 schema 4 工作流，普通 `dng_jxl` 继续只写 LinearRaw。
- 重新输入归档不再依赖外部软件：自动识别 `imag2` 私有归档标记，验证归档及原片哈希后在内存中恢复 DNG，再走 LibRaw 显影，保留方向、裁切与白平衡。快速预览、工作流预览和导出均已实测；缺 libjxl、损坏或未识别的外部 CFA JXL 明确失败。兼容 v26 原始排列和四象限两份 vivo 实验副本，旧副本恢复后哈希也与原片一致。
- 包内 CLI 端到端复跑：归档、重新显影为整尺寸 sRGB PNG、恢复原片均成功。归档再显影与直接显影的 PNG 哈希同为 `10f1a0d7fc14e007632b4a585472bb05a1528e40b395c211dc97c85fe1946a54`。报告在 `out/v27-e2e/archive.json`、`render.json`、`direct.json`、`restore.json`，旧副本实跑在 `out/v27-legacy-*.json`。
- `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored`（493 通过、0 失败、0 忽略）通过。新增 `dng_cfa_archive.rs` 覆盖压缩、重新输入、快速与精确预览、原片/归档导出一致、损坏拒绝和逐字节恢复；新增大小端 CFA 重排往返测试和旧容器解码回归。两项 Python 脚本测试各 4 项通过。文档 `texpolish health` 检查 16 个文件，无编码问题。
- 下一轮见 [TODO](docs/TODO.md)。当前仅支持经典 TIFF、IFD0 唯一主 RAW、16 位未压缩偶数尺寸 Bayer、连续条带到 EOF；大文件压缩峰值约 1.8 GB，后续可流式化。外部标准兼容和更多相机布局尚未承诺。

## 2026-12-15 · v26 后续实验 · vivo CFA 无损压缩

对 `IMG_20250412_122548.dng` 的[压缩实验](docs/DNG-JXL.md)已完成。原片未改动。分组 JXL 节省 49.85%，imagecodecs 与 [djxl 恢复脚本](scripts/restore_vivo.py)均逐字节还原成功。DNG 1.7.1 第 21 页仍未允许 CFA+52546，随包 LibRaw 无法直接显影实验 JXL。无损 JPEG SOF3 副本可直接显影，节省 7.72%。[实测报告](out/v27-vivo-79unv9zk/report.json)和文件仅供本机，含原片数据，不进入发布包。正式程序仍为 v26，未解除 CFA 归档限制。

## 2026-12-15 · v26 · 相机字段与真实压缩 CFA

[Windows x64 本地测试包](out/imag2-v26-windows-x64-test.zip) 34,140,146 B，163 项，ZIP CRC 通过，SHA-256 `1f96b6d4e93e4c6b3c0b1c7dceb670080f2d1c7362916782a37a27338a29eae4`。隔离解压到 `out/v26-portable/`，修改前快照在 `out/v26-base/`。包内无 DNG 原片。干净机和传递依赖许可审计待办。

- CLI `inspect-dng --camera` 通过[独立模块](crates/imag2-adapters/src/dng/camera.rs)按 IFD0、直接 Exif、唯一主 RAW 分组读取白名单，保留精确分数，缺失字段省略，异常字段报告 `issues`。默认输出、显影、桌面、归档资格和元数据写入策略均未变。
- [随包六机型实测](out/v26-check-8lc2mydh/summary.json)核对 89 个字段和源哈希。Pixel 4 XL、Pentax K-7 两份真实压缩 CFA 独立解压后与原片分别导出相同线性 RGB16 TIFF。实测显影范围均大于 DefaultCrop。合成中性灰块验证 AsShotNeutral 生效。见[方法与数据](docs/DNG-JXL.md#相机参数与压缩-cfa-实测v26)及[复跑脚本](scripts/dng_camera_check.py)。
- `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored`（480 通过、0 失败、0 忽略）、双 Release 构建、8 项 Python 测试和[随包 e2e](out/v21-e2e/run-hw44b7ew/report.json)通过。
- 下一轮见 [TODO](docs/TODO.md)。独立解码只覆盖传感器压缩，两组完整显影仍复用 LibRaw。需要另一显影器和带参考值的实拍色卡验证场景色准。可继续评估显式按相机默认框裁切。

## 2026-12-15 · v25 · RGB16 TIFF 嵌入 sRGB ICC

[Windows x64 本地测试包](out/imag2-v25-windows-x64-test.zip) 34,130,678 B，163 项，ZIP CRC 通过，SHA-256 `6edbf6dee64070bf14bc6167fb19f54a88bbb068ef80b6f6cd4f83f33e2a1039`。解压目录 `out/v25-portable/`，修改前快照 `out/v25-base/`。包内无相机原片。干净机验收和传递依赖许可审计仍待完成。

- 新增 `ColorPolicy::TagSrgb`（工作流 `color=tag_srgb`）：仅接受无嵌入 ICC 的输入，不调用 LCMS、不转换样本或位深，向输出嵌入程序内置的标准 sRGB ICC（CC0 Compact ICC Profiles `sRGB-v4.icc`，固定 commit，副本 `crates/imag2-adapters/src/srgb.icc`，SHA-256 `c56e1685d888f5edb92fe07f2750f387f8fe8e91b32ff8fb0b56bfbbb9458353`）。libvips 最终检查 uncoded 3 通道 RGB/SRGB/RGB16；已有 ICC、灰度或非 RGB 拒绝。显式 DNG 转换链只在 `metadata=strip` 下放行 `dcrawload`、`CICP2scRGB`、`scRGB2sRGB`；JXL 与硬件 AVIF/HEIC 明确拒绝。raster 路径支持无 ICC 输入并在编码为 RGB(A) 时嵌入。桌面色彩下拉新增“标记为 sRGB（嵌入标准 ICC）”。[参数与边界](docs/PARAMETERS.md)和[libvips 说明](docs/LIBVIPS.md)已更新。
- [16 位 DNG TIFF 预设](examples/dng-srgb16-tiff.json)改为 `tag_srgb`，仍输出单页无压缩 RGB16，默认携带内置 sRGB ICC；改回 `unmanaged` 可得到无 ICC 像素文件。`icc_native` 新增两项测试：8 位完整/有损容器嵌入与标签、已有 ICC/灰度拒绝，以及 16 位 TIFF 逐样本与位深不变。`dng_orientation` 新增实拍回归对比同一 DNG 的 `tag_srgb` 与 `unmanaged` 导出：4096×3072 RGB16，像素逐值相同，仅 ICC 从无变为标准 sRGB。
- `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored` **477 通过、0 失败、0 忽略**、CLI/桌面 Release 构建与 8 项 Python 测试通过。[随包 e2e](out/v21-e2e/run-ag9jh9pt/report.json)通过；[四机型复跑](out/v25-color-azlyx8yr/summary.json) 12 次导出全部成功，原片未变，自动 8 位与 16 位最大差仍为 1，预设 16 位输出含标准 ICC、线性 `unmanaged` TIFF 不含 ICC。[实窗验收](out/v25-ui-r37hbem2/exact.png)在隔离环境加载新预设，[状态页](out/v25-ui-r37hbem2/status.png)批处理成功 1/1，精确导出的 TIFF 与 CLI SHA-256 相同（`a477129368618baf7bc1a2b91becf92c1608f5ce400b0bbe5cb21f80e2ed84df`），4096×3072×3、每通道 16 位，ICC 字节与内置标准配置一致；[脚本](out/v25-check/ui.py)验证源文件未变。
- 下一轮继续 [TODO](docs/TODO.md) 中尚未覆盖的相机直出压缩 CFA、独立显影参考、白平衡/裁切/场景色准与选择性相机元数据提取。

## 2026-12-15 · v24 · DNG 八方向与 16 位 TIFF 显影

[Windows x64 本地测试包](out/imag2-v24-windows-x64-test.zip) 34,125,022 B，163 项，ZIP CRC 通过，SHA-256 `5cc9bcc2fbd0c9c1d0cb9132e374c6f50578d468a6dcd676789a7088f8f41f1d`。解压目录 `out/v24-portable/`，修改前快照 `out/v24-base/`。包内无相机原片。干净机验收和传递依赖许可审计仍待完成。

- 随包 libvips 8.19 对镜像方向 2、4、5、7 仍可能提示 `unimplemented dcraw flip value`。[显影入口](crates/imag2-adapters/src/vips/native.rs)在独立图头恢复 IFD0 方向后统一旋正。自动和显式 DNG 显影均检查唯一主 RAW、完整传感器预算和方向。已更新 DNG 精确预览缓存键。[方向脚本](scripts/dng_orientation_check.py)对 vivo 原片副本和用相同传感器值构造的 SOF3 CFA 逐像素对比八个方向，[v23](out/v24-orientation-n0287bl9/summary.json) 8/16，[v24](out/v24-orientation-tzaq72sr/summary.json) 16/16。CFA 归档限制不变。
- 新增[全尺寸 sRGB16 TIFF 预设](examples/dng-srgb16-tiff.json)，无嵌入 ICC。已有自动流程仍为 8 位。[四机型报告](out/v24-color-7v36hiav/summary.json)覆盖 vivo、Sigma、Canon 经 Adobe 转换和 iPhone。12 份导出成功，原片未变。以同一 LibRaw 线性输出为输入，独立转换到 sRGB 后，8 位和 16 位最大差各 1 个码值。具体边界及复跑方法见 [DNG 说明](docs/DNG-JXL.md)。[桌面精确预览](out/v24-ui-08jx2nxg/exact.png)和[批处理](out/v24-ui-08jx2nxg/status.png)通过，vivo TIFF 为 4096×3072×3、每通道 16 位，与 CLI 逐字节相同。
- `cargo fmt --all --check`、严格离线 Clippy、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored`（474 通过、0 失败、0 忽略）、双 Release、8 项 Python 测试、[随包端到端](out/v21-e2e/run-jvt86lvg/report.json)通过。下一步补充相机直接生成的压缩 CFA、独立显影参考和 RGB16 输出嵌入 sRGB ICC。见 [TODO](docs/TODO.md)。

## 2026-12-15 · v23 · WebP、PNG 缩略图与实窗滚动

[Windows x64 本地测试包](out/imag2-v23-windows-x64-test.zip) 34,119,249 B，162 项，ZIP CRC 通过，SHA-256 `3365885154a4d71fbe8d8db9d8253f56dd66f02d24908e2d026bc124e5673026`。解压目录 `out/v23-portable/`，修改前源码和锁文件在 `out/v23-base/`。包内不含原片。干净机验收和传递依赖许可审计尚未完成。

- [缩略图读取](crates/imag2-adapters/src/vips/preview.rs)为无 Alpha WebP 使用 `webpload(scale)`，按原图准入和定尺寸。无需方向变换的 PNG 纯缩小预览顺序读取。保留完整导出路径，四份网页 JPEG 与 v22 的 SHA-256 相等。[原生回归](crates/imag2-adapters/src/vips/preview.rs)包含中文路径、奇数尺寸、旋转、Display P3、Alpha、预算与取消。
- [桌面预览](apps/desktop/src/preview.rs)发出结果后唤醒 GPUI，沿用原队列和取消逻辑。桌面直接使用锁内已有的 async-channel 2.5.0，容量 1，50 ms 定时器仍负责常规轮询。两版各三轮，5K PNG/WebP 交替副本首屏 8 张完成中位 2590 → 2019 ms，滚动后 8 张 1608 → 1110 ms。见[单图和窗口数据](docs/BENCHMARKS.md)、[复跑脚本](scripts/thumbnail_window.py)。
- `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored`（472 通过、0 失败、0 忽略）、双 Release、8 项 Python 测试与[随包端到端](out/v21-e2e/run-m_bn0fi1/report.json)通过。下一轮优先核对压缩 CFA、旋转 DNG 和不同机型显影颜色。列表测试可扩展到多场景和不同 DPI。见 [TODO](docs/TODO.md)。

## 2026-12-15 · v22 · DNG 全尺寸显影与列表缩略图提速

[Windows x64 本地测试包](out/imag2-v22-windows-x64-test.zip) 34,109,264 B，162 项，CRC 通过，SHA-256 `9b6acaef0c1e29ea1920d38040c01ec662a410fadabb1534fb8b75c2107e2629`。解压目录 `out/v22-portable/`，修改前源码快照 `out/v22-base/`。包内没有用户原片。

- v21 的[失败报告](out/v22-check/v21.json)显示普通导出拒绝了 `VipsForeignLoadDcRawFile`。v22 为 `.dng` 自动选择全尺寸 LibRaw 显影，按主传感器和实际输出检查预算，16 位线性 Rec.2020 先转 sRGB8，再执行编辑。保留显式解码器的参数语义和 CFA 归档限制。元数据选 Strip，色彩选 Unmanaged 或 ConvertSrgb。详见 [DNG 说明](docs/DNG-JXL.md)。
- 隔离用户目录、PATH 仅 System32，[随包 CLI](out/v22-camera-b7r43rme/summary.json) 实跑 vivo 原片导出 PNG、JPEG、WebP、TIFF、像素 JXL、NVIDIA AVIF、Intel HEIC 和中文副本 PNG 均成功，CFA 归档按预期拒绝。JPEG 使用 2048 网页预设，其余为 4096×3072。PNG、无损 WebP、TIFF 经 Pillow 解码 RGB 哈希相同，原片哈希未变。[输入页](out/v22-ui-1deoxx2a/input.png)、[精确预览](out/v22-ui-1deoxx2a/exact.png)、[批处理](out/v22-ui-1deoxx2a/status.png) 实窗验收，桌面与 CLI 的 PNG 哈希相同。脚本在 `out/v22-check/{camera,ui}.py`。
- [性能数据](docs/BENCHMARKS.md) 覆盖普通及硬件格式、DNG 复用和 12 张 5K JXL。小图可用 JPEG 缩小解码、JXL DC 预览和无 ICC 的 sRGB 快速路径。JXL 列表不验证跳过的 AC 细节，不能当作文件完整性校验。精确预览与导出使用完整像素。
- `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored`（470 通过，0 失败，0 忽略）、双 Release、4 项打包测试和[随包端到端](out/v21-e2e/run-fwgmpocm/report.json)通过。后续优先做 WebP/PNG 解码、压缩或旋转 DNG 的机型覆盖与原色对照。干净机和许可审计仍待完成。

## 2026-12-15 · v21 · 批处理恢复、性能基准与端到端脚本

[Windows x64 本地测试包](out/imag2-v21-windows-x64-test.zip) **34,088,175 B，162 项，ZIP CRC 通过**，SHA-256 `7c892ed4d0528924236fd1a2d7dcabd8b3d0a9e33dff75375fba83bd09dee922`。修改前源码在 `out/v21-base/`。仅供本地测试，干净机验收与传递依赖许可审计仍待做。解压验收目录 `out/v21-portable-final/`。

- **可恢复批次清单（M6-04，CLI）**：`imag2 run --manifest batch.jsonl ...` 首次预检后发布独占 JSONL 清单，记录工作流、规范绝对路径、调度参数、后端选择与各项计划输出；`imag2 resume batch.jsonl [--report 新文件]` 核对全部源路径/摘要与目标目录后，仅执行未完成项。记录为 SHA-256 哈希链，提交前同步写入 `prepared` 输出摘要，随后保持 `persist_noclobber` 原子提交再写 `succeeded`；尾部未写完的末行会截断，其他损坏或外部修改会拒绝。已完成项经 SHA-256 复核计入 `skipped`，外部占位/修改输出或源变化时整批在执行前停止；原冲突跳过项保持跳过。详见 [恢复说明](docs/RECOVERY.md)。目录导入自动跳过中断遗留的 `.imag2-*` 未提交临时文件并在 `ImportReport.skipped` 记录，直接选择文件不受影响；已用 `out/v21-portable-final/imag2.exe` 实跑验证导入计划不含该临时文件。桌面未接入清单入口。
- **批处理性能基准（M6-05）**：新增 [基准示例](crates/imag2-app/examples/batch_benchmark.rs) 与 [BENCHMARKS](docs/BENCHMARKS.md) v21 节，分离导入/规划/执行/提交、记录每任务微秒耗时、准入峰值与进程工作集峰值。2 文件 worker × 12 后端线程三轮：8 张 5K JXL 运行墙钟中位 830 ms、工作集最大 356.5 MiB；1000 张 160×120 JPEG 规划约 4.03 s、运行约 10.68 s、工作集 32.2 MiB；混合 8+64 运行 1433.7 ms；取消延迟中位 3.22 ms。3240 成功 + 3000 取消任务逐条校验通过。原始数据 `out/v21-bench/aggregate.json`。结论：主要瓶颈是后端编解码与独立校验，原子提交不是主要耗时。
- **端到端脚本（X-02）**：[scripts/e2e.py](scripts/e2e.py)（`scripts/e2e.ps1` 转发；本机执行策略拒绝未签名 ps1 时直接用 Python）自建 COM JPEG、坏 JPEG 与 LinearRaw DNG，通过随包 CLI 实跑 JPEG→JXL→JPEG 严格重构 SHA 相等、混合 1 成功/1 失败、DNG 检查与 dry-run；报告 [run-512vuz2x/report.json](out/v21-e2e/run-512vuz2x/report.json)，5 次调用退出码 0/0/1/0/0。
- **验证**：`cargo fmt --all --check`、严格离线 Clippy、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored` **464 项通过，0 失败，0 忽略**（v20 460 + recovery.rs 3 + import 过滤 1）；打包脚本 4 项通过；CLI 与桌面 Release 构建通过。解压 `out/v21-portable-final/` 后 `python scripts/resume_smoke.py --exe out/v21-portable-final/imag2.exe` 强制结束 64 项批次于 3 项提交后：恢复成功 61、跳过 3、重复恢复 64 全跳过、尾行撕裂与损坏头拒绝、被替换输出保持不变，遗留 1 个 `.imag2-*` 临时文件且目录导入跳过。X-01 门禁已执行。
- **边界**：恢复验证覆盖本机进程中断，不含断电/网络盘；强制结束遗留的 `.imag2-*` 临时文件不自动删除。M6-06 的磁盘满、只读目录、网络盘与长期泄漏仍未验收；干净机、代码签名与 CI 仍待完成。其余见 [TODO](docs/TODO.md)。

## 2026-12-15 · v20 · AVIF 与 DNG 源图预览

[Windows x64 本地测试包](out/imag2-v20-windows-x64-test.zip) 33,940,068 B，161 项，CRC 通过。SHA-256 `0f02f67008c2adb8162fb3bb20cdaa6d2c9054cad81e062670e44bd8ce974014`。未包含用户原片。仅供本地测试，干净机验收与传递依赖许可审计仍待做。修改前源码在 `out/v20-base/`。

- [AVIF 实窗](out/v20-ui-v6ezlcad/avif.png) 5120×2880 → 1024×576，215 ms。原图 `nclx 2/2/2`，AV1 无显式颜色描述。v11 硬件后端在无附件单图且范围一致时接受该组合，RGB 解码按 BT.601 矩阵和 sRGB 解释并标记假设，不做 YUV 直通。输出仍须 1/13/1 limited。随包 [Intel](out/v20-check/intel.json) 与 [NVIDIA](out/v20-check/nvidia.json) 完整解码的 PNG SHA-256 一致。详见 [GPU-AVIF](docs/GPU-AVIF.md)。
- [DNG 实窗](out/v20-ui-v6ezlcad/dng.png) vivo V2324HA 4096×3072 CFA → 512×384，92 ms。`dng::source_preview` 优先复用原 JPEG 逻辑，没有合适候选才用 `dcrawload` 快速显影，按 CICP 转 sRGB。非 ASCII Windows 路径走有界 `dcrawload_buffer`，中文副本与原件 RGBA 一致。已选 JPEG 损坏、超预算仍报错，CFA 禁止 DNG JXL 重压缩。见 [DNG-JXL](docs/DNG-JXL.md)。
- 离线 fmt、严格 Clippy、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored` 460 项通过、0 失败、0 忽略，双 Release 和打包脚本 4 项通过。解压到 `out/v20-portable` 后用 [脚本](out/v20-check/ui.py) 隔离应用目录、PATH 仅 System32，两个窗口的列表及选中图均正常，源哈希未变。新 [同图对照](docs/BENCHMARKS.md) 覆盖普通和原生 PNG、双厂商 AVIF，并修复硬件回读探测改变诊断文本导致的首次精确缓存未命中。
- 后续扩大手机 RAW 方位、压缩 CFA 与 AVIF 布局语料，补真实照片预览延迟分布及显影色彩对照。其余见 [TODO](docs/TODO.md)。

## 2026-12-15 · v19 · libvips 策略扩展与路径统一

[Windows x64 本地测试包](out/imag2-v19-windows-x64-test.zip) **33,931,054 B，161 项，ZIP CRC 通过**。SHA-256 `093908c6456a386062ab3fbe370d85802451de3931f6b3c7d4654544875f4d16`。仅供本地测试，传递依赖许可审计和干净机测试仍待完成。

- libvips 原生 `jpegsave` / `pngsave` / `webpsave` / `tiffsave` 接入共享有界元数据与 ICC 策略：`metadata=strip|preserve|remove_gps`、`color=unmanaged|preserve_icc|convert_srgb`。活动策略要求主 JPEG/PNG/WebP/经典 TIFF 单帧（单图 TIFF 且无 pyramid/subIFD/BigTIFF/properties）；`vips/policy.rs` 统一判定输入布局、目标容器、TIFF 选项与不改工作色空间的动作白名单，拒绝返回 `unsupported_policy`，不静默降级。编码后由 `metadata.rs` / `icc.rs` 独立重开逐字节验证，原生图的内存准入计入附件副本。
- 默认 `strip + unmanaged` 的经典单图 TIFF 也会清理并独立验证 TIFF 目录标签，去掉 libvips 合成的 Software/Description/Orientation 等字段；复杂 TIFF 布局保留编码器目录标签并在验证说明中明确标注。`validate_plan` 的当前源保护同时比较 canonicalize 别名，拒绝经 `..`、符号链接或短名覆盖当前源；快速预览缓存键改为哈希原始路径字节，避免非配对代理码元碰撞。
- 预览色彩顺序统一：生成标准 sRGB RGBA8 前，libvips 路径带 profile 的 `PreserveIcc` 先在原工作色空间完成用户动作，再做显示转换；硬件与 raster 路径仍按显示需要提前转换并明确标注。新增 P3/gamma 顺序回归与 JXL/原生跨路径测试覆盖。
- 路径边界统一到 `imag2_core::native_path`：Windows 路径边界和 CLI/桌面显示使用原生分隔符，保留 URL、UNC、扩展路径与非配对代理码元；批次计划以 `Arc<HashSet<String>>` 共享源路径索引，避免逐作业复制。
- 验证：`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored` **456 项通过、0 失败、0 忽略**；CLI/桌面 Release 构建通过，4 项打包脚本测试通过。隔离解压 `out/v19-portable-check-20261215` 后随包 CLI `doctor` 加载 libjxl 0.13.0 / libvips 8.19.0 / LCMS 2.20；`examples/vips-photo-srgb.json` 转换 2 个带 Display P3 ICC 与 EXIF 的样本成功（32×24，输出 ICC 为 sRGB，EXIF `ImageDescription` 保留，2/2，报告 [report.json](out/v19-smoke/report.json)）。实窗策略控件/路径显示尚未做人工点击验收。
- 下一步：扩大真实相机样本的元数据/ICC 兼容矩阵（多页/子 IFD、CMYK/HDR/16 位、损坏 EXIF/GPS、超长 XMP），补同一图片的预览/精确导出像素差与耗时基准；评估跨任务复用已解析元数据/ICC、惰性颜色管线避免 PreserveIcc 全尺寸重导入、选择性元数据/输出 profile 策略。详见 [TODO](docs/TODO.md)。

## 2026-12-15 · v18 · HEVC/Intel 量化与硬件元数据/ICC

[Windows x64 本地测试包](out/imag2-v18-windows-x64-test.zip) 33,878,740 B，160 项，CRC 通过。SHA-256 `227b1722ab2038fc614bda3562877c398b2c49a859513f139951e9459a37f043`。解压到 `out/v18-portable-final` 后，随包 CLI 执行 Intel HEIC IQ+、保留 EXIF/XMP 与 RGB ICC 并独立回读成功（[报告](out/v18-check/package-run-final.json)，50 ms，峰值约 526.7 MB）。仅供本地测试，传递依赖许可审计和干净机测试仍待完成。

- `quantization=standard|iq|iq_plus` 现覆盖 AVIF 与 HEIC，原生 NVIDIA 与 Intel 均接入（后端版本 v10）。NVIDIA HEVC IQ 用空间 AQ 4，HEVC IQ+ 用 32×32 CTB Delta QP；Intel HEVC 用 4×4 ROI Delta QP（IQ/IQ+ 为 ±1/±2），Intel AV1 用 64×64 七档分段（步长 2/4）。FFmpeg 兼容桥对 NVIDIA 只允许标准模式，显式 Intel 不受 `IMAG2_FFMPEG` 影响。实现、验证串与边界见 [GPU 直连](docs/GPU-DIRECT.md) 和 [参数](docs/PARAMETERS.md)。
- 硬件导出 AVIF/HEIC 现支持 `metadata=strip|preserve|remove_gps`（本项目布局的 EXIF/XMP）与 `color=unmanaged|preserve_icc|convert_srgb`（RGB ICC）。`hardware/bmff.rs` 重建规范 `meta` 前缀和附件：`cdsc` 引用 Exif/XMP 项、ICC 写入 `colr` `prof` 属性并重算 `iloc` 偏移；写后由 `bmff::read` 严格解析、逐字节核验、独立 libheif 完整解码。解码到 PNG/JPEG 时复用 `vips.execute_with_metadata` 应用同一策略。第三方 HEIC 的受限 RGB ICC 保留已实测（[报告](out/v18-check/thirdparty-report3.json)，源为通用解析布局，Strip 元数据并保留 ICC）。
- 验证：`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored` 440 项通过、0 失败、0 忽略；CLI/桌面 Release 与测试包生成通过。新增 `bmff` 2 项单元测试与 [hardware_v18](crates/imag2-app/tests/hardware_v18.rs) 的 96 组 ignored 硬件矩阵（2 厂商 × 2 格式 × 3 档量化 × 8/10 位及 cs420/cs420_hq × Preserve+PreserveIcc 或 Strip+ConvertSrgb），11.40 s 全通过；此前 CLI 端到端检查还覆盖 GPS 删除拒绝条件、直通 NV12 转码、解码回 PNG 等，报告样本在 `out/v18-check/`。
- 本版只证明新量化模式真实生效、可往返且元数据/ICC 正确，不对 HEVC/Intel IQ 的普遍画质收益作结论。下一步做独立照片/文字/截图的质量与体积对照、补第三方 HEIC ICC 永久硬件测试和 HEIC/Intel 量化控件实窗点击。

## 2026-12-15 · v17 · NVIDIA AVIF 自适应量化已验收

[Windows x64 本地测试包](out/imag2-v17-windows-x64-test.zip) 33,846,794 B，160 项，CRC 通过。SHA-256 `154787d51262bc3b7533756a0e117a0cd3541e20d71e91a6b6091e7d318af0ab`。仅供本地测试，传递依赖许可审计和干净机测试仍待完成。

- Rust、C ABI 和 NVENC 已接通。两厂商 `Transcode` 都为 64 B，重编原生模块时须同步。IQ 使用 Spatial AQ 4，IQ+ 使用 64×64 偏移图。CPU 从已打包的 YUV 读取，显存直通在最终表面运行 CUDA PTX，只回传 8×8 亮度统计。按模式和位深独立试编码，与标准对照并验证回读。详见 [GPU-DIRECT](docs/GPU-DIRECT.md) 和 [参数](docs/PARAMETERS.md)。保持 schema 3，默认省略量化字段，非标准模式需 v17。
- RTX 5060 / 610.62。`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored`（437 项，0 失败，0 忽略）、CLI 与桌面 Release、4 项打包测试通过。显式 FFmpeg 9.1 另验 IQ 拒绝与 HQ AVIF/HEIC 导出及预览。`cuda_iq_matches_host_and_changes_the_encoded_frame` 确认 8/10 位整帧、裁剪与裁剪后旋转，三种模式各自的主机和显存输出字节一致且不同模式互异。
- [全组合结果](out/v17-check/20261215-101231-755470/results.json) 与 v16 对照，32 组默认 AVIF 和解码 PNG 双哈希全部相同。64 对同体积 SSIMULACRA2 平均差分别为 IQ +0.365 和 IQ+ +0.322。照片平均提升，仪表盘平均接近零，保持标准默认。[测量范围与复现](docs/BENCHMARKS.md)。
- 隔离解压、PATH 仅 System32，随包 [IQ+ 示例](examples/nvidia-avif-iq-plus.json) 将 03712 原图转为 5120×2880 10 位 AVIF，[独立回读成功](out/v17-portable/report.json)。[实窗精确预览](out/v17-ui-ri408f8_/output.png) 用 [验收脚本](out/v17-check/ui.py) 复现。
- 下一步优先扩大独立照片与截图样本，检查 P010 Q88 的 IQ 回退，补多款驱动复测。HEVC、Intel 暂不开放量化调优。其他方向见 [TODO](docs/TODO.md)。

## v17 前期记录（历史，以下缺口已完成）

### 已完成（仅由子智能体 iqui 核对格式，未运行 cargo 编译/测试）
- `crates/imag2-core/src/lib.rs`：新增公开 `Quantization { Standard（默认，serde 省略）, Iq, IqPlus }`；只在 `EncoderConfig::Avif` 增加 `quantization`，旧 AVIF JSON 逐字节保持，HEIC 拒绝非标准，含非法值与迁移测试。
- `apps/desktop/src/forms.rs`、`main.rs`、`tests.rs`：AVIF 独立“量化优化”三档选择，默认标准；IQ/IQ+ 仅允许原生 NVIDIA（自动路由优先 NVIDIA），Intel 和显式 `IMAG2_FFMPEG` 即时提示并保留用户选择，不静默降级；覆盖三档 × 8/10 位 × 两种 4:2:0 的工作流往返和拒绝测试。子智能体 `iqui` 已结束。
- `crates/imag2-adapters/src/hardware/codec.rs`：`EncodeOptions` 增加 `quantization`；`Codec::test` 增加量化参数并生成 IQ 探针样本；`encode` 层拒绝非标准量化搭配非原生 NVIDIA AVIF。**注意：尚未把 quantization 传给底层 C++。**
- `crates/imag2-adapters/src/hardware/gpu.rs`：从 AVIF 读取量化模式，校验原生 NVIDIA/未设置 `IMAG2_FFMPEG`，IQ/IQ+ 独立探针槽，IQ+ 估算新增 8×8 方差图和 64×64 偏移图内存，报告追加量化方式，后端修订 v9。

### 待实现（新会话从这里继续）
1. `crates/imag2-adapters/native/nvidia.cpp` 与 `native/transcode.h`：给单帧编码路径加入实际 NVENC 量化参数。IQ：`rc.enableAQ=1; rc.aqStrength=4`。IQ+：`qpMapMode=NV_ENC_QP_MAP_DELTA`，按 AV1 64×64 超块（HEVC 不使用）生成每块 `int8_t` 偏移，通过 `NV_ENC_PIC_PARAMS.qpDeltaMap`／`qpDeltaMapSize` 提交；保持现有 `CONSTQP`、P1/P4/P7 与 HQ，不启用时域滤波。验证驱动读回和同步 EOS 语义。对 UHQ 的前期结论：关闭 tf 后与 HQ 输出相同，不计划开放。
2. `crates/imag2-adapters/native/` 新增/接入 CUDA 局部统计内核（计划：8×8 亮度方差，显存中统计，映射到 64×64 超块后只回传小统计/偏移；需处理显存 pitch、位深 NV12/P010 10 位有效位、裁剪/旋转后的可见区域，以及设备失败时的明确错误）。或先实现 CPU 统计并明确其只服务非直通路径，再考虑直通；但直通路径必须确认真实生效，不能静默忽略 IQ+。
3. `crates/imag2-adapters/src/hardware/native.rs`：扩展现有 `imag2_nv` FFI 或加新入口，传量化模式/偏移图；补齐 `EncodeOptions` 字面量字段（`native.rs` 约 137、398、486、512 行；`gpu.rs`/`codec.rs` 新增处）。`Codec::test` 的调用与 FFmpeg 分支需确认编译。`gpu.rs` 直通调用 `vendor.transcode` 也必须把量化参数传下去，不能仅预检通过。
4. 更新 `docs/GPU-AVIF.md`、`GPU-DIRECT.md`、`PARAMETERS.md`、`TODO.md` 和 README；当前尚无这些文档的 v17 更新。至少验证默认 `standard` 的旧工作流输出与 v16 SHA-256 相同、Intel/HEVC/FFmpeg 标准路径不受影响。

### 评测准备（子智能体 iqbench 已完成脚本）
`imag2/out/v17-check/check.py` 已交付：在 imag2 根目录运行 `python out/v17-check/check.py --full` 为 P7、Q75/Q88 两质量全组合共 64 对；默认 32 对；`--small` 快速 8 对。脚本设 `verification.method` 校验 IQ/IQ+ 标志（沿用当前 `gpu.rs`）。已实测 `python out/v17-check/check.py --baseline-only --exe target/release/imag2-v16.exe`：16 组 v16 基线，4.533 s、两次 CLI 启动，结果 `out/v17-check/20261215-011742-058914/results.json`。最终全组合基线 `python out/v17-check/check.py --full --baseline-only --exe target/release/imag2-v16.exe`：仅两次 CLI、32 个结果、7.686 s，结果 `out/v17-check/20261215-011821-340501/results.json`。同体积插值、精确相等、缺端点、拒绝外推均有内存测试；结果含 rows、matched（候选/标准、low/high、绝对与百分比字节变化、双 hash、分数和差值）和 groups。样本为 03502/03585/03594 及 v16 的 screen（与前轮 iq-probe 六张照片不同；03594 实际为 5120×3000，取 1536×1024 原尺寸中心裁片），按相邻标准质量码流大小插值作同体积 SSIMULACRA2 对照。**这是评测脚本已验证，不是 v17 输出或画质已验证**；待原生 IQ 实现后可运行。

### 已有实验依据（v15 后的独立原型，不是 v17 代码）
`out/iq-probe/scores.json`（AV1）与 `scores-hevc.json`：24 组裁片同体积分数差，AV1 AQ4 8 位 +0.379、10 位 +0.330，AQ8 8 位 +0.346、10 位 −0.158；简单方差 DQP 图 AV1 8 位 +0.268、10 位 +0.308，12/12 正收益。HEVC AQ4 8 位 +0.077、10 位 −0.152，明显不如 AV1。Intel VPL 实验接口 perceptual 参数可回读但本机 AVIF 输出字节完全相同，HEVC 初始化返回 −15，所以 v17 只开放原生 NVIDIA AVIF。原型脚本在 `out/iq-probe/{build.py,mapped.py,score.py,hevc.py}`。

### 基线与可用版本
源码改动前快照：`out/v17-base/{apps,crates}`；v16 CLI 副本：`target/release/imag2-v16.exe`。最近完整通过验收的版本是 v16（见下节），**不是当前未编译的 v17 源码**。

## 2026-12-15 · v16 · 高质量色度采样

[Windows x64 本地测试包](out/imag2-v16-windows-x64-test.zip) 33,826,944 B，SHA-256 `d7bb9ffad49607fb016ba682ca7272fca3d531bfcf42f78f2d8932b3812c0814`。隔离解压后用随包 [HQ 预设](examples/nvidia-avif-hq.json) 处理 03712，5120×2880 AVIF 10 位，NVENC 和独立 libheif 回读均通过。[实窗输出及精确预览](out/v16-ui-9uqek51q/output.png)。

- schema 3 新增 `chroma=cs420_hq`。原有 `cs420` 保持默认。NVIDIA、Intel 的 RGB8 硬编码入口和显式 FFmpeg 桥均接入 HQ，硬件后端修订 v8。已有 YUV 直通不再采样。[实现和边界](docs/GPU-DIRECT.md)。
- 离线 fmt、Clippy `-D warnings`、全量含 ignored 431 项、FFmpeg HQ 单测、4 项打包测试、ZIP CRC 通过。标准模式与 v15 对照 28 份编码和解码哈希一致。HQ 的 28 组对照有 27 组提升，[数据与复现](docs/BENCHMARKS.md)。旧源码快照在 `out/v16-base/{apps,crates}`。
- 本轮完成 IQ 方案第一步。未改 QP、AQ、驱动预设。下一步可用 `out/iq-probe` 的实验证据继续独立调优量化。

## 2026-12-14 · v15 · 5K 性能与工作流草稿

[Windows x64 本地测试包](out/imag2-v15-windows-x64-test.zip) 33,811,804 B，SHA-256 `0978d6ed3cab66852e039497383d0b49040b150c7253d4fc01d7dfd3ce316bb3`。CRC 通过。隔离 LOCALAPPDATA，PATH 仅 System32，解压后最大样本 03712 无损转码、全部 RGBA 和 ICC 逐字节验证通过。沿用 schema 3 和 v14 依赖，许可证审计仍待办。

- [设置实窗](out/v15-ui-pj_n1sm2/settings.png) 默认 4096 MiB、2 文件并发。CLI run 和桌面启动按 CPU 数整除启动文件并发，限 1–12，显式 `--backend-threads` 仍为 1–64。库 API 的默认线程仍为 2。原 1024 MiB 对 145 张无损 JXL、NVIDIA AVIF 和严格 JPEG 重构全部预检失败。新版四种流程均 145/145 通过预检，JPEG、AVIF、无损 JXL 真实导出 435/435 成功。严格 JPEG 重构只抽测 3 张，仍需重构数据。
- `jxl/pipeline.rs` 独立的选中帧缓存按 SHA-256、布局与调度配置复用解码像素，最多 96 MiB 且不超过当次预算的 1/8。快速模式 100 ms 防抖，精确 200 ms。`hardware/yuv/avx2.rs` 加速 8/10 位主机转换，`vips.rs` 复用 ICC 验证结果。详见 [基准和边界](docs/BENCHMARKS.md)。
- `apps/desktop/src/document.rs` 在正常关窗时自动保存有效未命名工作流，草稿不包含输入、队列或设置。普通启动恢复，`--preset` 优先。已命名工作流只经确认写回。实测 [添加动作](out/v15-ui-pj_n1sm2/actions0.png) 后直接关闭，再启动 [恢复动作](out/v15-ui-pj_n1sm2/actions1.png)。
- fmt、离线严格 Clippy、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored` 共 426 项、双 Release 和 4 项打包测试通过。基线快照 `out/v15-base/{apps,crates}`。历史记录中的线程、内存与退出行为以 v15 为准。


## 2026-12-14 · v14 · 桌面图标与发布包精简

[Windows x64 本地测试包](out/imag2-v14-windows-x64-test.zip) 33,786,237 B，SHA-256 `685806c78af4f45ed176bc34e067125c1b0b975cc990b17b08a7ab69cb125f5b`。158 个文件，72 DLL，ZIP CRC 通过。比 v13 减少 1,862,371 B（5.22%）。许可审计仍待完成。

- [标题栏](out/v14验收/window.png) 使用原始 flux-operator.svg。Windows 资源组 1 含 16–256 px 共十档，运行 `python scripts/generate-icon.py` 可重建 ICO。[关于页](out/v14验收/about.png) 仅显示 libvips、libjxl、HEIC 验证库，保留代理和离线补装。FFmpeg 桥接仍可由 CLI 启用。
- 不再注册 Rust raster 或让 JXL 回退至该后端。保留测试对照实现和共用尺寸计算。旧工作流显式指定 raster 时提示改用 vips 或 auto，先在副本上复核效果。普通像素处理需 libvips，严格 JPEG 重构可在缺少 libvips 时独立运行。显示预览验证已缩小的帧，不再重复复制。
- 同图标双后端对照 ZIP 35,723,806 B。移除后端后桌面程序 31,453,696 → 30,264,320 B，CLI 8,412,160 → 6,108,160 B，两个 ZIP 成员压缩后合计少 1,292,941 B。清单另省去 libvips-cpp-42 和独立 JXL 目录的 gif、jpeg62、libpng16、libsharpyuv、libwebp、zlib1。官方开发归档和许可证保留。
- 全量离线含原生和硬件测试 420 项、fmt、严格 Clippy、双 Release 构建、4 项打包测试通过。解压至中文目录，PATH 仅 System32，隔离 LOCALAPPDATA，deps 通过，PNG → 无损 JXL 逐样本相等，智能裁剪反相 → 128×128 WebP 完整解码通过。实窗确认图标和关于页。以下均为历史记录。

## 2026-12-14 · v13 · libvips All 与输出扩展

[Windows x64 测试包](out/imag2-v13-windows-x64-test.zip) 共 35,648,608 B，SHA-256 `eea2942acc18e0242e1ccb13f85cab8348d957c70f8817af1afaf4c0ebc6b163`。ZIP CRC 通过，165 个文件含 79 个 DLL、41 个配置文件和 20 个工作流。以下旧版记录仅供追溯。

- 默认加载和补装 [官方 x64 All 8.19.0](https://github.com/libvips/build-win64-mxe/releases/download/v8.19.0/vips-dev-x64-all-8.19.0.zip)，归档 SHA-256 `93ec360ed025340fc50772a1cf708713c2b2f0031f79aaa56887073ec9ca49e9`。旧 Web 版留存。显式 DLL 覆盖仍优先。`imag2 deps` 检查实际路径和模块注册。Poppler、JXL、Magick、OpenSlide 分别通过 PDF、JXL、PPM、分块 TIFF 实际解码。通用 Magick 和 OpenSlide 暂不开放给工作流。
- [中文指南](docs/LIBVIPS.md) 列出 6 组 23 个输入、16 类 214 个动作和 7 组 22 个原生输出。桌面“全部分类”分别显示 24、224、32，包含自动识别、常用动作及其他输出路径。筛选不会改写当前输入或输出。schema 仍为 3。
- `vips::readback` 统一导出验证与精确预览的解码器。FITS 和 NIfTI 在私有目录生成文件后写入引擎临时文件。niftiio 在 Windows 下无法重开中文路径，因此对非 ASCII 输入保留临时副本直到延迟像素求值结束，输出从实际写入的文件复制回读。仅支持单文件 NIfTI-1，系统临时目录需为 ASCII 路径。
- `cargo test --offline --workspace --all-targets --quiet -- --include-ignored` 共 420 项通过，0 失败、0 忽略。`vips_actions` 实跑 214 项，`native_file_savers_round_trip` 遍历 22 个输出。`vips_native` 对十种新输出验证精确预览、中文路径和导入，JP2、JXL、QOI、PPM、NIfTI 另做 RGB 逐像素比对。fmt、严格 Clippy、CLI 与桌面 release 构建、352 项目录复核、4 项打包测试均通过。
- 测试包解压到中文目录后，实测 [输入](out/vips-ui-check/v13-input.png)、[动作](out/vips-ui-check/v13-actions.png)、[搜索](out/vips-ui-check/v13-search.png) 和 [JPEG XL 精确预览](out/vips-ui-check/v13-output.png)。CLI 仅保留 System32 搜索路径，随包智能裁切和反相示例成功写出 [128 × 128 WebP](out/v13%20验收/转换结果/pillow_inverted_128.webp) 并完整回读。

## 2026-12-14 · v12 · GPUI 与 libvips 原生工作流

当前测试包 [imag2-v12-windows-x64-test.zip](out/imag2-v12-windows-x64-test.zip) 共 27,731,592 B，SHA-256 `214f5e7231b5f9af48022da1a062cbc812ba386c8e10368930130686978b24bd`。`scripts/package_release.py` 现在检查桌面 GUI 子系统 2 和 CLI 控制台子系统 3。ZIP CRC 通过，97 个成员含 52 个 DLL 和 20 个工作流。旧版记录供追溯。

- 先看 [中文操作指南](docs/LIBVIPS.md)。当前 schema 3，v1/v2 由 `migrate_workflow_json` 读取。`vips::catalog` 将 8.19.0 目录整理为 12 输入、16 类 208 动作、4 组 12 输出。`imag2 vips` 列表，`imag2 vips NAME` 查询字段。GPUI 的 `vips_ui.rs`、`controls.rs` 与 CLI 共用此目录。`python scripts/generate_vips_catalog.py --check` 复核 293 个原生操作。
- `vips/native.rs` 管理原生图，`dispatch.rs` 负责属性与对象生命周期，`export.rs` 负责单文件写入和回读。`draw_mask` 的蒙版必须物化，直接传入延迟加载的灰度 PNG 曾导致访问异常。保留该回归样本。JPEG XL 像素用 Auto 和内存交接。原生扩展仅支持 Strip 和 Unmanaged。随包未启用 fwfft，四个依赖操作不列入菜单。HEVC 仍走专用硬件后端。
- 验收通过 `cargo fmt --all --check`、严格离线 Clippy、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored`（416 项，0 失败，0 忽略），两程序 release 构建。`vips_actions` 用指定类型图像执行全部 208 项，`native_file_savers_round_trip` 覆盖全部编码器。`vips_native` 检查 SVG、无头 RAW、RGB16 PNG 的两种预览、预算和同名保护。界面验收见 [输入](out/vips-ui-check/final-input.png)、[动作](out/vips-ui-check/final-actions.png)、[输出](out/vips-ui-check/final-output.png)。
- 后续可扩展多文件图层来源、动画帧时序和原生高级元数据策略。若更换运行库，先重新核验实际可调用操作，再更新目录、动作夹具和打包清单。以下 v11 及更早记录中的 schema 和功能范围按各版理解。

> 2026-12-14 v11 已交付。桌面与 CLI 默认逐源同目录并自动编号，`--output-dir` / `run --output` 指定公共目录。依赖管理仅补缺失项，支持 HTTP CONNECT 代理、直连、仅离线与可选 FFmpeg 9.1。测试包 [imag2-v11-windows-x64-test.zip](out/imag2-v11-windows-x64-test.zip) 27,341,052 B，SHA-256 `83a6925e5b36ae2038ccee931b05312c7c4d4ee704fa0d98bcb422a24666b5af`。下文早期默认输出和依赖分发记录仅供历史对照。

> 2026-12-14 更新。v10 交付 **外部依赖的自动寻找与下载**（M6-08 的一部分）与**可移植 Release 测试包**。`crates/imag2-adapters/src/runtime.rs` 统一搜索根：exe 旁 `third_party` → `%LOCALAPPDATA%\imag2\runtime` → 仅当 exe 位于项目 `target/` 下才用源码 `third_party`；图片父目录、cwd、整条 PATH 都不再参与这些 DLL 的搜索。`crates/imag2-app/src/dependencies.rs` 只读检测 libvips/libjxl/HEIC/ffmpeg/tar，`install` 是唯一联网入口（桌面“关于”页按钮或 `imag2 deps --install`）：HTTPS（rustls + webpki-roots）+ 锁定 SHA-256 + `.part` 原子改名 + staging 解压，校验失败不替换现有安装。系统 Schannel 的 curl 在本机不可用（`SEC_E_NO_CREDENTIALS`），内置 ureq 实测可下载；Windows `tar.exe` 实测可解 zip 与 7z。预览服务新增权限回退：持久缓存不可写时改用会话临时目录，再不行只保留快速预览并在预览面板显示提示；输出错误带目标路径与权限提示，桌面默认输出改为 `Pictures\imag2`。便携目录从空 `LOCALAPPDATA` 离线/联网安装均成功，只用用户运行库完成 5K JXL→JPEG（输出 SHA-256 `0c5b8896…2dce2`，与工作区结果一致）；`imag2-app` 17 项、桌面 59 项、fmt 与严格 Clippy 通过；测试包 `out/imag2-test-package.zip`（27,298,610 B，SHA-256 `8fa5d0bd…d606f`）。剩余：实窗验收、CI、完整许可证清单与干净机验收。

> 2026-12-14 更新。v9 交付 [第三方 HEIF 的干净光圈 `clap`](docs/HEIF-INPUT.md)。容器的三种变换属性现在共用一条按 `ipma` 关联顺序排列的变换链（`Rotate`/`Flip`/`Crop`），`Layout::display_info()` 折叠该链，所以同一组光圈数字在旋转前后指的是不同像素，两种顺序都实测。只接受整像素光圈：libheif 会把半像素光圈四舍五入（实测 255.5 → 256 宽、半像素偏移左界取 128），imag2 明确报 `unsupported`。显示几何小于编码几何时，注入的操作序列用编码几何校验、内存预留在显示尺寸之外补回编码帧。5 个样本与 pillow-heif 独立解码逐像素最大差 1（小图 0），显存直连两家 8/10 位 5 组 45.67–52.03 dB。另有真实布局回归夹具 `aperture-512x384.heic`、`small-aperture-96x64.heic`。全量离线 394 项（6 个包、全部 target，`--include-ignored`）、fmt 与严格 Clippy 通过；后端版本仍 v7、schema 2。

> 2026-12-14 更新。v8 交付 [第三方 HEIF 的 `irot`/`imir` 方向属性与驱动下限回退](docs/HEIF-INPUT.md)。属性按 `ipma` 关联顺序展开成普通旋转/翻转，落在编码几何之外，所以码流、设备缓冲与读回复核都不变，而尺寸约束、用户操作、报告和预览改用显示几何；显存直连命中时仍由 CUDA 内核或 oneVPL VPP 完成。10 个变体与 pillow-heif 独立解码逐像素最大差 1，两家 8/10 位共 5 组显存样本 45.74–51.32 dB。另实测 NVDEC 在 192×144 以下不肯创建解码器，第三方文件改为回退 libheif，自家输出仍把驱动失败当错误。`cargo test --offline --workspace --all-targets -- --include-ignored` **388 passed / 0 failed / 0 ignored**，fmt 与严格 Clippy 通过。后端版本仍为 v7，schema 2。

> 2026-12-14 更新。v7 交付 [Intel VPP 裁剪/旋转/翻转与第三方 HEIC 单图输入](docs/GPU-DIRECT.md)。Intel 8 种正交变换 × 8/10 位与主机重排逐样本相等，8 组大图三轮中位加速比 **3.04×**；第三方单图 HEIC 可直接导入并走硬件解码，无操作 PNG 与 pillow-heif 逐像素最大差 1，范围见 [HEIF 输入](docs/HEIF-INPUT.md)。`doctor --gpu` 四项联合探测通过。全量离线 384 项（含原生硬件）、fmt、严格 Clippy 与两个程序构建通过。后端版本 v7。

> 2026-12-14 更新。v6 交付 [双厂商设备表面传递、对齐裁剪与 CUDA 旋转翻转](docs/GPU-DIRECT.md)。[诊断](out/m5-v6/roundtrip/doctor.json) 16 项编解码、8 组联合探测通过。离线全量含原生硬件 367 项、显式 FFmpeg 另 9 项、fmt、严格 Clippy、CLI 和桌面构建均通过。下文 v5 主机中间帧是历史基线。

> 2026-12-14 更新。M4-11 已接入 [LinearRaw 无损和有损 JPEG 条带/分块](docs/DNG-JXL.md)。CLI 与桌面构建、fmt、严格 Clippy、全量离线 366 项（含原生和硬件）通过。两份 [真实导出](out/m4-ljpeg/final.json) 与 [七份外部交叉验证](out/m4-ljpeg/final-crosscheck.json) 通过。此前“只支持未压缩条带”是旧版限制。

> 2026-12-13 更新。当前优先 **M4 DNG**。已交付 [DNG 1.7 无损 JPEG XL 条带写入、回读和相机内嵌预览](docs/DNG-JXL.md)。全量离线 354 项通过，含原生库、相机与硬件测试。随后增加运行中关窗保护，复跑桌面 59 项、fmt、严格 Clippy、两个程序构建及[真实窗口混合导出](docs/DESKTOP-ACCEPTANCE.md)通过。以下 M5 数字为上次基线。

> 最后更新 2026-12-13。M5 v5 已完成 [双厂商硬件资源复用与中间帧加速](docs/GPU-DIRECT.md)，16 个同位深转码组合的中位加速比 5.02×（本机 dev）。[桌面顶栏](out/m5-header/header.png) 已合并为两行，工作流在流程页签右侧。全量 334 项通过。旧 v4 结果仅供对照。
> 新会话先读 §1、§4、§8。事实来源：[README](README.md)、[参数](docs/PARAMETERS.md)、[TODO](docs/TODO.md)、[组件契约](docs/COMPONENT-CONTRACTS.md)、[原生依赖清单](third_party/README.md)。
> 软件项目未启用 `.research` 账本，文档与可复现测试作为证据。本目录没有 `.git`，不能使用 git diff/status；修改前先读文件。

## 1. 当前状态

- **v13 原生文件工作流**。当前 schema 3，默认选用 libvips All。能力、测试与使用边界见本文开头和 [原生操作指南](docs/LIBVIPS.md)。以下里程碑记录中的版本按当时状态理解。
- **v11 依赖与输出（历史基线）**。入口见 [README](README.md)、[组件契约](docs/COMPONENT-CONTRACTS.md)。安装使用内嵌锁，代理按命令行或桌面输入、`IMAG2_PROXY`、`HTTPS_PROXY`、`HTTP_PROXY`、`ALL_PROXY` 取值。校验后再安装，Windows 目录改名临时拒绝时有限重试。首次直连下载校验成功但 libvips 目录移动曾报 os error 5，离线重试成功，未改权限。FFmpeg 9.1 已用锁定的 Gyan ZIP 完成离线解压和定位，未替代默认 SDK。HEIC 独立验证库仍随包提供。`plan_batch_beside_sources` 按 job ID 固定输出根，同目录 `Number` 保护所有源名，包括通过短路径父目录引用的缺失源。当时工作流 schema 为 2。
- **v11 验收（历史基线）**。全量 `cargo test --offline --workspace --all-targets --quiet -- --include-ignored` 400 项通过，fmt、严格 Clippy 与两个 Release 构建通过。`python scripts/smoke_runtime.py` 在 [隔离目录](out/v11-proxy-ccn6cz7b/installed.json) 验证代理拒绝时未直连、GitHub 两个归档及重定向共 4 次 CONNECT、已安装后零访问、逐源双目录与二次编号、公共目录。解压包 94 个条目、52 DLL、CRC 通过。[实窗](docs/DESKTOP-ACCEPTANCE.md) 默认模式、目录切换、关于检测、已齐全时离线安装和两张同名 5K JXL 转 JPEG 通过，与 CLI 输出 SHA-256 `0c5b8896…2dce2` 一致。待补普通用户目录缺库实窗联网、干净机及许可审计。当前 v13 验收数字见本文开头。

- **M6-08 依赖分发（2026-12-14 部分交付）**。搜索顺序固定为 `<exe>/third_party` → `%LOCALAPPDATA%/imag2/runtime` → 仅当 exe 位于项目 `target/` 下的源码 `third_party`；`runtime::roots()` 是唯一入口，`system32()` 只作后备，ffmpeg 仍允许 PATH。`dependencies::check` 真正加载库后再报告版本与路径，`install` 按 `third_party/dependencies.lock.json` 的 SHA-256 逐个归档校验：优先复用 `runtime/downloads`，否则 `https_only` 下载到 `.part`、校验后原子改名，再用 `%SystemRoot%/System32/tar.exe` 解到 staging、确认目标在运行库根内且非符号链接后整体 rename；任何一步失败都保留旧安装。桌面入口在“关于”页，CLI 为 `imag2 deps`（只读，缺失时退出 1）与 `imag2 deps --install [--offline]`；普通启动、预览、转换从不联网。权限方面：工作区文件被打了 Low 完整性标签，Low IL 进程不能写 Medium 目录，因此本轮加了预览缓存回退（持久目录失败 → 会话临时目录 → 仅内存快速预览）、带路径与提示的输出错误、默认输出 `Pictures\imag2`，并把发布物做成 zip（资源管理器解压后为正常完整性）。便携实测：空 `LOCALAPPDATA` 下离线与联网安装、5K JXL 转换、桌面 `--help` 均通过；`cargo test --offline --workspace --all-targets -- --include-ignored` 全量通过（含原生与硬件用例）。

- **M5 v7**。Intel 的裁剪、旋转与翻转改由同一 oneVPL 会话内的 VPP 完成：输入 surface 的 `Info.Crop*` 决定源矩形，`mfxExtVPPRotation` 与 `mfxExtVPPMirroring` 表达方向（镜像作用在旋转之后），输出 surface 直接送编码器。`doctor --gpu` 的联合探测对两家都做裁剪加旋转，Intel 走 VPP。第三方 HEIF 由 `hardware/heif.rs` 做通用 ISOBMFF 解析（`pitm`/`iinf`/`iloc`/`iprp`/`hvcC`/nclx），严格解析失败才启用；超出单 IDR 硬件假设时回退 libheif。grid、多图、辅助图、`irot`/`imir` 明确拒绝。版本 v7，schema 2。

- **M5 v8**。`irot`/`imir` 已是通用解析的一部分：属性按 `ipma` 声明顺序生效（与 libheif `box.cc` 一致），重复即报格式错误，展开成 `Rotate`/`Flip` 插在操作序列最前面，所以纯 CPU 与显存直连共用一份语义。`Layout` 因此有编码几何（`ispe`/`hvcC`/SPS/设备缓冲）与显示几何（`display_info()`，供 `256..8192` 偶数约束、操作、预估、报告、预览）两份尺寸；libheif 回读置 `ignore_transforms` 以免转两次。驱动自身的最小帧尺寸（实测 NVDEC 需 ≥192×144）不再是文件错误：通用解析来的文件遇到 `ProcessingFailed` 回退 libheif，自家文件仍直接上抛，RGB 转码路径不会被驱动失败触发。grid、多图、辅助图、`clap` 仍拒绝。回归夹具 `crates/imag2-adapters/src/hardware/rotated-256x192.heic` 与 `small-96x64.heic`。

- **M5 v9**。`clap`（干净光圈）进入通用解析：`Layout::orientation` 换成 `ipma` 关联顺序的变换链 `heif::Transforms`（`Rotate`/`Flip`/`Crop`），`display_info()` 折叠整条链，所以光圈放在旋转之前或之后都成立且指不同的像素。矩形在解析期按当前画面解算并做边界校验，后端不再换算。只接受整像素光圈：libheif 会把 255.5 宽取整成 256、把半像素偏移的左界取 128，imag2 报 `unsupported`。显示几何会小于编码几何，因此 `check_job` 用编码几何校验注入后的操作序列，`admit` 在显示尺寸的内存预估之外补回整张编码帧。实测 5 个样本与 pillow-heif 逐像素最大差 1（96×64 小图 0，走 `libheif CPU HEVC`，证明回退路径只裁一次），两家 8/10 位显存直连 5 组 45.67–52.03 dB。回归夹具 `aperture-512x384.heic`、`small-aperture-96x64.heic`。全量离线 394 项、fmt 与严格 Clippy 通过；后端版本仍 v7，schema 2。
- **实测**。`scripts/gpu_geometry.py` 同一批 5K 和 24MP，三轮 dev 中位数，[v5](out/m5-v6/v5/results.json) 到 [v6](out/m5-v6/final/results.json) 的 8 组 NVIDIA 几何转码中位加速比 2.73×，RGB PSNR 最低 45.817 dB，SSIM 最低 0.977892。Intel 用同一脚本的 `--vendor intel`，[v5 基线](out/m5-v7/intel-baseline/results.json) 到 [v7](out/m5-v7/intel-final/results.json) 中位加速比 3.04×，PSNR 最低 46.363 dB，SSIM 最低 0.979027。另有 [整帧](out/m5-v6/whole/results.json) 与 [跨厂商验证](out/m5-v6/roundtrip/results.json)。容器和验证仍需要主机资源。NVENC 没有驱动内缩放（实测只有左上角裁剪），缩放仍留 CPU。

- **M4-10**。`crates/imag2-adapters/src/dng/preview.rs` 只解码选中的单条 JPEG，主 RAW 无需可重压缩。`render_interactive` 共用快速缓存与生成许可，桌面固定请求源图，不应用编辑动作。缩略图 96 边、选中图 512 边。Sigma 选中图用 640×480 档，窗口生成 69 ms，切回命中 0 ms。1024 边会触发 5424×3616 档，dev 下约 4.9 秒。三档原片与压缩副本 RGBA 全等。没有 JPEG 不影响导出预检。`scripts/desktop_dng_preview.py` 使用本机 144 DPI 坐标和隔离目录。`Desktop::should_close` 在 Running 阶段拒绝关窗并提示等待或取消，避免未完成验证就退出。实测关窗后 2 份输出通过 `verify-dng`，已有压缩副本按预期失败。详情见 [验收截图](out/m4-preview/guarded/selected-6.png)。
- **M4-11**。`dng-jxl` v2，schema 仍为 2。[原工作流](examples/dng-jxl.json) 同时支持 classic TIFF LinearRaw RGB 未压缩 strip（8/12/16 位，12 位限偶数宽）、无损 JPEG 7 SOF3 strip/tile（8/12/16 位）和有损 JPEG 34892 SOF0 strip/tile（8 位）。前两类按样本核对。最后一类保留每段 JPEG 字节，使用 BMFF JXL 重构，直接读 RGB 可能有差异，桌面和报告均有提示。`inspect-dng` 检查 JPEG 头尾，不解码。`verify-dng SOURCE OUTPUT` 和批处理均回读全部段。已有 50972/51111 按输出分块重算，原始文件摘要 50973 不动。禁止像素操作，保留 ICC 和辅助图。拒绝 CFA、浮点、未压缩 tile 和未经验证的私有指针。
- **相机验证**。iPhone 12 Pro 大端 12 位 64 个 SOF3 tile，整文件减少 26.68%，36,578,304 个样本全等。Adobe DNG Converter 9.8 转 Canon 5D III 小端 8 位 40 个 SOF0 tile，整文件减少 10.53%，全部 1,655,933 个 JPEG 字节相同，直接解码 RGB 最大差 5/255。Apple iOS MakerNote 原位保留，Adobe 单段 MakN 原样搬运。已锁 `md-5` 0.10.6 提升为直接依赖。详见 [使用说明和复现](docs/DNG-JXL.md)。
- [Sigma sd Quattro 12 位实测](out/m4/sigma.json) 单条变 11 条，112,046,774 → 36,396,656 B，整文件减少 67.52%，全部 66,699,264 个 RAW 样本一致。3 张 JPEG 预览、Exif 有效值、MakerNote 和 6 份相机配置均已核对。另有 [5 份外部读取器复核](out/m4/metadata-crosscheck.json)。合成矩阵覆盖三个位深 × 两种端序 × 单条/多条。未实测 Adobe 软件和其他机型。

- **v5 优先阅读**。`hardware/gpu.rs` 在执行期复用本次准入的源布局，`stream::extract` 仍重新核对实际提交字节。SDK 单图 AVIF/HEIC 同位深、偶数宽高、1/13/1 limited、无显式色度定位，无操作或每一步仅含偶数对齐裁剪，直接复用主机 NV12/P010（含连续裁剪原地压紧），验证报告含 `direct NV12` / `direct P010`。其余情况仍走 RGB8，转换按 `backend_threads` 分带。CUDA GPU 0 primary 引用和 oneVPL 硬件会话各一个空闲槽，成功清理帧状态才归还，进程退出释放。未实现显存零拷贝。保留独立读回、预算、取消、源保护和 schema 2，版本号 v5 使旧精确预览缓存失效。
- **v5 实测**。[基线](out/m5-yuv/v4/results.json) 和 [新版](out/m5-yuv/final/results.json) 用 `scripts/gpu_transcode.py` 跑同一批 5K/24MP 素材，3 轮 `execute_ms` 中位数，3.36–6.51×。全量离线测试 334/334，显式 FFmpeg 环境另跑应用测试 9/9，fmt、严格 clippy 和两个程序构建通过。[新一轮大图往返](out/m5-yuv/final-roundtrip/results.json) 16 份输出、32 次解码，两家 RGB 全等。`out/m5-cuda/` 与 `out/m5-yuv/vpl_check.py` 有原生并发与异常复用对照。
- **桌面顶栏**。`TitleBar::window_options()` + GPUI Kit Assets，第一行合并软件名称、阶段和窗口按钮，第二行流程页签左、工作流右。文件名可截断，悬停看路径，未命名初始状态不再误标已保存。关闭保护共用 `Desktop::should_close`。150% 实窗验证、尺寸与截图见 [桌面清单](docs/DESKTOP-ACCEPTANCE.md)。

### v4 与更早的历史记录

- **M5 双厂商 SDK 直连 v4（2026-12-13）**。`nvidia-avif/heic` 默认直连 CUDA Driver、NVENC、NVDEC，仅显式 `IMAG2_FFMPEG` 保留旧桥接；`intel-avif/heic` 直连系统 oneVPL，仅选 Intel D3D11 API 2.x 硬件。采用 nv-codec-headers n13.1.15.0（SDK 13.1.15、驱动 610.0+）、libvpl 2.17.0 头；本机 RTX 5060 / 610.62、Intel Graphics / 32.0.101.8737、dispatcher 2.16.0.0，16 项真实试跑全部 verified。普通任务不加载 GPU 驱动，格式/位深/方向独立探测并缓存，失败不回退。`auto` 仍选 NVIDIA，`intel` 显式选核显；沿用 schema 2，无新增协议字段。桌面 Intel 下拉、预设往返、快速/精确预览已接入，真实点击未验收。编码单帧、不透明、SDR 4:2:0、256–8192 偶数宽高、strip、unmanaged/convert_srgb、nclx 1/13/1 limited；P010 编解码，RGB 处理仍为 8 位。AVIF 检查序列头、容器和单帧一致，支持 1/13/1 或 1/13/6、full/limited，Pillow 样本通过。CPU 直接转换 RGB8↔NV12/P010，无中间 RGB 文件；原生驱动调用同步，取消仅在调用前后/转换行边界响应，NVIDIA 无硬超时。完整机制和限制见 [GPU-DIRECT](docs/GPU-DIRECT.md)。

- **M5 容器与实测 v4**。Rust 将 AV1 OBU、HEVC Annex B 与受限单图容器互转；HEVC 校验 VPS/SPS/PPS、尺寸、位深与颜色，兼容两家参数集差异。独立 libheif 1.23.7 + libde265 1.1.3 严格读回 HEIC；AVIF 由 libvips/libheif 读回。缺 HEIC 验证库只影响该格式编码。真实 5K JXL、合成 24MP JPEG 共 16 份编码与双厂商硬解全部成功，RGB PSNR 45.821–52.598 dB，跨厂商 RGB 全等、源哈希未变。脚本 `scripts/gpu_roundtrip.py`，正式报告 `out/m5-direct-final/{doctor,results}.json` 及逐任务报告。旧 [AVIF](docs/GPU-AVIF.md)/[HEIC](docs/GPU-HEIC.md) 的 FFmpeg 画质数值只作历史，不能与当前不同色度转换直接比较。HEIC 仍仅本项目单图布局，手机网格、旋转、附加项未支持。

- **M1 完成**：六模块 Rust workspace、schema v1、DAG、能力注册、有界执行、原子提交、CLI、GPUI 六页签桌面、raster/libvips/libjxl 后端、DNG 容器预检。
- **M2-01..03 完成**：稳定 `ErrorKind` 贯通前后端；libvips 原生惰性图逐通道 USM；十种操作双后端矩阵、透明预乘缩放。锐化不用 `vips_sharpen`，原因见 PARAMETERS §2。
- **M2-04 完成**：JPEG/PNG/WebP/TIFF 有界 ICC 读取与逐字节保留；raster 与 libvips 均可用。无 profile 不补写、报告 `no-profile`。普通元数据与 ICC 独立控制（元数据策略见 M2-06）。
- **M2-05 完成**：libvips/LCMS 转换至 8-bit sRGB，再执行操作；无 profile 按 sRGB 解释并报告。独立解析参考的 512 个 P3 色块：ΔE2000 中位数 **0**、最大 **0.545060**；输出 profile 与 Alpha 已核验。
- **M2-06 完成**：双后端普通元数据 `preserve`（EXIF TIFF payload、XMP XML、Photoshop/IPTC 原始字节）与方向归一化。解码先按源 Orientation 旋正，保留的主 EXIF Orientation 2..8 原位改为 1（无操作也改），缩略图方向与内容不动。
- **M2-07 完成**：双后端 `remove_gps`。standalone EXIF 只接受标准 TIFF/Exif/Interop/GPS 已知字段，移除 0x8825 并原位压缩目录，旧 next/目录尾/GPS 子目录与外置值清零；其他外置 payload 偏移不变，inline padding 随 12 字节 entry 移动，主 Orientation 归一化为 1。MakerNote、未知 LONG/IFD、缩略图/image pointer、XMP/IPTC/Photoshop 一律预检拒绝。classic TIFF 源由 `gps_tiff.rs` 验证 root GPS 叶后只搬运既有 flat 子集，GPS 不进入输出。桌面元数据下拉已有 Strip / Preserve / RemoveGps 三项；不承诺全位置匿名化（扩展归 M6-01）。
- **按用户要求使用最新稳定原生依赖**：libjxl **0.13.0**、libvips **8.19.0**、LCMS **2.20**，已下载官方二进制、对应源码与 CC0 ICC 金样本；URL、SHA-256、源码归档位置在 [dependencies.lock.json](third_party/dependencies.lock.json)。以后先核对上游新版本，不能只沿用交接基线。
- **可选库延迟加载**：普通启动与普通像素任务不加载 libjxl；首次相关严格重构预检/执行或主动 `doctor` 才加载。缓存成功/失败，句柄常驻。libvips 为核心启动组件；LCMS/GLib/codec 属于官方包的直接导入依赖，无法仅靠外围加载器改成完全首次任务映射。
- **桌面**：十种动作分类动态表单、参数/格式切换保留、排序与命名预览；输出页已开放 Unmanaged / PreserveIcc / ConvertSrgb 与 Strip / Preserve / RemoveGps 两组独立策略，下拉选择、格式切换和预设往返已有无窗口测试。
- **M3-01 完成**：共享 `PreviewService` 先走真实导出/验证，再缩小并将带 ICC 的保留结果转显示 sRGB；默认 512 MiB 持久磁盘 LRU（API 可配）、OS 目录租约、重复请求合并、单生成准入、取消/损坏恢复和发布前原始源复核。键含内容、完整工作流、分支、边长、后端/LCMS 版本、调度限制与渲染修订。
- **M3-02 已接入**：可见行 96 边异步缩略图、1024 边选中工作流预览、拖放复用递归导入、源格式/尺寸/位深/Alpha 信息；独立预览线程、200 ms 防抖/旧 generation 丢弃、32 待办与 64 项状态/GPU 图片淘汰。输入状态筛选（全部/预览就绪/预览失败/待处理）已实现，保留原始输入索引，空结果与删除后的行号不漂移。500 图导入已在合成语料上实测（中位 36.6 ms）；2026-12-13 两轮实际窗口滚动的 UI 帧工作预算已通过（2,557 帧，max 10.4705 ms，全部 <16 ms），实际屏显间隔仍未测，拖放/编辑刷新缺窗口截图。
- **M3-01b 快速显示预览完成（2026-12-12，用户要求解决预览慢）**：`PreviewService::render_interactive` 直接解码/应用操作/把最终显示缩放追加到同一原生图，返回 sRGB RGBA8；不编码容器、不写临时文件、不做输出验证。后端新增 `ProcessingBackend::preview_pixels` 默认接口（默认 `unsupported_operation`），raster、vips、JXL（含 Lazy）实现；`PreserveIcc` 在快速路径改写为 `ConvertSrgb`，带非 sRGB profile 的残留会被拒绝而不是错误显示。32 MiB/96 项内存 LRU，键含路径、文件长度/修改时间、完整工作流、分支、边长、调度限制与修订号；`refresh_interactive`/界面“刷新”清空，覆盖保留时间戳的外部编辑。桌面新增“快速 / 精确导出”切换，精确路径仍是原 `render` 的真实导出+验证。5K JXL 12 张冷缓存实测：精确 96 边中位 1,272 ms → 快速 454 ms（2.8×）；精确 1024 边中位 4,852 ms → 快速 451 ms（10.8×）；热显示 0.3 ms 对磁盘命中 270 ms。窗口实测快速首次 497 ms、切图 449 ms、切回 0 ms，精确 1,364 ms（预设先缩 2048）。原始报告 `out/m3-accept/desktop-benchmark-interactive.json`，截图 `out/m3-accept/04`–`08`。
- **M3-05 预设库已在实际窗口完成点击验收（2026-12-13）**：本轮在隔离应用目录（`out/m3-followup/roaming/imag2/presets`，用 `APPDATA`/`LOCALAPPDATA` 重定向，不动用户真实预设）逐项点击 新建（中文名“验收预设-甲”）、重命名（→“验收预设-乙”，库内条目与名称输入同步）、导出（原生保存对话框写出 `out/m3-followup/exported-preset.json`）、导入（改名为“验收预设-导入”）、加载（保留原 `web` 分支 ID 与 Gamma，状态栏“已加载库内预设”）、删除二次确认（“再次点击确认删除…”→“已删除库内预设”）。截图 `out/m3-followup/03-library.png`–`09-deleted.png`。仍差：无键盘-only 路径验收（归 M3-09）。
- **M3-06 已实现（2026-12-13）**：`imag2_engine::plan_job_retry(original, previous, job_id, registry)` 与 `AppService::plan_job_retry` 从原 `BatchPlan` 重建单项子计划，保留 `job_id`/`input_index`/operations/export/实际输出路径/compiled workflow/scheduler/collision/`output_root`/全部 `source_keys`，不重新渲染名称、不重跑成功项；只接受 `previous` 中状态为 `Failed` 的项（Succeeded/Cancelled/Skipped/未知/重复/映射不一致一律 `invalid_request`）。新尝试重新 fingerprint+probe+estimate（支持修复损坏或缺失源；执行期仍两次校验），原计划已选后端则固定该后端，输出已存在记 `output_conflict` 失败而不换编号/不转 Skipped。桌面 worker 保存原计划与最新任务状态副本，`Command::Retry` 只执行该单项并返回普通 `BatchReport`；`Command::Run`/`Command::Plan` 开始前清空重试上下文，避免跨批次重试旧 job。界面新增“重试选中失败项”“打开输出目录”（系统 `open_with_system`）“复制失败原因”，以及报告“查看/复制/上一份/下一份”；原批次与每次重试的真实报告分别保留，不拼接累积耗时/峰值，JSON 预览最多显示前 20 项（复制/保存仍是完整报告）。实际窗口实测：mixed 批次（1 成功 + 1 损坏）后把损坏源换成有效 JPEG，只重试该失败项成功、另一项输出 SHA-256 仍为 `EA533A94EF13CC6BB2CB3A90E77BC094551861AE999AB14315DB5344DC379115`，两份报告可切换；截图 `out/m3-followup/11-mixed-result.png`、`14-retry-success.png`。限制：`LazyJxlBackend` 用 `OnceLock` 缓存加载失败，补装 DLL 后重试通常仍需重启。
- **M3-07 完成（2026-12-13）**：完整 Workflow 文档由 `imag2_app::workflows::WorkflowFileStore` 管理：`from_app_data` 使用 `%APPDATA%/imag2/recent-workflows.json`，可注入路径；`open` 复用 `load_workflow`（BOM/4 MiB/v1 迁移/完整 DAG）并在加载前后复核原始字节 SHA-256；`save(..., None)` 原子 create-new，`save(..., Some(revision))` 只在目标仍为普通文件且字节 revision 未变时 `persist` 覆盖，外部修改/删除/目录/junction 均 `output_conflict`；本进程内提交用静态 Mutex 串行，跨进程仍是“最后检查后立即 rename”的常规窗口。最近 10 项规范路径去重持久化，坏记录/不可写只给 `diagnostic`，不阻断打开保存。桌面顶部文档栏提供 打开/保存/另存为、按分支编辑（`document_graph` 从完整图提取单分支，合并时保留其他分支、共享前缀与 export 顺序，只重建被编辑分支并剪掉无用祖先）、最近列表；未保存修改按“编译后的源/分支顺序/操作/导出设置”比较，忽略内部节点 ID 与共享拓扑，打开/加载库内预设/关闭窗口前显示 保存后继续/放弃/取消；打开失败保留当前文档。验证：`crates/imag2-app/tests/workflows.rs` 12 项、桌面 `document_graph` 5 项与 `document` 4 项；实际窗口 `out/m3-document/01-open.png`–`06-banner-clipped.png`（已保存→未保存修改→关闭确认→放弃退出），确认横幅展开时内容行裁剪、底栏不被覆盖。未窗口验收：最近列表点击、另存为、外部修改冲突提示。
- **500 图 UI 帧工作测量已通过（2026-12-13）**：发现 GPUI 0.3.12 已有零新增依赖的 `ZED_MEASUREMENTS=1`；`window.rs:2030–2053` 的 `measure("frame duration", ...)` 包住 `handle.update`、`Window::draw`、平台 `present` 和 arena 清理，Windows 下包含 DirectX renderer 与 DXGI `Present` 返回。新增 `scripts/desktop_scroll_benchmark.py`，只操作自身 PID 窗口，严格解析 Rust 时长单位，完整行起点到正常退出 EOF 连续收帧；不裁慢帧，阶段统计仅诊断；独立截图子进程 5 s 超时，前后源 SHA-256 复核，隔离 APPDATA/LOCALAPPDATA，采集/阈值/人工覆盖分开。最终报告 `out/m3-scroll-final2/report.json`：连续包络 **2,557 帧，p50 5.7715 / p95 6.2047 / p99 7.9653 / max 10.4705 ms，≥16 ms 为 0**；两轮下滚均显示第 496–500 项，上滚均返回 1–5 项，源未变、进程退出 0、无异常日志。人工确认见同目录 `REVIEW.md`，采样时脚本副本 SHA-256 与报告一致。加固激活和清理后的版本另做短程冒烟（216 帧，max 9.0226 ms），4 项 Python 解析/阈值回归通过。**该口径只证明 UI 帧生成与提交工作预算，不含输入分发、vsync 等待、GPU 完成或屏显间隔**；PresentMon/ETW 的真实屏显测量仍未做。此前以为需 `hdrhistogram` 才能计时的结论已被此内置 hook 取代；产品 Rust/Cargo 未改。本轮新增：`scripts/desktop_scroll_benchmark.py`、`scripts/test_desktop_scroll_benchmark.py`、`out/m3-scroll-final2/`（报告/日志/源清单/采样脚本快照/REVIEW）、`out/m3-scroll-hardened-smoke/`；文档更新 BENCHMARKS、DESKTOP-ACCEPTANCE、TODO、ROADMAP、README 与本文件。
- **M2-08 完成**：普通 JXL 像素编解码。`EncoderConfig::Jxl { quality, lossless, effort }`（quality 1..100、effort 1..9）；libjxl 解码只读 header 预检 8-bit `Gray`/`GrayAlpha`/`RGB`/`RGBA` 单帧非 premultiplied，`decode` 直接返回 `DynamicImage` + data ICC，`encode` 直接吃 RGBA 缓冲，**不经 PNG/TIFF 中间文件**。像素经 `vips_image_new_from_memory_copy` 交给 libvips 惰性图（原生后端），无 libvips 时交 raster；两条路径共用 crop/rotate/flip/颜色操作。色彩三策略：`unmanaged`、`preserve_icc`（data ICC 必须与 original ICC 逐字节相同，否则 `unsupported_policy` 并提示 `convert_srgb`）、`convert_srgb`（vips+LCMS）。普通 JXL 首版只支持 `metadata=strip`。缺 libjxl 时普通像素请求报带权威路径的 `backend_unavailable`，不回退；无关像素任务不加载 libjxl。预览复用「真实导出→显示 sRGB」，`PreviewService` 修订号 `export-then-srgb-rgba-v2-jxl`。**内存**：JXL 编码按实测校正为 104 B/输出像素 + 192 MiB，5K JXL 编码需 `--memory-mb 2048`（实测峰值 1.63 GB；预算不足时预检即报 `budget_exceeded`）。
- **M2-09 完成**：`SCHEMA_VERSION=2`，`core/workflow_migration.rs` 做 v1→v2（只改版本号，逐项校验 v1 encoder 允许列表，v1 出现 `jxl` 拒绝，未来版本/未知字段继续拒绝），`app::load_workflow` 编译前迁移。顺带修复 serde internally-tagged 单元变体静默忽略未知字段的漏洞。示例全部升 v2 并新增 `examples/jxl-lossless.json`；桌面新增独立 Jxl 三参数表单、普通 Jxl metadata 只允许 `strip`、三种色彩策略可选且不静默改写。
- **质量门**　2026-12-13 SDK v4 全量 `cargo test --offline --workspace --all-targets -- --include-ignored --quiet` 共 **330 passed / 0 failed / 0 ignored**，子进程复跑不重复计数。`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings` 与 CLI/桌面构建通过。显式 FFmpeg 桥接另跑 6 项通过。代码集成后最终构建的跨厂商大图验收亦全部通过。
- **真实语料**：`5k_jxl/03439_sunsetofthegods_5120x2880.jxl` → 缩放 2048×1152 PNG：680 ms（execute 548 ms，峰值 924 MB）；无损重编码 5120×2880：1.23 s，逐 RGBA 样本（含 alpha=0 的隐藏 RGB）与 data ICC 全等，峰值 1.63 GB。验收工作流在 `out/jxl-accept/{downscale,lossless}.json`，报告在 `out/jxl-accept/*-report.json`。
- **历史 M5 待办**包括第三方 HEIC 布局、设备选择、高位深和零拷贝，以及等码率/SSIM 与桌面实测。当前优先级见 §8。
- **仍未开放**：JXL 像素输出的元数据搬运（`preserve`/`remove_gps` 仅对四种普通格式）、有损 JXL 的 `preserve_icc` 只接受 original==data ICC、通用 DNG 显影、手机网格 HEIC、端到端高位深/HDR、完整设备选择、GPU 零拷贝、严格重构/RAW 预览、全位置匿名化（M6-01）。其能力继续明确不可用。

## 2. 构建与运行

工作目录：`C:\Users\Administrator\Documents\dsh\imag2`。全部 cargo 命令带 `--offline`。

```powershell
cargo build --offline -p imag2-cli -p imag2-desktop
.\target\debug\imag2.exe doctor
.\target\debug\imag2.exe deps
.\target\debug\imag2.exe deps --install
.\target\debug\imag2.exe deps --install --offline
cargo test --offline --workspace
cargo test --offline --workspace -- --include-ignored
cargo fmt --all --check
cargo clippy --offline --workspace --all-targets -- -D warnings
python -m unittest discover -s scripts -p test_desktop_scroll_benchmark.py -v
.\target\debug\imag2-desktop.exe --help
.\target\debug\imag2-desktop.exe
```

`deps` 只读检测，缺必需库时退出码 1；`--install` 才联网，`--offline` 只用 `runtime/downloads` 或锁文件旁的本地归档。测试包用 `python scripts\package_release.py -o out\imag2-test-package.zip` 生成（Release 下 `imag2.exe`/`imag2-desktop.exe` + 固定 DLL 清单 + 许可 + examples，约 27 MB）。

`doctor` 主动探测 libjxl 0.13.0、DNG 条带、libvips 8.19.0、raster、metadata-color（LCMS 2.20）。`doctor --gpu` 另跑 NVIDIA/Intel AVIF 与 HEIC 的 8/10 位硬编硬解。普通服务/桌面的 JXL、DNG 与 GPU 初始状态为未探测。`AppService.components()` 保存构造时快照，`BackendRegistry::statuses()` 使用各后端的当前状态且不触发加载。

```powershell
.\target\debug\imag2.exe run --workflow examples\web-images.json .\photos --output .\converted --dry-run
.\target\debug\imag2.exe run --workflow examples\web-images.json .\photos --output .\converted --report report.json
```

预设里的 `export.metadata` 改 `preserve` / `remove_gps`、`export.color` 改 `preserve_icc` / `convert_srgb` 即使用既有 schema v1 字段（见 [preserve-png.json](examples/preserve-png.json)、[remove-gps-png.json](examples/remove-gps-png.json)）。严格 JPEG/JXL 重构仍必须 `metadata=preserve`、`color=preserve_icc` 且无像素操作。

## 3. 代码与测试地图

| 文件（相对项目根） | 职责 |
| --- | --- |
| `crates/imag2-core/src/lib.rs` | 唯一协议、稳定错误码、策略/调度；`ProcessingBackend` 默认 `status()` 可被延迟后端覆盖 |
| `crates/imag2-engine/src/graph.rs` | DAG 校验与编译 |
| `crates/imag2-engine/src/retry.rs` | 单项失败重试：保留 job_id/输入序号/输出路径与全源保护，重新预检后只执行该项（M3-06） |
| `crates/imag2-engine/src/planning.rs` | 能力匹配、命名与保护、预算、BatchPlan；`preflight_job` 由普通规划与重试共用 |
| `apps/desktop/src/queue.rs` | 重试选中失败项、打开输出目录、复制失败原因、报告查看/复制/历史（每份真实报告独立） |
| `crates/imag2-engine/src/registry.rs` | 固定路由顺序；严格 JXL 失败保留 dedicated 后端错误码 |
| `crates/imag2-engine/src/runner.rs` | 有界 worker、准入预算、验证与原子提交、事件报告 |
| `crates/imag2-adapters/src/lib.rs` | `discover` 延迟注册、`discover_with_probe` 主动探测；默认线程数与调度器一致为 2 |
| `crates/imag2-adapters/src/runtime.rs` | 统一运行库搜索根：exe 旁 `third_party`、`%LOCALAPPDATA%/imag2/runtime`、项目 `target/` 下的源码目录；`system32()` 后备 |
| `crates/imag2-app/src/dependencies.rs` | 逐项检测 libvips/libjxl/HEIC/ffmpeg/tar；按锁文件哈希下载、staging 解压与安装报告（唯一联网入口） |
| `scripts/package_release.py` | 生成可移植测试包：冻结 DLL 清单、examples、许可与 README，并打印 SHA-256 |
| `crates/imag2-adapters/src/lazy.rs` | LazyJxlBackend、权威路径覆盖、OnceLock 状态与句柄生命周期 |
| `crates/imag2-adapters/src/icc.rs` | ICC v2/v4 header/tag/通道校验；四容器有界提取与输出回读 |
| `crates/imag2-adapters/src/metadata.rs` | 普通元数据有界提取/容器重写/独立回读；EXIF/IPTC/XMP 原始 payload，TIFF 平面标签子集，RemoveGps 策略分派 |
| `crates/imag2-adapters/src/exif.rs` | classic TIFF EXIF 结构校验、`inspect` 布局、Orientation 归一化与 GPS 缺席回读 |
| `crates/imag2-adapters/src/exif/gps.rs` | RemoveGps 严格字段白名单、目录压缩/擦除规划与写入（先全量验证后修改） |
| `crates/imag2-adapters/src/metadata/gps_tiff.rs` | TIFF 源 root GPS 叶验证、ICC/flat/pixel 区间别名检查（只验证不搬运 GPS） |
| `crates/imag2-adapters/src/raster.rs` | 8-bit 静图、十种操作、四种编码、ICC 原样保留；拒绝转换 |
| `crates/imag2-adapters/src/vips.rs` | libvips 原生惰性图、LCMS 动态符号/真实变换校验、ICC 转换/保留、原生回读 |
| `crates/imag2-adapters/src/jxl.rs` | libjxl 0.13.0+ opaque C API，JPEG 双向逐字节重构 |
| `crates/imag2-adapters/src/dng.rs`、`src/dng/{backend,writer,profiles,verify,jpeg,ljpeg}.rs` | 只读检查、能力自测、classic TIFF 重写、Sigma/Apple 固定位置数据、SOF0 预检、SOF3 解码、摘要和提交前验证 |
| `crates/imag2-adapters/src/jxl/pixels/strip.rs`、`tests/dng_roundtrip.rs`、`scripts/dng_crosscheck.py` | 8/12/16 位条带、端到端测试、独立 TIFF 复核 |
| `crates/imag2-adapters/src/hardware.rs` | 直连 SDK 类型接口及 FFmpeg 硬件后端模块入口 |
| `crates/imag2-adapters/src/hardware/{gpu,codec,native,yuv,stream}.rs` | 共享双厂商路由/探测、显式桥接、C ABI 边界、RGB8↔NV12/P010、单图码流封装/提取 |
| `crates/imag2-adapters/native/{nvidia,intel}.cpp` / `build.rs` | 动态加载 NVENC/NVDEC/CUDA 与 oneVPL 硬件会话，MSVC C++17 离线构建 |
| `crates/imag2-adapters/src/hardware/{avif,sequence,heic,hevc}.rs` | 严格单图布局、序列头/参数集、色彩位深尺寸与边界校验 |
| `crates/imag2-app/tests/nvidia_avif.rs` | 8/10 位硬件往返、Pillow 全范围样本、预览、色值与拒绝测试 |
| `crates/imag2-app/src/workflows.rs` | 完整 Workflow 打开/保存、原始字节 revision 冲突保护与最近 10 项（M3-07） |
| `crates/imag2-app/tests/workflows.rs` | M3-07 文件边界、revision 冲突、目录/junction 拒绝与最近记录隔离 |
| `apps/desktop/src/document.rs` | 文档身份、语义脏标记、打开/保存/另存为/最近列表与未保存修改确认 |
| `apps/desktop/src/document_graph.rs` | 从完整图提取单分支、合并回原图并保留其他分支/共享前缀/export 顺序 |
| `crates/imag2-app/src/lib.rs` | 可克隆共享服务、导入、预设读写、预览键；注册表与延迟库由预览/批次共享 |
| `crates/imag2-app/src/preview.rs` / `preview/tests.rs` | M3-01 实际导出→显示服务、磁盘 LRU/目录锁/去重/取消；12 项验收含 24MP/native |
| `scripts/desktop_scroll_benchmark.py` | 原生 PID 窗口输入/限时截图、GPUI 完整帧工作连续包络、源哈希与独立验收状态 |
| `scripts/test_desktop_scroll_benchmark.py` | 严格时长单位/坏行拒绝、单个 ≥16 ms 样本也必须失败、空样本拒绝 |
| `out/m3-scroll-final2/REVIEW.md` | 完整两轮 500 图报告、日志、源清单、采样脚本快照和首末行人工复核入口 |
| `apps/desktop/src/preview.rs` | 独立 worker、RGBA→BGRA、可视行队列与 generation、缩略图状态上限与 GPUI 图片释放 |
| `apps/desktop/src/main.rs` / `forms.rs` / `controls.rs` | 六页签后台服务、操作/编码描述表、通用表单；ICC 选择保持独立 pixel_color |
| `crates/imag2-adapters/tests/icc_raster.rs` | 两种 profile × 4×4 搬运，strip/无 profile，损坏/解压/预算/输出增长 |
| `crates/imag2-adapters/tests/icc_native.rs` | 原生 4×4 搬运、P3 独立色差、sRGB profile、GRAY/Alpha、损坏 TRC 与顺序 |
| `crates/imag2-adapters/tests/metadata.rs` | 双端序 EXIF、EXIF/XMP 与 XMP/Photoshop 跨容器矩阵、Orientation=6 像素 oracle、Strip/ICC 独立、损坏/预算/9 MiB raw hex |
| `crates/imag2-adapters/tests/metadata_guards.rs` | SOS 后 APP1、JPEG 填充预算、XMP 单节点属性预算、TIFF 平面元数据与头/目录重叠 |
| `crates/imag2-adapters/tests/metadata/gps.rs` | M2-07：双端序 36 组 EXIF GPS 删除字节/像素/ICC、双端序 TIFF 往返、24 组 TIFF 拒绝、16 组无 GPS 合法组合 |
| `crates/imag2-app/tests/lazy_startup.rs` | 新进程模块句柄：启动/无关像素不载 jxl，普通 JXL 请求与严格重构才载，缺 DLL 隔离 |
| `crates/imag2-adapters/src/jxl/pixels.rs` / `src/jxl/pipeline.rs` | 普通 JXL 的 header 预检、内存解码/编码与像素路由（vips 内存交接或 raster） |
| `crates/imag2-adapters/src/vips/pixels.rs` / `src/raster/pixels.rs` | 已解码 U8 样本直接导入/导出，无中间容器 |
| `crates/imag2-app/tests/jxl_pixels.rs` | 缺 DLL 隔离、两条内存路径 + 操作像素 oracle、P3 ICC 往返与预览命中、策略/预算隔离 |
| `crates/imag2-core/src/workflow_migration.rs` | schema v1→v2 显式迁移与严格拒绝 |
| `apps/cli/tests/lazy_doctor.rs` | 主动 doctor、权威坏路径、普通命令独立性 |
| `crates/imag2-engine/tests/lazy_reconstruction.rs` | 缺 DLL 严格重构错误码优先级 |

## 4. 不变量

1. **源只读、输出不覆盖**：路径别名/硬链接/大小写保护；临时编码 → 独立验证 → 源指纹复核 → `persist_noclobber`。
2. **单图失败隔离**：坏源、缺库、超限不影响其他可执行任务。全局坏 DAG/路径/冲突仍整体失败。
3. **能力等于事实**：未探测不得宣告可用；注册表状态不能把代理注册当作 DLL 加载成功。
4. **auto 顺序固定**：jxl → vips → raster；执行期失败不换后端。显式路径/环境覆盖失败不回退到其他 DLL。
5. **严格重构**：拒绝全部像素操作与非恒等策略；无 JPEG reconstruction 直接失败，禁止用像素重编码替代。
6. **参数单点定义**：先 core，再适配器/界面。序列化形状或新增枚举变体须升级 schema 并迁移；普通 JXL 已把版本升到 2，新变体一律走迁移。
7. **libvips 进程级固定线程数**：首个加载的 `backend_threads` 绑定 OnceLock；改值需重启。默认 AdapterConfig 与 SchedulerConfig 都为 2。
8. **ICC 与元数据独立**：Strip 普通元数据时仍可 PreserveIcc；不允许为无 profile 伪造 preserve 成功，也不允许坏 profile 静默当成无 profile。
9. **元数据按原始 payload 计保真**：跨容器只承诺 EXIF TIFF 字节（方向修正与 remove_gps 擦除除外）、XMP XML 字节、Photoshop/IPTC 原始块相等，不承诺 APP/chunk 包装、压缩流或偏移相同。无法证明承载或方向的组合必须预检拒绝，不得“看似成功”地丢块或漏删 GPS 字节。
10. **两条预览语义必须分开**：精确预览走真实导出/验证→显示转换/缩小，ICC 与 EXIF 顺序沿用原后端，缓存命中继续预检/核对源指纹；快速预览只做显示近似（不编码、不模拟压缩/元数据），界面必须标注且不得当作导出成功证据。两条路径都不得用旧图掩盖当前预算/线程错误；目录只允许一个 PreviewService（克隆共享），UI 只接收生成好的图像并拒绝旧 generation。
11. **工作流文档按语义保存，文件更新必须防覆盖**：未保存判断基于编译后的源/分支顺序/操作/导出设置，不含编辑器内部节点 ID 与共享拓扑；保存新文件 create-new，更新已有文件必须持有打开/上次保存的原始字节 revision，外部修改、删除、目录或链接一律拒绝，不提供强制覆盖。打开/加载失败不得改变当前文档。

## 4a. 预览服务与桌面接入（M3-01/01b/02）

- API：`PreviewService::new(AppService, PreviewConfig)`；`render(&PreviewRequest, &CancellationToken)` 是精确导出预览，`render_interactive(&PreviewRequest, &CancellationToken)` 是快速显示预览，`refresh_interactive()` 清空快速内存缓存。阻塞接口只放后台。`PreviewRequest` 包含 source/workflow/branch/maximum_edge/scheduler；边长 1..4096。返回 RGBA8 + source_info/backend/version/cache_hit/elapsed_ms。
- 快速路径：`ProcessingBackend::preview_pixels` 默认 `unsupported_operation`；raster/vips/JXL 在原生图末尾追加 `Inside(maximum_edge, upscale=false)`，按工作流顺序先处理颜色/操作，再 materialize RGBA8。`PreserveIcc` 在 app 层改写为 `ConvertSrgb`；残留的非 sRGB profile 由 `preview::finish` 拒绝，避免错误显示。不编码容器、不写临时文件、不做回读验证，也不模拟 JPEG 质量/背景或元数据策略。
- 精确路径：原分支先真实编码并独立验证，包括 JPEG 质量/透明背景和 metadata 拒绝，再用原像素后端生成缩小 PNG，PreserveIcc 的带 profile 结果经 LCMS 转显示 sRGB。普通 JXL 和受限 AVIF/HEIC 已支持。严格重构和 RAW 不支持精确预览。DNG 源图浏览见 M4-10。不做显示器 profile 软打样。
- 缓存：精确默认 `%LOCALAPPDATA%/imag2/preview-cache`，512 MiB 已提交图像容量（API 可配）；私有临时目录不计入容量，正常结束/失败自动清理。目录 OS 租约避免多实例 LRU 脱节；第二个独立服务报 `output_conflict`。缓存自有文件名为 64 位小写 hex + `.preview`，JSON 头 + RGBA + 摘要，有界读回和坏项重建；LRU 热度按 mtime 持久化。快速缓存是同进程 32 MiB/96 项内存 LRU，键含规范化路径、源文件长度/修改时间、完整工作流、分支、边长、调度限制与 `direct-srgb-rgba-v1`；命中不重新解码但会复核文件状态，显式刷新是唯一强制重解码入口。
- 并发：clone 共享重复请求合并与单渲染许可；取消/失败释放许可并通知 joiners。精确生成末尾和命中/合并发布前都复核原始源指纹。精确缓存身份额外包含完整 scheduler 和实际 LCMS/组件诊断，防止预算/线程/版本变更假命中。
- 桌面：单独 `imag2-preview` worker，不排在批次 worker 后；96 边快速缩略图、1024 边快速/精确选中大图，预览面板有“快速 / 精确导出”切换。快速与精确是不同 `RequestId`，不会互相复用结果；缩略图固定快速。队列最多 32 个待办，64 项状态含失败，选中优先、离屏裁剪、过期 generation 丢弃；编辑防抖 200 ms、事件轮询 50 ms。RGBA→BGRA 在后台做，淘汰调用 `drop_image`。主任务开始取消当前预览并暂停新调度，原生调用可能延迟到安全点才响应。
- 性能：24MP 合成 JPEG 精确路径冷生成 485 ms、10 次磁盘命中中位 55.43 ms。5K JXL 12 张冷缓存：精确 96 边中位 1,272 ms、1024 边 4,852 ms；快速 96 边 454 ms、1024 边 451 ms；快速热命中 0.3 ms。窗口实测快速首次 497 ms、切图 449 ms、切回 0 ms，精确（预设先缩 2048）1,364 ms。计时不含 UI 轮询/GPU 呈现；数据见 `docs/BENCHMARKS.md` 与 `out/m3-accept/desktop-benchmark-interactive.json`。
- **可复用模式（后续格式）**：新格式接快速预览只实现 `ProcessingBackend::preview_pixels`，用 `preview::display_job` 在操作末尾追加显示缩放（Inside、不放大），解码后走该格式既有颜色/操作图，最后输出 RGBA8；不编码、不写临时文件、不验证导出。`probe` 要能 header-only 给出尺寸/帧/位深/Alpha，颜色由 app 层把 PreserveIcc 改写为 ConvertSrgb，后端无法转换就拒绝。缩略图 96 与选中图 1024 是同一条路径，缓存/刷新沿用 `PreviewService` 的 32 MiB 内存 LRU 与 `refresh_interactive`，不要在格式后端另建缓存。逐条契约见 `docs/COMPONENT-CONTRACTS.md` 的“为其他格式复用快速显示”。
- 桌面布局坑：GPUI `.h_flex()` 默认 `items_center`；承载虚拟列表的主内容横排必须 `items_stretch`，左列需确定高度，否则输入区被垂直居中且列表 viewport 变空。本轮已修复，不能只用无窗口逻辑测试判断布局。

## 5. ICC 实现边界

- 提取上限 `min(16 MiB, max_input_bytes, memory_budget/8)`，PNG 解压也有界；JPEG 分段缺失/重复、TIFF 越界、WebP 标志不符、PNG 损坏/重复明确失败。输出回读用独立的内存派生文件限额，不能套用源文件大小上限。
- libvips `keep=1<<3` 仅保留 ICC；输出独立解析 profile 并逐字节比对，同时检查实际输出通道。原有完整像素/Alpha 验证保持。
- LCMS `cmsOpenProfileFromMem` + `cmsIsIntentSupported` 不足以发现坏 TRC；还须 `cmsCreateTransform` 真正构造到 sRGB 的变换，释放临时 transform/profile，才交给 libvips。原因是上游 `vips_icc_transform` 会为坏/不兼容 profile 选默认回退。
- 转换采用 sRGB、relative colorimetric、BPC=false、8-bit。方向先归一化，ICC 转换在 brightness/gamma 等操作之前。无 profile 按 sRGB 解释；转换后灰度输出中性 RGB，保持 profile 兼容。
- PreserveIcc 拒绝 RGB profile + Grayscale；raster 输出统一 RGB(A)，所以拒绝 GRAY profile。libvips 可保留 GRAY 到兼容 PNG/TIFF/无 Alpha JPEG；WebP 与灰度 Alpha 合成 JPEG 需 ConvertSrgb。
- ICC profile 结构校验与转换有效性不同：PreserveIcc 只搬运结构/通道兼容的 v2/v4 profile，不声称验证所有色彩语义；ConvertSrgb 会验证 LCMS 可构造实际变换。

## 5a. 普通元数据与方向（M2-06）

- 共用 `metadata.rs`：encode 后只重写引擎临时容器；EXIF/IPTC/XMP 提取上限 `min(16 MiB, max_input_bytes, memory_budget/16)`，PNG raw hex 包装另给最多 3 倍 wire 预算，decoded 总量仍受原限额。
- 方向：解码已 `apply_orientation`/`autorot`，所以 EXIF 主 Orientation 2..8 一律原位改 1（无用户操作也改）；只改两个 SHORT 字节，其余 payload 逐字节保留。缩略图方向与内容不更新。XMP 非恒等/结构化 Orientation、DTD 明确拒绝。
- 载体矩阵：EXIF/XMP → JPEG/PNG/WebP；XMP/Photoshop → JPEG/PNG/classic TIFF。WebP 无 IPTC 槽位、standalone EXIF→TIFF、TIFF 平面标签/Orientation→其他容器、原始 TIFF IPTC→JPEG 均 `unsupported_policy`。
- TIFF 子集：平面 Orientation、DocumentName/ImageDescription/Make/Model/PageName/Software/DateTime/Artist/HostComputer/Copyright、XP 标签、tag 700/33723/34377；含 EXIF/GPS 子 IFD、未知描述标签或 BigTIFF 拒绝。多页与 SubIFD 前置检查沿用输入限制。
- 拒绝类别：结构/CRC/类型/重复/方向错误 `source_unreadable`；无法安全承载或指针布局 `unsupported_policy`；目录/marker/chunk/XML/属性/解压预算 `budget_exceeded`。所有拒绝都不创建输出、不改源。
- 提交前独立读回：metadata payload 比对、Strip 时断言字段缺席，再跑既有 ICC 与全像素/Alpha 验证。libvips 的 TIFF saver 会自动写 Software/Orientation 等，所以 Strip/Preserve 都经过同一写入器清理后重写。

## 5b. EXIF GPS 删除（M2-07）

- `metadata::prepare` 对 Preserve/RemoveGps 共用提取器。RemoveGps 额外要求 JPEG/PNG/WebP 源没有 XMP/IPTC/Photoshop（不区分是否含 GPS），再调用 `exif::remove_gps`；TIFF 源调用 `metadata::gps_tiff::validate` 后跳过 34853。
- standalone EXIF 编辑：`inspect` 先完成结构、循环、深度/目录/tag 与 image pointer 校验；严格白名单只接受标准 TIFF/Exif/Interop/GPS 字段。0x8825 可位于主 TIFF IFD、Exif 或 Interop 目录；重复/共享 incoming 链接拒绝。删除时先对保留 entry 做原位稳定压缩（12 字节整体含 padding），旧 next 四字节开始到目录尾清零，GPS 子目录与全部外置值清零；保留外置 payload 偏移不变；主 Orientation 在压缩前写成 1。
- 必须拒绝：MakerNote/未知 LONG/未知 IFD、SubIFD、thumbnail 与 strip/tile/JPEG/free pointer、任何外置值跨目录、GPS 存储与保留区共享字节、结构损坏。错误分类：结构/类型/共享布局 `source_unreadable`；不透明或未知载体 `unsupported_policy`；预算 `budget_exceeded`。
- TIFF 源：只接受单 root IFD（next=0）的单个 GPS 叶；GPS 字段严格 0..31 标准类型/数量，叶 next=0；GPS 目录/值不得与 root 目录、全部外置值（含 ICC）、strip/tile/JPEG 像素区间重叠。源 TIFF 重编码后只搬运既有 flat 子集，GPS 字节不进入输出，源文件保持只读。
- 输出独立回读：实际 EXIF 再跑一次 `inspect` 断言无 0x8825，再按普通 Preserve 的 payload 比对逻辑与规划值比较，最后跑 ICC 与全像素。
- 明确不承诺：XMP/IPTC/自由文本/缩略图内的位置信息；这些输入直接拒绝，扩展归 M6-01。桌面已有三项下拉，但实际点击/截图验收仍未做。

## 6. 原生库位置与部署

搜索顺序固定为 `runtime::roots()`：`<exe>/third_party` → `%LOCALAPPDATA%/imag2/runtime` → 仅当 exe 位于项目 `target/` 下时才用 `<项目>/third_party`。`system32()` 只作系统 DLL 后备，ffmpeg 额外允许 PATH；图片父目录和进程 cwd 永远不是运行库根。便携包把 `third_party/` 与 exe 并列解压即可；用户级安装写 `%LOCALAPPDATA%/imag2/runtime/`，归档缓存在其 `downloads/`，卸载删掉整个 `imag2` 目录即可。

- libvips All 位于 `third_party/libvips-all-8.19.0/vips-dev-8.19/bin/libvips-42.dll`，保留同目录依赖、`vips-modules-8.19` 和配套配置。
- libjxl：`third_party/libjxl-0.13.0/x64-windows/bin/jxl.dll`，同目录 brotli/jxl_cms/jxl_threads 保持配套。
- 两者 Windows 均使用 `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS`，不改全局 PATH。libvips GLib 符号由独立句柄保活。
- 源码在 `third_party/sources/`，完整源码归档在 `third_party/downloads/`。旧 0.11.1/8.18.7 仅保留追溯，不是当前默认版本。
- libjxl 官方 ZIP 为 Deflate64，`Expand-Archive` 不支持；安装器与手工安装都用官方 `.7z`，本机 `%SystemRoot%/System32/tar.exe`（bsdtar）实测可直接解压，7zr 只在历史步骤里使用。源 tar 有 12 个 POSIX benchmark 符号链接在 Windows 未物化，完整归档仍在；此源码树未递归获取 git submodule。详见 third_party/README。
- **安装策略**：`dependencies::install` 只接受 `https://` 且逐个归档核对 [dependencies.lock.json](third_party/dependencies.lock.json) 的 SHA-256；下载写 `.part` 后原子改名，解压到 `.staging-*` 再整体 rename，校验失败不覆盖已有工作安装。`--offline` 只复用 `runtime/downloads` 或锁文件旁的本地归档，便于内网/无网分发。
- `runtime::HEIF` 指向 `third_party/heif-verify/bin/heif.dll`，可用 `IMAG2_HEIF_DLL` 覆盖；它随完整测试包分发，不参与联网安装。
- 发布打包用 `python scripts\package_release.py -o out\imag2-test-package.zip`，脚本按固定清单收 52 个 DLL 并复核存在性。CI、完整传递依赖许可清单、代码签名与干净机验收仍属 M6-08 未完成部分；本地开发目录不等于可发布包。

## 7. 环境与已知坑

- Windows x64；Rust 1.100.0 / MSVC 14.44；GPUI Kit 固定 `=0.9.1`。
- **cargo 必须离线**：rsproxy TLS `SEC_E_NO_CREDENTIALS`，本地索引部分候选被 yank。保留 Cargo.lock；新增 crate 前确认缓存。本轮新增 `ureq`（已锁 2.12.1，随缓存离线可用）；M3 曾把已锁 `image` 提升为 app 常规依赖，并加为 desktop 直接依赖。
- 不用 native 命令输出管道/重定向；测试子进程用 inherited stdio，避免沙箱 named pipe 拒绝。
- **工作区文件带 Low 完整性标签**：本机 DSH 沙箱把工作区标记为 `Low Mandatory Level`，Low IL 进程不能写 Medium 完整性目录（`%LOCALAPPDATA%`、文档、桌面），于是持久缓存/输出目录会报 `拒绝访问 (os error 5)`。不要在工作区里直接双击 exe 验收；用 `out/imag2-test-package.zip` 解压到普通用户目录，或显式把 `LOCALAPPDATA`/输出目录指到可写位置（本轮实测用隔离 `LOCALAPPDATA`）。`imag2-desktop.exe` 默认输出 `Pictures\imag2` 也是为此。
- **Schannel HTTPS 在本机不可用**：`curl.exe`/Git curl 报 `schannel: AcquireCredentialsHandle failed: SEC_E_NO_CREDENTIALS (0x8009030e)`；下载器改用本地缓存的 `ureq 2.12.1` + `rustls`/`webpki-roots`，实测可访问 GitHub Releases。`Cargo.lock` 因此新增 ureq、ring、rustls 等（全部来自本机 cargo 缓存），仍保持 `--offline` 构建。
- **别把 PATH 当 DLL 搜索目录**：PATH 里有 DSH 自带 sharp 的 libvips 8.x，全 PATH 扫描会产生大量错误候选；`runtime::roots()` 只含 exe 旁、用户运行库和（仅 target 下）源码目录，vips/jxl 只用 `system32()` 作系统后备。ffmpeg 是例外，仍查 PATH。
- **`tar.exe` 能解 7z**：Windows 自带 bsdtar 对 libjxl 官方 `.7z` 实测可列目录并解压，安装器因此不引入 7-Zip 运行依赖；官方 ZIP 的 Deflate64 仍不支持，别换成 zip。
- 文件读写用 read/edit/write，中文不经 PowerShell 编码管道。文档修改前后使用同范围 `texpolish health`。
- `image::ImageReader` 会把小 TIFF 的 tag 限额收缩到像素内存，可能静默丢 ICC；共享读取器用手写有界 TIFF tag 提取。独立测试对 RGB TIFF 用默认 TiffDecoder。
- image TIFF wrapper 无法构造灰度+Alpha TIFF decoder；该原生边界测试使用 native 全像素/IFD 核验加独立原始 profile payload 检查，未声称 image wrapper 支持此布局。
- **libvips 的 TIFF saver 会自动写 Software/Orientation 等普通标签**：因此 Strip 不能只把 `keep=0` 交给 saver，否则输出仍有字段；raster/libvips 现在都在编码后经同一 `metadata::write` 清理并按策略重写，再用同一读取器验收（`native_round_trip_and_alpha` 曾因此失败一次）。
- PNG 的 raw IPTC/8bim 是十六进制文本，包装约为 payload 的 2.03 倍；wire 读取预算与 decoded payload 预算必须分开，否则 9 MiB 输入会在自己的验收里 `budget_exceeded`。
- EXIF 方向只在 IFD0 inline SHORT 上原位改两字节；不要顺手改缩略图 Orientation、拍摄尺寸或颜色说明——本轮不声称这些字段同步。JPEG 首个 SOS 之后的 APP1/APP13 与尾随数据一律拒绝，不静默丢。
- 桌面元数据与 ICC 是两个独立下拉；重构预设固定 Preserve/PreserveIcc，RemoveGps 仅用于像素格式。三项下拉尚未做实际点击/截图验收。
- **5k_jxl 语料实测（2026-12-12）**：目录内为 **145 个 5120×2880 普通像素 JXL（合计 1.30 GB）** 加一个 `MParallel.exe`。M2-08 之前 `run --dry-run` 全部 `unsupported_format`；现在普通像素路径已接通，单张 5K 解码+缩放到 2048 用 680 ms、无损重编码 1.23 s，这 145 张应作为 M3-02 缩略图/预览与批处理的真实验收集。注意 5K JXL **编码**需要 `--memory-mb 2048`（详见 §1 内存说明）。
- **remove_gps 的隐含边界**：XMP/IPTC/Photoshop 即使不含 GPS 也整类拒绝（本工具不做位置字段解析）；MakerNote 与缩略图同理。别把“删除成功”理解为全位置匿名化。TIFF 源的 GPS 只验证不搬运，输出是新编码容器，不能拿“输出无 GPS”反推源被修改。
- **工作流文档的未保存标记不等于文件字节差异**：`document::workflow_baseline` 比较 `compile_workflow` 后的源/分支顺序/操作/导出设置，所以切分支后即使内部节点 ID 重建，只要参数恢复原值就应回到“已保存”；不要改回比较完整 JSON，否则会出现假未保存。revision 是文件原始字节 SHA-256（含 BOM/空白），更新路径先拒绝符号链接/目录/junction，再核对 revision 后原子 persist；跨进程竞态窗口仍是常规限制。

## 8. 下一轮工作

libvips 后续可扩展多文件图层、动画时序与原生元数据策略。All 版已完成 FFT 接入。正式分发前需复核新增依赖许可、干净机安装和更多真实 RAW 样本。

1. **优先 M5 GPU 与 HEIF**。缩放需自写重采样内核（NVENC 无驱动内缩放，见 GPU-DIRECT 的探测记录），先对照 Lanczos 的像素与色度相位再决定是否自动路由。HEIC 剩余 grid 拼块、多图、辅助图与独立相机写出的 10 位样本；`irot`/`imir`（v8）与 `clap`（v9）已落地，别再重复实现，显示几何走 `Layout::display_info()`、容器变换由 `Layout::transforms.operations()` 产出。另有显卡枚举选择、等码率画质和桌面实窗待办。
2. **M3-07 残留窗口项（低风险）**：最近工作流列表点击打开、另存为、外部修改后保存的冲突提示与失败状态下关闭确认，代码/自动化已覆盖，缺实际截图；不要重复实现文件 revision 保护。
3. **屏显时序与性能扩充**：实际 displayed-frame 仍须 PresentMon/ETW 按 PID 测量，不能把本轮 `draw_submit_clear_ms` 当屏显间隔。复现现有 UI 工作测量用 `python scripts/desktop_scroll_benchmark.py --output out/scroll-new --rounds 2 --steps 600 --delta 60 --warmup-seconds 5`；新目录、固定窗口/DPI、人工复核首末行与 stderr、进程退出后统计连续包络。脚本滚动循环 160 s 是协作式限制，不是全程硬超时；无人值守须外部进程监督。真实 JPEG/PNG/TIFF 冷热缓存与取消延迟按 M6-05 扩充。
4. **M6-01 扩展 remove_gps**：XMP/IPTC/Photoshop 位置字段策略、MakerNote/缩略图处理与独立真实语料；当前实现仍是“验证后拒绝”而非解析。
5. **M4 DNG**。M4-11 待 Adobe Camera Raw / Lightroom 实际打开、更多机型、大单条带资源优化和 JPEG 输入桌面实窗验收。CFA 尚未开放，见 [规范核对](docs/COMPONENT-CONTRACTS.md)。

6. **M6-08 发布验收（下一轮第一优先）**。`out/imag2-test-package.zip` 需在普通用户目录做一次真实窗口验收（首次启动、关于页“检测/下载运行库”、预览缓存提示、默认输出目录、一次 5K JXL→JPEG），并记录截图与日志；干净机（无 VS/CMake/7-Zip）再跑 `doctor` 与最小转换。CI（windows-latest 的 fmt/clippy/test + 打包）、完整传递依赖许可清单、代码签名与自动更新尚未做。依赖安装器若要支持断点续传，先补归档级 Range 下载与测试，别改“校验失败保留旧版”的行为。

做完每项跑 fmt/clippy/test，按实际范围启用原生测试，更新 TODO、参数/契约、README 和本文件。详细验收见 [TODO](docs/TODO.md)，长期范围见 [ROADMAP](docs/ROADMAP.md)。
