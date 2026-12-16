# NVIDIA AVIF 硬件编解码与验收

> 当前默认已升级为 NVIDIA SDK 直连，并新增 Intel oneVPL。最新使用方式、16 项硬件能力和跨厂商大图验收见 [GPU-DIRECT](GPU-DIRECT.md)。本页下述性能和 PSNR/SSIM 为旧 FFmpeg 路径的历史记录；其色度转换与当前直连不同。

Windows x64，RTX 5060，驱动 610.62，FFmpeg `9.0.1-full_build-www.gyan.dev`，libvips 8.19.0。FFmpeg 由用户安装。`IMAG2_FFMPEG` 可指定绝对可执行文件路径，设置后不再搜索 PATH。未设置时仅从 PATH 的绝对目录搜索。使用 FFmpeg 编号 0 的 GPU，硬件会话失败时不回退到 CPU 编解码。更换外部工具或修复探测失败后请重启应用。

## v17/v18 量化

v17 支持 [IQ+ 10 位预设](../examples/nvidia-avif-iq-plus.json)，或将其中的 `quantization` 改为 `iq` 试用空间 AQ。删除这个字段即恢复标准量化。v18 把 `quantization` 扩展到 HEIC 和 Intel：选择 AVIF 或 HEIC，后端选自动、NVIDIA 或 Intel，并按原生硬编条件预检。NVIDIA 在 `IMAG2_FFMPEG` 兼容桥下只接受标准量化，显式 Intel 不受该变量影响。在桌面「输出」页的「量化」中切换，选择「精确导出」查看结果。照片样本平均受益，仪表盘改善很小，[测试结果](BENCHMARKS.md) 包含退步样本。

```powershell
.\target\release\imag2.exe run --workflow examples/nvidia-avif-iq-plus.json .\photos --output .\iqplus --report .\iqplus-report.json
```

`doctor --gpu` 检查标准能力。IQ 与 IQ+ 首次使用时按模式和位深单独试编码；报告 `verification.method` 含 `IQ spatial AQ strength 4`、`IQ+ 64x64 delta QP map`（NVIDIA AV1）或 `IQ+ 32x32 delta QP map`（NVIDIA HEVC），Intel 另标 `IQ AV1 segmentation`、`IQ+ AV1 segmentation`、`IQ HEVC ROI` 或 `IQ+ HEVC ROI`。直通 YUV 也会应用量化，见 [实现与故障处理](GPU-DIRECT.md)。

## 使用

```powershell
.\target\debug\imag2.exe doctor --gpu
.\target\debug\imag2.exe run --workflow examples/nvidia-avif-10.json .\photos --output .\avif-out --memory-mb 2048 --workers 1
.\target\debug\imag2.exe run --workflow examples/nvidia-decode.json .\avif-out --output .\png-out --memory-mb 2048 --workers 1
```

桌面可加载 [8 位硬编预设](../examples/nvidia-avif.json)、[10 位硬编预设](../examples/nvidia-avif-10.json) 或 [硬解预设](../examples/nvidia-decode.json)，也可在输出页选择「AVIF · NVIDIA 硬编码」和编码位深，默认 8 位。普通格式到普通格式仍按 `jxl → vips → raster` 选择。`auto` 和 `nvidia` 可选择 AVIF 专用后端。硬解可输出 PNG/JPEG/WebP/TIFF。AVIF → AVIF 分别检查源位深的解码能力和目标位深的编码能力。

**精度边界**　10 位 AVIF 采用 P010 编码输入。颜色管理、像素操作、预览和普通格式输出仍走 8 位处理链。10 位 AVIF 解码后转为 RGB8，重编码会损失精度。此路径仅适用于 SDR，不提供 HDR 或高位深无损往返。

## 能力与限制

