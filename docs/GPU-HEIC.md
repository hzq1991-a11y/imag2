# NVIDIA / Intel HEIC 编解码与验收

> 当前默认已升级为 NVIDIA SDK 直连，并新增 Intel oneVPL。最新实现与硬件能力、跨厂商大图验收见 [GPU-DIRECT](GPU-DIRECT.md)。v33 的规范双 item Alpha 硬解见下节；本页后半性能和 PSNR/SSIM 保留为旧 FFmpeg 路径历史记录，输入布局限制继续适用。

## v33 规范双 item Alpha 硬解（开发中）

本项目 canonical 双 item 透明 HEIC 的 8/10 位主图与辅助图可分别由 NVDEC 或 oneVPL 硬解。主图使用 limited BT.709；辅助图为 full-range HEVC，直接取 Y 接回 straight Alpha，10 位到 RGBA8 的截位与独立 libheif 校准一致。只接受本项目严格标记和验证的双 item 布局，第三方任意 Alpha、辅助图、多图和增益图仍拒绝；AVIF Alpha 仍不支持。显式 `IMAG2_FFMPEG` 的 Alpha 兼容路径继续 CPU 回读，行为不变。

[2048×1152 release 三轮对照](../out/v33-alpha-large/decode-comparison-release.json)使用 `cargo test --release`，报告记录 `build_profile=release`；后端 2 线程、2048 MiB，每个解码器预热 1 次，在本机热进程中测量。两厂商 × 8/10 位共四组 RGBA8 Alpha 与独立 libheif 逐字节相同，RGB 最大差 1。硬解中位数 38.04–55.30 ms，CPU 69.82–119.54 ms，各组 CPU/硬解耗时比 1.26–2.61，仅限本机此样本。计时含文件读取、双图提取和 CPU YUV/RGBA 转换，排除预检、探测、输出编码及验证；带 Alpha 的显存直通路径仍不在此能力内。[旧 debug 报告](../out/v33-alpha-large/decode-comparison.json)中的 Rust 转换未优化，保留为历史，不代表发布性能。v33 已通过本机格式、严格 Clippy、全工作区含 ignored 测试、release 双程序构建及 CLI 验收，尚未发布；完整表格见 [Alpha 说明](GPU-ALPHA.md)。

## 历史 FFmpeg 路径基线

2026-12-13，Windows x64，RTX 5060，驱动 610.62，FFmpeg `9.0.1-full_build-www.gyan.dev`。`doctor --gpu` 同一进程中 [AVIF](GPU-AVIF.md) 与 HEIC 的 8/10 位硬编和硬解共八项均为 `verified`。每个组件的 `available` 表示至少一项通过，具体方向和位深见 `detail`。普通启动不试跑，首次任务按需探测。更换 FFmpeg 或验证库后需重启。

## 使用

在项目根目录执行以下命令。桌面可直接加载 [8 位](../examples/nvidia-heic.json)、[10 位](../examples/nvidia-heic-10.json) 和 [解码到 PNG](../examples/nvidia-decode.json) 三份预设。

```powershell
.\target\debug\imag2.exe doctor --gpu
.\target\debug\imag2.exe run --workflow examples/nvidia-heic-10.json .\photos --output .\heic-out --workers 1 --memory-mb 2048
.\target\debug\imag2.exe run --workflow examples/nvidia-decode.json .\heic-out --output .\png-out --workers 1 --memory-mb 2048
```

- 使用 FFmpeg 的 GPU 0。可用 `IMAG2_FFMPEG` 指定绝对路径。`auto` 或 `nvidia` 进行硬编时按目标格式选后端，解码器由源格式决定。硬件不可用会报错。普通硬解输出支持 JPEG、PNG、WebP 无损和 TIFF。快速预览跳过编码，精确预览实际导出、验证再显示。
- 输出单帧 SDR；HEIC 保留透明度的支持方式与本项目规范双 item 容器相关：主图仍是硬件 HEVC 彩色图，隐藏辅助图是独立硬件 HEVC Alpha，全范围 4:2:0 Y 承载直通 Alpha（8 位 0–255，10 位按 `4v+v/64`），由 [alpha.rs](../crates/imag2-adapters/src/hardware/alpha.rs) 用 `pitm`、隐藏 item、`auxC` 通用 CICP 类型、`auxl`、两项 `ispe`/`pixi`/`hvcC` 封装。Alpha 为独立的 Q100/standard 硬件会话，输出有损；默认按规范误差报告，不保证端点逐值无损。`metadata=strip|preserve|remove_gps` 与 `color=unmanaged|preserve_icc|convert_srgb` 仍按策略作用于主图和允许的附件。透明 PNG 也可继续用 `flatten`/`extract_band` 消除 Alpha 后走既有不透明路径；动作执行后仍含 Alpha 的 AVIF 明确拒绝，HEIC 则走双图路径。详见 [Alpha 实测与生产接入](GPU-ALPHA.md)。输出宽高须为 256–8192 的偶数，具体上限受设备约束。编码支持 `quantization=standard|iq|iq_plus`（原生 NVIDIA 或 Intel；`IMAG2_FFMPEG` 兼容桥只支持标准），`chroma=cs420` 或 `cs420_hq`，`bit_depth=8` 或 `10`。10 位走 P010，RGB 操作和显示仍为 8 位。速度 fast/balanced/quality 对应 P1/P4/P7。主图 HEVC 使用 `QP = 1 + round((100 − quality) × 50 / 99)`，Q88 对应 QP 7，始终有损。IQ/IQ+ 的 NVIDIA 为 AQ4 / 32×32 Delta QP，Intel 为 4×4 ROI Delta QP。
- **输入支持本项目的规范单图或双 item（透明）HEIC，也支持[通用解析](HEIF-INPUT.md)接受的第三方单图 HEIC/HEIF**，上限 512 MiB 且遵守调度限制。第三方文件需单个本地 `hvc1` 图像项、Main/Main 10、显式 nclx、偶数宽高和单 IDR 切片；方向、镜像与整像素干净光圈已支持。自己的输出可保留 EXIF/XMP 与 RGB ICC；第三方文件的普通元数据保留仍不支持（可选 Strip），其受限 RGB ICC 可用于 `preserve_icc` 或 `convert_srgb`。手机网格、多图、第三方辅助图、增益图与 HDR 等布局仍拒绝并说明原因；本项目输出双图的严格规范标记才进入 Alpha 读取与预览路径。

