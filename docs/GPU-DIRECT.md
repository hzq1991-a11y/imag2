# NVIDIA SDK 与 Intel oneVPL 直连

2026-12-13，Windows x64 MSVC。默认 NVIDIA 路径直接加载系统驱动的 `nvcuda.dll`、`nvEncodeAPI64.dll`、`nvcuvid.dll`，不需要安装 CUDA Toolkit 或 FFmpeg。Intel 路径直接使用系统 `libvpl.dll`，仅筛选 Intel、D3D11、API 2.x 硬件实现。普通启动、组件状态查询和无关像素任务不加载这些库；首次相关任务才按格式、方向、位深独立探测，缓存成功或失败，修复环境后需重启。

## 使用

在项目根目录运行：

```powershell
.\target\debug\imag2.exe doctor --gpu
.\target\debug\imag2.exe run --workflow examples/intel-avif-10.json .\photos --output .\intel-avif --workers 1 --memory-mb 2048
.\target\debug\imag2.exe run --workflow examples/intel-decode.json .\intel-avif --output .\decoded --workers 1 --memory-mb 2048
```

Intel 预设：[AVIF 8 位](../examples/intel-avif.json)、[AVIF 10 位](../examples/intel-avif-10.json)、[HEIC 8 位](../examples/intel-heic.json)、[HEIC 10 位](../examples/intel-heic-10.json)、[硬解 PNG](../examples/intel-decode.json)。NVIDIA 预设继续有效。桌面输出后端下拉已加入 Intel，预设往返和两种预览有自动化验证，新增下拉的实际窗口点击尚未验收。

`backend=auto` 保持 NVIDIA 优先的既有路由，普通格式保持 jxl → vips → raster。`backend=intel` 明确选择 oneVPL，`backend=nvidia` 明确选择 NVIDIA。编码后端按目标格式选，解码器按源格式选。失败不会换厂商、工具或软件编码器。每个组件 `available` 只表示至少一项试跑成功，具体任务仍检查所需格式、位深和方向。

Windows x64 MSVC 上，未设置 `IMAG2_FFMPEG` 时 NVIDIA 使用直连 SDK；显式设置该变量则保留旧 FFmpeg 桥接，并以该绝对路径为权威，路径无效直接失败。Intel 不受这个变量影响。非 Windows x64 MSVC 的 NVIDIA 路径仍使用 FFmpeg，Intel 明确不可用。

## v18 量化扩展与硬件元数据

`quantization` 从 NVIDIA AV1 扩展到两厂商的 AVIF 与 HEIC。原生 NVIDIA 的 HEVC IQ 使用空间 AQ 4，IQ+ 使用 32×32 CTB 的 Delta QP 图；Intel HEVC 用 4×4 ROI 的 `MFX_ROI_MODE_QP_DELTA` 图（IQ/IQ+ 强度分别为 ±1/±2，只在归一化活动度 `|z|≥0.5` 的区域提交），Intel AV1 用 64×64 的七档分段量化（IQ/IQ+ 的 `AltQIndex` 步长为 2/4）。所有模式仍复用既有质量映射、P1/P4/P7、HQ 与显存直通；IQ 与 IQ+ 均关闭时域滤波。`IMAG2_FFMPEG` 下 `auto`/`nvidia` 拒绝非标准模式，显式 `intel` 不受影响。后端版本为 v10，报告中的量化核验字符串分别为 `IQ spatial AQ strength 4`、`IQ+ 64x64 delta QP map`、`IQ+ 32x32 delta QP map`、`IQ AV1 segmentation`、`IQ+ AV1 segmentation`、`IQ HEVC ROI`、`IQ+ HEVC ROI`。

