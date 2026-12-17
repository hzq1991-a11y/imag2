# HEIC Alpha 双图硬件编解码与规范证据（v29–v33）

2026-12-15，本机 NVIDIA NVENC 与 Intel oneVPL。v30 起，本项目输出的 HEIC 支持保留透明度：主图与隐藏的全范围 4:2:0 Alpha 辅助图分别硬件编码为 HEVC，再由 [alpha.rs](../crates/imag2-adapters/src/hardware/alpha.rs) 写成双 item HEIF。AVIF 保留 Alpha 的硬件输出按用户决策不实现，也不做“主图硬件 + Alpha 软件单色”的混合路径；动作执行后无 Alpha 时仍可硬编 AVIF/HEIC，`flatten` 行为不变。软件编码路径保持原有边界；该能力从 v32 发布包起随包提供。

## v33 双图硬解（开发中）

本项目 canonical 双 item HEIC 现在可在 NVIDIA NVDEC 或 Intel oneVPL 上分别硬解主图与 Alpha 辅助图，支持 8/10 位。主图限定 limited BT.709；辅助图限定 full-range HEVC，取原始 Y 作为 Alpha，不经 YUV→RGB 或 limited-range 缩放。10 位 Alpha 转 RGBA8 采用截位并与独立 libheif 校准，避免按 0–1023 重新归一化造成 1 级差异。RGB8 与 Alpha 在主机接成 straight RGBA，编码和解码能力应分别理解：Alpha 编码仍有损，硬解与 libheif 相同不表示恢复原图 Alpha。

双图硬解仅接受本项目严格标记和校验的 canonical 布局；第三方任意 Alpha/辅助图布局仍拒绝，AVIF Alpha 仍不支持。显式 FFmpeg 的 Alpha 兼容分支继续 CPU libheif 回读，行为不变。这里也不承诺带 Alpha 的设备表面直通转码或全 GPU 像素操作。

[2048×1152 release 解码对照](../out/v33-alpha-large/decode-comparison-release.json)：使用 `cargo test --release`，报告记录 `build_profile=release`；后端 2 线程、2048 MiB，每个解码器预热 1 次，在本机热进程中测 3 轮并取中位数。计时含文件读取、受限提取及 CPU YUV/RGBA 转换，排除预检、探测、输出编码和输出验证。下表耗时和 CPU/硬解耗时比按 JSON 精确值计算后保留两位小数，报告保留原始精度。

| 厂商 | 位深 | 双图硬解 ms | CPU libheif ms | CPU/硬解耗时比 | RGB 最大差 | RGBA8 Alpha 最大差 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| NVIDIA | 8 | 55.30 | 69.82 | 1.26× | 1 | 0 |
| Intel | 8 | 38.04 | 71.64 | 1.88× | 1 | 0 |
| NVIDIA | 10 | 54.13 | 107.34 | 1.98× | 1 | 0 |
| Intel | 10 | 45.85 | 119.54 | 2.61× | 1 | 0 |

这四组 release 硬解均快于 CPU，仅证明本机此样本与上述计时范围的收益，不能推广为所有尺寸、图像或驱动的性能结论。[此前 debug 对照](../out/v33-alpha-large/decode-comparison.json)保留为历史：当时 Rust YUV/RGBA 转换处于未优化调试构建，硬解耗时 126.64–150.46 ms、CPU 67.59–113.52 ms，不用于发布性能判断，也不与 release 数值混算。v33 已通过本机格式、严格 Clippy、全工作区含 ignored 测试、release 双程序构建及 CLI 验收，尚未发布；以下 v29/v30 内容保留其原始取证与验收范围。

## 三层证据

1. [RGB 灰度代理矩阵](../out/v29-alpha-probe-verified/results.json)：NVIDIA/Intel × AVIF/HEIC × 8/10 位共 8 项通过。它把灰度复制成 RGB，经现有 4:2:0 通道往返；不能证明 Alpha 辅助图或单色编码能力。
2. [原生 Query/Init 报告](../out/v29-alpha-native-init.json)：NVIDIA 四项 `monoCap=0`，但设置 `NV_ENC_CONFIG.monoChromeEncoding=1` 后均 `initStatus=0`。Intel 四项 monochrome 请求均 Query=-3（unsupported）、Init=-15（invalid video param），相同 NV12/P010 的 4:2:0 对照全部 Query/Init/Get/Close=0，返回配置未被修正。Intel 结论仅覆盖当前 SDK、驱动与这组表面/参数，不泛化为所有 Intel 硬件永不支持单色。
3. [实际码流及独立解码报告](../out/v29-alpha-raw-checked/inspection.json)：NVIDIA 直接把 alpha 值送入全范围 Y 平面，UV 中性；FFmpeg `trace_headers` 读取序列头，软件解码后提取原始 Y，避免 RGB 转换的范围缩放。编码由原生 SDK 完成，FFmpeg 仅作离线检查工具。

