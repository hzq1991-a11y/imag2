# HEIF 输入

v7 起，imag2 除了读自家写出的 HEIC，也能读第三方单图 HEIF/HEIC（libheif、`heif-enc`、手机单图导出的常见布局）。网格（grid）、多图与辅助图仍然拒绝，并且都会给出具体原因。

v8 补上方向属性 `irot`/`imir`：真实相机与手机文件几乎都带其中之一，此前一律拒绝。v9 补上干净光圈 `clap`（`docs/HEIF-INPUT.md` 下文“方向与干净光圈”），于是 `ipma` 里的三种变换属性都能解析。v18 在保留 nclx 的前提下解析 `colr` 的 RGB ICC（`prof`/`rICC`），供硬件输出保留或转 sRGB。

## 两条解析路径

| 来源 | 路径 | 行为 |
| --- | --- | --- |
| imag2 自己写出的 HEIC | 严格解析（`hardware/heic.rs`） | 逐字节复核 `moov/trak/mdia/minf/stbl` 单样本布局、`stsd` 字段与 `colr`，与 v6 完全一致 |
| 第三方 HEIF | 通用解析（`hardware/heif.rs`） | 读 ISOBMFF 条目与属性，只在满足下列约束时放行 |

严格解析失败后才会尝试通用解析，自家文件的校验强度没有放宽；`codec::verify` 的读回检查保持不变。

## 通用解析接受的布局

- `ftyp` 品牌属于 `heic`、`heix`、`heim`、`heis`、`hevc`、`hevx`、`mif1`、`msf1`，或在 compatible brands 里出现其中之一。
- `meta` 版本 0，`hdlr` 处理器为 `pict`。
- `pitm`（v0/v1）指明主条目；`iinf`（v0/v1）里的 `infe`（v2/v3）声明条目类型。
- `iloc`（v0/1/2）使用 32 或 64 位偏移与长度、construction method 0，数据区间落在某个 `mdat` 内。
- `iprp`/`ipco` 与 `ipma`（v0/v1）关联属性：`ispe` 尺寸、`colr` 的 nclx、`hvcC`、可选的 `pixi`、可选的 `irot`/`imir`/`clap`，以及可选的 RGB `colr` `prof`/`rICC` ICC。
- 主条目必须是**单个 `hvc1`**，HEVC 4:2:0，8 或 10 位，`lengthSizeMinusOne = 3`，SPS 与 `ispe`/`hvcC` 尺寸和位深互相一致。
- nclx 要求原色 1（BT.709）、传递 13（sRGB）、矩阵 1 或 6；limited 与 full range 都接受，range 按矩阵与范围求解码。
- 解析器只提取主图像的受限 RGB ICC；第三方文件的 EXIF/XMP 不作为输入元数据保留，硬件输出对第三方源的非 Strip 元数据策略返回 `unsupported_policy`。
- 宽高 2–8192 且为偶数，像素总数受调度上限约束。

## 方向与干净光圈

`irot` 的 90° 逆时针步数（0–3）、`imir` 的轴（0 垂直、1 水平）与 `clap` 的矩形都按 `ipma` 里声明的**关联顺序**作用，与 libheif 的 `box.cc` 一致：先出现的属性先作用，每个属性作用在前一个属性产生的画面上。属性重复出现即报格式错误，不猜。

`clap` 的八个 32 位字段是宽/高的分子分母与两个偏移的分子分母；偏移相对画布中心，所以矩形是 `left = (width - aperture_width) / 2 + horizOff`、`top` 同理。两种顺序确实不同：`irot` 之后再 `clap` 裁的是转过的画面，`clap` 之后再 `irot` 裁的是码流画面，同一组数字落在不同像素上（见下方 v9 实测）。

三件事都不改变码流，只改变显示几何，因此解析器给布局留两份尺寸：

- **编码几何**：`ispe`、`hvcC`、SPS 与设备解码缓冲区用的宽高，永远是码流里的那个。
- **显示几何**（`Layout::display_info()`）：按关联顺序把 `Rotate`/`Flip`/`Crop` 折过一遍的结果，用于 `256..8192` 偶数约束、用户操作、预估、报告与预览。

处理管线里这些属性被展开成普通操作（`Rotate` 90/180/270、`Flip`、`Crop`）插在最前面，所以纯 CPU 路径与显存直连路径用的是同一份操作序列，不存在两套语义。显存几何转码命中时，验证报告会写成 `direct NV12/P010 container orientation and orthogonal transform`，由 CUDA 内核或 oneVPL 的 VPP 直接完成；只有 `clap` 时报告仍写 `direct NV12/P010`，裁剪由同一份 `Region` 表达。