硬件导出的 AVIF/HEIC 现在支持 `metadata=strip|preserve|remove_gps` 与 `color=unmanaged|preserve_icc|convert_srgb`（后两档独立）。写回由 [bmff.rs](../crates/imag2-adapters/src/hardware/bmff.rs) 重建规范 `meta` 前缀，把 EXIF/XMP 作为主图像项的 `cdsc` 附件、把 RGB ICC 写成 `colr` 的 `prof` 属性，并重新计算 `iloc` 偏移；写后由 `bmff::read` 严格解析并逐字节比较，同时执行独立完整解码与像素比对。`remove_gps` 复用有界 EXIF 编辑器，源存在 XMP/IPTC/Photoshop 时按策略拒绝；非本项目布局的 HEIF 源不允许保留元数据，只允许 Strip。硬件解码到 PNG/JPEG 时通过 `vips.execute_with_metadata` 应用同一策略；本项目输出的已带元数据/ICC 的 AVIF/HEIC 可直接再次导入，第三方 HEIC 的受限 RGB ICC 可用于 `preserve_icc`/`convert_srgb`。新增 `hardware_v18_quantization_metadata_matrix` 覆盖两厂商 × 两格式 × 三档量化 × 4 种位深/色度组合 ×（保留元数据+保留 ICC / Strip+sRGB）共 96 组，`bmff` 单元测试覆盖可选载荷往返与损坏拒绝。

## v17 原生 NVIDIA AV1 量化

`standard` 延续原有 CONSTQP。`iq` 开启空间 AQ，强度 4。`iq_plus` 单独启用 `NV_ENC_QP_MAP_DELTA`，不叠加 AQ。均保留 P1/P4/P7 和 HQ，IQ 两档关闭时域滤波。模式和位深分别缓存探测结果。SDK 没有当前 RC 配置的读取接口，探测以同一混合纹理图的标准码流为对照，要求输出不同并通过独立解码和色块检查。单张均匀图片仍可能得到全零偏移。

IQ+ 在目标 Y 平面按 8×8 计算 `n × sum(Y²) − sum(Y)²`。P010 右移 6 位取完整 10 位，标准差除以 4 换到 8 位单位。边缘小块只统计可见像素。每个 64×64 超块取各小块 `log(1 + 标准差)` 的均值。用全图超块均值和标准差归一化，分母下限 0.4，截断到 ±1.5 后乘 5 取整。较平坦块通常得到负偏移，纹理强的块通常得到正偏移。偏移图依光栅顺序每超块一字节，生命周期覆盖 EOS、同步锁定码流和编码器释放。

主机输入直接读取已打包的 YUV。显存直通使用[驱动 JIT 内核](../crates/imag2-adapters/native/variance_ptx.h)读取最终方向、裁剪和 pitch 下的亮度，只回传每个 8×8 块的一个 32 位统计量。两条路径共用后续偏移计算。每小块预算 8 B，每超块 5 B。IQ 两档选中直通后若驱动失败，任务报错。标准档保留第三方 HEIF 的既有回退。`cargo test --offline -p imag2-adapters --lib cuda_iq -- --ignored` 验证两种位深的整帧、裁剪、裁剪加旋转，包括非整块边缘，各档与主机重排参考逐字节一致。见 [画质对照](BENCHMARKS.md)。

## v16 高质量色度采样

在 AVIF、HEIC 硬编码输出中选择「色度采样 → 高质量 · 4:2:0」，或加载 [NVIDIA 10 位示例](../examples/nvidia-avif-hq.json)。默认 `cs420` 沿用原有路径。`cs420_hq` 生效于 RGB8 到 NV12/P010 的转换。直接传递 YUV 表面时保留原色度，报告注明 `no chroma resampling`。切换到「精确导出」才会模拟实际压缩。新选项需要 v16 及以后版本。

[标量实现](../crates/imag2-adapters/src/hardware/yuv/hq.rs) 对每个 2×2 像素块按 RGB 最大最小通道差赋予 1–1.6 的权重，求共享色度。用偏移平方近似光响应，按四个像素各自的亮度目标补偿，再执行一次有界牛顿修正，减轻 RGB 裁切造成的误差。这一近似仅用于局部补偿，保留原 ICC 策略、BT.709 矩阵、sRGB 传递标志及有限范围。4:2:0 仍会丢失部分细小彩色结构，建议保留原图。