| NVIDIA 请求 | 实际单色字段 | 全范围字段 | 字节 | 原生位深 MAE | 最大误差 |
| --- | --- | --- | ---: | ---: | ---: |
| AV1 8 位 | `mono_chrome=0` | `color_range=1` | 1768 | 0.001953125 | 1 |
| AV1 10 位 | `mono_chrome=0` | `color_range=1` | 1840 | 0.0671569824 | 2 |
| HEVC 8 位 | `chroma_format_idc=1` | `video_full_range_flag=1` | 2496 | 0 | 0 |
| HEVC 10 位 | `chroma_format_idc=1` | `video_full_range_flag=1` | 2490 | 0.0648071289 | 2 |

输入 512×320，含全透明、全不透明、逐码值渐变和 8 像素棋盘。8 位参考 0–255，10 位参考按 `v*4+v/64` 映射为 0–1023；表中误差单位分别是 8 位和 10 位码值，不可直接当作相同量纲比较。质量 90、P4、标准量化。HEVC 8 位在本样本上逐值相同，不意味着编码器支持无损；AV1 10 位的不透明区为 1022–1023，已经证明不能无条件承诺 alpha=1 精确保持。

## 决策

[AV1-AVIF v1.0 §4](https://aomediacodec.github.io/av1-avif/v1.0.0.html#auxiliary-images) 要求 Alpha 辅助 AV1 图像 `mono_chrome=1`。当前实测输出不满足，因此不能把中性 UV 的彩色码流封成合规 AVIF Alpha，也不能只改序列头的标志位：码流语法与编码数据依赖该字段。

后续用户决策：继续 HEIC Alpha 双图硬件编码生产接入；放弃 AVIF Alpha，也不开展“主图硬件 + Alpha 软件单色编码”混合方案。AVIF 的允许条件保持为动作执行后无 Alpha；`flatten` 等操作消除透明度后仍可硬件编码。以下规范证据给出 HEIC 接入约束；v30 已按这些约束完成生产 BMFF、HEIF 解析与 Alpha 回读接入。

## HEIC Alpha 规范证据与接入约束

证据层级：本轮读取了 AOMedia 规范仓库讨论中对 MIAF 条文的逐字引用、Nokia HEIF 技术说明和成熟 libheif 源码；没有读取 ISO/IEC 23008-12 或 ISO/IEC 23000-22 完整标准正文。因此这里记录可追溯的实现依据及其边界，不宣称完成 HEIF 全条款审计，也不宣称生成文件完整符合 MIAF。

- **4:2:0 可以承载 Alpha 的 Y 平面。** [AOMedia 规范讨论对 MIAF §7.3.5.2 的逐字引用](https://github.com/AOMediaCodec/av1-avif/issues/93#issuecomment-676534294)写明：优先单色，但不能单色时可使用含 luma/chroma 平面的彩色格式，例如 4:2:0 YCbCr；此时只有 luma 相关，MIAF renderer 应忽略 chroma。其中 `should ... if possible` 是单色建议，`shall ... luma plane and chroma planes` 与 `chroma planes shall be ignored` 是彩色承载约束。[另一处上游逐字引用](https://github.com/AOMediaCodec/av1-avif/issues/68#issuecomment-590951249)给出相同文本。这个依据支持 HEIC 辅助图的 4:2:0 Y 承载；AVIF 自身额外要求 `mono_chrome=1`，不能据此放宽 AVIF。
- **Alpha 使用全范围。** 同一 §7.3.5.2 引文规定 0 为全透明、最大码值为全不透明、样值除以最大码值为 Alpha 乘数。生产路径直接将 Alpha 写入 Y，8 位为 0–255、10 位为 0–1023；辅助 HEVC 的 VUI 应明确 `video_full_range_flag=1`，不能通过 RGB 转换或 limited-range 映射改变该语义。UV 可填中性值，但解码附加透明度时只取原始 Y，不做 YUV→RGB 或色彩传递函数转换。
- **采用通用 CICP Alpha 类型。** 接入采用 `auxC.aux_type=urn:mpeg:mpegB:cicp:systems:auxiliary:alpha`，使所选 Alpha 语义与上述 MIAF 引文一致；不以 HEVC 专用 URN 自动继承 MIAF 条款作为证明。此前兼容原型用的是 `urn:mpeg:hevc:2015:auxid:1`；v30 生产路径已经以通用 URN 输出并经独立 libheif 1.23.7 严格回读。选择该 URN 不等于满足 MIAF 的其他品牌、属性和编码档次约束，不能仅据此添加 `miaf` 合规声明。
- **保持真实的 item 描述。** `auxl` 从 Alpha 辅助 item 指向主图；辅助 item 标记 hidden，主图作为 `pitm`；两项各自关联实际码流的 `hvcC`、尺寸与位深属性。`pixi` 描述重建图像的分量，4:2:0 码流如实写三个分量及各自位深，不伪装为单色。[Nokia HEIF 技术说明](https://nokiatech.github.io/heif/technical.html)分别说明独立编码的 image item、hidden/auxiliary 角色及 `pixi` 的分量语义；上述 libheif 源码验证了 `auxl` 的关联方向。
- **首版采用 straight Alpha，不写 `prem`。** RGB 保持未预乘的值，`prem` 缺省表示未预乘；预乘语义需要从主图到 Alpha item 的反向 `prem` 引用，并且像素本身已预乘。[libheif 维护者对 MIAF 的说明](https://github.com/strukturag/libheif/issues/471#issuecomment-827627983)及该版本源码支持这一约定。不能只写引用而不匹配像素语义。
- **独立 item 与 HEVC 多层辅助码流分开处理。** HEVC 的 alpha-channel SEI 和 auxiliary-layer 机制不能替代 HEIF 的 `auxC`/`auxl` 关联，也不能把多层码流的约束直接套到两个独立 image item 上。上述 [libheif 维护者说明](https://github.com/strukturag/libheif/issues/471#issuecomment-827627983)称 HEIF 对 Alpha 描述 SEI 使用建议措辞，libheif 当时不发送它。此处仅把它记录为成熟上游的解释；未读到完整 ISO 条文，不能据此宣称所有 SEI 情形已核验。

接入验收仍需覆盖通用 URN、彩色透明边缘、动作后的 Alpha 状态和输出 RGBA；原生 Alpha 与参考的误差必须单独报告。以下实验只证明其明确列出的样本和读取器行为，读取成功不能替代规范符合性，也不能把有损 Alpha 宣称为端点或逐值无损。

## HEIC 双 item 兼容原型

[隔离封装脚本](../scripts/heic_alpha_mux_probe.py) 将既有 NVENC 主图和本轮全范围 HEVC alpha 码流组合为两个图像 item：`pitm=1`，隐藏辅助图 `item=2`，`auxl` 从 2 指向 1，`auxC=urn:mpeg:hevc:2015:auxid:1`。两项分别拥有 extent 和属性关联；alpha `hvcC` 参数集来自其原始码流，`pixi` 如实记录 4:2:0 的三个分量，没有伪装成单色。

[统一整数参考报告](../out/v29-heic-alpha-experiment/integer-reference-verified/report.json)中，libheif 1.23.7 / libde265 严格模式接受 8/10 位样本，主图 `has_alpha=true`，三种读回均零警告，主图的原生 Alpha 平面逐值等于直接解码辅助图所得 Y 平面。8 位与参考逐值相同，10 位原生 Alpha 最大误差 2、MAE 0.06480712890625，转 RGBA8 后 Alpha 最大误差 1；两项 HEIC 大小分别 5575 / 5451 B。

[三路对照](../out/v29-heic-alpha-experiment/integer-reference-comparison/comparison.json)确认 libheif Alpha、FFmpeg 原始 Y、直接 libde265 解码 Annex B 所得 Y 逐值相同，没有封装引入的差异。10 位纯色矩形端点准确，但全图棋盘等区域中，原本全透明的 41280 点有 320 点变为 1，原本全不透明的 41280 点有 39 点变为 1022；不能从纯色矩形推断全图端点精确。旧浮点参考报告保留为历史，后续使用统一整数参考报告。

这证明该 libheif 构建可以正确关联并读出这两个实验文件的透明度；尚未完成 HEIF 规范核验、其他读取器验证、任意 PNG/操作组合及生产集成。实验仅以固定合成灰度主图测试辅助关系，未验证彩色透明边缘或隐藏 RGB 的效果。

## v30 生产接入

- [alpha.rs](../crates/imag2-adapters/src/hardware/alpha.rs) 生成带私有规范前缀的双 item 容器：`pitm=1` 是主图，隐藏 `item=2` 是 Alpha，`auxl` 从 2 指向 1，`auxC` 使用通用 CICP Alpha 类型。两项分别有 `ispe`、`pixi`、`hvcC`；Alpha 为真实三分量 4:2:0，使用全范围 VUI。主图保持 limited，Alpha 不经 RGB 色彩转换或范围缩放。首版只写 straight Alpha，不写 `prem`。Exif/XMP 和主图 ICC 可继续按既有策略写出，独立回读验证。
- `heic.rs` 只把本项目严格标记的双 item 文件交给 `stream::extract` 之后的 Alpha 路径；`hevc.rs` 额外检查 Alpha 的 Main/Main10、4:2:0、全范围 VUI 和单个 IDR。输入、硬解和直接转码都不会静默丢掉 Alpha；第三方 HEIF 的辅助图仍被拒绝。`stream.rs` 保留原始主码流和 Alpha 码流字节，封装不修改编码数据。
- 产品和驱动探针均支持 NVIDIA NVENC 与 Intel oneVPL 的 8/10 位硬件 HEVC Alpha 编码。Alpha 采用独立的 `Q100` / standard 会话，主图仍按用户质量与档位编码；Alpha 是有损的，尤其 10 位全透明/全不透明端点也可能偏离码值 0/最大码值。报告明确列出原生位深 MAE、最大误差及端点误差，不宣称 Alpha 无损。2 个硬件会话、Alpha 输入副本、容器和回读预算均计入 `memory-budget`；任一编码、封装或验证失败不会留下目标半成品。
- 精确导出、快速预览和 HEIC 源输入的透明 RGBA 路径均复用规范回读。验证由 libheif/libde265 完整解码主图与 Alpha，解码结果必须 `has_alpha=true`、零警告、尺寸和位深一致；Alpha 与处理后的输入逐通道比较，规范在 8/10 位下分别使用 `v` 与 `4v+v/64` 整数参考，默认门槛为归一化最大误差不超过 4/255 且 MAE 不超过 0.5/255。公开的 Alpha 误差是编码结果，不作为原图无损声明。
- 生产容器带私有规范标记，未知、重复、方向错误、尺寸不符、循环引用、重叠 extent 和尾随数据均拒绝；所有传递给 libheif 的同一缓冲区在调用前再次校验规范布局并与预检结果比较，缩小检查与解码之间的文件替换窗口。AVIF 仍在动作执行后要求不透明；保留 Alpha 的源图没有 `flatten`/`extract_band` 时返回 `unsupported_format`。
- 本机正式 CLI 验收见 [results.json](../out/v30-heic-alpha-cli-verified/results.json)：512×320 彩色透明 PNG 经 NVIDIA/Intel × 8/10 位输出 4 个 HEIC，大小 9,445–14,698 B；RGBA8 Alpha 最大误差分别为 0、1、1、1，MAE 为 0、0.001953125、0.004425048828125、0.011016845703125（8 位码值），编码耗时 87–172 ms。集成回归 `heic_alpha` 4 项通过，覆盖两家厂商 × 8/10 位、低主图质量下独立 Alpha 质量、裁剪/旋转/翻转、PNG/HEIC 重输入、快速与精确预览、元数据/ICC 策略、AVIF 拒绝、`flatten` 保留、预算、取消与无覆盖提交。以上只针对本项目输出的受限布局；完整 ISO/MIAF 审计、其他读取器和任意 HDR/动画/第三方 Alpha 仍未承诺。

## 复跑

原生探针是 ignored 测试；必须在有相应驱动的 Windows x64 MSVC 环境运行。报告路径和 raw 目录使用新名称，文件通过 create-new 保护既有证据。

```powershell
$env:IMAG2_ALPHA_PROBE_REPORT='C:\absolute\new-init-report.json'
cargo test --offline -p imag2-adapters --lib alpha_monochrome_capability_probe -- --ignored --nocapture --test-threads=1
Remove-Item Env:IMAG2_ALPHA_PROBE_REPORT

$env:IMAG2_ALPHA_RAW_DIR='C:\absolute\new-raw-dir'
cargo test --offline -p imag2-adapters --lib alpha_monochrome_raw_probe -- --ignored --nocapture --test-threads=1
Remove-Item Env:IMAG2_ALPHA_RAW_DIR
python scripts/inspect_alpha_probe.py --ffmpeg C:\absolute\ffmpeg.exe --dir C:\absolute\new-raw-dir
```

HEIC 实验使用上述已保存的 v29 raw 和灰度代理夹具，另开一个全新子目录；既有目录会被拒绝，保护旧报告：

```powershell
python scripts/heic_alpha_mux_probe.py --out out/v29-heic-alpha-experiment/new-run
python scripts/heic_alpha_mux_probe.py --compare-existing --out out/v29-heic-alpha-experiment/new-comparison
```

正式 CLI 验收会创建新目录并拒绝覆盖已有证据：

```powershell
python scripts/heic_alpha_acceptance.py --exe target/debug/imag2.exe --out out/v30-heic-alpha-cli-new
```

Python 检查需要 numpy；RGB 代理脚本另外需要 Pillow。检查脚本核对必需字段、字段冲突与位深，保存码流哈希和检查器哈希，并对每个外部调用设置 30 秒超时。不设置上述环境变量时，初始化报告只打印，原始码流写入临时目录，不向既有证据目录写入。

验证：`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings` 与 `cargo test --offline --workspace --all-targets --quiet -- --include-ignored` 全部通过。全量运行包含新增两项驱动诊断和既有透明 PNG flatten 回归；诊断通过表示取证成功，不等于设备支持 Alpha。
