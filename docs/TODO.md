# imag2 TODO

## v48 签名打包与 GitHub 发布（2026-12-23，已发布）

- [x] 核对无需重编：High 最终候选 v48.1（`imag2.exe` SHA-256 `dcc1fddb1d18657c057085b5e463ed87f037884c7426616eae8f0562b06f0d97`，`imag2-desktop.exe` `85d0db2835888e68cd7595eaf0ce87417d8cd8cb17641b7cba02de534c917b92`）晚于最后源码改动且哈希与交接一致；未重编，交付后也不得重编以免覆盖签名。
- [x] 在正常完整性暂存区 `C:\Users\Administrator\Documents\imag2-v48-release\sign` 用本地项目证书签名并加 DigiCert 时间戳，`signtool verify /pa /v` 两 EXE 0 警告 0 错误，`Get-AuthenticodeSignature` Valid；回填 `target/release` 并设 Medium。最终 CLI 9,212,144 B SHA-256 `f271ab5a2dc19ab9e38f6dc6119d10b676600ab5d5fc71ae308992d49ab63c85`，desktop 31,931,632 B `b3a3c90d6a9e34dae00f896b0d544e24e70a2d096644e9f949d4154cc32e1d05`。
- [x] `scripts/package_release.py` 包内 README 增加 v48 说明，`scripts/verify_release.py` 增加 `deps` 与 jpegli 编码校验；`test_package_release.py` 5 tests OK。生成 `out/release-v48/imag2-v48-windows-x64.zip`：35,829,128 B、180 条目、SHA-256 `ad199fde864a7237e79cca93d26cd95c99c52fcb2ba1df48eba40331f03fde26`、Medium；证书 SHA-256 `ef1504da7db82c3a075be6d3cd6d9fc1cffb5cb07c8eff6e91b946c2d64a2125`。独立正常完整性目录验包 exit 0：doctor、deps（message=null、jpegli 0.12.0 可用）、软件、jpegli、NVIDIA/Intel HEIC Alpha 编解码与 Alpha 检查、桌面存活 5 秒全部通过；见 [verification.json](../out/release-v48/verification.json)。
- [x] 推送已审源码到 GitHub `main`：发布提交 `e4759028fee4a90a682dab5e5ca19e63067ca1f6`（tree `d88f8118d7d645b97b2c61c692e168d3acf3a7f4`，334 文件逐 blob 一致），轻量标签 `v48` 同提交；创建并公开 [v48 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v48) id `494630114`（`2026-12-23T13:28:11Z`），ZIP 资产 id `928193375`、证书资产 id `928194089`，服务端 digest 与匿名下载回读大小、SHA-256 均一致。远端原有用户 README 精简提交 `26eb7e78` 已保留，未回退；证据见[发布记录](../out/release-v48/github-release.json)与[发布绑定](../out/release-v48/release-binding.json)。

## v48.1 jpegli 接入 JXL/AVIF 输入修复与 ICC 写入（2026-12-23，已随 v48 发布）

- [x] 复现并修复 JXL 输入：`jxl/pipeline.rs::check_pixel_job` 白名单加入 `Jpegli`（此前报 “JXL pixels require a JXL, JPEG, PNG…”）；JXL 解码像素经既有 `VipsBackend::execute_pixels` → `save_jpegli` 编码。JXL 估算按 56 B/px + 32 MiB。
- [x] 复现并修复 AVIF/HEIC 硬件解码输入：`hardware/gpu.rs::validate` 的软件导出白名单加入 `Jpegli`（此前报 “hardware encoding requires AVIF/HEIC…”）；Gpu 已有 `encoding(job)==None` 分支解码后交 `vips.execute_with_metadata`。NVIDIA/Intel AVIF、10-bit AVIF、AVIF alpha、HEIC/旋转/alpha 均实测成功。
- [x] **修复 jpegli ICC 从不写入**：`save_jpegli` 原只写裸 JPEG，`convert_srgb` 必报 `independent ICC readback differs...`，`preserve_icc` 仅无 profile 源碰巧通过；`VipsBackend::save` 改为接收 `icc: Option<&[u8]>`，新增 `embed_jpeg_icc` 在 SOI 后写入多段 APP2 `ICC_PROFILE\0`（每段最多 65519 B、≤255 段），`metadata::write` 保留 APP2；DisplayP3 PNG preserve/convert、JXL preserve_icc、AVIF convert_srgb+preserve 均实测 succeeded。
- [x] 补全硬件 JPEG 解码→jpegli：`core::hardware_backend` 的 `jpeg_outputs` 加 Jpegli，`hardware/jpeg.rs` 白名单/文案加 jpegli（保留 Intel/Nvidia 既有 strip+unmanaged 限制）；实测 JPEG 源 + backend=intel succeeded（intel-jpeg）。
- [x] 预览不加载 jpegli：`preview/interactive.rs` 的 `hardware_software_export` 加 Jpegli（硬件源交互预览换 Png）；`jxl/pipeline.rs::preview_display` 将 Jpegli 临时换 Png；JXL 预览测试通过。
- [x] 测试：`vips.rs::icc_embedding_tests` 2 项（512 B 与 70,000 B 多段 ICC 经独立 reader 逐字节读回、拒绝非法入参）；`tests/jpegli_pipeline.rs` 增至 5 个 ignored 测试（新增 ICC preserve/convert、JXL→jpegli+preview、AVIF 硬件→jpegli）。`cargo fmt --all --check`、严格离线 Clippy、全工作区含 ignored 串行测试 exit 0（51 个 ok 结果段，jpegli_pipeline 5/5）、`test_package_release.py` exit 0。
- [x] High 上下文重编候选：`imag2.exe` 9,204,224 B SHA-256 `dcc1fddb1d18657c057085b5e463ed87f037884c7426616eae8f0562b06f0d97`；`imag2-desktop.exe` 31,923,712 B `85d0db2835888e68cd7595eaf0ce87417d8cd8cb17641b7cba02de534c917b92`（未签名、未打包/发布；正式 v47 资产未动）。release CLI 对 5k JXL、6000×4000 AVIF（auto/intel）、AVIF srgb+preserve、JXL preserve_icc 全部 exit 0 succeeded。
- [ ] 未做：JXL 输入的 EXIF/XMP 搬运（仍要求 metadata=strip，既有策略）；AVIF/HEIC 交互预览自动化；真实桌面点击；jpegli 性能基准。

## v48 jpegli 懒加载编码器、设置记忆与依赖状态（2026-12-23，已随 v48 发布）

- [x] 本地编译 jpegli 0.12.0（google/jpegli + vendored submodules）为 `third_party/jpegli-0.12.0/bin/jpegli.dll` + 自写 C ABI 桥（RGB8→JPEG、quality、mem_dest）；写入 `dependencies.lock.json`、`packaging`、`THIRD_PARTY_NOTICES.md`、`SOURCE-OFFER.md`。
- [x] 新增 `EncoderConfig::Jpegli{quality,background}`（serde `jpegli`、jpg、schema 4）、桌面 `JPEG · jpegli` 输出格式、预览白名单、示例 `examples/jpegli-photo.json`。
- [x] 适配器懒加载 `LazyJpegli`（OnceLock 缓存成功/失败；默认相对程序根 `jpegli-0.12.0/bin/jpegli.dll`；`IMAG2_JPEGLI_DLL`/配置/`--jpegli-library` 权威），仅 jpegli 预检/执行或 doctor/deps 探测时加载，启动/普通 JPEG 不加载。
- [x] libvips 管线 `save_jpegli`：colourspace→sRGB、alpha flatten 到背景、RGB8、桥编码；lossy 验证、内存估算 8B/px+32MiB、元数据/ICC 策略、JPEG APP 限制、`export.rs` jpegsave 映射；硬件 jpeg 后端当前拒绝 jpegli（用 auto/vips）。
- [x] 设置写入程序同目录 `imag2-settings.json`（资源调度 6 项与依赖代理/离线，字段 clamp、原子写、启动恢复、`--backend-threads` 显式覆盖）；工作流预设仍只存管线字段，未把设置塞进预设。
- [x] 依赖管理/关于：`dependencies::check` 增加必需 jpegli 项；设置页依赖块按实时报告动态显示，齐全时绿色“运行库齐全”、缺必需才列名；About 进入触发探测。
- [x] `cargo fmt --all --check`、离线 Clippy `-D warnings`、全工作区含 ignored 串行测试 exit 0（0 failed/0 ignored）、`python -B scripts/test_package_release.py` 5 tests OK、CLI validate 示例。
- [x] High 上下文编译候选 release（未签名未打包未发布）：`imag2.exe` 9,198,592 B SHA-256 `1ba689cdaa8c4532cac797252bbd352b79b56c9e9a67e1db8f1d4c3fa01cbd9e`；`imag2-desktop.exe` 31,922,176 B `faad5acb5a6853dafdf16939be390347e59393dc05b488a333729f510d8515ae`；CLI doctor/deps/run jpegli 实测通过（见 HANDOFF）。
- [ ] 未做：真实桌面窗口点击验证设置自动保存/依赖卡片；jpegli vs libjpeg-turbo 画质/体积/速度基准；16-bit/CMYK/PreserveIcc 实图验证（intel/nvidia 硬件解码→jpegli 已在 v48.1 补全）。

## v47 默认每任务4内部线程、签名打包与 GitHub 发布（2026-12-18，已发布，v48 前的版本）

- [x] 按用户要求把库/CLI/桌面每任务默认 `backend_threads` 固定为4，取消按 CPU/文件worker自动分摊并删除 `recommended_threads`；文件worker默认仍2，`--workers 6` 不传内部线程时为6×4，CLI/桌面显式 `--backend-threads` 仍1..64。同步延迟示例、帮助与文档；未改质量、内存估算和预算默认。
- [x] 统一 libvips 进程级固定线程与测试夹具（此前硬编码2在默认改4后触发线程不匹配）；新增 CLI 默认/`--workers 6` 单测并更新桌面、lazy startup 断言。
- [x] 最终 `cargo fmt --all --check`、严格离线 Clippy、全工作区含 ignored 串行测试全部通过（0 failed/0 ignored，adapter lib 201 passed）；`python -B scripts/test_package_release.py` 5 tests OK，打包/验包脚本编译检查通过。
- [x] 构建 release，并在正常完整性暂存区用本地证书签名/时间戳两 EXE；最终 CLI 9,156,336 B、SHA-256 `A303C090F804FAAF93C7EF66340CDAD2029CA6705D0118C0CF762A79F689F78E`，desktop 31,839,984 B、`9AD470A2EC99374B73F4B079936BB87DB021E3BF68E39ECD5B5A8322C42F23B3`；签名校验 Valid，回填 target 并设 Medium。**交付后勿再编译覆盖签名。**
- [x] 生成 `out/release-v47/imag2-v47-windows-x64.zip`：35,572,717 B、174 条目、SHA-256 `419d82a435c0355f14136082ac34994e242d11a3c698f1ead22ac8c3d52069cc`、Medium。独立正常完整性目录验包 doctor/软件/两家硬件/两家解码/桌面存活5秒全部通过，包内EXE哈希同最终签名构建且签名 Valid；最终 CLI/桌面 `--help` 实测默认4。[验包](../out/release-v47/verification.json)、[交接](../HANDOFF.md)。
- [x] 更新交接、TODO、根 README、打包 README 与本地发布绑定；最终文本卫生 0 问题。本地自签名仅本机 CurrentUser 信任，非公共 CA；未动 v44 正式签名包。
- [x] 推送已审源码到 GitHub `main`（发布提交 `f577966785ed31a422bc32fb81cedf605bd4b3b2`，tree `53bf475be8e0e419cc6f865630d740d038664146`，328 文件逐 blob 一致），轻量标签 `v47` 同提交。创建并公开 [v47 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v47) id `487295871`（`2026-12-18T02:22:57Z`）；ZIP/证书资产 id `898915673`/`898932176`，服务端 digest 与匿名下载回读大小、SHA-256 均与本地一致，见[发布记录](../out/release-v47/github-release.json)。之后仅追加文档记录，不改标签/资产。
- [ ] 继续 v45/v46 的后续方向：分阶段测JPEG解析、系数编码、重构写出，评估流式内存/上游算法；更多图型、effort、64线程和 Unix 实机待验证。v47 只是线程默认值和本地打包，不宣称 CPU 满载或固定内存上限。

## v46 严格 JXL 恢复方向独立内存准入（2026-12-18，本地未发布）

- [x] 确认v45内部线程虽已生效，严格恢复仍共用编码估算导致有限预算过大：101.9MP图旧恢复预约9711.4MiB，实测提交约2GiB，只能串行。`crates/imag2-adapters/src/jxl.rs` 把共用估算拆为 `StrictWorkspace::{Encode,Restore}`：编码仍 `像素数×96+JPEG源字节×8+64MiB`，恢复 `像素数×32+JXL源字节×8+64MiB`；规划与执行同阶段同源字节数，带溢出检查。未改质量/effort/线程默认/schema/依赖/完整逐字节验证。
- [x] 7张真实照片、3种内部线程（1/8/12）×3轮共63次恢复全部等于原JPEG，输入/生成JXL/CLI未变；101.9MP恢复提交1964.4–1980.4MiB、工作集760.0–762.5MiB，墙钟t1/8/12中位5.372/4.138/4.143s。新恢复估算3492.1MiB、旧9711.4MiB，7张估算/最坏提交1.76–2.29倍；编码估算9767.5MiB不变。[恢复报告](../out/v46-restore-memory/results.json)、[基准](BENCHMARKS.md)、[参数](PARAMETERS.md)、[大图指南](LARGE-IMAGES.md)。
- [x] 最终重建CLI完整准入复验：v45在4096MiB拒绝恢复，v46默认/显式4096MiB恢复成功（约4.10/4.12s、提交约1.98GB）；编码4096MiB仍拒绝、12288MiB仍成功且JXL同v44。12288MiB下2 worker×12内部线程两份大图JXL，v46同时准入两项，批次墙钟中位8.126→4.323s（约1.88×），平均CPU 1.37→2.71核，调度预约9711.4→6984.3MiB、提交1979.9→3928.1MiB；全部输出精确、源/EXE前后不变。[最终验收](../out/v46-restore-admission-final/results.json)、[脚本](../scripts/jxl_restore_admission.py)。
- [x] 最终fmt、严格离线Clippy、全工作区含ignored串行回归通过（0 failed/0 ignored）；最终CLI/桌面release构建成功，CLI SHA-256 `56e00c7fc8a855edc8c42ed4ff0cf25a44bb1db9b69ba62a6c52a3b13cfafae8`，并在该CLI上重跑全部准入/并发验收。6份既有文本+4份新增脚本卫生为0问题/0排除，见`out/v46-base/health-*.json`；未打包/签名/推送/Release，也未动v44正式签名副本。
- [ ] 继续分阶段测JPEG解析、系数编码、JPEG重构写出，评流式内存/上游算法；更多图型、effort、64线程与Unix实机待验证。本轮仅修正恢复准入估算，不视为硬内存上限，也不声称CPU已充分利用；不可据此下调编码估算。

## v45 严格 JPEG↔JXL 内部多线程（2026-12-18，本地未发布）

- [x] 确认普通像素JXL原有runner，而严格重构未设置parallel runner；补齐JPEG→JXL、独立重构校验、JXL→JPEG与DNG有损JPEG条带的线程透传。共享runner提取为独立模块，不让严格opaque API依赖像素ABI；每调用独占上下文，保持析构顺序、取消、输出边界与完整逐字节校验。
- [x] 三轮1/2/4/8/12/24线程真实101.9MP图和4GiB四图批次共68进程/158任务全部成功；18次恢复原JPEG字节相同，跨线程JXL输出同v44，输入/EXE前后未变。[原始报告](../out/v45-threads-final/results.json)、[完整数据](BENCHMARKS.md)、[脚本](../scripts/jxl_threads_benchmark.py)。测量后仅补Unix裸soname搜索分支，Windows路径不变；最终二进制另做冒烟绑定。
- [x] 少量大图推荐每任务8–12内部线程；内存允许时保留2文件worker，四图批次w2/t8与w2/t12约1.234/1.228s，继续加到4文件worker受准入限制无益。保留原自动建议上限12与显式1..64，未改全局默认、96B/px保守内存估计或默认4GiB预算；不把3.2GiB工作集误当6.3GiB提交内存或9.5GiB预约。
- [x] 完整fmt、严格Clippy、工作区含ignored串行回归通过（0失败/0忽略），最终CLI/桌面release构建成功；最终CLI再跑8/12线程真实大图压缩与恢复共4项全部成功，JXL同v44、JPEG逐字节恢复，源/EXE前后哈希不变。[最终冒烟](../out/v45-final-smoke/results.json)；9份既有文件同范围与3份新增文件文本卫生均0问题/0排除。最终EXE哈希、构建权限与未发布边界见[交接](../HANDOFF.md)。
- [ ] 后续先分阶段测JPEG解析、系数编码和重构JPEG写出，再评流式内存/上游算法；更多照片、effort、64线程和Unix实机待扩展。当前24线程平均约2.2核，不能用继续堆内部线程替代串行瓶颈分析；不因单图测量贸然降低准入预算。未发布或改动桌面正式v44签名副本。