参考 [NVIDIA NPP](https://docs.nvidia.com/cuda/npp/index.html.md) 的颜色格式转换接口、[Highway](https://github.com/google/highway/blob/783beece/hwy/ops/generic_ops-inl.h) 的交错通道处理和 [SharpYUV](https://raw.githubusercontent.com/webmproject/libwebp/main/sharpyuv/sharpyuv.h) 对上采样方式的说明。当前输入是主机内存中的 RGB8，直接在 CPU 分块处理并交给硬件编码器。复用已有 AVX2 读写，一次处理两行、每行八像素，非 AVX2 设备和行尾走标量。无新增动态库、整图中间缓存或 GPU 往返。[画质与速度数据](BENCHMARKS.md)。

## 实现和边界

- [原生 NVIDIA 模块](../crates/imag2-adapters/native/nvidia.cpp) 用 CUDA primary context、同步 NVENC 单关键帧和 CUVID parser/NVDEC 解码。每次调用独立持有资源并恢复调用线程原 CUDA 上下文；只加载所需方向的驱动 DLL。采用 nv-codec-headers **n13.1.15.0**，对应 Video Codec SDK 13.1.15，要求 NVIDIA 驱动 **610.0+**。
- [原生 Intel 模块](../crates/imag2-adapters/native/intel.cpp) 用 oneVPL 会话及运行时分配的 GPU surface；Map/Unmap 在主机侧复制，`EncodeFrameAsync`/`DecodeFrameAsync` 后同步并验证可见尺寸、位深、布局及编码实际参数。采用 libvpl **2.17.0** 头文件，本机 dispatcher **2.16.0.0**。不编译或重分发显卡驱动。两套头文件许可为 MIT，归档与 SHA-256 见[依赖锁](../third_party/dependencies.lock.json)。
- [像素转换](../crates/imag2-adapters/src/hardware/yuv.rs) 在 CPU 完成 RGB8 → NV12/P010、2×2 平均色度和解码后的 YUV → RGB8。编码统一 BT.709 limited，AVIF 解码兼容已验证的 BT.709/BT.601、full/limited。P010 为小端、高 10 位有效。v5 对大图按偶数行分带，含调用线程在内最多使用 `backend_threads` 个线程。小图和探测样本单线程执行。
- [码流与容器](../crates/imag2-adapters/src/hardware/stream.rs) 直接接 AV1 低开销 OBU 或 HEVC Annex B，校验序列头后由 Rust 写单图 AVIF/HEIC。AV1 去除 temporal delimiter/padding；HEVC 提取 VPS/SPS/PPS 和一个 IDR，移除 SEI。解码时从已复核的压缩数据恢复驱动所需的头。原生提取限制 512 MiB；Intel 的额外可写码流副本计入预算。
- 输出为 SDR、4:2:0，宽高为 256–8192 的偶数且受设备限制；AVIF 在动作执行后仍须不透明，HEIC 另外支持本项目的规范双 item 透明输出（彩色主图 + 独立全范围 HEVC Alpha，Alpha 有损且误差单独报告）。v18 起本项目输出的 AVIF/HEIC 支持 Strip/Preserve/RemoveGps（EXIF/XMP）与三种色彩策略（RGB ICC）；第三方 HEIF 源的普通元数据保留仍不支持，解析器支持其受限 RGB ICC。AVIF 输入布局限制见[AVIF 文档](GPU-AVIF.md)；HEIC 输入与透明支持范围见[HEIC 文档](GPU-HEIC.md)，手机网格、第三方附加图、增益图等未开放。
- AV1 质量映射为 `QP=1+2*(100-quality)`。NVIDIA HEVC 为 `1+round((100-quality)*50/99)`；Intel HEVC 的基准 QP 最低为 10，Main10 的 API 值再加 12 抵消运行时的位深校正。Fast/Balanced/Quality 对应 NVIDIA P1/P4/P7、Intel TargetUsage 7/4/1。相同 quality 不是相同码率或相同画质。
- 编码提交前仍由 libheif 独立整帧解码；HEIC 使用隔离的 libheif 1.23.7 + libde265 1.1.3。引擎继续源指纹复核、输出验证和无覆盖原子提交。快速预览跳过编码与读回，但 HEIF 源必须使用所选硬件解码器。精确预览执行真实导出并验证。
- SDK 调用为同步单帧，取消在转换行边界和调用前后响应。正在进行的驱动调用不能强制中断。oneVPL 的 busy 重试有界，SyncOperation 最多等待 30 s。NVIDIA 的同步驱动调用没有进程级硬超时。

## v6 显存转码与几何处理（2026-12-14）

继续使用已有工作流和 schema 2。源和输出均为受支持的单图 AVIF/HEIC、同位深、偶数宽高、nclx 1/13/1 limited、无显式色度位置时，以下操作可保持 NV12 或 P010。源格式的容器限制仍然有效。每步裁剪的 x、y、宽、高均须为偶数。

| 场景 | NVIDIA | Intel |
| --- | --- | --- |
| 整帧 | 直接将 NVDEC 映射注册给 NVENC | 在同一 oneVPL 会话内传递解码表面 |
| 连续对齐裁剪 | CUDA 内核 | 同设备 D3D11 `CopySubresourceRegion`，对齐区重复边缘 2×2 单元 |
| 旋转 90/180/270 度、水平或垂直翻转，可混合裁剪 | CUDA 内核 | 合成后仍有旋转或镜像时走 RGB8 |
| 缩放、调色、跨位深或非对齐裁剪 | RGB8 | RGB8 |

[Rust 坐标规划](../crates/imag2-adapters/src/hardware/yuv.rs) 将操作链合成为从输出到源的正交整数映射。原生层校验四角边界与色度相位。[CUDA PTX](../crates/imag2-adapters/native/geometry_ptx.h) 由驱动加载，分别移动 Y 样本与 UV 对，使用设备实际行距。变换只需一张目标表面。Intel 裁剪要求单切片、单 mip、同设备的 NV12/P010 纹理。两条路径均不向主机复制中间原始帧。压缩码流、容器和独立读回仍使用主机资源，几何操作会在显存内写入新表面，重编码仍有损。

报告 `verification.method` 含 `direct NV12` 或 `direct P010`，同时标出 `CUDA device memory` 或 `D3D11 device memory`。预检后实际提交的码流会重新解析。驱动失败不重试 RGB。取消在这次联合原生调用前后检查，驱动执行中不能中断。快速预览仍走 RGB8，精确预览跟随真实导出，后端版本 v6 使旧精确缓存失效。

### 几何转码实测

RTX 5060，Windows x64 dev，Q88 balanced，单 worker，后端 2 线程，2048 MiB。输入为 5K 实拍和 24MP 合成图的 NVIDIA 编码副本。裁剪原点 (18, 10)，宽减 32、高减 24，再顺时针旋转 90 度并垂直翻转。下表是 [v5 RGB8](../out/m5-v6/v5/results.json) → [v6 CUDA](../out/m5-v6/final/results.json) 三轮 `execute_ms` 中位数，包含封装和独立验证，排除预检、排队和提交。八组比值中位数 **2.73×**。此数据仅适用于本机这组带几何处理的任务。

| 方向 | 5K 8 位 | 24MP 8 位 | 5K 10 位 | 24MP 10 位 |
| --- | ---: | ---: | ---: | ---: |
| AVIF → HEIC | 887 → 387 | 1306 → 476 | 1393 → 511 | 2135 → 702 |
| HEIC → AVIF | 913 → 396 | 1359 → 521 | 1350 → 456 | 2109 → 653 |

[脚本](../scripts/gpu_geometry.py) 将首轮输出再次硬解，与输入的硬解 RGB8 经 Pillow 独立几何变换的结果比对。全图 PSNR 45.817–57.161 dB，逐通道 8×8 非重叠块 SSIM 0.977892–0.998345，全部达到这批样本的回归线 40 dB 和 0.97。与 v5 相比 PSNR 最多下降 0.101 dB，未做等码率对照。另有 10 组 8/10 位裁剪加旋转或翻转测试，以 CPU 独立重排解码后的原始 YUV 平面，再用相同 NVENC 参数编码，输出 AVIF 文件逐字节一致。

```powershell
python -B scripts/gpu_geometry.py out/geometry-old --baseline --exe out/m5-v6/imag2-v5.exe --rounds 3
python -B scripts/gpu_geometry.py out/geometry-new --rounds 3
```

[主动诊断](../out/m5-v6/roundtrip/doctor.json) 16 项独立编解码、8 组同格式整帧和几何联合探测通过。联合探测在 `doctor --gpu` 生成色块，分别测试整帧及裁剪（NVIDIA 再旋转），独立解码后检查位置和颜色。另有 [16 组无操作转码](../out/m5-v6/whole/results.json)、[16 份输出和 32 次跨厂商硬解](../out/m5-v6/roundtrip/results.json) 及 [Intel 贴边裁剪、并发与错误恢复测试](../out/m5-v6/intel-test/test.py)。fmt、严格 Clippy、双程序构建及全量离线 367 项通过，显式 FFmpeg 桥另跑 9 项通过。

### 驱动内缩放的探测（2026-12-14，未接入）

NVENC API 13.1 没有把输入分辨率与编码分辨率分开的缩放路径。把 `NV_ENC_PIC_PARAMS::inputWidth/inputHeight` 设成源尺寸、`encodeWidth/encodeHeight` 设成目标尺寸，并按源尺寸注册解码表面后，驱动按目标尺寸读取表面左上角：1024×576 编到 512×288 与 CPU Lanczos 的 PSNR 只有 **10.70 dB**，是裁剪而不是缩放；目标 410×230 在入口校验即被拒绝（源内边界检查按目标尺寸计算，属于预期行为）。

因此显存缩放必须自写重采样内核，不能靠编码器代劳。v6 继续把 `resize` 留在 RGB8/CPU 的 Lanczos 路径：只要任务里出现缩放，整条链就不进显存转码，画质口径不变。是否值得为缩放写一个 CUDA/VPP 重采样器、以及需要多高的画质门槛，留到后续任务单独评估。

## v7 Intel VPP 几何与第三方 HEIF 输入（2026-12-14）

Intel 的旋转与翻转从 RGB8 主机处理改为同一 oneVPL 会话内的 VPP：把解码 surface 的裁剪矩形、`mfxExtVPPRotation` 与 `mfxExtVPPMirroring` 合成后写入新建的输出 surface，再交给编码器。矩阵语义与 CUDA 内核一致：输出 (u, v) 取源 (x + u·xx + v·yx, y + u·xy + v·yy)。8 种正交变换 × 8/10 位在 NV12/P010 上与主机重排逐样本相等（16/16，无容差）。

VPP 的三个实现约束已写进 [intel.cpp](../crates/imag2-adapters/native/intel.cpp)：解码 surface 的 `FrameRateExtN/D` 必须非零，否则 Init 返回 -15；video memory 模式下 VPP 从 surface 自身的 `Info.Crop*` 取源矩形，不读 `mfxVideoParam`；`MFXVideoVPP_GetVideoParam` 回填 `kept = 2` 才能确认两个扩展缓冲没有被丢弃。镜像作用在旋转之后，8 个矩阵全部可表达，非法矩阵在入口显式拒绝。

| 场景 | v6 | v7 |
| --- | --- | --- |
| Intel 旋转 90/180/270 度、翻转 + 裁剪 | RGB8 主机 | VPP 显存 |
| NVIDIA 几何 | CUDA 内核 | 不变 |

`doctor --gpu` 的联合探测现在对两家厂商都做裁剪加旋转，Intel 走 VPP，四项 `same-codec device frame + geometry` 均为 passed。

### Intel 实测

同一批 5K 与 24MP 输入，Intel oneVPL 硬件编解码，Q88 balanced，单 worker，后端 2 线程，2048 MiB，8 组三轮 `execute_ms` 中位数。基线是 [v5 可执行文件](../out/m5-v6/imag2-v5.exe)（Intel 旋转当时走 RGB8），新路径报告 `direct NV12 orthogonal transform (D3D11 device memory, VPP geometry)`。

| 方向 | 5K 8 位 | 24MP 8 位 | 5K 10 位 | 24MP 10 位 |
| --- | ---: | ---: | ---: | ---: |
| AVIF → HEIC | 1378 → 379 | 1634 → 574 | 1693 → 406 | 2091 → 934 |
| HEIC → AVIF | 1189 → 384 | 1483 → 496 | 1558 → 592 | 2269 → 692 |

八组比值中位数 **3.04×**。画质回归线与 NVIDIA 相同（PSNR ≥ 40 dB、SSIM ≥ 0.97），实测 46.363–55.147 dB 与 0.979027–0.997541。数据在 [基线](../out/m5-v7/intel-baseline/results.json) 与 [v7](../out/m5-v7/intel-final/results.json)。

```powershell
python -B scripts/gpu_geometry.py out/m5-v7/intel-baseline --vendor intel --baseline --exe out/m5-v6/imag2-v5.exe --rounds 3
python -B scripts/gpu_geometry.py out/m5-v7/intel-final --vendor intel --rounds 3
python -B scripts/intel_geometry_summary.py
```

后端版本升到 v7：Intel 的几何输出从 RGB8 变成显存路径，旧精确预览缓存必须失效。第三方 HEIF 单图输入的解析范围见 [HEIF 输入](HEIF-INPUT.md)。

## v8 方向属性与驱动下限（2026-12-14）

容器里的 `irot`/`imir` 不再被拒绝：通用解析把属性按 `ipma` 关联顺序折成普通 `Rotate`/`Flip`，插进操作序列最前面，于是显存直连路径不需要第二套几何语义——CUDA 内核与 oneVPL VPP 照旧读同一份 `Region`，只是矩阵前面多了方向项。验证报告相应写成 `direct NV12/P010 container orientation and orthogonal transform`。

v9 的 `clap` 走同一条链：干净光圈在解析期就解成 `Crop`，`Region` 的起点因此多一次平移、宽高换成光圈尺寸，直连路径照旧由内核或 VPP 裁到该矩形；只有 `clap` 时报告仍写 `direct NV12/P010`，与旋转组合时写完整串。两家 8/10 位 5 组实测 45.67–52.03 dB，见 [HEIF 输入](HEIF-INPUT.md)。

由此带来的几何分工：`Layout.info` 始终是编码几何（`ispe`/`hvcC`/SPS 与设备解码缓冲），`Layout::display_info()` 是交换宽高后的显示几何，供 `256..8192` 偶数约束、用户操作合成、内存预估、报告与预览使用。libheif 回读置 `ignore_transforms`，避免方向被应用两次。

| 样本（512×384 libheif 写出，仅追加属性） | 后端 | RGB PSNR |
| --- | --- | ---: |
| `rot90` 8 位 | NVIDIA CUDA | 45.74 dB |
| `rot270+mirror-h` 8 位 | NVIDIA CUDA | 46.33 dB |
| `rot90` 10 位 | NVIDIA CUDA | 50.90 dB |
| `rot90` 8 位 | Intel VPP | 46.42 dB |
| `rot270+mirror-v` 10 位 | Intel VPP | 51.32 dB |

10 个变体与 pillow-heif/libheif 独立解码逐像素最大差 1。另一处驱动行为：NVDEC 在 192×144 以下直接 `cuvidCreateDecoder failed (status 1)`，与码流合法性无关（64×64、96×64、128×96、160×120 全部失败，192×144 起正常）。第三方文件遇到 `ProcessingFailed` 回退 libheif，自家输出仍把驱动失败当错误上抛，RGB 转码路径不会被驱动失败触发。

数据与脚本：[尺寸探测](../out/m5-v8/size_probe.py)、[变体比对](../out/m5-v8/compare.py)、[显存样本](../out/m5-v8/device_check.py)；解析范围见 [HEIF 输入](HEIF-INPUT.md)。

## v5 中间帧与硬件资源复用（历史基线）

直接选择现有预设即可。源和目标同位深、源宽高为偶数、nclx 1/13/1 limited、无显式色度位置、无操作或仅含偶数 x/y/宽/高的裁剪时，直接传递解码后的 NV12 或 P010。连续裁剪合成一次，在原主机缓冲内移动 Y 行和 UV 行。报告 `verification.method` 包含 `direct NV12` 或 `direct P010`，有裁剪时另标 `aligned crop`。10 位保留到编码器输入，重编码本身有损，仍有主机和显存之间的复制。

位深改变、奇数偏移、全范围、矩阵 6、缩放或调色等情况走 RGB8 操作图，显式 FFmpeg 桥保留原路径。快速预览仍按 RGB8 显示。解码前重新解析实际码流并复核色度位置，维持预算、线程限制和独立读回。后端版本升为 v5，使旧版精确预览缓存失效。

每个厂商保留至多一份空闲资源，由调用独占取用。NVIDIA 复用 GPU 0 的 primary context 引用，每帧独立创建编解码器并恢复调用线程上下文。Intel 复用 dispatcher 和硬件会话，每帧重新初始化编解码组件，同步后释放表面并检查组件 Close。调用失败丢弃该份资源。驱动在进程空闲时可能继续占用资源，正常 EXE 退出自动释放。独立编译成 DLL 时，宿主需在工作线程结束后、卸载前调用 `imag2_nv_release_idle()` 和 `imag2_vpl_release_idle()`。独立复核见 [CUDA 并发](../out/m5-cuda/context_test.py)、[CUDA 退出](../out/m5-cuda/exit_test.cpp) 和 [Intel 并发](../out/m5-yuv/vpl_check.py)。

### 大图转码对照（2026-12-13）

同一组 v4 NVIDIA 编码的 5K 与 24MP 素材，在两个厂商上做 AVIF ↔ HEIC。下表为 [v4](../out/m5-yuv/v4/results.json) → [v5](../out/m5-yuv/final/results.json) 的 `execute_ms` 三轮中位数。均为 Windows x64 **dev 未优化构建**，Q88 balanced，单 worker，后端 2 线程，2048 MiB。计入传输、封装和独立验证，不含预检探测、排队与提交。每组比值为 3.36–6.51×，16 个比值中位数 5.02×。结果仅适用于本机和该测试配置。

| 厂商与方向 | 5K 8 位 | 24MP 8 位 | 5K 10 位 | 24MP 10 位 |
| --- | ---: | ---: | ---: | ---: |
| NVIDIA AVIF → HEIC | 1279 → 345 | 1849 → 445 | 2377 → 511 | 3598 → 663 |
| NVIDIA HEIC → AVIF | 1325 → 394 | 1910 → 503 | 2353 → 484 | 3610 → 696 |
| Intel AVIF → HEIC | 1959 → 347 | 2613 → 466 | 3110 → 524 | 4359 → 1163 |
| Intel HEIC → AVIF | 2028 → 391 | 2693 → 473 | 3067 → 471 | 4238 → 1069 |

每组首轮输出再次硬解，以转码输入的解码 RGB8 为参考，RGB PSNR 变化 −0.152 至 +0.092 dB。此指标受 8 位显示量化影响。原始 P010 有效低位另有逐样本单测。[普通图往返](../out/m5-yuv/final-roundtrip/results.json) 中 16 组双厂商硬解 RGB 全等。复现用 [gpu_transcode.py](../scripts/gpu_transcode.py)，参数 `--corpus` 指向已有 `gpu_roundtrip.py` 输出。两个目标目录均须为新目录。

```powershell
python scripts/gpu_transcode.py out/compare-v4 --exe out/m5-yuv/imag2-v4.exe --rgb-baseline
python scripts/gpu_transcode.py out/compare-v5
```

## v4 本机验收基线

设备：RTX 5060 / 610.62；Intel Graphics / 32.0.101.8737；oneVPL dispatcher 2.16.0.0。正式 CLI [doctor 报告](../out/m5-direct-final/doctor.json) 的两个厂商 × 两种格式 × 两种位深 × 两个方向共 **16/16 verified**。

离线质量门：`cargo fmt --all --check`、`cargo clippy --offline --workspace --all-targets -- -D warnings`、CLI 与桌面构建通过；`cargo test --offline --workspace --all-targets -- --include-ignored --quiet` **330 passed / 0 failed / 0 ignored**（不重复计入隔离子进程）。显式 FFmpeg 桥接另外 **6/6** 应用测试通过。

应用测试包含 514×320 渐变、Unicode 路径、两种预览与缓存、跨格式转码、透明/奇数编码拒绝、内存预算、源保护、Pillow full-range BT.601 样本。原生测试另覆盖奇数 AV1 解码、并发、CUDA 上下文恢复、截断/多帧/错误尺寸位深/短缓冲区。它们的独立脚本在 `out/nv-direct/`、`out/vpl-tests/`；应用级证据以正式 CLI 和 Cargo 验收为准。

用[可复跑脚本](../scripts/gpu_roundtrip.py) 对真实 5120×2880 JXL 与合成 6000×4000 JPEG 验收。脚本重新生成同源 sRGB PNG，保存逐任务报告和源哈希，再以两个厂商分别硬解同一文件，比较 RGB 像素。命令：

```powershell
python scripts/gpu_roundtrip.py out/m5-direct-new
```

需要 Python、NumPy、Pillow，输出目录必须不存在，且需取消 `IMAG2_FFMPEG` 环境覆盖。最终[结果](../out/m5-direct-final/results.json)：16 份输出编码、32 次同厂商/跨厂商硬解全部通过；16 组跨厂商解码 RGB **逐字节一致**，源 SHA-256 未变。下表每格为 **文件字节 / RGB PSNR dB**，Q88 balanced：

| 编码路径 | 5K JXL | 24MP 合成 JPEG |
| --- | ---: | ---: |
| NVIDIA AVIF 8 | 299,614 / 45.821 | 143,500 / 48.107 |
| NVIDIA AVIF 10 | 493,217 / 47.333 | 171,747 / 50.446 |
| NVIDIA HEIC 8 | 2,649,815 / 48.149 | 356,802 / 49.538 |
| NVIDIA HEIC 10 | 2,317,386 / 49.967 | 363,691 / 52.598 |
| Intel AVIF 8 | 516,385 / 46.074 | 164,751 / 48.478 |
| Intel AVIF 10 | 889,102 / 47.879 | 207,855 / 50.841 |
| Intel HEIC 8 | 1,864,881 / 47.363 | 305,993 / 49.413 |
| Intel HEIC 10 | 1,670,557 / 49.022 | 329,719 / 52.095 |

正式报告中的编码执行 1.219–2.329 s、同厂商解码至 PNG 0.772–2.369 s，包含 CPU 处理、主机/GPU 复制及独立验证，不能当纯 GPU 吞吐。新的色度转换与旧 FFmpeg/swscale 不同，旧报告中的 PSNR/SSIM 仅保留为历史，不据此宣称本轮质量提升。新脚本计算全分辨率 RGB MSE/PSNR，尚未计算本轮 SSIM，也未做等码率或 CPU 性能对照。

后续仍需扩展第三方 HEIC 布局、桌面下拉点击验收、DXGI/oneVPL 完整设备与能力枚举、高位深 RGB 操作、GPU 缩放和 Intel 旋转翻转。