## 实现与验证

当前 FFmpeg 没有 HEIC muxer。[编码桥](../crates/imag2-adapters/src/hardware/codec.rs) 调用 `hevc_nvenc` 写私有单帧 MP4。[封装器](../crates/imag2-adapters/src/hardware/heic.rs) 核对单样本表和长度，提取 `hvcC`，移除 SEI，写出主图项、`ispe`、`pixi`、`colr` 和长度前缀 IDR。[参数集检查](../crates/imag2-adapters/src/hardware/hevc.rs) 核对 VPS/SPS/PPS、裁剪后尺寸、位深和颜色。输入硬解固定 `hevc_cuvid`，检查实际可见宽高和 RGB 字节数。FFmpeg 子进程超时 30 秒，执行中可取消。

[独立读回](../crates/imag2-adapters/src/hardware/readback.rs) 通过 [libheif 1.23.7 与 libde265 1.1.3](../third_party/README.md) 对暂存 HEIC 严格解码，检查源位深、解码警告、实际 RGB8 平面与行跨度。v18 写回后还会读取规范容器并逐字节核对 EXIF/XMP/ICC。引擎复核源文件后无覆盖提交。将 `IMAG2_HEIF_DLL` 指向缺失的绝对路径时，两项 HEIC 编码探测明确失败，HEIC 两项硬解和 AVIF 四项均通过。重建脚本的上游样图只验证独立库自身，应用硬解范围以本页输入限制为准。

## 实测

Q88，balanced，单 worker，2048 MiB。耗时取报告 `execute_ms`，含像素处理、传输和验证。两张源图的 SHA-256 在任务前后相同。使用 [同源 sRGB PNG](../out/m5-gpu10/reference.json) 与实际硬解 PNG，均转为 FFmpeg `gbrp`，按全尺寸 RGB8 计算 `psnr_avg` 与 `All`。

| 输入 | 位深 | 编码 ms | 解码到 PNG ms | HEIC 字节 | PSNR dB | SSIM |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 5120×2880 JXL | 8 | [1152](../out/m5-heic/encode8.json) | [584](../out/m5-heic/decode8.json) | 2,932,352 | [40.55](../out/m5-heic/03439_sunsetofthegods_5120x2880-8-psnr.log) | [0.985914](../out/m5-heic/03439_sunsetofthegods_5120x2880-8-ssim.log) |
| 5120×2880 JXL | 10 | [1306](../out/m5-heic/encode10.json) | [566](../out/m5-heic/decode10.json) | 2,538,976 | [41.54](../out/m5-heic/03439_sunsetofthegods_5120x2880-10-psnr.log) | [0.986682](../out/m5-heic/03439_sunsetofthegods_5120x2880-10-ssim.log) |
| 6000×4000 合成 JPEG | 8 | [948](../out/m5-heic/encode8.json) | [446](../out/m5-heic/decode8.json) | 446,335 | [39.66](../out/m5-heic/image-00-00-8-psnr.log) | [0.984200](../out/m5-heic/image-00-00-8-ssim.log) |
| 6000×4000 合成 JPEG | 10 | [1168](../out/m5-heic/encode10.json) | [505](../out/m5-heic/decode10.json) | 420,710 | [40.69](../out/m5-heic/image-00-00-10-psnr.log) | [0.984219](../out/m5-heic/image-00-00-10-ssim.log) |

这两张图的 10 位文件均较小且 PSNR 提高约 1 dB。样本有限，尚未做等码率或 CPU 吞吐对比。[硬件集成测试](../crates/imag2-app/tests/nvidia_avif.rs) 另验 514×320 渐变图的 8 位 40.90 dB、10 位 41.72 dB，均通过这张图的 35 dB 门槛。测试覆盖同服务 `.HEIF` 10 位 → AVIF 8 位 → HEIC 10 位、预览及缓存、Unicode 路径、预算拒绝、奇数尺寸与透明输入隔离。桌面表单已做无窗口测试，实际控件点击仍待验收。