## v44 运行期写入拒绝诊断 · Low 启动令牌（2026-12-17，当前）

- [x] 复现用户 `io`/os error 5：目标目录 `C:\Users\Administrator\图片\新建文件夹` 对当前 Administrator 有继承 FullControl 且无 Deny ACE，Defender CFA 关闭；正常限制令牌可创建/删除临时探针。用 DSH 默认 Low Mandatory Level 令牌运行最终签名 v44 CLI，在编码前 `tempfile_in` 阶段约 20ms 精确复现相同错误，报告见[Low 令牌](../out/diagnose-write-v44/low-token-report.json)。
- [x] 用签名 v44 包内 CLI 在正常限制令牌下实际转换原图字节相同副本（JXL 预算120MP/12288MiB）成功且 libjxl 逐字节重构比对通过；输出到用户原目标 `Machi 馬吉 - The Herta Swimsuit (1)_output.jxl`，41,745,098 B、SHA-256 `c4710f5f153a4b45e7f39b2e9efff38b9a189aa05ba8324b08ef12271c0f8240`；见[普通令牌报告](../out/diagnose-write-v44/medium-token-report.json)、[绑定](../out/diagnose-write-v44/diagnosis.json)。
- [x] 把已验签 v44 解压到桌面正常目录 `C:\Users\Administrator\Desktop\imag2-v44-signed`，保留旧 v42 目录；从正常 Windows 界面双击新目录的桌面程序即可用，不要从 Low DSH 终端/文件入口启动。交付 EXE 文件为 Medium 不会把 Low 调用者提升为普通令牌。
- [ ] 改进 UX：`output_error` 当前把所有 PermissionDenied 都说成目录不可写。后续应检测 Low 完整性并给出明确启动方式，或提供显式正常权限/UAC 重启；不要把这类权限失败归为编码器或大图预算问题，也不要未经用户同意改为每次启动强制 UAC。

## v44 发布包高完整性重编、本机签名与 GitHub 资产替换（2026-12-17，当前）

- [x] 回查发布链发现旧 v44 EXE、ZIP 与解压副本继承 Low 完整性标签且未签名；确认不是 101.9MP 大图修复回退。用 High Mandatory Level 管理员上下文 `cargo clean` 指定的 CLI/桌面包并离线 release 重编/重链，实际 71 秒完成；不是仅给旧 EXE 补签。应用源码、依赖、默认行为与 v44 标签不改。
- [x] 在正常 Medium 完整性暂存区生成 imag2 专用 RSA-3072 SHA-256 代码签名证书（不可导出私钥，SHA-1 `E2D8473C35B110440550199C5287E7E73D449BF4`），通过 Windows SDK `signtool` 给两个新 EXE 加 Authenticode 签名与 DigiCert 时间戳，`signtool verify /pa /v` 无警告/错误；仅本机 CurrentUser Root 信任公钥，私钥不入库/包/日志。
- [x] 把签名 EXE 回填 `target/release` 并设 Medium，重打包 `out/release-v44/imag2-v44-windows-x64.zip`：35,566,157 B、174 条目，SHA-256 `3798641f018e6b1bc23352fd0de5a42cf5713a979f505bf07b4f24b5982ede4a`，Medium。CLI 9,152,752 B / `30bc4843bb55dd482942834247a9beb7aa713eae018e13aa707205fe00a13fe7`；desktop 31,835,888 B / `473186bb76a77462b7c09c99d1f0e952fba49f10e476f5be35866bc73729693c`。旧 Low 未签名 ZIP（35,552,919 B / `acd706add4d0e56769a0b4929952e2b268a5cd1383983c4ba5202f9bc554d51f`）与旧元数据只留 `out/release-v44/archive/` 历史。
- [x] 独立正常完整性目录验收新签名 ZIP：包内 EXE 与最终签名构建字节相同、Authenticode Valid、Medium；doctor/软件 sRGB PNG/两家 HEIC Alpha 独立解码及 Alpha 检查/桌面存活5秒通过；包内新 CLI 再跑原图全部 11 项（7 准入拒绝、JXL 重构与逐字节恢复、两家 8K AVIF 成功）且源/EXE 前后未变。证据见[高完整性绑定](../out/release-v44-high/high-integrity-release.json)、[验包](../out/release-v44-high/verification.json)、[真实大图](../out/release-v44-high/large-jpeg-results.json)。
- [x] 更新 GitHub v44 Release 正文并保持标签指向旧发布提交 `46c3904a74d1ce92c4c2df38980e44a079618cf6`：上传并核对新 ZIP 后才删旧资产；新 ZIP 资产 id `896394904` 最终名仍为 `imag2-v44-windows-x64.zip`，服务端大小/digest 与本地一致；另上传公钥 `imag2-v44-local-code-signing.cer`（资产 `896396626`、1,114 B、SHA-256 `ef1504da7db82c3a075be6d3cd6d9fc1cffb5cb07c8eff6e91b946c2d64a2125`）。匿名下载新 ZIP/证书均与本地和远端 digest 一致；详见[新发布记录](../out/release-v44/github-release.json)、[替换绑定](../out/release-v44-high/github-replacement.json)和[远端源码核验](../out/release-v44-high/remote-source-verification.json)。
- [ ] 当前是**本机自签名**，不是公开可信 CA/云端构建证明；其他机器仍可能警告，只有本机 CurrentUser 信任。两个 imag2 EXE 已签，第三方 DLL/ZIP 未签；UAC 仍 `asInvoker`（交付 Medium、构建 High，不自动提权）。若要面向所有用户消除警告，需另取公共信任的代码签名或可验证发布流水线；重新编译会覆盖签名。

## v44 大图修复与发布 · 101.9MP JPEG 与 Intel 大图 AV1（2026-12-17，应用修复已发布；初版资产已被上节替换）

- [x] 独自复现指定Machi原图：8742×11656、101,896,752像素，JPEG独立完整解码正常。定位默认100MP像素限制、JXL约9768MiB估计超过4GiB、原尺寸AVIF超过8192三项独立准入。120MP/12GiB下JXL原尺寸重构并恢复与原JPEG SHA-256完全相同；原片未改。
- [x] 显式缩到6144×8192后进一步复现Intel AVIF独立解码失败：oneVPL写出未定义`seq_level_idx=23`，FFmpeg/libaom给出精确原因。按AV1 Annex A对本地Intel大于35,651,584像素、受限Main单关键帧、level20–23输出规范化为31，容器av1C同步；只改level位，外部输入/NVIDIA/HEVC/小图不变，保留完整回读门禁。NV12/P010 8/10位与surface转码实机回归通过。
- [x] 改进libvips/JXL/引擎像素预算错误和硬编尺寸错误，显示实际数字与设置入口；新增两家显式8K缩放AVIF示例和发布清单条目、可复跑 `scripts/large_jpeg_acceptance.py`、[大图指南](LARGE-IMAGES.md)。
- [x] 最终release真实图11项验收全部符合预期：[报告](../out/v44-large-jpeg-verified/results.json)。7项准入拒绝、JXL与JPEG恢复、双厂商8K AVIF共4项成功；JXL小14.971%，两家AVIF均由独立生产读取器和Pillow完整解码，源/EXE哈希未变。release CLI/desktop已构建，公开版本更新为 v44。
- [x] 最终fmt、严格离线Clippy、全工作区含ignored串行回归通过（0失败/0忽略）；打包器5项单测通过，17份改动文本编码卫生0问题/0排除。未做真实桌面点击。
- [x] 构建v44 Windows x64便携包，附更新后的v44说明、大图指南与两家8K示例；独立解压验包通过：程序字节与最终构建一致、doctor运行库、软件sRGB PNG、两家HEIC Alpha编码及独立解码与Alpha检查、桌面启动保持正常，并用包内CLI对真实101.9MP样张再次通过11项验收。
- [x] 将v44源码、测试、脚本、示例和文档同步到GitHub main，发布带Windows x64 ZIP的v44 Release；发布后核验远端commit/tree、发布元数据与下载资产SHA-256。精确提交、资产校验和与报告见本节下方发布记录及[交接](../HANDOFF.md)。
- [x] 初版资产（历史，已被上述 High 重编/签名包替换）曾为 `out/release-v44/imag2-v44-windows-x64.zip`：35,552,919 B、174条目，SHA-256 `acd706add4d0e56769a0b4929952e2b268a5cd1383983c4ba5202f9bc554d51f`。发布提交 `46c3904a74d1ce92c4c2df38980e44a079618cf6`、tree `abc2b34053871c06162c202e706e793a6f162c95`、标签v44同提交；[公开Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v44) id `486551364` 于 `2026-12-17T15:01:00Z` 首次发布。旧包独立验包与包内CLI真实图11项验收保留作历史，不当作当前签名资产证据；当前结果见[交接](../HANDOFF.md)顶部。
- [ ] 原尺寸大于8192的AVIF/HEIC硬编需另立标准grid/tile容器及预算/颜色/变换/独立回读契约；不可仅放宽尺寸常量。Maximum parameters大图的其他驱动/读取器兼容，以及更多比例和大图元数据样本待扩充。当前inside示例遇奇数结果仍明确拒绝，不自动裁切或降低分辨率。

## v42 发布 · Windows x64 便携包与 GitHub 源同步（2026-12-17）