解码本身仍拿编码尺寸：libheif 读回时置 `ignore_transforms`，避免把属性应用两次。这条对 `clap` 同样成立：CPU 回退得到的是完整码流画面，裁剪由我们自己的操作序列做一次。

**只有整像素光圈才接受。** libheif 会把落在半像素上的光圈四舍五入（实测 255.5 → 256 宽；`horizOff` 为 1/2 时左边界取 128 而不是 128.5），我们改为明确拒绝，因为两个读取器对“这个文件描述哪些像素”会给出不同答案。拒绝条件：分子不能被分母整除（`unsupported`，消息含 fractional）、分母 ≤ 0、光圈宽高不在 2..8192、`(width - aperture_width)` 或 `(height - aperture_height)` 为奇数（圆心不在像素边界）、矩形越界（`source_unreadable`）。

## 解码与回退

满足硬件解码假设（单帧、单 IDR、单一切片）的文件直接走 NVDEC 或 oneVPL；超出这些假设的第三方文件回退到 libheif CPU 解码，再进入 RGB8 处理。两条路都会做独立的 libvips/libheif 读回复核。

驱动自己还有最小帧尺寸：实测 NVDEC 在 192×144 以下直接 `cuvidCreateDecoder failed`，与码流是否合法无关。通用解析得到的文件遇到这类驱动拒绝时改由 libheif 解码（仍报 `nvidia-heic` 后端、方法串写 `libheif CPU HEVC`），失败的驱动调用不会落到 RGB 转码上；自家写出的文件依旧把驱动失败当错误上报，不静默降级。

显存几何转码仍要求 nclx 1/13/1 limited，因此矩阵 6 或 full range 的第三方文件只走 CPU 路径。

## 暂不支持

| 布局 | 结果 |
| --- | --- |
| grid（`grid` 主条目或 `dimg` 派生） | `unsupported_format`，消息含 grid 与块数 |
| 多张顶层图（例如 libheif 的 `example.heic`） | 拒绝，消息给出顶层图数量 |
| alpha/深度等 `auxl` 辅助图 | 拒绝 |
| ICC-only 色彩（无 nclx）、外部数据引用 | 拒绝（有 nclx 时 RGB ICC 可用） |
| 奇数宽高 | 拒绝（与硬件路径一致） |
| 半像素或越界的 `clap` | 拒绝（见“方向与干净光圈”） |

## 方向实测（v8）

样本用 pillow-heif 1.9.0（libheif 1.23.7）写出的 512×384 八位 HEIC，`out/m5-v8/heif_orient.py` 只往 `ipco` 追加 `irot`/`imir` 并重建 `ipma`/`iloc` 偏移，码流逐字节未改：

- 10 个变体（`rot90`、`rot180`、`rot270`、`rot0`、`mirror-h`、`mirror-v`、`rot90+mirror-h`、`mirror-h+rot90`、`rot180+mirror-v` 等）导出 PNG 与 pillow-heif 独立解码逐像素比对，全部 max|d| = 1、平均 0.024。
- 两种属性顺序的样本本身相差 mean 101.81，说明顺序语义确实被测到，而不是碰巧相等。
- `irot 1 + imir 1` 的样本在两家显存路径都直接命中：NVIDIA 45.74 / 46.33 / 50.90 dB，Intel 46.42 / 51.32 dB（8 位与 10 位），方法串均为 `direct ... container orientation and orthogonal transform`。
- 目录 `crates/imag2-adapters/src/hardware/rotated-256x192.heic` 与 `small-96x64.heic` 是回归夹具：前者验证编码 256×192 / 显示 192×256，后者验证低于驱动下限时回退 libheif。

复现：

```powershell
python -B out\m5-v8\make_variants.py
python -B out\m5-v8\compare.py out\m5-v8\samples
python -B out\m5-v8\device_check.py
python -B out\m5-v8\size_probe.py
```

## 干净光圈实测（v9）

样本同样由 pillow-heif 1.9.0 写出 512×384 八位 HEIC，`out/m5-v9/clap_probe.py` 只追加 `clap`（必要时连同 `irot`）并重建 `ipma`/`iloc`，码流逐字节未改。光圈 256×192，偏移 +64 / −32，所以矩形是 (192, 64)–(448, 256)。

先确认 libheif 的语义，再让 imag2 复现：