- `doctor --gpu` 实测 8 位、10 位各自的 NVENC 和 NVDEC，共四次独立试跑。本机四项均为 `verified`。`available` 表示其中至少一项已验证，具体能力见 `detail`。普通启动不探测，任务按需触发并缓存。编码探测由 libheif 独立读回红蓝色块。解码探测使用固定的 [8 位夹具](../crates/imag2-adapters/src/hardware/red-blue.avif) 和 [10 位夹具](../crates/imag2-adapters/src/hardware/red-blue-10.avif)，无需同时具备编码能力。
- 编码目前只接受不透明单帧，可选 `quantization=standard|iq|iq_plus`，色度可选 `cs420` 或 `cs420_hq`，输出宽高均为 256–8192 的偶数，具体上限还受设备限制。源文件可以是透明 PNG：先用 libvips `flatten` 把 Alpha 合并到指定背景（或 `extract_band` 去掉 Alpha），硬件编码器只接收处理后的 RGB8 帧；最终仍含 Alpha 会在编码前拒绝，不会静默丢弃。保留 Alpha 的硬件输出按用户决策不实现，也不开展“硬件主图 + 软件单色 Alpha”的混合路径；需要保留透明度的 AVIF 使用软件编码。v29 实测本机 NVENC 接受单色参数但实际 AV1 仍为 `mono_chrome=0`，Intel NV12/P010 的单色请求被拒绝，因此当前组合未通过 AVIF Alpha 的单色规范门槛。详见 [Alpha 实测与决策](GPU-ALPHA.md)。速度 Fast/Balanced/Quality 对应 NVENC P1/P4/P7。质量 1–100 映射到 `QP = 1 + 2 × (100 − quality)`，始终有损。尺寸小于 256 时不隐式放大或加边。
- v18 硬件输出支持 `metadata=strip|preserve|remove_gps` 与 `color=unmanaged|preserve_icc|convert_srgb`。`preserve` 保留本项目布局可承载的 EXIF/XMP，`remove_gps` 复用有界 EXIF 删除；含 XMP/IPTC/Photoshop 时不安全删除并拒绝。`preserve_icc` 逐字节核验 RGB ICC；`convert_srgb` 先用 libvips/LCMS 转 sRGB，`unmanaged` 将样本视为 sRGB。仍有颜色的样本写出 BT.709 原色、sRGB 传递函数和 BT.709 矩阵，有限范围（nclx 1/13/1 limited）；元数据与 ICC 独立。JPEG/PNG/WebP/TIFF/JXL 的解码和像素操作仍在 CPU。
- 硬解接受本项目规范单图布局（含 v18 写出的 Exif/XMP 附件与 RGB `colr` ICC），也接受第三方受限单个 `av01` 图像项，含可选的单个空 temporal delimiter。交叉检查 `ispe`、`pixi`、`av1C`、`nclx`、AV1 序列头与单帧 OBU 边界。第三方 AVIF 带 ICC 或额外属性仍不支持。接受明确标记的 1/13/1 和 1/13/6，全范围或有限范围，按对应的 BT.709 或 BT.601 矩阵转换。拒绝声明冲突、Alpha、HDR、图集、序列、容器旋转/镜像/裁剪或额外项目。其他合法 AVIF 布局仍可能不兼容。NVDEC 解码后逐维校验可见尺寸和 RGB 字节数。GPU 对齐余量不占用可见像素限制。
- v20 额外接受无附件单图的 `nclx 2/2/2`。AV1 序列必须也为 2/2/2 或省略颜色描述，且范围一致。对照随包 libheif 后，RGB 转换采用 BT.601 矩阵并按 sRGB 显示。报告标明该假设，保留原范围，禁止直通。这不适用于缺少 `nclx`、只缺部分色彩参数或 HDR 的输入。新编码仍须为 1/13/1 limited。
- FFmpeg 通过受限协议和临时文件传递 RGB，不使用 shell 或命名管道。子进程超时 30 s，执行中取消会终止并回收子进程。预检和首次 256×256 能力探测为独立同步步骤。NVENC 输出在暂存路径检查位深、尺寸和限定颜色，再由 libvips/libheif 全像素读回，并对写回的 EXIF/XMP/ICC 做字节核验。10 位回读先检查 `bits-per-sample=10` 和 RGB16 布局。引擎复核源指纹后无覆盖提交。普通输出沿用原像素验证。快速预览不编码，硬解 AVIF 源仍用临时 RGB 传输。精确预览实际编码、验证和解码显示。

## 实机记录（2026-12-13）