- [x] 确认今日有益源码/测试/示例/脚本与 v33–v42 验收一致并落盘；v43 Wuffs 候选在忽略的 `out/` 归档、不进入提交/发布。无新生产依赖，公开版本定为 v42，保留 v42 的严格准入、Auto 与质量语义。
- [x] 完成最终 release CLI/桌面构建与回归，生成 `out/release-v42/imag2-v42-windows-x64.zip`（35,545,112 B，171 条目，SHA-256 `4a68ef4243b9ba32b644ca38a4fe37d28638afe21f6a77077745966b0af82129`）。发布说明补全 v34–v43 边界，便携包新增 `examples/nvidia-jpeg.json`；打包器 5 项测试通过。
- [x] 独立解压验包：最终 EXE 与包内字节相同，`doctor` 识别 libvips 8.19.0、libjxl 0.13.0，软件 sRGB 转换成功，NVIDIA/Intel HEIC Alpha 编解码与透明通道检查通过，桌面存活 5 秒；[报告](../out/release-v42-verify/verification.json)。源码与资产发布到 [v42 Release](https://github.com/hzq1991-a11y/imag2/releases/tag/v42) 及 `main` 功能发布提交 `76e7f7d`，之后另有仅更新文档的发布记录提交；公开下载回读哈希与本地 ZIP 一致。提交/在线资产摘要见[交接](../HANDOFF.md)。
- [ ] 后续仍按 HANDOFF 的未完成边界推进：GPU surface 内的跨格式颜色转换、独立 decoder/encoder/跨厂商组合、GPU 缩放/高位深中间帧等均未因本次发布变成已实现；Wuffs v0.3.6 无 PNG 编码器的负结果仍有效。

## v43 未合入实验 · google/wuffs PNG 输入解码候选（2026-12-17）

- [x] 核对 Wuffs stable v0.3.6（commit `b69ebf4606d8dbf2a67accf6ca2ce88434c5062a`）：是内存安全的解码库，可增加 PNG 等输入解码选项，**没有 PNG 编码器**；不能用它直接替代当前较慢的 PNG 写出编码，也不是 libvips 既有支持以外的必需格式能力。没有新生产依赖/路由/schema，未开子智能体。
- [x] 冻结 v42 源码/CLI 到 `out/v43-base/`，实现仅影响主执行路径常规 RGB/RGBA PNG 输入的原型：Wuffs 解码后经 libvips memory import 交现有输出/独立回读，其余回到 libvips。修正导入图的分辨率元数据后，有效 release 对照输出逐字节等于基线；初始 `pHYs` 不一致的报告只留作历史、不采用。
- [x] 五份聚焦 release 探针共 172 个基线与候选任务，全部成功、逐样本输出哈希一致；所有实际走 Wuffs 的 PNG 输入均回退：默认 PNG→PNG 2K/5K +2.4%/+3.9%，fast +4.3%/+6.1%，fast 截图约 +21%–41%，RGBA/高细节大图约 +2%–5%。单线程 fast 也慢；未走 Wuffs 的 JPEG→PNG 约 ±0.5% 只是噪声。证据与范围见[基准](BENCHMARKS.md)和[归档说明](../out/v43-wuffs-negative-experiment/README.md)。不以“字节一致”或单看 Wuffs 解码器计时替代端到端收益。
- [x] 结论：**候选不合入**；保留的 Wuffs 源码/许可证、C++、Rust FFI、构造与探针仅在 `out/v43-wuffs-negative-experiment/`，已从生产源码与依赖移除。`crates/` 与 v42 冻结基线逐字节比较 0 差异。候选与被测原始数据属于历史，不是最终程序。
- [ ] 若以后专攻 PNG 写出（比解码/交接更可能占据慢路径），应另选有独立 release 端到端证据、许可证与压缩/元数据/Gamma/ICC/验证契约的编码器进行同料测试；Wuffs v0.3.6 本身没有此能力。本次未改默认或显式路由，也不声称 Wuffs 在所有平台/语料上都更慢；任何新路线仍不得跳过现有独立回读。

## v42 本机验收 · JPEG 全范围 BT.601 色彩交接 AVX2 位精确加速（2026-12-17）

- [x] 复核 v41 后剩余成本：显式 Intel JPEG→JPEG 正交直传仍是 GPU surface，但 NVIDIA Hybrid/软件输出和 Intel 非直传路线必经全范围 BT.601 NV12↔RGB8 CPU 转换；v37 阶段中 5K 的 NV12→RGB 约27 ms。未改路由/质量/ABI，无新依赖，选择用运行时 AVX2 加速这段共同瓶颈，不把 CPU 优化冒充 GPU shader 或新格式支持。
- [x] `hardware/jpeg_native/color.rs` 为 `pack`、`unpack` 增加 x86_64 AVX2 目标特性函数和 `is_x86_feature_detected!("avx2")` 分派；整数系数、舍入、钳位与原标量一致，非 AVX2/非 x86_64 保持标量。取消仍按行/带检查，线程划分和内存预算不变；仅测试用 `IMAG2_JPEG_COLOR_FORCE_SCALAR=1` 可做同二进制对照，不在生产路径。
- [x] 冻结标量/任意 NV12 的边界、随机与多线程逐字节测试通过（含16×16、18×22、1030×1034、2050×1026）；fmt、严格全工作区 Clippy、全工作区 `--include-ignored --test-threads=1` 全部通过（0 failed / 0 ignored）。最终 CLI SHA-256 `94a1b1b404cedf4cb37fb594b4314d80361241074e4664fde316d5e3a26e1d64`，desktop `925359c14ac8acd238aacc9cbf075872dc5932701017b4919e60e65aa15619e8`，均来自最终 release。
- [x] [标量报告](../out/v42-jpeg-color-scalar-final.json) 与 [AVX2 报告](../out/v42-jpeg-color-avx2-final.json) 来自同一最终 release 单元测试二进制、交替热轮且输出逐字节一致：5K 单线程 RGB→NV12 `24.366→14.946 ms`（1.63×）、NV12→RGB `41.938→15.501 ms`（2.71×）；5K 两线程 `14.845→9.252 ms`（1.60×）、`25.897→12.661 ms`（2.05×）；2K 两线程为1.43×/2.07×。更多线程受内存带宽/调度影响，增益较低；只证明所列纯转换范围。
- [x] 最终 [端到端五轮报告](../out/v42-jpeg-production-release-5rounds/results.json)：真实三照片、2K/5K、PNG/Q88、1/2 worker、5轮，NVIDIA/Intel/Auto 共 **1200/1200** 成功，新老 NVIDIA/Intel 输出分别逐字节相同、输入/EXE未变。显式 NVIDIA 八组墙钟1.0094–1.0928×、Intel八组1.0028–1.0542×，多数但非全部执行中位数略升；5K JPEG 的 NVIDIA w1/w2墙钟1.057×/1.093×、Intel w1/w2 1.042×/1.054×。PNG 多数仅0–2%，不能把纯转换倍率当整任务收益；同轮 Auto 软件八组墙钟仍更快，默认不变。首跑三轮诊断虽720/720成功，但偶发主机停顿；正式只用更稳定的五轮复验。
- [ ] 当前仅优化 CPU 色彩桥；下一步要减少 AVIF/HEVC 等跨范围/格式的硬件路线成本，仍需把解码显存帧上的范围/矩阵/采样直接交目标编码器并单独立颜色契约。GPU缩放、高位深中间帧、独立 decoder/encoder偏好、NVIDIA→Intel等跨厂商组合仍未实现；不要重复已被 v40 否定的“仅把 JPEG 换成硬解再走 CPU RGB”。

## v41 本机验收 · Intel JPEG EXIF/正交操作 oneVPL VPP 直传（2026-12-17）

- [x] 核对 v39/v40 能力矩阵：显式 Intel JPEG→JPEG 仅身份像素在 GPU 上零复制，带 EXIF 方向或裁剪/旋转/翻转仍经 CPU RGB；NVIDIA JPEG 无对应硬编，硬解后软件编码正常；v40 的 AVIF/HEIC 负结果不重开。冻结基线在 `out/v41-base/`，无新依赖/schema，Auto 与质量参数不变。
- [x] 为显式 Intel、合规 JPEG→JPEG 增加同一 oneVPL 会话内的 D3D11 VPP 几何路径：EXIF 方向先于显式操作，仅正交旋转/镜像和偶对齐裁剪可留在显存，要求与现有最终几何一致；缩放、调色、其他目标/厂商仍走原路线，显式失败不回退。编码直接消费原始或 VPP 处理后的 NV12 surface；编码后回读对应最终帧作独立质量参考，并非零回读/纯硬件吞吐声明。原身份入口与行为保留，版本升为 v4。
- [x] 实机覆盖全部 8 种 EXIF 方向、纯裁剪、组合旋转/翻转/裁剪、输出尺寸/MAE、直传标记、源不变以及含灰度操作的旧 RGB 回退；原生/单测及全工作区含 ignored 串行测试通过，0 failed / 0 ignored。严格 Clippy、fmt 通过；最终 release CLI SHA-256 `d18bbf3fef4bc1ade0c6ebdae81281a7f7ff426ba13305f7250d6417a350830d`，desktop `615aac752391a73226f3c11b5d8524f1e73881cdb332e245117e6cd41296867f`。
- [x] [最终 release 报告](../out/v41-intel-jpeg-vpp-release-final/results.json)（2K/5K 三照片准备语料、恒等/EXIF6/EXIF6+裁剪旋转翻转、1/2 worker、三轮）432/432 成功，输入与 EXE 哈希稳定，各构建跨轮字节稳定，恒等旧新字节相同。八个带几何组执行和改善 1.044–1.612×；完整墙钟七组 1.036–1.376×，余下一组 2K 双 worker 组合为 0.988×，须保留混合结论。5K 四组墙钟 1.237–1.376×、执行和 1.384–1.612×；恒等未改路径为噪声。小尺寸/多 worker 不承诺普遍收益，普通 Auto 仍按软件。复跑脚本见 `scripts/intel_jpeg_vpp_benchmark.py`；非最终二进制的首跑仅留历史。
- [ ] 后续真正可能减少 AVIF/HEVC 转换瓶颈的是把解码 surface 上的范围/矩阵/采样在显存中转换后直接交给目标硬编，先建立颜色、格式与独立质量契约；仅把 JPEG 换成硬件解码再回 RGB 已被 v40 否定。GPU 缩放、高位深中间帧、独立 decoder/encoder 偏好、NVIDIA→Intel 等跨厂商组合仍未实现；不要按线程数继续盲扩会话或把新直传说成超过 Auto。

## v40 未合入实验 · JPEG 硬件解码接 AVIF/HEIC 硬编（2026-12-17）

- [x] 在不改 schema/依赖的前提下实现候选：同厂商硬件 JPEG 解码严格 baseline420 且无显式软件 loader 的源到 RGB，再交给既有 AVIF/HEIC 硬编；覆盖 EXIF、ICC/Strip、内存、取消、无覆盖与原生失败。`cargo fmt`、严格 Clippy、默认工作区和专项 ignored 测试通过（候选源码归档于 `out/v40-negative-experiment/`）。
- [x] release 三照片 ×2K/5K ×AVIF/HEIC ×1/2 worker ×NVIDIA/Intel ×3轮，对冻结 v39 共 **576/576** 成功；16组中15组墙钟更慢，总倍率 `0.847–1.126×`，只有5K Intel HEIC双worker `1.126×`，热执行总 `0.859–1.057×`。所有AVIF颜色门禁通过；[哈希修正审计](out/v40-jpeg-hw-release/stability-corrected.json)确认各构建三轮自身字节稳定；原始报告内嵌的错误字段由该文件 supersede。数据和范围见[基准](BENCHMARKS.md)。
- [x] 结论：仅把解码调用换成硬件、随后仍走 CPU RGB→limited BT.709，收益不足且覆盖了原有较快路线；**实验不采用，恢复 v39 五个源码/测试为逐字节同基线**，未加新依赖/ABI/schema/行为变化。未开子智能体，未打包或发布。
- [x] 恢复后强制重编译最终 release；fmt、严格工作区 Clippy、重编译后的全工作区 `--all-targets -- --include-ignored --test-threads=1` 全部通过、0 failed / 0 ignored；最终 CLI SHA-256 `506129e768103b60d8a54f1540b4a5b7ac6674e2658d19f19cc9593662d95ea1`、desktop `5fc0bba1483a90d95b4fe5e8363fe756898e8016129abf430d6d6b8c1cb6b0ab`。本轮说明文档卫生复检通过，详见[交接](../HANDOFF.md)。
- [ ] 若继续这条方向，必须直接利用解码器的显存 surface，在 GPU 完成范围/矩阵/采样转换再送入 AVIF/HEVC 编码器并验证颜色与预算；仅共享 Rust 对象或增加一次硬件解码不会奏效。先把“同厂商”与“无主机往返”分开证明，再考虑 opt-in，不据单独正向子组改默认。

## v39 本机验收 · Intel JPEG D3D11 NV12 直传同会话硬编（2026-12-17）

- [x] 对显式 Intel、JPEG 源与目标、`operations=[]`、EXIF `Orientation::NoTransforms` 的身份像素子集，把 oneVPL 解码得到的 D3D11 NV12 surface 直接送入**同一会话**的 JPEG 硬编，省去编码前 RGB 解包、NV12 打包与上传。其他方向、目标、操作和方向标签仍走 v38 RGB 路线；显式硬件失败不回退，Auto/质量/压缩参数不改，`intel-jpeg` 版本串升为 v3。
- [x] 原生 `imag2_vpl_jpeg_transcode` 严格解码并核对只产生一帧，同会话编码同步、校验 JPEG 起止及输出偏移，再返回原始解码 NV12 作参考；任何失败销毁整个独占会话，成功关闭组件后才归还。Rust 有界未初始化缓冲接收 JPEG+NV12、校验写入长度，以 `image` 完整重开输出并用 full601 `color::unpack` 解出硬件解码参考 RGB 后全图比较；报告注明直传、无编码前主机往返、参考来自 Rust 解包的原始硬件 NV12。
- [x] ignored 实机测试覆盖直属原生直传、512×320 与真实照片路径、EXIF 方向6必须回退 RGB、尺寸/质量、重复输出字节稳定、失败后下一次仍正确；[应用集成](../crates/imag2-app/tests/intel_jpeg.rs)与[原生会话回归](../crates/imag2-adapters/src/hardware/jpeg_session_tests.rs)覆盖并纳入全工作区含 ignored 串行测试。实际报告路由与方法串已核对。
- [x] [最终 release 720 项报告](../out/v39-direct-benchmark-final/results.json)：720/720 成功、语料及 EXE 哈希前后未变、两个构建各自跨轮逐字节稳定；Intel 旧/新输出有意不同（`intel_baseline_current_byte_equal=false`），脚本新增显式 `--allow-intel-byte-change` 才能放过，默认严格校验不变。四组 Intel JPEG 热执行中位数下降 17.6–27.0%，完整墙钟改善 1.021–1.212×（5K 两组 1.163–1.212×；2K 双 worker 2.1% 接近噪声）；未改 PNG 路径约在噪声内，NVIDIA 两版墙钟也见最高约5.4%波动，不能宣称 PNG 收益。Pillow 相对软件源解码的 RGB MAE 均值从0.04024–0.05909降至0.00902–0.01048、最大从0.07192–0.11616降至0.01161–0.01569；只是保真/颜色检查，不等同等码率或主观画质。Auto 软件在这八组完整墙钟仍全部更快，因此普通 Auto 继续软件。
- [x] `cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace --all-targets --quiet -- --include-ignored --test-threads=1` 全部通过，0 failed / 0 ignored。最终 `cargo build --offline --release -p imag2-cli -p imag2-desktop` 成功；最终 CLI 9,126,400 B、SHA-256 `24583fe251df48fd29942b94e6d51343b841201dc7114afab5004f31aa42c6e2`，桌面 31,814,144 B、SHA-256 `28d7176927c0d9cadc2b58db55b393513b673eb0f738abd0fa00acb613431274`。非最终 CLI 的完整试跑 `out/v39-direct-benchmark-v2` 留作历史，不计正式结果；最终基准报告绑定上述 CLI 哈希。未打包、推送或发布，公开 Release 仍 v32。
- [ ] 直传目前仅身份像素 JPEG→JPEG；需要 EXIF 方向/旋转裁剪/缩放/调色、JPEG→PNG 等目标或其他厂商时仍是原硬解/RGB/软件输出。它不是独立 decoder/encoder 选择或跨厂商组合，也不支持 HEVC/AV1 新的高位深/Alpha/GPU缩放；原始 NV12 为独立质量检查仍会回读，未宣称零回读或纯硬件吞吐。继续推进可先实测直接路线的细阶段，再独立设计跨厂商与 GPU 处理契约，除非有证据不继续改会话容量。

## v38 本机验收 · Intel 多槽会话、未初始化输出与 JPEG 扩展名（2026-12-17）

- [x] `native/intel.cpp` 将 oneVPL 空闲会话由单槽改为至多四槽的独占借用池；取不到空闲或并发超四路仍新建会话，不降并发；每图继续独立 Init/Sync/drain/Close，成功关闭才交还，错误销毁整个会话，退出先 `release_idle` 再卸载 dispatcher。新增诊断 `imag2_vpl_idle_count()` 与 ignored release 实机测试，确认并发两个借用者实际保留两槽、显式释放归零以及释放后可重新建立。无新依赖、Auto 路由或像素/质量参数变更。
- [x] `hardware/jpeg_native.rs` 的 Intel 原生输出改用 `MaybeUninit<u8>` 有界预分配，成功且校验实际写入长度后才形成已初始化字节切片，避免编码前清零最坏 512 MiB 容量与解码前清零整幅 NV12；取消/失败继续丢弃未读缓冲。仅扩池的 720 项对照显示收益不普遍；加入按需初始化后，最终发布验证二进制的 Intel JPEG 热执行中位数下降 7.5–13.5%，四组 JPEG 完整墙钟改善 1.025–1.084×；PNG 与其他差异仍在噪声/无稳定收益范围，不能推广为任意照片加速。正式证据见[最终复验](../out/v38-final-benchmark-verified/results.json)，首次候选构建报告保留作历史。
- [x] 两个 JPEG 后端、桌面导入及 raster 软件入口统一识别 `.jpg/.jpeg/.jpe/.jif/.jfi/.jfif`（大小写不敏感），共用 `imag2_core::is_jpeg_filename()`；Auto 仍不自动选择 JPEG 硬路线，签名/完整 baseline420/EXIF/预算检查不变。512×288 源经 Intel 输出 PNG，四个别名与 `.jpg` 对照五份输出 SHA-256 完全一致且报告 `intel-jpeg`；`.jfif` 另经 NVIDIA 实际解码输出 PNG，报告 `nvidia-jpeg` 且同一 SHA-256。最终二进制复验报告见[别名验收](../out/v38-alias-check/verified-run/report.json)与[对照](../out/v38-alias-check/verified-run/report-nvidia.json)。
- [ ] 后续 Intel 应先做细阶段跟踪再决定是否继续改动会话容量/生命周期；当前不按并发数继续扩槽。NVIDIA 逐图 parser/decoder/surface 复用、独立 decoder/encoder 偏好或跨厂商组合、GPU 缩放/高位色深/AVIF Alpha、第三方 HEIF 网格/多图/辅助图另立契约和证据，不在本轮冒充已实现。
- [x] 最终 fmt、严格工作区 Clippy、全工作区全部含 ignored 测试通过（0 failed / 0 ignored）；release CLI/桌面构建成功，最终 CLI SHA-256 `613d943d7151733de468912619deceb62ae21a1ba368b220c3670cf7ddfadede`、desktop `b7cf191869bd589145acc27c443f9bb32b2550fb7873ed427f50186f427dd548`。最终二进制重跑 720 项基准与 JPEG 别名报告；文档按 text-encoding-hygiene 复检，未打包/发布。

## v37 本机验收完成 · NVIDIA JPEG 阶段测量与 primary-context 复用（2026-12-17）

- [x] 建立独立于诊断探针的 strict production 计时入口：分模块/上下文、parser、解析解码提交、Map/状态同步、NV12 拷回、逐图清理；普通生产不读时钟，加计时输出与未加计时生产逐字节相同。三照片 2K/5K 报告证明重复初始化是主要成本（59–63 ms 降至约 0.04 ms）；计时范围与全部中位数见[基准](BENCHMARKS.md)。
- [x] 生产路径复用至多一个进程内 CUDA primary context 与驱动模块；每图仍创建/校验/销毁独立 parser、decoder、surface、ctx lock，恢复线程原上下文。失败驱逐缓存，共享所有权保护仍在进行的调用者；动态宿主要求 join 后 `imag2_nv_jpeg_release_idle`。诊断探针保留原冷生命周期和 580B ABI。
- [x] 并发/恢复专项通过：三线程共享上下文、一个损坏流拒绝后其余解码继续、显式释放与重建；NVIDIA JPEG 应用 2 项集成覆盖预览、硬解软编、旋转裁剪、预算、取消、无覆盖与源不变。CLI 验收解码 MAE 0.021659 / 软编重编码 MAE 0.453280，doctor decode verified、encode unsupported。
- [x] release 三照片 2K/5K、PNG/q88 JPEG 软重编码、1/2 文件 worker 对照旧 v36/新 NVIDIA/Intel/Auto 共 **576/576** 成功；旧新 NVIDIA 每输出 SHA-256 一致。分阶段总中位数 2K 105.055–111.716→31.300–35.465 ms、5K 214.834–230.814→152.705–166.447 ms；完整墙钟改善 1.09–1.90×。Auto 八组仍最快，普通 Auto 和输出质量参数不变；报告见[实际验收](../out/v37-jpeg-production-release-v2/results.json)，未打包/推送/发布，公开版本仍 v32。
- [ ] 后续如继续压 NVIDIA JPEG 热路径，先评估逐图 parser/decoder 或 surface 的有界复用及 CPU 转换/回读占比；当前只证明 primary context 复用，不宣称纯硬件吞吐或与软件等画质。若评估 nvJPEG，需强制硬件 backend 实测并单列依赖，不把现有 Hybrid 冒充固定 NVDEC。
- [ ] Intel 多 worker 仍缺少细阶段跟踪；有实测依据后再评有界多槽会话池，不按并发数盲目扩池。
- [ ] 独立 decoder/encoder 偏好或跨厂商组合仍未实现；当前每任务选同一厂商，硬解软编沿目标编码器走已实现路径。高位深软件中间帧、GPU 缩放另立质量/预算契约。

## v36 本机验收完成 · NVIDIA JPEG Hybrid 生产接入（2026-12-17）

- [x] 将已实测的 NVIDIA `nvcuvid` JPEG Hybrid（CUDA+CPU）接入生产 `nvidia-jpeg` 后端：显式 `backend=nvidia` 且 `.jpg/.jpeg` 源；复用严格 baseline420 解析、EXIF、像素操作、内存/像素/码流预算与无覆盖提交。Auto 仍走软件 JPEG，普通像素源显式选 Nvidia 的 JPEG 目标在无编码器时明确拒绝，不误标或回退。
- [x] 补齐硬解软编：JPEG 目标由 libvips 软件重编码并在 `verification.method` 同时报告 Hybrid 解码与 `libvips software JPEG encode`；PNG/TIFF/WebP 无损/普通像素 JXL/显式 libvips saver 沿用既有硬解加软件输出组合。快速预览跳过目标编码、精确预览真实导出再读回；修复 HEIC/AVIF 目标在快速预览替换编码器时被误路由到 `nvidia-jpeg` 的回归。
- [x] 原生生产 FFI 严格校验指针/尺寸/容量和单帧回调；Map 后强制 GetDecodeStatus，InProgress 时 `cuCtxSynchronize` 一次再查并要求 `Success`；完整逆序清理，驱动/cleanup 失败不报成功。诊断探针保留 580B ABI 与旧三 flags 行为。截断扫描必须拒绝，下一独立解码恢复并与基线逐字节一致。
- [x] release 验收：CLI PNG 解码 MAE 0.021659/max3，libvips 软件重编码 JPEG MAE 0.453280/max3，doctor decode verified/encode unsupported；三张真实照片×2K/5K×两份、两文件worker共 24 分支全部成功，PNG 最大 MAE 0.633735，JPEG 最大 0.124775。证据见[CLI](../out/v36-nvidia-jpeg-cli-final/results.json)与[照片](../out/v36-nvidia-jpeg-photos-final/results.json)。
- [x] 最终格式、严格工作区 Clippy、全工作区含 ignored 测试、release 双程序构建与 NVIDIA CLI/doctor 复验通过；文档、示例与 HANDOFF 更新；公开 Release 仍 v32，未打包/推送/发布。
- [x] v37 已完成 NVIDIA JPEG 分阶段性能与 Auto 软件对照，并据实测实现有界 primary-context 复用；普通 Auto 仍软件路线，证据与限制见上节。
- [ ] 若继续优化 Intel 多 worker，先分阶段跟踪会话启动/颜色转换/像素处理/验证开销，再评有界多槽会话池；当前 2K 四 worker 未改善，不盲目加并发。
- [ ] 后续考虑独立 decoder/encoder 偏好或跨厂商组合（例如 NVIDIA Hybrid JPEG 解码→Intel oneVPL JPEG 编码，或 Intel/NVIDIA HEIF 解码→另一厂商编码）；当前仍每任务选一个后端。高位深软件中间帧、GPU 缩放另立质量/预算契约。

## v35 本机验收完成 · JPEG转换与真实照片（2026-12-17）

- [x] Intel JPEG full601转换按偶数行带并行；冻结v34整数公式、饱和边界/伪随机/非整带尺寸逐字节核对，取消与线程上限验证通过。release 5K纯转换双线程约快1.6倍，无额外整图缓存。
- [x] 真实三照片×2K/5K×1/2/4文件worker×新旧Intel/Auto×3轮，共648任务全部成功；新旧Intel输出哈希全同，源不变。完整墙钟并无普遍提速，Auto仍快，默认路由不变。数据见[基准](BENCHMARKS.md)。
- [x] NVIDIA现有nvcuvid JPEG Hybrid隔离探针，Default/PreferCUDA/PreferCUVID测试图及2K/5K照片真实解码、拷回、独立颜色检查通过。修正Map后状态仍为InProgress的异步检查时机，显式同步后仍要求Success；不宣称专用NVDEC JPEG，不安装nvJPEG。
- [x] v36 已完成 NVIDIA JPEG Hybrid 生产接入：共用严格 JPEG 解析/EXIF/预算，补软编码输出与快速/精确预览、损坏和失败恢复测试；上下文复用与吞吐优化转 v36 未完成项。探针不能替代生产接口。
- [ ] 若继续优化Intel多worker，先分阶段跟踪会话启动/颜色转换/像素处理/验证开销，再评有界多槽会话池；当前2K四worker未改善，不盲目加并发。
- [x] 最终格式、严格Clippy、工作区含ignored全部通过（0失败/0忽略），release双程序构建与Intel CLI/doctor验收通过；NVIDIA三照片两尺寸加测试图×3偏好21/21实际解码与独立核对全部成功。交接及文档已更新，公开版本仍v32。

## v34 开发中 · 硬解软编与 Intel 会话复用（2026-12-17）

- [x] 审查现有混合路径：两家HEIF→JPEG/PNG/TIFF/WebP、Intel JPEG→PNG/TIFF/WebP原已支持硬解软编；缺口为普通像素JXL和显式Vips saver。
- [x] 扩展两家HEIF及Intel JPEG硬解→普通像素JXL、显式libvips saver，内存像素交接；保留重构路径、显式loader拒绝与各编码器策略。HEIF RGB ICC支持保留/转换，Intel JPEG仍Strip+Unmanaged，JXL仅Strip。10位源在软件像素链为8位，不能称源10位无损。
- [x] 新增5项应用回归，覆盖两厂商HEIF 8/10位、方向/奇数裁剪、Intel JPEG EXIF、HEIC Alpha隐藏RGB、ICC、两种预览、缓存、预算/取消/源不变；缺JXL库及仅够解码的预算下快速预览仍成功，精确预览明确失败。实际硬解路线字符串逐项核对。
- [x] Intel JPEG改用与AV1/HEVC共用的单槽独占会话池；统一API析构顺序，成功finish才归还、失败销毁。3项硬件专项覆盖跨格式/位深切换、原生失败恢复、双worker并发与变尺寸。
- [x] release新旧交替基准252项成功，新旧硬件输出哈希全部一致；热执行中位数旧/新约7.97–29.31倍，CPU Auto在这组渐变图仍更快，保持普通Auto JPEG软件策略。证据 [报告](../out/v34-jpeg-session-release-verified/results.json)、[基准](BENCHMARKS.md)、[复跑脚本](../scripts/intel_jpeg_sessions.py)。
- [x] fmt、严格工作区Clippy、全工作区全部含ignored测试通过，0失败/0忽略；最终CLI和桌面release构建成功。未打包/推送/发布，公开Release仍v32。
- [x] v35完成真实照片/更大尺寸、批处理墙钟与1/2/4worker分布及full601按行并行，结论见上节；未改默认。
- [x] v35完成已有nvcuvid JPEG Hybrid独立实机探针，标注CUDA+CPU；未安装新依赖、未新增NVIDIA JPEG生产入口。若评nvJPEG仍须强制hardware backend实际验证，不能按RTX型号猜专用单元。
- [ ] 后续设计再考虑独立decoder/encoder偏好或跨厂商组合；当前backend仍是每任务同一厂商选择，Intel JPEG源→硬件AVIF/HEIC仍由目标HEIF后端接收、JPEG经软件解码。高位深软件中间帧、GPU缩放须另立质量/预算契约。

## v33 开发中 · 硬件利用与 JPEG 扩展（2026-12-17，本机验收）

- [x] 实现 NVIDIA/Intel 规范 HEIC Alpha 双图硬解；8/10 位、跨厂商和两种预览定向回归通过，CLI 报告在 `out/v33-heic-alpha-cli/results.json`。
- [x] 补测2048×1152双图硬解 **release**：Alpha与独立软件逐字节一致、RGB max1，硬解38.04–55.30 ms，软件69.82–119.54 ms，各组快1.26/1.88/1.98/2.61倍；数据 `out/v33-alpha-large/decode-comparison-release.json`。昨日debug数据保留为历史，不作发布性能结论；仅本机此样本。
- [x] Intel JPEG 强制硬件实际编解码/WIC交叉探针通过；明确JPEG full-range BT.601、baseline4208位范围。证据 `out/v33-format-probe/JPEG-PROBE.md`。
- [x] 完成 Intel JPEG 初版后端及应用闭环；解码探针中心max0/全图MAE0.281562通过，JPEG编码/解码、EXIF方向、几何、两种预览、取消/预算/无覆盖/懒加载回归通过。当前仅Strip+Unmanaged，其他策略明确拒绝。
- [x] JPEG原生补齐额外帧/剩余码流保护和错误码分类；修复改名JPEG绕严格解析、无扩展输入路由、实际像素峰值预检与既有HEIF显式loader快速预览兼容。release CLI验证及doctor双方向verified，证据 `out/v33-intel-jpeg-cli-release/results.json`。
- [ ] 评估小图会话复用及大图CPU/GPU传输，按实际性能选择默认策略；NVIDIA JPEG优先评nvJPEG依赖与强制backend支持/已有NVDECODE hybrid入口，不宣称所有GPU具有专用JPEG单元。
- [x] 更新公开文档、Intel JPEG示例与随包清单，审最终差异；fmt、严格Clippy、release双程序构建、打包清单5项回归通过。
- [x] 最后一轮全工作区含ignored测试全部通过，0失败/0忽略；交接与文档最终编码复检通过。尚未打包/发布，详情见 [HANDOFF](../HANDOFF.md) 顶部v33验收记录。

## v32 · 第二轮处理流程复审（2026-12-15）

- [x] 修复 CLI 报告与计划输出/目录冲突、晚期报告错误隐藏结果，以及 recent 工作流索引覆盖文档；定向回归通过。
- [x] 修复硬件 subsample/bandfold/bandunfold 几何、显式 TIFF 单页元数据和 WebP scale 原图预算；两厂商定向回归通过。
- [x] 本轮最终格式、严格 Clippy 与工作区全部含 ignored 测试门禁通过，0 失败、0 忽略；交接与恢复说明已更新。
- [x] 发布 v32：生成 `out/imag2-v32-windows-x64.zip`，隔离解压验证 `doctor`、软件 sRGB PNG、NVIDIA/Intel HEIC Alpha 编解码及桌面启动；推送公开 `main`、标签 `v32` 并上传 GitHub Release 资产（35,129,674 B，169 项，SHA-256 `965e7f9ed9bde358226a3cdb3e4bec99da55dcceb12e2907b2cd2b2ddc0659e5`）。详见 [Release v32](https://github.com/hzq1991-a11y/imag2/releases/tag/v32)。
- [ ] 按明确用例扩展硬件已验证几何动作名单；对其余显式 loader 继续逐项审查原图与加载后预算，不能依靠默认尺寸不变的推断放行。

## v31 · 处理流程审查（2026-12-15）

- [x] 修复目录导入遍历预算、硬件 libvips 几何/loader 预检、HEIC Alpha 输出预算、Windows 临时文件身份校验、Raster ICC 快速预览与桌面预设库关闭守卫；回归和最终门禁结果见 [交接](../HANDOFF.md)。
- [ ] 后续单独评估更多 libvips loader 及内容相关动作的硬件尺寸/内存语义；补预设库写入中关闭的实窗验收，以及网络盘、断电和身份检查后外部并发替换的故障注入。本轮文件身份回归覆盖同步替换与本地文件系统，不宣称封闭全部竞争窗口。

配套：[路线图](ROADMAP.md)（为什么做、做到什么程度）与 [交接](../HANDOFF.md)（当前状态、怎么跑）。
规则：一个任务一次提交/一次评审；每项都有可执行的验收；没有验收证据不勾选。
优先级：**P0** 阻塞下一里程碑，**P1** 本里程碑内完成，**P2** 可延后。
估时为单人 + AI 辅助的参考值（±50%）。

## v28 · 透明 PNG 经 libvips 合并背景后硬件 AVIF/HEIC（2026-12-15）

- [x] 修复硬件后端的 Alpha 判定时机：预检接受 libvips `flatten`/`extract_band` 等可能移除 Alpha 的动作，执行期在 `into_rgb8()` 前再次检查处理后的最终帧，仍含 Alpha 返回 `unsupported_format`；有 libvips 像素动作的工作流不再被 `hardware_backend()` 提前排除。`convert_srgb`/`preserve_icc` 策略白名单放行 `flatten` 与 `extract_band`。
- [x] 514×320 透明 PNG 实测：NVIDIA AVIF 8 位（`out/v28-alpha-check/out-nvidia/alpha_gpu.avif`，SHA-256 `e2f537a025575436d6f36b4cd100c4c37d95734046f222f8eba8627d9dbcb345`）与 Intel HEIC 8 位（`out/v28-alpha-check/out-intel/alpha_intel8.heic`，SHA-256 `42d7e28aeab3584474c0ef160dc0cebcd9bcbd6fe5c529398c622ba8e322de44`）均成功并独立回读；透明区域解码为白色背景、输出无 Alpha。未加 `flatten` 的对照仍被拒绝。报告见 `out/v28-alpha-check/report-*.json`。硬件集成回归 `flatten_alpha_png_before_hardware_avif_and_heic` 与全工作区 500 项含 ignored 测试通过。
- [x] v30 起 HEIC 保留透明度的硬件输出已接入本项目规范双 item 路径：主图与独立全范围 HEVC Alpha 分别硬件编码，使用通用 CICP `auxC`、隐藏辅助图和 `auxl`，独立 libheif 回读和 Alpha 误差报告。AVIF 保留 Alpha 按用户决策不实现并维持动作后无 Alpha 约束；需要保留透明度的 AVIF 使用软件编码。详见 [GPU-ALPHA](GPU-ALPHA.md)、[GPU-HEIC](GPU-HEIC.md)、[GPU-AVIF](GPU-AVIF.md)。

## v30（已完成）· 硬件 HEIC 保留 Alpha 的设计与验收

- [x] 完成单色请求探针与 NVIDIA 实际码流检查：NVENC 四项 `monoCap=0` 但初始化成功，原始 AV1 8/10 位仍 `mono_chrome=0`，HEVC 仍 `chroma_format_idc=1`；全范围标志生效。Intel 四项 monochrome 请求 Query=-3、Init=-15，4:2:0 对照全部成功。独立软件解码直接比较 Y 平面，细节与复跑见 [GPU-ALPHA](GPU-ALPHA.md)。这是明确能力边界，不是透明输出验收通过。
- [x] AVIF 保留 Alpha 决策：当前实测不满足 `mono_chrome=1`，放弃 AVIF Alpha 硬件输出及“硬件主图 + 软件单色 Alpha”混合方案；保持动作执行后无 Alpha 的允许条件，`flatten`/`extract_band` 行为不变。
- [x] HEIC 隔离双 item 原型通过 libheif 1.23.7 / libde265 严格回读：8/10 位 `has_alpha=true`、零警告、Alpha 与辅助 Y 逐值相等；独立 FFmpeg 与直接 Annex B libde265 输出也逐值相同。8 位参考误差 0，10 位原生最大误差 2、RGBA8 最大误差 1。[报告](../out/v29-heic-alpha-experiment/integer-reference-verified/report.json)。仅为固定样本的读取器兼容证据，尚未完成规范核验和生产接入。
- [x] [alpha.rs](../crates/imag2-adapters/src/hardware/alpha.rs) 扩展 BMFF 写入器：`pitm=1` 主图、隐藏 `item=2`、`auxl 2→1`、通用 CICP `auxC` 与各自 `ispe`/`pixi`/`hvcC`；Alpha 为真实三分量 4:2:0 和全范围 VUI，主图保持 limited；只支持本项目规范标记的单帧 SDR 同尺寸双图。
- [x] 主图与独立 Q100/standard 硬件 Alpha 会话一起写入临时输出，预算包含第二次会话、Alpha 输入副本和容器增长；失败不留下目标半成品。报告明确 Alpha 有损、原生/归一化 MAE、最大误差及端点误差，不宣称无损；超出门槛返回明确失败。
- [x] `heic.rs`、`stream.rs`、`hevc.rs` 和 `readback.rs` 严格验证本项目单个 Alpha 辅助图，保留对未知、多重、尺寸不符、循环/错误方向 `auxl`、重叠 extent 和尾随数据的拒绝；传递同一缓冲区给 libheif 前再次校验规范布局并与预检比较。独立 libheif/libde265 回读报告 `has_alpha`，规范误差门槛为归一化最大误差不超过 4/255、MAE 不超过 0.5/255；第三方辅助图仍拒绝。
- [x] 快速预览、精确导出、GPU 探针（`alpha` 会话）、CLI 报告和硬件集成回归已接入：`heic_alpha` 4 项覆盖 NVIDIA/Intel × 8/10 位、低主图质量下独立 Alpha 质量、裁剪/旋转/翻转、PNG/HEIC 重输入、快速/精确预览、元数据/ICC 策略、AVIF Alpha 拒绝、`flatten`、预算、确定取消和无覆盖输出。正式 CLI 四组合验收见 [results.json](../out/v30-heic-alpha-cli-verified/results.json)。
- v29 灰度代理烟测：脚本 [gpu_alpha_probe.py](../scripts/gpu_alpha_probe.py)，完整报告 [results.json](../out/v29-alpha-probe-20261215/results.json)。NVIDIA/Intel × AVIF/HEIC × 8/10 位均成功（8/8）；RGB 代理回读灰度代理 MAE 0–0.081、最大误差 0–2、每种均 RGB neutral spread=0。每例编码 29–66 ms、解码 27–39 ms。**这只证明现有彩色 4:2:0 通道可搬运灰度 RGB 图，不证明合规 alpha auxiliary stream；因此尚未开始 BMFF 集成。**
- 规范依据：AV1-AVIF v1.0 §4 明文要求辅助 AV1 图像 `mono_chrome=1` 和 alpha `auxC` URN；libheif v1.23.5 将 Alpha 构造成 monochrome 图、设置 NCLX full range、用新编码器实例编码并建立 auxiliary→primary 的 `auxl`。见 [AV1-AVIF §4](https://aomediacodec.github.io/av1-avif/v1.0.0.html#auxiliary-images)、[libavif writer](https://raw.githubusercontent.com/AOMediaCodec/libavif/main/src/write.c)、[libheif encoder](https://raw.githubusercontent.com/strukturag/libheif/v1.23.5/libheif/context.cc)。
- 原设计依据（v28 时状态）：主图路径只给硬件编码器 RGB8；当时 `bmff.rs` 只封装单图 extent，`heif.rs` 明确拒绝辅助图，验证只检查解码 RGB。AVIF alpha 使用 auxiliary image 的 `auxC` + `auxl` 表达；HEIF alpha 的 aux 类型与 codec 要求需独立核实，不能只给当前主 item 增加 Alpha 标志。这些约束已在 v30 的 HEIC 实现与独立回读中落实。

## v27 · CFA 无损归档与自动解码（2026-12-15）

- [x] 新增显式 `dng_cfa_jxl` 与 `dng_cfa_restore`、schema 4 迁移、桌面选项、两个随包预设。无压缩 16 位 2×2 Bayer 经可逆奇偶行列重排后由 libjxl 单通道无损编码；归档含原片和归档 SHA-256 校验。兼容的 imag2 CFA 归档无需手动解包：显影/缩略图/工作流预览自动在内存解码，损坏或外部不兼容格式明确拒绝。
- [x] 原片压缩、自动重新输入、快速与精确预览、8 位 sRGB 导出、恢复逐字节一致与损坏拒绝覆盖在 `dng_cfa_archive.rs`。v26 两份既有实验副本兼容；普通 LinearRaw DNG JXL 路径保持原规则。详见 [交接](../HANDOFF.md) 与 [DNG 说明](DNG-JXL.md)。
- [ ] 后续可做流式解码/压缩以降低内存，以及兼容更多真实相机压缩布局；本版本仅支持未压缩 16 位经典 TIFF、单一 IFD0 Bayer、偶宽偶高。外部 Adobe/RAW 软件兼容仍未承诺；自定义归档不属于标准 DNG 允许列表。

## v26 · 相机字段和压缩 CFA（2026-12-15）

- [x] `inspect-dng --camera` 有界读取相机、曝光、白平衡、裁切与黑白电平。六机型 89 个字段与独立读取结果一致，默认结构报告不变。双端序、BigTIFF、非法字段、多主图有回归测试。[字段契约](COMPONENT-CONTRACTS.md)
- [x] Pixel 4 XL 和 Pentax K-7 相机直出压缩 CFA 经独立解压对照、线性 RGB16 全图比较、绿色梯度定位与白平衡灰块测试。六份原片未变。[结果和复跑步骤](DNG-JXL.md#相机参数与压缩-cfa-实测v26)
- [ ] 用独立显影器及有测量参考值的实拍色卡核对去马赛克、白平衡与场景色准。评估显式按 DefaultCrop 裁切的选项，保留现有全尺寸默认行为。选择性相机字段目前只供 CLI 检查，写回输出需另行定义字段、隐私与验证规则。

## v25 · RGB16 输出嵌入 sRGB ICC（2026-12-15）

- [x] 新增 `tag_srgb` 色彩策略：仅接受无 ICC 输入，不转换像素或位深，在保存时嵌入程序内置的 CC0 标准 sRGB ICC；libvips 要求最终为未编码 RGB/RGB16，已有 ICC、灰度或非 RGB 布局拒绝，JXL 与硬件 AVIF/HEIC 明确拒绝。DNG 显式转换链保留 Strip 限制。[16 位示例](../examples/dng-srgb16-tiff.json)改默认嵌入 sRGB ICC，`unmanaged` 仍可输出无 ICC。原生测试与实拍 DNG 回归验证 RGB16 样本逐值不变。
- 相机直出压缩 CFA、白平衡和裁切对照、选择性读取已在 v26 完成，独立显影与色准余项见 v26。

## v24 · DNG 方向和 16 位输出（2026-12-15）

- [x] 修复方向 2、4、5、7 显影错误。未压缩和构造的 SOF3 CFA 各八种方向逐像素通过。[预览回归](../crates/imag2-app/tests/dng_orientation.rs)覆盖中文路径、源图、两种 TIFF 预览、旋正后裁剪、非法方向与半尺寸预算。
- [x] 随包提供[16 位 sRGB TIFF](../examples/dng-srgb16-tiff.json)，验证桌面表单往返、实窗输出和四机型显影后的颜色转换。[精度与验证范围](DNG-JXL.md)和[实窗记录](DESKTOP-ACCEPTANCE.md)。
- [x] 评估在不降位深的条件下为 RGB16 TIFF 嵌入 sRGB ICC；由 v25 的 `tag_srgb` 实现。

## v23 · WebP、PNG 与实窗列表（2026-12-15）

- [x] 加快大图 WebP 和 PNG 的列表预览。四张图经五轮服务测试，两个版本各做三轮首屏和滚动窗口验收。补充旋转、ICC、透明度和预算测试，四组成品逐字节一致。见[基准](BENCHMARKS.md)与[交接](../HANDOFF.md)。
- [ ] 扩充不同照片、透明 WebP 和交错 PNG 的实窗样本，支持其他 DPI 的行识别。M3-02 仍需拖放和编辑后预览更新的实窗证据，屏显间隔另测。

## v22 · DNG 普通导出与缩略图（2026-12-15）

- [x] 复现并修复打包版 vivo CFA 只能浏览、普通导出失败的问题。独立桌面和随包 CLI 已实测，七种输出及中文路径通过。[报告与实窗](../HANDOFF.md)
- [x] 优化短边受限的 JPEG 解码、JXL DC 缩略图、无 ICC 的 sRGB 显示和 DNG 源图复用。新增[跨格式基准](BENCHMARKS.md)和像素、预算、方向及缓存回归。
- [x] 首轮 WebP/PNG 列表与窗口计时见 v23。压缩 CFA 副本、旋转 DNG、四机型显影后转换对照和 16 位输出见 v24。相机原生压缩及元数据待办移至 v24。

## v21 · 批处理恢复、性能基准与端到端回归（2026-12-15）

- [x] **M6-04 可恢复批次清单（CLI）**：`imag2 run --manifest batch.jsonl` 创建独占 JSONL 清单并记录工作流、绝对路径、调度参数与每项输出；`imag2 resume batch.jsonl` 核对源与已完成输出后只执行未完成项。记录采用哈希链校验，提交前同步写入 `prepared` 摘要、成功后写 `succeeded`，提交仍为无覆盖重命名。尾部未写完末行会截断，其余损坏或外部修改会报错。实际杀进程、重复恢复与占位保护由 [恢复回归](../crates/imag2-app/tests/recovery.rs) 和 [隔离进程脚本](../scripts/resume_smoke.py) 验证；限制见 [恢复说明](RECOVERY.md)。桌面暂未接入清单入口。
- [x] **M6-05 批处理性能基准**：新增 [批处理基准示例](../crates/imag2-app/examples/batch_benchmark.rs)，分离导入、规划、执行与提交并记录每任务微秒耗时、准入估计与进程工作集峰值，覆盖 8 张真实 5K JXL、1000 张合成小图、混合及取消。三轮数据、瓶颈结论与边界见 [BENCHMARKS](BENCHMARKS.md) 和 `out/v21-bench/`。
- [x] **X-01 提交门**：v21 执行 fmt、严格离线 Clippy 与全量含 ignored 测试，结果见 [HANDOFF](../HANDOFF.md)；作为持续门禁后续继续执行。
- [x] **X-02 端到端脚本**：`python scripts/e2e.py`（`scripts/e2e.ps1` 转发）在隔离目录自建 JPEG→JXL→JPEG 严格重构、混合失败批次与 DNG 双预检，输出机器可读报告；最新随包报告见 [e2e 报告](out/v21-e2e/run-512vuz2x/report.json)。本机 PowerShell 执行策略拒绝未签名 ps1 时直接运行 Python 入口。

## v20 · AVIF 和 DNG 预览（2026-12-15）

- [x] 无附件 AVIF 在 nclx 与序列一致为 2/2/2 时支持快速与精确预览，拒绝颜色和范围冲突，输出严格验证不变。双厂商 PNG 完整输出一致。[验证记录](../HANDOFF.md)
- [x] DNG 优先内嵌 JPEG，无可用候选时使用 LibRaw 快速显影并转 sRGB。无内嵌图的 vivo CFA、中文路径、内存上限、缓存和已有 Sigma 路径均通过。两张用户原图已在隔离解压版确认缩略图与大图。
- [x] 新增 [同图显示与精确导出基准](BENCHMARKS.md)，修复首次硬件精确预览回读后缓存未命中。完整回归 460 项通过。
- [ ] 补充更多第三方 AVIF 及真实照片多轮延迟，验证 v19 的普遍性能预算。压缩 CFA、旋转与颜色对照见 v24。

## v19 · libvips 策略扩展与路径统一（2026-12-15）

- [x] libvips 原生 `jpegsave` / `pngsave` / `webpsave` / `tiffsave` 接入共享的有界元数据与 ICC 策略（Strip / Preserve / RemoveGps 与 Unmanaged / PreserveIcc / ConvertSrgb）。输入布局、目标容器、TIFF 复合选项和动作白名单由 `vips/policy.rs` 在预检与执行期统一检查；不支持组合报告 `unsupported_policy`，不静默降级。
- [x] libvips 快速与精确预览统一为“先执行原操作，再做显示色彩转换”。新增 P3/gamma 顺序回归与 JXL/原生跨路径测试，覆盖 Orientation/GPS/ICC、原生四格式 P3 与拒绝边界。
- [x] `imag2_core::native_path` 统一 Windows 路径边界与界面显示（含 UNC、扩展路径、非配对代理码元），保留 URL 文本；CLI、桌面与各适配器不再混出两种分隔符。批次计划共享源路径索引，快速预览缓存以原始路径字节作为键，避免非配对码元路径碰撞。
- [x] 复核修复两项稳健性缺口：`validate_plan` 的当前源保护现在同时比较 canonicalize 结果，拒绝经 `..`/符号链接/短名别名覆盖当前源；经典单图 TIFF 的默认 `strip + unmanaged` 也会清理并独立验证 TIFF 目录标签，避免 libvips 合成的 Software/Description 等残留。两项均有回归测试，复杂 TIFF（pyramid/subIFD/BigTIFF/properties）保留编码器目录并在验证说明中标注。
- [x] 示例 `vips-photo-srgb.json` 与发布包清单、START 说明、README/HANDOFF/参数与契约文档已更新；严格 Clippy、全量含 ignored 测试与打包脚本测试通过，最终测试数见 HANDOFF。
- [ ] 补齐第三方/真实相机样本的元数据与 ICC 兼容矩阵：多页/子 IFD TIFF、CMYK/HDR/16 位输入、损坏 EXIF/GPS、XMP 超长或奇怪 XML；当前以有界解析器和预检拒绝为主，尚未做大规模真实样本对照。
- [ ] 为硬件/原生/普通管线补充同一图片的预览与精确导出像素差值及耗时基准，明确各路径的视觉容差和性能预算。
- [ ] 评估后续增强：跨任务复用同源文件已解析的元数据/ICC（按内容指纹失效）、PreserveIcc 快速预览的惰性颜色管线（避免全尺寸重导入）、选择性元数据/输出 profile 策略，以及真实桌面窗口的策略拒绝与路径显示验收。

## v18 · 量化扩展到 HEVC/Intel 与硬件元数据/ICC（2026-12-15）

- [x] `quantization=standard|iq|iq_plus` 覆盖 AVIF 与 HEIC，原生 NVIDIA 与 Intel 均接入。NVIDIA HEVC 用 AQ4 / 32×32 Delta QP，Intel HEVC 用 4×4 ROI Delta QP，Intel AV1 用 64×64 七档分段；FFmpeg 兼容桥只允许标准模式。实现与验证串见 [GPU 直连](GPU-DIRECT.md)。
- [x] 硬件导出的 AVIF/HEIC 支持 `metadata=strip|preserve|remove_gps`（本项目布局的 EXIF/XMP）与 `color=unmanaged|preserve_icc|convert_srgb`（RGB ICC）。`bmff.rs` 写回规范 `meta` 并重建 `iloc`/`cdsc`/`colr`，写后独立读回逐字节核验；解码到 PNG/JPEG 沿用同一策略。第三方 HEIC 的受限 RGB ICC 保留已由 CLI 实测。
- [x] 新增 2 项 `bmff` 单元测试与 96 组 `hardware_v18_quantization_metadata_matrix`（两厂商 × 两格式 × 三档量化 × 4 种 8/10 位/色度采样 × 保留/Strip 策略）。全工作区含 ignored 440 项通过，fmt、严格 Clippy、CLI/桌面 Release 与测试包通过。
- [ ] HEVC/Intel IQ/IQ+ 的独立照片、文字与截图画质/体积评测；当前只证明模式真实生效、可往返与元数据/ICC 正确，不宣称普遍画质收益。
- [ ] 补充 HEIC/Intel 量化控件的实际窗口点击验收，以及第三方 HEIC ICC 的永久硬件回归测试（当前为 CLI 端到端与解析器测试证据）。

## v17 · IQ 自适应量化（2026-12-15）

- [x] 原生 NVIDIA AV1 的 IQ（Spatial AQ 4）和 IQ+（64×64 自定义 Delta QP Map）。8/10 位显存直通整帧、裁剪、裁剪加旋转与主机对照逐字节一致。验收见 [HANDOFF](../HANDOFF.md)。
- [x] `out/v17-check/check.py` 已交付，已用 v16 跑通 16 组基线（`out/v17-check/20261215-011742-058914/results.json`）及全组合 32 组基线（`out/v17-check/20261215-011821-340501/results.json`，7.686 s）；`--full` 对 v17 为 64 对，同体积插值边界已做内存测试。
- [x] v16 默认 32 组双哈希一致。[64 对画质、体积与耗时](BENCHMARKS.md)、437 项工作区测试、[测试包](../out/imag2-v17-windows-x64-test.zip)、[5K 解压验收](../out/v17-portable/report.json) 和 [实窗精确预览](../out/v17-ui-ri408f8_/output.png) 完成。
- [ ] 扩大独立照片、文字和截图样本，针对 IQ 的 P010 Q88 下降样本复核，并在其他驱动和显卡上验证探针与直通。
- [x] v18 已将量化模式扩展到 HEVC 与 Intel；独立画质评测仍待做，见 v18 节。

## v16 · 感知画质第一步（2026-12-15）

- [x] 8/10 位 AVIF 与 HEIC 选配 `cs420_hq`，支持原生 NVIDIA、Intel 和 NVIDIA FFmpeg 桥。桌面预设往返、精确预览、直通和旧版哈希通过，[对照结果](BENCHMARKS.md)。
- [x] 量化与采样独立。v17 已交叉复测 NVENC AV1、两种采样和两档质量；v18 扩展 HEVC/Intel 模式，独立画质评测仍待做，见 [原型数据](../out/iq-probe/scores.json)。

## v15 · 大图性能与工作流退出（2026-12-14）

- [x] CLI 与桌面按可用 CPU 选择线程，共享预算 4096 MiB。145 张 5K JXL 实际转 JPEG、NVIDIA AVIF、无损 JXL 全部成功，见 [基准](BENCHMARKS.md)。
- [x] 选中图复用解码帧、RGB8 快速预览、ICC 校验复用、NV12/P010 运行时 AVX2 分派和标量对照测试。
- [x] 未命名工作流正常关窗保存草稿并在下次启动恢复。[实窗恢复缩放动作](../out/v15-ui-pj_n1sm2/actions1.png)，另有冲突、损坏、保存期间编辑回归。
- [ ] GPU 缩放与调色、高位深及 HDR、显示器 ICC 软打样。补充已命名文件另存后退出与版本冲突的实窗验收。

## v14 · 图标与运行库精简（2026-12-14）

- [x] 使用 flux-operator.svg 生成桌面程序图标，实窗确认标题栏和精简后的关于页。
- [x] 移除发布程序的 raster 回退，保留测试对照和独立严格重构。清单减少 7 个 DLL，实测数据和隔离验收见 [交接](../HANDOFF.md)。
- [ ] 在未安装开发工具的普通用户环境复核安装、显示与缺库恢复，完成第三方许可和图标来源审计。

## v13 · libvips All 与分类扩展（2026-12-14）

- [x] 默认查找、依赖补装、目录生成和便携包统一使用官方 x64 All 8.19.0。归档哈希、四个模块的真实解码和便携包结果见 [交接](../HANDOFF.md)。
- [x] 原生工作流共 23 个输入、214 个动作和 22 个输出。新增正逆 FFT 和四个依赖 FFT 的动作。`vips_actions` 全目录实跑通过。
- [x] 十种新增输出通过精确预览、中文路径导出和重新导入，五种做了无损像素比对。桌面输入与输出分类仅筛选，输出参数和命名区各自滚动。实窗完成 JPEG XL 搜索及精确预览。全量 420 项、严格 Clippy、fmt、4 项打包测试通过。
- [ ] 多文件图层、动画时序及原生扩展的元数据保留。补充相机 RAW 机型样本与非 ASCII 系统临时目录的 NIfTI 兼容方案。详见 [能力边界](LIBVIPS.md)。

## v12 · Windows 启动与 libvips 工作流（2026-12-14）

- [x] GPUI 主程序改为 Windows GUI 子系统，CLI 保留控制台。打包脚本及 ZIP 内 PE 复核分别为 2 和 3。
- [x] 12 种文件解码、16 类 208 个原生动作、4 组 12 种文件编码接入工作流和参数编辑器。界面可搜索、折叠高级参数、预览与保存。实窗截图与测试包哈希见 [交接](../HANDOFF.md)。
- [x] `vips_actions` 逐项实跑，`native_file_savers_round_trip` 校验全部编码器与金字塔，`vips_native` 检查预览与无覆盖，JXL 内存图及 schema 迁移回归通过。全量 416 项通过，离线严格 Clippy 与格式检查通过。
- [x] 更换运行库后核验四项依赖 `fwfft` 的操作，结果见 v13。其余后续工作列入 v13 待办。

## M1 基线（已完成，勿重复实现）

- [x] 六模块 workspace、schema v1、DAG 编译、能力注册、有界执行、原子提交、CLI、GPUI 桌面（2026-12-12 起为六页签）、raster/libvips/libjxl、DNG 预检、五份文档。
- 证据：`cargo test --offline --workspace` 100 passed（M1 交付时 72，M2-01/导航壳后 100）；原生 2 passed；JPEG→JXL→JPEG SHA-256 相等。

## M2 像素链路补全（P2 收尾）

目标：两条后端语义一致；ICC/元数据不再一律拒绝；JXL 成为通用输出格式。
出口：`ROADMAP.md` §5 M2 的 5 条。

- [x] **M2-01 错误码目录**（P0，1d）— **已完成（2026-12-12）**
  在 `imag2-core` 定义稳定 `ErrorKind`（`source_unreadable`/`unsupported_operation`/`unsupported_policy`/`unsupported_format`/`budget_exceeded`/`output_conflict`/`backend_unavailable`/`verification_failed`/`source_changed`/`source_protected`/`processing_failed`/`cancelled`/`io`/`json`/`backend_panic`/`collision_skip`/`invalid_request`），`engine::JobError.code` 携带该类型，CLI JSON 与桌面显示同一 code。
  证据：`crates/imag2-core/tests/error_codes.rs` 18 项（逐 code 的 snake_case/序列化/取 kind）；`apps/cli/tests/diagnostics.rs` 2 项（全局失败 JSON code、干跑与执行同报 `unsupported_policy` 且退出码 1）；engine 26 项断言任务/计划级 code（source_changed 优先于执行期重探测、输出冲突、预算、验证失败）；`docs/PARAMETERS.md` §8 错误码表与旧码迁移映射；`cargo clippy --workspace --all-targets -- -D warnings` 通过。

- [x] **M2-02 libvips sharpen**（P0，1–2d）— **已完成（2026-12-12）**
  用 libvips 原生惰性图实现 `Operation::Sharpen`：逐通道 USM + 硬阈值，高斯核与 raster 的 `unsharpen` 对齐；没有直接调 `vips_sharpen`，因为它在 Lab L\* 上软阈值锐化且 sigma 上限 10，实测高频彩图只有 20.195 dB，无法满足 35 dB 门槛。取舍与公式见 [PARAMETERS](PARAMETERS.md) §2。
  证据：`crates/imag2-adapters/tests/parity.rs`；滤波参数 324 组最差 90.787 dB（RGB/RGBA）、86.015 dB（灰度），max error 1；Alpha 逐像素不变；越界参数预检拒绝。

- [x] **M2-03 操作语义矩阵测试**（P0，2–3d）— **已完成（2026-12-12）**
  10 种操作 × raster/libvips × {RGB, RGBA, 灰度}；几何操作尺寸与像素完全一致；调色 ≤1 LSB；模糊/锐化用 PSNR 阈值。
  证据：`crates/imag2-adapters/tests/parity.rs` 11 项（60 基础矩阵 + 324 滤波参数 + 几何变体 + 透明边缘 + 混合序列 + 非法参数 + 预算），`cargo test --offline -p imag2-adapters -- --include-ignored` 50 passed。真实 Lanczos 缩小的容差与透明限制已写入 [PARAMETERS](PARAMETERS.md) §2，没有声称普遍逐像素相等。


- [x] **M2-04 ICC 读取与保留**（P0，2–3d）— **已完成（2026-12-12）**
  JPEG APP2、PNG iCCP、TIFF tag 34675、WebP ICCP 有界提取；raster 编码器写入原始 ICC，libvips 使用 `icc-profile-data` blob + `keep=ICC`。普通元数据仍 Strip，无 profile 不补写，报告标注 `no-profile`。
  证据：`tests/icc_raster.rs` 11 项，含两种 CC0 金样本的 32 个跨格式组合、16 个 strip 组合、16 个无 profile 组合、损坏/分段/预算/PNG 解压扩张与输出增长；`tests/icc_native.rs` 的 32 个原生跨格式组合与 GRAY 通道边界。输出独立读回 profile 逐字节相等。
  文件：`src/icc.rs`、`src/raster.rs`、`src/vips.rs`、`tests/fixtures/icc/`（相对 `crates/imag2-adapters/`）。

- [x] **M2-05 ICC 转换 sRGB**（P1，2–3d）— **已完成（2026-12-12）**
  libvips 8.19.0 + LCMS 2.20 用 `vips_icc_transform`，relative colorimetric / BPC=false，转换发生在操作前。LCMS 先构造真实变换校验 TRC/LUT，拒绝静默 fallback；raster 继续明确拒绝转换。
  证据：`tests/icc_native.rs` 7 项（含 CIEDE2000 公式公开参考值测试），512 个独立解析参考色块 ΔE2000 中位数 **0**、最大 **0.545060**；输出 sRGB 色度矩阵、重复转换、Alpha、不带 profile、真实灰度 profile、操作顺序与损坏 TRC 拒绝均通过。CLI `doctor` 实际显示 8.19.0 / LCMS 2.20 转换能力；桌面三种色彩策略与预设往返已有测试。
  文件：`vips.rs`、`lib.rs`、桌面 `main.rs`、`docs/PARAMETERS.md`、`docs/COMPONENT-CONTRACTS.md`。

- [x] **M2-06 元数据 preserve 与方向归一化**（P0，2–3d）— **已完成（2026-12-12）**
  像素路径支持 `preserve`：双后端共用 `metadata.rs` 提取 EXIF TIFF payload、XMP XML 与 Photoshop/IPTC 原始块，像素编码后重写引擎临时容器并独立读回；`exif.rs` 有界校验 classic TIFF 并把主 Orientation 2..8 原位归一化为 1（无操作也改，缩略图方向不动）。WebP 无 IPTC 槽位、standalone EXIF→TIFF、复杂 TIFF 子 IFD 等组合预检拒绝 `unsupported_policy`。GPS 子 IFD 的受限删除已由 M2-07 开放。
  验收：`tests/metadata.rs` 11 项 raster + 4 项 native（双端序 3×3 EXIF/XMP、3×3 XMP/Photoshop、JPEG→PNG→JPEG、Orientation=6 有/无 Rotate90、Strip 与 ICC 独立、坏 EXIF/重复/CRC/预算、9 MiB raw hex 扩张）；`tests/metadata_guards.rs` 4 项（SOS 后 APP1、JPEG 填充、XMP 属性预算、TIFF 头/目录重叠）。raster 方向像素误差 0；native 与独立 JPEG 解码参考最大通道差 **2**（阈值 3），EXIF/IPTC/XMP payload 逐字节一致。
  文件：`src/metadata.rs`、`src/exif.rs`、`tests/metadata.rs`、`tests/metadata_guards.rs`、`tests/raster_pipeline.rs`、`tests/icc_raster.rs`、桌面 `main.rs`/`tests.rs`、`docs/PARAMETERS.md` §4、`docs/COMPONENT-CONTRACTS.md`、`examples/preserve-png.json`。

- [x] **M2-07 remove_gps 决策与实现**（P1，3–5d）— **已完成（2026-12-12）**
  实现最小 EXIF/TIFF IFD 编辑器：standalone EXIF 只接受已知指针无关字段，移除主 IFD 的 GPS 指针并原位稳定压缩目录，旧 next 四字节、目录尾与 GPS 子目录/外置值全部清零；其余外置 payload 偏移不变、entry 完整保留（含 inline padding），主 Orientation 归一化为 1。MakerNote/未知 LONG 或 IFD/缩略图与 image pointer/XMP/IPTC/Photoshop 即使无 GPS 也预检拒绝；TIFF 源复用 `gps_tiff.rs` 验证 root GPS 叶与 ICC/flat/pixel 区间别名后仅搬运保留字段。raster 与 libvips 共用该层，输出独立回读确认无 GPS 指针。
  验收：`tests/metadata/gps.rs` 5 项（raster 4 + native 1）通过，含双端序 36 组 EXIF 转换（GPS 存储清零、其余 EXIF/ICC/像素一致）、双端序 TIFF 往返、24 组 TIFF 别名/未知指针/预算拒绝、16 组无 GPS 合法组合；`apps/cli/tests/diagnostics.rs` 新增混合批次成功/拒绝隔离与源文件不变检查。不承诺清除 XMP/IPTC/自由文本等不透明位置载体，扩展仍归 M6-01。
  文件：`crates/imag2-adapters/src/exif.rs`、`src/exif/gps.rs`（新）、`src/metadata/gps_tiff.rs`（新）、`src/metadata.rs`、`src/raster.rs`、`src/vips.rs`、`tests/metadata/gps.rs`（新）、`apps/cli/tests/diagnostics.rs`、桌面 `main.rs`/`tests.rs`、`examples/remove-gps-png.json`（新）。

- [x] **M2-08 JXL 像素编解码**（P1，3–4d）— **已完成（2026-12-12）**
  新增 `EncoderConfig::Jxl { quality, lossless, effort }`（`quality` 1..100、`effort` 1..9）与 libjxl 普通像素编解码，与严格 JPEG 重构路径彻底分离：`jxl/pixels.rs` 只依赖 header 的 `inspect` 预检（8-bit `Gray`/`GrayAlpha`/`RGB`/`RGBA`、单帧、非 premultiplied、无 spot/depth/extra channel），`decode` 直接返回 `DynamicImage`+data ICC，`encode` 直接吃 RGBA 缓冲；中间不经过 PNG/TIFF，解码结果经内存 `vips_image_new_from_memory_copy` 交给 libvips 惰性图，或交给 raster 后端。色彩三策略：`unmanaged`、`preserve_icc`（要求 data ICC 与 original ICC 逐字节一致，否则明确 `unsupported_policy` 并提示改 `convert_srgb`）、`convert_srgb`（复用 vips+LCMS）。普通像素 JXL 首版只允许 `metadata=strip`，不搬运 JXL box 元数据。无 libjxl 时普通像素请求返回带权威路径的 `backend_unavailable`，不静默回退像素后端；无关像素任务不加载 libjxl。普通 JXL 预览复用「真实导出→显示 sRGB」，`PreviewService` 修订号升为 `export-then-srgb-rgba-v2-jxl`。
  验收：`crates/imag2-adapters/src/jxl/pixels` 12 项（6 纯 Rust + 6 原生）含 C 结构体逐字段偏移、透明像素 RGB 保留、有损 quality 排序与 alpha 逐样本无损、Gray/LA + GRAY ICC、linearRGB original ICC、XYB→sRGB DATA ICC、Orientation 6、header-only inspect 与截断/重复 jxlc/尾部 box 拒绝、16-bit/float/animation/premultiplied/双 alpha 预检拒绝；`crates/imag2-app/tests/jxl_pixels.rs` 4 项（缺 DLL 隔离、native 与 raster 两条内存路径 + crop/rotate/flip 像素 oracle、P3 ICC 经 JXL 往返 + 预览命中、策略/预算/严格重构隔离）。真实 5K 语料：`5k_jxl/03439_sunsetofthegods_5120x2880.jxl` 解码并缩至 2048×1152 输出 PNG 用时 680 ms（execute 548 ms，峰值 924 MB）；无损重编码 5120×2880 用时 1.23 s 并逐 RGBA 样本（含 alpha=0 的隐藏 RGB）与 data ICC 全等（峰值 1.63 GB）。内存估算按实测校正为 JXL 编码 104 B/输出像素 + 192 MiB 固定开销，因此 5K JXL 编码需 `--memory-mb 2048`。
  文件：`crates/imag2-core/src/lib.rs`、`crates/imag2-adapters/src/jxl.rs`、`src/jxl/pipeline.rs`（新）、`src/jxl/pixels.rs`（新）、`src/jxl/pixels/tests.rs`（新）、`src/vips.rs`、`src/vips/pixels.rs`（新）、`src/raster.rs`、`src/raster/pixels.rs`（新）、`src/lazy.rs`、`src/lib.rs`、`crates/imag2-engine/src/registry.rs`、`crates/imag2-app/src/preview.rs`、`crates/imag2-app/tests/jxl_pixels.rs`（新）、`apps/desktop/src/forms.rs`、`docs/PARAMETERS.md`、`examples/jxl-lossless.json`（新）。

- [x] **M2-09 schema v2 与迁移**（P0，2d）— **已完成（2026-12-12）**
  `SCHEMA_VERSION` 升到 2；`core/workflow_migration.rs` 提供 v1→v2 迁移（只改版本号，v1 的 encoder 允许列表逐项校验，v1 出现 `jxl` 直接拒绝，未来版本与未知字段继续拒绝且不默认当前版本）；`app::load_workflow` 在编译前调用迁移并保留 BOM/4 MiB 限制。顺带堵住 serde internally-tagged 单元变体（`source`/`grayscale`/`webp_lossless`/`tiff`/`jxl_to_jpeg`）静默忽略未知字段的漏洞。
  验收：`crates/imag2-core/tests/workflow_migration.rs` 6 项、`crates/imag2-app/tests/workflow_migration.rs` 4 项（含全部 7 个示例经 app 加载编译）；桌面表单新增独立 Jxl 与三参数、7 格式往返、普通 Jxl 的 metadata 只允许 `strip` 且三种色彩策略均可选、不静默改写策略。
  文件：`crates/imag2-core/src/lib.rs`、`crates/imag2-core/src/workflow_migration.rs`（新）、`crates/imag2-core/tests/workflow_migration.rs`（新）、`crates/imag2-app/src/lib.rs`、`crates/imag2-app/tests/workflow_migration.rs`（新）、`crates/imag2-app/tests/application.rs`、`apps/desktop/src/{forms.rs,form_tests.rs,main.rs,tests.rs}`、`examples/*.json`。

- [x] **M2-10 文档与能力同步**（P1，1d）— **已完成当前能力复核（2026-12-12）**
  更新 `PARAMETERS.md` 操作/编码/策略矩阵、`COMPONENT-CONTRACTS.md` ICC/元数据结论、`README.md` 组件状态、`doctor` 文案。
  验收：本轮修改前 `cargo test --offline --workspace -- --include-ignored` **194 passed / 0 failed / 0 ignored**；逐项核对 README 已开放能力均有测试或运行时探测对应。`doctor` 实测 libjxl 0.13.0 / libvips 8.19.0 / LCMS 2.20；JXL 像素与 DNG/GPU/HEIF 继续按不可用描述。修正双后端“同一结果”的过强措辞，并统一 standalone EXIF GPS 指针目录角色；后续功能落地时继续同步矩阵。

## M3 桌面工作台（P1/P5 桌面部分）

目标：预览、缩略图、完整操作编辑、预设库、失败重试。
出口：`ROADMAP.md` §5 M3 的 4 条。

- [x] **M3 导航壳：顶部六页签**（2026-12-12，X-04 记录）— 输入 / 动作 / 输出 / 状态 / 设置 / 关于，每页只渲染当前内容；输入→动作→输出→状态提供上一步/下一步，空输入禁止继续；预检、执行、失败自动切到状态页；设置页承载调度与导入限制（后端线程显示启动时固定值），关于页显示运行时组件探测结果。
  证据：`apps/desktop/src/tests.rs` 12 项无窗口测试（含 `six_tabs_follow_the_batch_workflow_without_advancing_empty_input`、`processing_opens_status_while_background_editing_tasks_preserve_navigation`、`backend_thread_startup_setting_accepts_only_supported_limits`）；实际窗口验收截图 `out/gui-acceptance/*.png`，从界面完成 1 项真实转换（`converted2/input_web.jpg`，184,380 B，成功）。预览与缩略图仍是 M3-01/02，未包含在本项。

- [x] **M3-01 预览服务**（P0，3–4d）— **已完成（2026-12-12）**
  `PreviewService` 先通过原工作流分支真实导出，再经同一后端缩小显示；PreserveIcc 的导出像素在显示前由 LCMS 转 sRGB。源内容/完整工作流/分支/尺寸/后端及 LCMS 版本/调度限制纳入键；默认 512 MiB 磁盘 LRU（API 可配置）、目录 OS 租约、并发去重、单渲染准入、源发布前复核、取消及损坏恢复。桌面只在独立预览线程请求并转换 RGBA→BGRA。
  验收：`crates/imag2-app/src/preview/tests.rs` **12 项通过（含 2 个 ignored 原生/24MP 项）**，覆盖真实 JPEG 质量/背景、EXIF 方向顺序、策略/操作/源/尺寸/分支/版本失效、预算与中间放大拒绝、去重/失败/取消、源中途变化、跨重启 LRU、目录租约、坏像素/超大头、P3 显示/Alpha。24MP 合成 JPEG 的服务命中 10 次均 <100 ms；计时边界与实测数值见 [BENCHMARKS](BENCHMARKS.md)。
  文件：`crates/imag2-app/src/preview.rs`、`src/preview/tests.rs`、`apps/desktop/src/preview.rs` 与 `main.rs`。精确预览仍会真实全尺寸导出。快速预览（M3-01b）直接解码显示，不写文件。DNG 内嵌图见 M4-10，硬件格式见 M5。

- [x] **M3-01b 快速显示预览（用户反馈“预览太慢”）** — **已完成（2026-12-12）**
  新增 `PreviewService::render_interactive` 与 `ProcessingBackend::preview_pixels`：直接解码、按序应用操作并把最终显示缩放追加到同一原生图，返回 sRGB RGBA8；不编码容器、不写临时文件、不做输出验证。32 MiB/96 项内存 LRU 按文件长度/修改时间、工作流、分支、边长与调度限制失效，`refresh_interactive`/界面“刷新”强制重解码。桌面增加“快速 / 精确导出”切换，精确路径保留真实导出与验证，界面明确标注快速结果不模拟压缩。
  验收：5K JXL 12 张冷缓存，精确 96 边中位 1,272 ms → 快速 454 ms（2.8×）；精确 1024 边 4,852 ms → 快速 451 ms（10.8×）；快速热命中 0.3 ms。窗口实测快速首次 497 ms、切图 449 ms、切回 0 ms；精确窗口内 1,364 ms。数据见 [BENCHMARKS](BENCHMARKS.md)，截图 `out/m3-accept/04`–`08`。
  文件：`crates/imag2-app/src/preview/interactive.rs`、`crates/imag2-core/src/lib.rs`、`crates/imag2-adapters/src/{preview.rs,jxl/pipeline.rs,raster.rs,vips.rs,lazy.rs}`、`apps/desktop/src/{preview.rs,main.rs}`。

- [ ] **M3-02 输入区缩略图与拖放**（P0，3–4d）— **已接入，余项待验收**
  已有虚拟可视行列表、96 边异步缩略图、1024 边选中工作流预览、拖放同一导入路径与递归开关、源尺寸/格式/位深/Alpha 信息；200 ms 编辑防抖、过期 generation 拒绝、最多 32 待办/64 项缩略图状态（含失败）、淘汰释放 GPUI 图像；主任务期间取消预览并暂停新调度。输入状态筛选已实现：全部 / 预览就绪 / 预览失败 / 待处理，按缩略图结果过滤但保留原始输入索引，选中项与“移除选中”不因过滤漂移。
  证据：桌面新增 **状态筛选、可见行队列、离屏裁剪、旧响应/取消、缓存上限、BGRA/Alpha、独立缩略图工作流、Unicode 拖放递归/数量** 等无窗口测试；当轮桌面合计 47 项通过（M3-07 后 56 项）。145 张真实 5K JXL 窗口截图 `out/m3-accept/03-input-filter.png` 显示筛选栏与 7 行真实缩略图；500 张 24MP 合成语料路径导入中位 **36.6 ms**。2026-12-13 新增 `scripts/desktop_scroll_benchmark.py`，用 GPUI 内置 `ZED_MEASUREMENTS` 记录完整 draw/平台提交/arena 清理，不需新增 crate；两轮真实窗口往返、连续包络 **2,557 帧，p50 5.7715 / p95 6.2047 / p99 7.9653 / max 10.4705 ms，≥16 ms 为 0**，首末行截图已复核、源哈希不变、正常退出。报告与人工复核见 `out/m3-scroll-final2/`，计时边界见 [BENCHMARKS](BENCHMARKS.md)。**已通过 UI 帧工作预算；实际屏显间隔仍未测**。拖放与编辑后预览更新已有代码/测试、未单独截图，因此整体保持未勾选。
  文件：`apps/desktop/src/main.rs`、`src/preview.rs`、`src/tests.rs`；逐项窗口清单见 [DESKTOP-ACCEPTANCE](DESKTOP-ACCEPTANCE.md)。

- [x] **M3-03 操作区补齐**（P0，3–4d）— **已完成（2026-12-12）**
  十种操作全部可编辑（crop/brightness/contrast/gamma/blur/sharpen 新增）；按“几何与尺寸 / 颜色与明暗 / 细节与滤镜”分类选择，枚举值下拉，数值带范围提示；参数非法时卡片标红并禁用预检/开始；卡片可折叠、可用 ↑ / ↓ 或拖拽标题排序。
  证据：`apps/desktop/src/forms.rs`（表单描述与校验）、`controls.rs`（下拉/数值控件）、`form_tests.rs` 8 项（参数往返、非法值、未知选项、排序）；实际窗口截图 `out/ui-acceptance/02-actions.png`、`03-sharpen-added.png`。

- [x] **M3-04 输出区动态参数**（P1，2d）— **已完成（2026-12-12）**
  格式改为下拉，切换时只显示该编码的参数并保留各格式已填值（JPEG 质量与背景 RGB、PNG 压缩、JXL effort）；命名模板实时预览复用引擎 `render_name`；后端与冲突策略改为下拉并带说明；2026-12-12 随 M2-04/05 开放三种 ICC 色彩策略，随后 M2-06 增加 Strip / Preserve 普通元数据下拉；切格式与预设往返保留选择。
  证据：`apps/desktop/src/forms.rs`、`form_tests.rs`（编码往返与命名向量）；`imag2-engine` 导出 `render_name` 供前端共用；实际窗口截图 `out/ui-acceptance/04-output.png`。

- [x] **M3-05 预设库**（P1，2–3d）— **已完成（2026-12-13）**
  应用数据目录（`%APPDATA%\imag2\presets`）内的列表/新建/重命名/删除/导入导出；保留文件对话框兼容。
  验收：`crates/imag2-app/tests/presets.rs` **11 项通过**（不覆盖、损坏隔离、v1 迁移、Unicode、遍历/设备名拒绝、4 MiB 边界），桌面 helper 3 项通过。实际窗口已在隔离应用目录逐项点击 新建/重命名/导出/导入/加载/删除二次确认（截图 `out/m3-followup/03`–`09`）；键盘-only 路径归 M3-09。

- [x] **M3-06 队列与报告操作**（P1，2d）— **已完成（2026-12-13）**
  单项重试、打开输出目录、报告查看/复制、失败原因复制；取消后保留成功项。
  验收：`imag2_engine::plan_job_retry` 从原 `BatchPlan` 重建单项子计划（保留 job_id/input_index/operations/export/实际输出/scheduler/output_root/source_keys，不重渲染名称），只接受 `previous` 中 Failed 项；新尝试重新 fingerprint/probe/estimate（可修复源），已选后端固定，输出被占用记 `output_conflict` 失败、不换编号。引擎 6 组 + app 1 组 + 桌面真实 worker 1 项测试；实际窗口：mixed 批次 1 成功 1 失败 → 修复源 → 只重试失败项成功、成功输出 SHA-256 不变、两份报告可切换；截图 `out/m3-followup/`。`LazyJxlBackend` 的 OnceLock 失败缓存意味着补装 DLL 后通常要重启。

- [x] **M3-07 工作流打开/保存与最近文件**（P2，1–2d）— **已完成（2026-12-13）**
  标题栏合并软件信息与窗口按钮，流程页签右侧提供工作流文件名、打开、保存、另存为。动作页提供编辑分支切换与最近 10 项。未保存修改在打开其他文件、加载库内预设和关闭窗口前提示“保存后继续 / 放弃修改并继续 / 取消”。[两行布局实窗验收](DESKTOP-ACCEPTANCE.md) 已通过。
  验收：`WorkflowFileStore` 复用 `load_workflow`（BOM、4 MiB、v1 迁移与完整 DAG 校验）；`open` 在加载前后复核原始文件字节 SHA-256，`save` 对新文件 create-new，对已有文件只接受打开/上次保存的 revision 并原子替换，外部修改、删除、目录与 Windows junction 均拒绝为 `output_conflict`；最近记录损坏或不可写只产生诊断，不阻断打开保存。`crates/imag2-app/tests/workflows.rs` **12 项**、桌面 `document_graph` **5 项**与 `document` **4 项**通过；打开失败或当前界面不支持的编码保留原文档。实际窗口（隔离 `APPDATA`/`LOCALAPPDATA`）验证：打开后显示“已保存”，添加动作后显示“未保存修改”，关闭请求出现三按钮确认，选择放弃后正常退出；确认横幅展开时内容区裁剪不压底栏；截图 `out/m3-document/01-open.png`–`06-banner-clipped.png`。仍未窗口验收：最近列表点击、另存为与外部修改冲突提示。

- [x] **M3-08 桌面验收清单与基准**（P0，1d）— **文档、服务基准与窗口帧工作测量已交付（2026-12-13）**
  [DESKTOP-ACCEPTANCE](DESKTOP-ACCEPTANCE.md) 已逐项区分自动化证据与实际窗口待办；[BENCHMARKS](BENCHMARKS.md) 记录服务冷生成/磁盘命中，以及 500 图实际窗口两轮滚动的硬件、尺寸/DPI、原始样本、连续采样边界与首末行人工复核。源清单、日志、脚本快照、机器报告与人工复核在 `out/m3-scroll-final2/`。UI 帧工作预算通过，实际屏显间隔未测；其余 M3-02 窗口项继续按清单验收。

- [ ] **M3-09 可访问性与文案**（P2，2d）
  键盘导航、焦点顺序、控件标签；中文文案统一（去英文残留）。
  验收：仅键盘可完成一次完整批处理。

## M4 DNG 写入器（P3）

2026-12-13 完成限定子集。见 [支持矩阵、命令与验证报告](DNG-JXL.md)。12 种合成布局、单条拆分、真实 Sigma sd Quattro 12 位原片和外部 TIFF 读取器均通过。未做桌面实窗点击和 Adobe 软件兼容性验收。
出口：`ROADMAP.md` §5 M4 的 5 条。

- [x] **M4-01 合成 DNG 构造器**（P0，3–4d）
  测试内生成未压缩 LinearRaw DNG，含双端序、Exif/GPS/预览 IFD。未压缩 tile 仅做拒绝测试。JPEG tile 见 M4-11。
  验收：构造器输出能被现有 `inspect_dng` 判定 eligible；可作为回归基线。
  文件：`crates/imag2-adapters/tests/dng_fixtures/mod.rs`。

- [x] **M4-02 TIFF/DNG 写入框架**（P0，4–6d）
  标签写入、IFD 排序、偏移重算、SubIFD/Exif/GPS 复制、未知标签保留；写入前做全量布局规划，避免回填失败。
  验收：写出的最小 DNG 可被 `inspect_dng` 读取且标签值一致；偏移越界被测试捕获。
  文件：`crates/imag2-adapters/src/dng/writer.rs`（新，必要时拆模块）。

- [x] **M4-03 未压缩透传重写**（P0，3–4d）
  不改压缩与像素，仅重排容器与偏移；输出像素字节与原条带完全一致。
  验收：8/16-bit、双端序样本逐字节一致；源文件不变。
  文件：`writer.rs`、`tests/dng_roundtrip.rs`。

- [x] **M4-04 52546 编码**（P0，5–7d）
  未压缩 LinearRaw RGB 8/12/16 位条带由 libjxl 无损编码，写 52546 和 1.7.0.0，重建条带表，保留黑白电平、矩阵和码值。未压缩 12 位限偶数宽。
  验收：解码回条带逐样本一致；`inspect_dng` 对输出的 photometric/bit depth 判定正确。
  文件：`writer.rs`、`jxl.rs`（复用编码封装）。

- [x] **M4-05 元数据、预览与未知 IFD**（P0，3–5d）
  复制原 IFD 元数据；预览 IFD 原样保留（重写偏移）或明确丢弃并记录；禁止悬空指针。
  验收：Exif/GPS/预览数量与内容核对；丢弃策略在报告与文档中可见。

- [x] **M4-06 独立验证器**（P0，2–3d）
  只读工具：校验标签一致性、偏移合法、条带可解码；与 libjxl 解码结果比对。
  验收：故意破坏的样本被拒绝；正常样本通过；可作为 CLI `verify-dng` 子命令。
  文件：`crates/imag2-adapters/src/dng/verify.rs`、`apps/cli`。

- [x] **M4-07 能力开关与 UI**（P0，1d）
  只有 M4-01..06 全绿才把 `dng_jxl` 标为可用。CFA、浮点等不支持子集预检拒绝。桌面显示支持矩阵。
  验收：`doctor` 与桌面一致；无证据时保持 unavailable。

- [x] **M4-08 真实样本验收**（P1，2–3d）
  用公开/用户提供的相机 DNG 跑通；记录相机型号、布局、结果；无样本时发布说明写明限制。
  验收：至少 1 个真实样本像素一致；失败样本进入已知限制列表。

- [x] **M4-09 文档与模糊测试**（P1，2d）
  支持矩阵、限制、危险操作说明；畸形 DNG 变异语料（截断/循环/超大 tag）纳入测试。
  验收：变异语料不 panic、不越界、错误可读。

- [x] **M4-10 相机 JPEG 内嵌预览**（2026-12-13）
  96 边缩略图和 512 边选中图已接入共享快速预览。双端序方向、预算和拒绝测试通过。Sigma 原片与压缩副本三档像素一致，[实窗切换、预检、混合批次和关窗保护](DESKTOP-ACCEPTANCE.md)通过。仍需其他机型和第三方 RAW 查看器实测。

- [x] **M4-11 JPEG LinearRaw 条带与分块**（2026-12-14）
  SOF3 逐值验证，SOF0 原 JPEG 码流重构验证，更新压缩分块摘要。20 组合成布局、篡改拒绝及 [iPhone 与 Adobe DNG Converter 实测](DNG-JXL.md) 通过。待补 Adobe 查看器和桌面两种 JPEG 输入的实窗验证。

## M5 GPU 与 HEIF（P4）

- [x] **v6 双厂商显存转码和 GPU 几何处理**（2026-12-14）。NVDEC → CUDA → NVENC 与 oneVPL/D3D11 均支持同位深整帧传递和偶数对齐裁剪，NVIDIA 另支持旋转、翻转及组合。16 项独立编解码、8 组联合探测及 367 项全量测试通过。8 组 NVIDIA 大图几何转码相对 v5 的中位加速比为 2.73×，见 [复现和画质门槛](GPU-DIRECT.md)。

- [x] **v7 Intel VPP 几何与第三方 HEIC 单图输入**（2026-12-14）。Intel 的裁剪、旋转与翻转改由同一 oneVPL 会话内的 VPP 完成，8 种正交变换 × 8/10 位与主机重排逐样本相等；8 组大图三轮中位加速比 **3.04×**，PSNR 46.363–55.147 dB、SSIM 0.979027–0.997541，见 [v7 实测](GPU-DIRECT.md)。新增通用 HEIF 解析，第三方单图 HEIC（`hvc1`、单 extent、`iloc`/`iprp`/`hvcC`）可直接导入并走硬件解码，网格、多图、辅助图与 `irot`/`imir` 明确拒绝，范围与画质核对见 [HEIF 输入](HEIF-INPUT.md)。后端版本升到 v7；全量离线 384 项（含原生硬件）、fmt、严格 Clippy 与构建通过。

- [x] **v8 第三方 HEIF 方向属性与驱动下限回退**（2026-12-14）。通用解析接受 `irot`/`imir`，按 `ipma` 关联顺序展开成普通旋转/翻转操作，布局同时保留编码几何（`ispe`/SPS/设备缓冲）与显示几何（尺寸约束、操作、报告、预览）；显存直连命中时由 CUDA 内核或 oneVPL VPP 完成，方法串写 `direct ... container orientation and orthogonal transform`。10 个变体与 pillow-heif 独立解码逐像素最大差 1，两家 8/10 位共 5 组显存样本 45.74–51.32 dB；另实测 NVDEC 在 192×144 以下拒绝创建解码器，第三方文件改由 libheif 解码而不把驱动失败当文件错误。全量离线 388 项（`--include-ignored`，含原生硬件）、fmt 与严格 Clippy 通过。范围与复现见 [HEIF 输入](HEIF-INPUT.md)。

- [x] **v9 第三方 HEIF 干净光圈 `clap`**（2026-12-14）。`Layout` 的方向字段升级为按 `ipma` 关联顺序排列的变换链（`Rotate`/`Flip`/`Crop`），`display_info()` 折叠整条链，所以 `clap` 在旋转之前或之后都成立且语义不同。只接受整像素光圈：libheif 会把 255.5 宽取整成 256、半像素偏移的左界取 128，imag2 报 `unsupported` 而不跟随。显示几何小于编码几何时，`check_job` 用编码几何校验注入的操作序列，`admit` 在显示尺寸的内存预估之外补回编码帧。5 个样本端到端与 pillow-heif 逐像素最大差 1（低于驱动下限的小图 0，方法串 `libheif CPU HEVC`），两家显存直连 8/10 位 5 组 45.67–52.03 dB。真实布局回归夹具 `aperture-512x384.heic`、`small-aperture-96x64.heic`。后端版本仍 v7；fmt、严格 Clippy 与全量离线 394 项（6 个包、全部 target，`--include-ignored`）通过。范围与复现见 [HEIF 输入](HEIF-INPUT.md)。

- [ ] **下一步 GPU 中间处理与 HEIC 输入**。GPU 缩放：2026-12-14 已实测 NVENC API 13.1 没有驱动内缩放（按源尺寸注册、按目标尺寸编码时驱动只读左上角，与 CPU Lanczos 的 PSNR 10.70 dB），缩放需自写 CUDA/VPP 重采样内核，见 [探测记录](GPU-DIRECT.md)。HEIC 剩余项：grid 拼块、多图、alpha/辅助图与独立相机写出的 10 位样本（`clap` 已在 v9 落地，`irot`/`imir` 在 v8）。

- [x] **v5 硬件资源复用和中间帧加速**（2026-12-13）。NVIDIA primary context 与 Intel oneVPL 硬件会话各保留一份空闲资源。符合条件的同位深转码直通 NV12/P010，支持对齐裁剪，普通转换按线程预算分带。16 组大图对照的中位加速比为 5.02×，见 [实测口径](GPU-DIRECT.md)。尚需 GPU 零拷贝、缩放与调色高位深处理和第三方 HEIC。

- [x] **NVIDIA SDK 与 Intel oneVPL 直连（2026-12-13）**：AVIF/HEIC、8/10 位、编解码共 16/16 verified；原生 RGB8↔NV12/P010、Rust 单图容器、独立 libheif 验证、桌面 Intel 选择、快速/精确预览已接入。两张大图共 16 份输出、32 次硬解，跨厂商 RGB 全等；330 项全量测试通过。详见 [直连验收](GPU-DIRECT.md)。M5-01 仍缺完整设备枚举；M5-02 已完成紧密 RGB8 输入子集；M5-03/04 已完成受限单帧会话；M5-07/08/09 已完成受限单图路径，Alpha/高位深处理、等码率/SSIM 与实际窗口项仍保留。

- [x] **首条可用路径：NVIDIA AVIF 硬编与硬解**（2026-12-13）：可选 FFmpeg 桥接 NVENC/NVDEC，`doctor --gpu` 真实独立试跑，CLI/桌面/预览接入，编码后经 libheif 独立解码。RTX 5060 上 5K JXL 与 24MP JPEG 往返、渐变图质量门及源码保护已验证。范围、限制与报告见 [GPU 验收](GPU-AVIF.md)。以下原 M5 任务仅完成此子集，直连 SDK、Intel 与窗口验收仍待完成。

- [x] **NVIDIA HEIC 单图硬编与硬解**（2026-12-13）。8/10 位 HEVC 硬件会话、Rust 单图封装、隔离的 libheif + libde265 读回、CLI、桌面表单与两种预览已接入。见 [HEIC 实机记录](GPU-HEIC.md)。手机网格、附加项和通用编码插件仍待开发。

- [x] **NVIDIA AVIF 10 位与第三方硬解**（2026-12-13）支持 P010 编码和 10 位 AV1 解码，8/10 位与编解码方向独立试跑。桌面预设、快速与精确预览、Pillow 全范围矩阵 6 样本已纳入测试。处理链仍为 RGB8，M5-02 自研转换器和 HDR 管线未实现。

前置：M2/M3 稳定；设备能力探测先行。原则：无设备即不可用，不静默回退。
出口：`ROADMAP.md` §5 M5 的 4 条。

- [ ] **M5-01 GPU 探测与 `doctor --gpu`**（P0，3d）
  DXGI 适配器列表、`nvEncodeAPI64.dll` 版本、oneVPL `MFXEnumImplementations`；结果进入能力模型。
  验收：无设备/无 DLL/驱动过旧分别给出明确状态；不按名称猜测。

- [ ] **M5-02 RGBA→NV12/P010 转换器**（P0，2–3d）
  CPU 实现，含奇偶宽高、stride、色度采样测试；GPU 零拷贝后置。
  验收：已知图案逐像素/逐块比对；非法 stride 拒绝。
  文件：`adapters/src/hardware/convert.rs`（新）。

- [x] **M5-03 NVENC 会话与单帧编码：受限单图已交付**（完整 caps 枚举另归 M5-01）
  加载 `nvEncodeAPI64.dll`（`NvEncodeAPICreateInstance`），创建会话、查询 caps、初始化、编码一帧、锁定位流。
  验收：真实 NVIDIA 设备上产出 HEVC 码流；无设备时测试 skip 且 API 测试通过。
  文件：`crates/imag2-adapters/native/nvidia.cpp`，另含 NVDEC。

- [x] **M5-04 oneVPL 会话与单帧编码：受限单图已交付**
  `MFXLoad`/`MFXEnumImplementations`/`MFXCreateSession`/`MFXVideoENCODE_*`；HEVC 优先，AV1 次之。
  验收：Intel iGPU 机器通过；否则 skipped 并保留接口测试。

- [ ] **M5-05 libheif 引入与 ABI 决策**（P0，2–3d）
  下载/固定官方 Windows 发行版，读取插件头文件确认 ABI v3 或 v4，写死目标并记录；许可证入清单。
  验收：版本/ABI 写进 `COMPONENT-CONTRACTS.md`；DLL 在 `third_party/libheif-<ver>`。

- [ ] **M5-06 HEVC/AV1 插件回调**（P0，4–6d）
  `encode_image`/`get_compressed_data`/`query_input_colorspace2`/`query_encoded_size`；HEVC 每包一枚 NAL（VPS/SPS/PPS 齐备），AV1 OBU（单 sequence header）。
  验收：回调单测；libheif 能封装成功。

- [ ] **M5-07 容器写出与色彩**（P0，3–4d）
  HEIC/AVIF 封装、色彩标记（nclx）、Alpha、裁剪；不写错误品牌/兼容品牌。
  验收：独立解码器识别格式与色彩；文件可被系统查看器打开（若有）。

- [ ] **M5-08 独立解码与质量阈值**（P0，3–4d）
  用 libheif 解码输出；无损要求像素一致；有损记录 PSNR/SSIM 与码率阈值。
  验收：测试报告含设备/驱动/版本/数值；低于阈值失败。

- [ ] **M5-09 路由、UI 与文档**（P1，2d）
  `BackendPreference::{Intel,Nvidia}` 仅在能力可用时可选；失败不换后端；桌面显示设备与版本。
  验收：显式选择不可用后端返回 `backend_unavailable`。

## M6 生产化（P5）

- [ ] **M6-01 remove_gps 扩展**（P1，3–5d，M2-07 已交付受限子集）
  XMP/IPTC/Photoshop 位置字段策略、MakerNote 与缩略图处理、独立真实语料验证；当前对不透明载体一律预检拒绝。

- [ ] **M6-02 AVIF/HEIC 软件编码**（P1，5–8d）
  评估 libheif 自带编码器（x265/aom/svt）与 libavif；选择可分发组合；10/12-bit 评估。
  验收：无 GPU 也能输出 AVIF/HEIC；质量/码率记录。

- [ ] **M6-03 监视目录**（P1，3–4d）
  防抖、稳定文件判定（大小/mtime 两次一致）、失败重试、与取消集成。
  验收：新增/改名/删除事件不重复处理；半写文件不处理。

- [x] **M6-04 可恢复批次清单**（P1，3–4d）— 2026-12-15 v21 完成 CLI 版，见顶部 v21 与 [恢复说明](RECOVERY.md)；桌面接入与断电/网络盘验证不在本项。
  批次清单（JSONL/SQLite 二选一）记录每项状态；中断后只重跑未完成项；幂等。
  验收：杀进程后恢复不重复提交、不覆盖已完成输出。

- [x] **M6-05 性能基准**（P0，2–3d）— 2026-12-15 v21 完成，见顶部与 [BENCHMARKS](BENCHMARKS.md)。
  导入/规划/执行/提交分离计时；24 线程；内存峰值；大图/小图/混合集。
  验收：`docs/BENCHMARKS.md` 可复现；瓶颈有结论。

- [ ] **M6-06 长跑与故障注入**（P0，3–4d）— 已覆盖 1000 文件、长路径/Unicode、取消延迟（中位 3.22 ms）、无额外输出与 12 轮重复结果一致；仍缺磁盘满、只读目录、网络盘、长时间内存泄漏与断电注入。
  1000 文件、取消延迟、磁盘满、只读目录、长路径/Unicode、网络盘。
  验收：无泄漏、无覆盖、报告完整；失败可读。

- [ ] **M6-07 解析器变异测试**（P1，2–3d）
  DNG/TIFF/JPEG 头变异；不 panic、不越界；超时上限。
  验收：变异语料回归纳入 CI。

- [ ] **M6-08 CI 与发布包**（P0，4–6d，**2026-12-14 部分交付**）
  - [x] v11 按实际探测补库，支持 HTTP CONNECT 代理、直连、仅离线、可选 FFmpeg。`python scripts/smoke_runtime.py` 验证空目录联网补库、代理拒绝不直连、重定向、离线、重复安装和 5K 多目录转换。FFmpeg 9.1 归档单独验证离线安装与发现。
  - [x] 桌面和 CLI 默认按每个输入的父目录输出，保留自定义目录、原图保护和重试。全量离线 400 项、fmt、严格 Clippy 与 [实窗转换](DESKTOP-ACCEPTANCE.md)通过。
  - [x] 依赖自动寻找：`runtime::roots()` 固定为 exe 旁 `third_party` → `%LOCALAPPDATA%\imag2\runtime` → 仅 target 下的源码 `third_party`；libvips/libjxl 不再扫描整条 PATH，ffmpeg/tar 单独例外。
  - [x] 依赖自动下载：`imag2 deps --install [--offline]` 与桌面“关于”页按钮；只接受 HTTPS，逐个核对锁定 SHA-256，`.part` 原子改名，staging 解压后 rename，失败保留旧安装；离线只复用已验证归档。
  - [x] 可移植测试包：`python scripts/package_release.py -o out/imag2-test-package.zip`（两个 exe + 52 个固定 DLL + examples + 许可 + README，约 27.3 MB）；空 `LOCALAPPDATA` 下离线/联网安装与 5K JXL 转换实测通过。
  - [x] 公开源码与 GitHub Release：仓库 `hzq1991-a11y/imag2` 已推送 `main` 和 `v27` 标签；[Release v27](https://github.com/hzq1991-a11y/imag2/releases/tag/v27) 上传 `imag2-v27-windows-x64.zip`（34,211,189 B，168 项，SHA-256 `c865c6d54e586ca09522239abca578c3806fea16144bc03467c656f6f50ab2ef`）。公开源码只含源码、构建头文件和许可证；采用 GPL-3.0-or-later，随包附 `COPYING`、`THIRD_PARTY_NOTICES.md` 与 `SOURCE-OFFER.md`。
  - [ ] GitHub Actions（windows-latest）：fmt/clippy/test + 打包；`THIRD_PARTY_LICENSES.md` 完整传递依赖清单；干净机验收；代码签名与自动更新。
  验收：干净机器启动 + `doctor` + 最小转换；许可证与实际 DLL 一致；真实窗口验收见 [HANDOFF](../HANDOFF.md) §8 第 6 项。

## M7 1.x 生态（可选，v1.0 后）

- [ ] **M7-01 后端插件 ABI**（P1，6–10d）：动态库声明能力/版本/签名；主程序不改即可接入。
- [ ] **M7-02 脚本化批处理**（P1，3–5d）：CLI 读取多工作流清单；稳定 JSON 事件流。
- [ ] **M7-03 本地化**（P2，3–5d）：中/英文案抽取与切换。
- [ ] **M7-04 安装包**（P2，3–5d）：MSIX 或 Inno Setup；卸载/升级。
- [ ] **M7-05 深色主题**（P2，2–3d）。

## 跨阶段持续项

- [x] **X-01 提交门**：`cargo fmt --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、`cargo test --offline --workspace` — v21 已执行，结果见顶部与 [HANDOFF](../HANDOFF.md)。
- [x] **X-02 端到端脚本**：`scripts/e2e.ps1`（转发到 `scripts/e2e.py`）固化 JPEG→JXL→JPEG 哈希、混合失败批次、DNG 预检，输出机器可读结果 — v21 已验证，见顶部。
- [ ] **X-03 文档链接检查**：README/ROADMAP/TODO/HANDOFF 互链与锚点。
- [ ] **X-04 每里程碑结束更新**：`HANDOFF.md` 状态、`ROADMAP.md` 实际工期、`README.md` 实测记录。
- [x] **X-06 可选原生库延迟加载与版本更新**（2026-12-12）— 普通启动与普通像素任务不加载 libjxl，首次严格 JPEG/JXL 请求或显式 `doctor` 才加载；缓存成功/失败并持有句柄。官方最新稳定 libjxl 0.13.0、libvips 8.19.0、LCMS 2.20 二进制和源码已下载，来源/哈希见 `third_party/dependencies.lock.json`。`lazy.rs` 单测、`app/tests/lazy_startup.rs` 新进程模块句柄检查与首次重构、`cli/tests/lazy_doctor.rs`、`engine/tests/lazy_reconstruction.rs` 均通过；注册表状态与缺 DLL 错误码保持真实。
- [ ] **X-05 依赖评审**：新增 crate 前确认离线可用；LGPL/专利条款入清单。