- 只加 `clap`：pillow-heif 解码得 256×192，且与中心窗口裁剪逐像素相等（max|d| = 0），说明偏移相对中心。
- `irot 1` 与 `clap` 两种关联顺序：`clap, irot` 得 192×256（先裁后转），`irot, clap` 得 256×192（先转后裁），后者与“在转过的画面上按同一数字裁剪”逐像素相等（max|d| = 0）。顺序语义由此被测到。
- 小数光圈：255.5 宽被 libheif 取整成 256，`horizOff = 1/2` 时左边界取 128；imag2 对这两个文件报 `unsupported`（fractional），不跟着猜。

随后 imag2 端到端导出 PNG，与 pillow-heif 独立解码逐像素比对：

| 样本 | imag2 | pillow-heif | max\|d\| | 平均 |
| --- | --- | --- | --- | --- |
| `clap` | 256×192 | 256×192 | 1 | 0.028 |
| `clap-rot90` | 192×256 | 192×256 | 1 | 0.028 |
| `rot90-clap` | 256×192 | 256×192 | 1 | 0.034 |
| `frac-quarter`（254×192，左移 1 px） | 254×192 | 254×192 | 1 | 0.031 |
| `small-clap`（96×64 码流，64×48 光圈） | 64×48 | 64×48 | 0 | 0.000 |

`small-clap` 低于 NVDEC 的 192×144 下限，实际走 libheif CPU 解码（方法串 `libheif CPU HEVC`），逐像素相等说明回退路径只裁一次，`ignore_transforms` 同时关掉了 `clap`。四个小数/半像素样本按预期被拒绝且不产生输出。

显存直连另用自家编码的 nclx 1/13/1 文件（`out/m5-v9/device_clap.py`）跑 8/10 位与两家厂商，输出 256×256，与 pillow-heif 解码的 PSNR：

| 用例 | 方法 | PSNR |
| --- | --- | --- |
| NVIDIA 8 位 `clap` | `direct NV12 (CUDA device memory)` | 46.46 dB |
| NVIDIA 8 位 `clap + irot` | `direct NV12 container orientation and orthogonal transform` | 45.67 dB |
| NVIDIA 10 位 `clap` | `direct P010 (CUDA device memory)` | 52.03 dB |
| Intel 8 位 `clap + irot 270` | `direct NV12 ... (D3D11 device memory, VPP geometry)` | 46.51 dB |
| Intel 10 位 `clap` | `direct P010 (D3D11 device memory)` | 51.75 dB |

回归夹具：`crates/imag2-adapters/src/hardware/aperture-512x384.heic`（真实 libheif 布局，编码 512×384 / 显示 256×192）与 `small-aperture-96x64.heic`（驱动下限以下）。单元测试还覆盖关联顺序、负偏移、重复属性、小数与越界拒绝。

复现：

```powershell
python -B out\m5-v9\clap_probe.py
python -B out\m5-v9\compare_clap.py
python -B out\m5-v9\device_clap.py
```

## 无操作导出的实测

样本 `out/thirdparty-heic/libheif-single.heic` 由 pillow-heif 1.9.0（libheif）写出，266652 字节，sha256 `d418d37c7f7639547ca63a989bba772b5ed02606d94a82fdad15e0142adc1be6`。

- `inspect` 得到 1024×768、8 位、矩阵 6、full range；CLI 走 NVDEC 解码（52 ms），没有回退。
- 无操作导出 PNG 与 pillow-heif 解码逐像素比较：每通道平均绝对误差 0.011 / 0.032 / 0.065，最大差 1。换成 JPEG q90 时差异会升到 3 左右的均值，属于编码损失。
- libheif 上游 `example.heic`（2 张 1280×854 主图 + 2 张缩略图）被拒绝并说明原因；把主条目类型改成 `grid` 的变体报 grid 不支持。

```powershell
.\target\debug\imag2.exe run --workflow out\thirdparty-heic\flow-png.json `
  --output out\thirdparty-heic\run-png out\thirdparty-heic\libheif-single.heic
python -B out\thirdparty-heic\compare_png.py out\thirdparty-heic\libheif-single.heic `
  out\thirdparty-heic\run-png\libheif-single_output.png
```

## 遗留

- 第三方 10 位样本：10 位已由自家编码后追加属性的文件覆盖（通用解析、8/10 位、两家显存），但还没有独立相机或手机写出的 10 位 HEIC。
- grid 是手机 HEIC 的主要布局，仍需实现拼块与边缘填充。
- `irot`/`imir`/`clap` 之外的变换属性（例如 `iovl` 叠图）仍未支持。
- 通用解析只读 64 KiB 元数据窗口，超出会拒绝。