| 输入 | AVIF 位深 | 编码执行 | 解码至 PNG 执行 | AVIF 体积 |
| --- | ---: | ---: | ---: | ---: |
| 真实 5120×2880 JXL | 8 | 989 ms | 487 ms | 396,067 B |
| 合成 6000×4000 JPEG | 8 | 1055 ms | 540 ms | 172,923 B |
| 真实 5120×2880 JXL | 10 | 1206 ms | 890 ms | 984,587 B |
| 合成 6000×4000 JPEG | 10 | 1295 ms | 825 ms | 237,776 B |

8 位数据来自首版 [编码报告](../out/m5-gpu/final-encode.json) 和 [解码报告](../out/m5-gpu/final-decode.json)。10 位数据来自 v2 [编码报告](../out/m5-gpu10/encode.json) 和 [解码报告](../out/m5-gpu10/decode.json)。另测 [5K 10 位转 8 位](../out/m5-gpu10/to8.json)，执行 1133 ms，独立 `vipsheader` 确认 5120×2880、8 位、1/13/1 limited。源 SHA-256 复核一致。调度使用 2048 MiB、1 文件 worker，峰值为调度预留。表中 `execute_ms` 包含像素处理、文件传输和验证，两轮实测环境负载不同，不能据此推断 GPU 吞吐或相对 CPU 的加速比。CUVID 会把 6000 行宽对齐到 6016，解码表面限额纳入有限对齐余量，输出仍须严格为 6000×4000。

[硬件集成测试](../crates/imag2-app/tests/nvidia_avif.rs) 使用 514×320 渐变图验证非对齐宽度、Unicode 路径、两种预览和缓存、真实位深、失败隔离、内存拒绝及源不变。Q88 下 8 位输出 2950 B，RGB PSNR 41.18 dB，10 位输出 2773 B，RGB PSNR 41.85 dB。门槛 >35 dB 只针对这份图。另用 Pillow 12.3.0 生成 [第三方样本](../crates/imag2-adapters/src/hardware/pillow.avif)，256×256 左红右蓝，质量 90，4:2:0，1/13/6 full。NVDEC 两处色块中心的每通道误差均 ≤4。仅篡改容器范围的副本在预检阶段被拒绝，未创建输出。

```powershell
cargo test --offline -p imag2-adapters --lib hardware
cargo test --offline -p imag2-app --test nvidia_avif -- --include-ignored --nocapture --test-threads=1
```

### 大图往返画质

用 [sRGB PNG 预设](../examples/srgb-png.json) 从同一批源文件导出无损参考图，见 [参考报告](../out/m5-gpu10/reference.json)。将参考 PNG 与实际 NVDEC 导出的 PNG 各自转成 `gbrp`，用 FFmpeg `psnr` 的 `psnr_avg` 和 `ssim` 的 `All` 比较全分辨率 RGB8。下表数值链接至单帧原始统计。

| Q88 输入 | 8 位 PSNR (dB) | 10 位 PSNR (dB) | 8 位 SSIM | 10 位 SSIM |
| --- | ---: | ---: | ---: | ---: |
| 5K JXL | [40.36](../out/m5-gpu10/03439_sunsetofthegods_5120x2880-8-psnr.log) | [41.22](../out/m5-gpu10/03439_sunsetofthegods_5120x2880-10-psnr.log) | [0.978652](../out/m5-gpu10/03439_sunsetofthegods_5120x2880-8-ssim.log) | [0.981318](../out/m5-gpu10/03439_sunsetofthegods_5120x2880-10-ssim.log) |
| 合成 24MP JPEG | [39.67](../out/m5-gpu10/image-00-00-8-psnr.log) | [40.64](../out/m5-gpu10/image-00-00-10-psnr.log) | [0.982103](../out/m5-gpu10/image-00-00-8-ssim.log) | [0.981851](../out/m5-gpu10/image-00-00-10-ssim.log) |

两张图的 10 位文件分别为 8 位的 2.49 倍和 1.38 倍。PSNR 均上升，合成图 SSIM 略降。这两份样本只能说明同质量参数下的表现。等码率对比和更大样本的 SSIM 门槛仍待验证。

此前 FFmpeg QSV 未找到 0x8086 适配器的结果已被当前 oneVPL 实机验收取代；Intel 和 NVIDIA SDK 直连均已完成受限 AVIF/HEIC 8/10 位路径。完整设备选择、零拷贝、独立 CPU 吞吐对照和桌面新控件点击验收仍待完成。
