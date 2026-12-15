# 在 imag2 中使用 libvips 8.19.0 All

## 输入列表（v23）

浏览大图时，无透明通道的 WebP 和 JPEG 可以直接解码成较小的图，再缩至列表尺寸。带透明通道的 WebP 保留完整解码。无需方向变换的 PNG 可逐行读取。列表小图用于选片，检查压缩细节请切换到输出页的“精确导出”。

## DNG 转普通图片（v24）

需要保留更多显影层次时，打开 `examples/dng-srgb16-tiff.json`。该预设按 DNG 的方向标签旋正，显影为全尺寸 16 位线性 Rec.2020，经 scRGB 转为 16 位 sRGB，保存为单页无压缩 TIFF。输出清除相机元数据，预设的 `color=tag_srgb` 嵌入标准 sRGB ICC，不改动已转换的样本或位深。需要无 ICC 输出时把色彩策略改回 `unmanaged`；若编辑软件询问如何解释无标签像素，指定 sRGB。屏幕预览仍为 8 位。普通动作可能将工作像素降至 8 位，请保持示例操作链。此预设输出已显影像素，请另存原始 DNG。

保持输入“自动识别”，加载 `examples/srgb-png.json` 导出全尺寸 PNG，或加载 `examples/web-images.json` 缩至长边 2048 的 JPEG。选择其他普通输出时，元数据用 `strip`，颜色用 `unmanaged`、`tag_srgb` 或 `convert_srgb`。`tag_srgb` 只接受无 ICC 的输入，要求最终为未编码的 RGB/RGB16，不转换样本或位深。输入页显示源图，动作和输出页应用工作流，可切换精确导出。DNG JPEG XL 是单独的归档选项，不能用于 CFA 原片。

自动识别会检查主 RAW 及预算，使用 LibRaw 全尺寸显影、自动亮度和 16 位线性 Rec.2020 到 8 位 sRGB 的转换，之后才执行编辑。`tag_srgb` 可为这类已经转换为 sRGB 的输出嵌入标准 sRGB ICC，`convert_srgb` 仍可执行转换并附加 sRGB ICC。手动选择 `dcrawload` 时仍由工作流自行控制位深、半尺寸和颜色转换；选择 `tag_srgb` 时须保持 `strip`，并显式完成到未编码 RGB/RGB16 的转换。相机元数据与原始 ICC 不转移至普通显影输出。

v20 桌面导入 DNG 时优先显示相机内嵌 JPEG。没有合适的 JPEG 时，程序尝试用随包 LibRaw 快速显影并转换为 sRGB。窗口标明预览来源，显影效果与相机直出可能不同。这里显示的是源图，CFA 原片仍不支持 DNG JPEG XL 重压缩。Windows 中文路径的相机 RAW 通过内存读取，无需改名。对于容器和 AV1 码流都未指定色彩的受限单图 AVIF，硬件解码按 BT.601 矩阵和 sRGB 解释，保留原范围。

## 从两个工作流开始

双击 `imag2-desktop.exe`。点“打开工作流”，选择 `examples/vips-svg-gif.json`，导入一个 SVG。输入页可以修改渲染 DPI。点“输出”检查命名和目录，再点“预检”和“开始批处理”。

试照片时，选 `examples/vips-smartcrop-webp.json` 和宽高都至少 128 像素的照片。动作依次为智能裁切和反相，输出为质量 85 的 WebP。若希望保留原色，移除“反相”即可。默认输出与源文件同目录，重名自动编号。

试照片色彩策略时，可选 [照片缩小并转换为 sRGB](../examples/vips-photo-srgb.json)：将图像缩小到一半，保留普通元数据，并把带 ICC 的输入转换为 sRGB 后输出 PNG。要保留原工作空间，可在输出页把色彩策略改成“保留 ICC”，再在“精确导出”中核对。

## 三个页签

| 页签 | 怎么选 | 注意事项 |
| --- | --- | --- |
| 输入 | 自动识别，或在 6 组 23 个解码器中按中文名、命令名查找 | 指定后对当前分支的全部输入生效。混合格式一般用自动识别。 |
| 动作 | 常用操作与 16 个 libvips 分类分开。按类别选操作，可搜索中文名和原生名，再点“添加到操作链” | 星号为必填项。高级参数留空可让库自动选择，显式关闭会保存为 `false`。上下移动会改变执行顺序。 |
| 输出 | 顶部按分类筛选，或直接搜索名称、扩展名或命令名。7 组 22 项原生输出与常用像素编码、硬件编码、字节重构和 DNG 分列 | 单帧 JPEG、PNG、WebP、经典 TIFF 可独立选择元数据与 ICC，具体输入和动作在预检时核对。其他原生输出仍用 Strip 和 Unmanaged。普通 JXL 像素输入或输出选自动。 |

输入和输出切换分类只筛选列表，选定具体项目才会修改工作流。输出页左右两栏可独立滚动，切换格式时保留已填参数。要恢复自动解码，请在输入分类中选“全部分类”，再选“自动识别”。

### 输入格式

- JPEG、PNG、WebP、TIFF 分别用 `jpegload`、`pngload`、`webpload`、`tiffload`。需要读高位深、指定 JPEG 缩小倍数或选择 TIFF 页时，显式指定解码器。JPEG 缩小倍数可选 1、2、4、8。
- `gifload` 支持选页。多页文件需要指定解码器。`page` 从 0 开始，`n` 控制页数。多页按垂直长图处理，导出单张，不保留动画时序。
- `svgload` 处理 SVG、SVGZ 和 `.svg.gz`，可调整 `dpi`、`scale`。`heifload` 取决于 libheif 提供的解码器，随包支持 AV1。`uhdrload` 用于 Ultra HDR JPEG。
- `vipsload` 读 `.v` 和 `.vips`，`csvload` 读数值 CSV，`matrixload` 读 libvips 文本矩阵 `.mat`。`rawload` 读无头像素，必须提供宽度、高度、波段数，按需指定偏移和样本类型。相机 DNG 仍走专用流程。
- PDF 用 `pdfload`，可选页和渲染 DPI。JPEG 2000、QOI、Netpbm 分别用 `jp2kload`、`qoiload`、`ppmload`。要用 libvips 的 JPEG XL 模块，请显式选 `jxlload`。
- OpenEXR、Radiance HDR 和相机 RAW 分别用 `openexrload`、`radload` 和 `dcrawload`。不同机型的 RAW 支持取决于底层解码库。
- 科学图像支持 FITS、单文件 NIfTI-1（`.nii`）和 MATLAB 矩阵。MATLAB 文件需要手选 `matload`，因为 `.mat` 默认按 libvips 文本矩阵读取。

### 动作与参数

可选 214 项，涵盖几何变换、图像转换、波段处理、色彩管理、图层合成、图像拼接、卷积滤波、形态学、边缘检测、频域处理、直方图、算术运算、矩阵运算、统计分析、图像生成和绘图。All 版新增 `fwfft`、`invfft`、`fractsurf`、`freqmult`、`phasecor`、`spectrum`。要查看频谱可直接用 `spectrum`。正变换得到复数图，再做逆变换或取幅值后更适合普通图像输出。

各动作要求的色彩空间、通道数、图像大小和矩阵形状不同。例如先用 `colourspace` 转到 `lab` 再执行 `Lab2XYZ`，用 `extract_band` 提取一个通道后再做单通道分析。生成器会替换当前图像，每个任务仍需一个源文件用于命名和调度。

| 参数 | 输入示例 | 含义 |
| --- | --- | --- |
| 数值数组 | `1,0,0,1` | `affine` 的单位变换矩阵 |
| 图像 | `$in`、`$source` | 上一步结果、经过解码及方向归一化的原图 |
| 图像矩阵 | `0,-1,0;-1,5,-1;0,-1,0` | 供 `conv` 等使用，每行等长，最大 256 × 256，单字段上限 16 KiB |
| 图像数组 | `$in\|$source` | 用竖线分隔，最多 64 项。附加输入只接受当前图、源图和数字矩阵 |
| 绘制蒙版 | `0,255;255,0` | `draw_mask` 接受单通道，绘制前转为 8 位。绘图使用独立画布，后续仍能访问原图 |
| 统计结果 | `avg`、`getpoint`、`find_trim` | 标量或向量变成单行数值图。可继续处理或用矩阵、CSV 导出。`project` 与 `profile` 用 `output-index` 选列 0 或行 1 |

预览和常用动作会把原生样本转换成可显示的 8 位图。保留浮点或高位深数据时，尽量连续使用原生动作及适配的原生输出。色彩管理动作可使用内建配置名。

普通元数据与 ICC 策略现已扩展到原生文件管线：`jpegsave`、`pngsave`、`webpsave`、`tiffsave` 四个单文件输出可独立选择 Strip / Preserve / RemoveGps 与 Unmanaged / PreserveIcc / TagSrgb / ConvertSrgb。活动的元数据或色彩策略只接受主 JPEG / PNG / WebP / TIFF 输入（单帧、无子 IFD），并限制可能改变工作色空间的原生动作；例如几何缩放、旋转、裁切、反相和线性调色可保留，`colourspace`、通道提取、频域和统计动作需要改回 Strip + Unmanaged。`tag_srgb` 还要求源无 ICC、最终为未编码 RGB/RGB16，且不改样本或位深；显式 DNG 转换链只额外放行 `CICP2scRGB` 与 `scRGB2sRGB`。带活动的 `tiffsave` 仅支持单图经典 TIFF，不接受 pyramid、SubIFD、BigTIFF 或 properties XML。拒绝会在预检或执行期报告 `unsupported_policy`，不会静默降级。其他原生输出和专用格式继续使用 Strip + Unmanaged；JXL 与硬件 AVIF/HEIC 像素工作流明确拒绝 `tag_srgb`。

### 输出分组

| 分类 | 编码器 | 说明 |
| --- | --- | --- |
| 网页与通用图像 | `jpegsave`、`pngsave`、`webpsave`、`gifsave`、`qoisave` | 照片、透明图和调色板图可分别选用对应格式。QOI 适合快速无损读写 |
| 高效压缩与归档 | `avifsave`、`jxlsave`、`jp2ksave` | AVIF 使用 AV1。JPEG XL 的无损、质量 Q 和感知距离互斥。JPEG 2000 无损时留空 Q，关闭色度抽样或保留默认 |
| HDR 高动态范围 | `radsave`、`uhdrsave` | Radiance 输出 `.hdr`。Ultra HDR 生成新的增益图与颜色配置 |
| 大图与金字塔 | `tiffsave`、`dzsave` | TIFF 可选分块、金字塔和 SubIFD。Deep Zoom 输出单个 ZIP，校验目录、CRC 和尺寸，暂不支持 ZIP64 |
| Netpbm 与浮点图 | `ppmsave`、`pgmsave`、`pbmsave`、`pfmsave` | 依次保存彩色、灰度、黑白和浮点图。PBM 仅保留黑白两色，PFM 用二进制 |
| 科学图像 | `fitssave`、`niftisave` | FITS 或单文件 `.nii`。NIfTI 支持中文源路径和目标路径，系统临时目录需为纯 ASCII 路径 |
| 像素与矩阵 | `vipssave`、`rawsave`、`matrixsave`、`csvsave` | 原生 VIPS 和 RAW 需要未编码样本。矩阵和 CSV 适合单通道。RAW 需另记尺寸、波段和数据类型 |

`jxlsave` 保存处理后的像素。需要从 JXL 恢复原始 JPEG 字节时，请用“字节重构与 DNG”中的专用流程。HEVC 仍走硬件 HEIC 路径。

快速预览显示处理结果，不模拟压缩。带 ICC 的 `PreserveIcc` 在 libvips 管线中先于原始工作色空间执行用户动作，最后才转换到显示用 sRGB；带 profile 的硬件或 raster 预览仍按显示需要提前转换为 sRGB。精确预览会先真实导出再解码。Deep Zoom 和无头 RAW 输出只提供快速预览。预检会检查参数、解码、已知尺寸和资源预算，执行时逐步复核实际尺寸。依赖内容的限制可能在执行时才得到诊断。内存估算不能强制限制原生库的每次分配。

## CLI 与工作流

```powershell
.\imag2.exe vips
.\imag2.exe vips smartcrop
.\imag2.exe vips webpsave
.\imag2.exe run --workflow examples/vips-smartcrop-webp.json photo.png --output converted --collision number
```

首条命令列出类型、分类、原生名和中文名。指定名称可查询字段、取值和初始值。工作流版本为 3，旧版 1 和 2 打开后迁移。`args` 中的值全部为字符串，键名区分大小写。输入解码器是分支中的第一项操作，自动识别省略该项。

```json
{"type":"vips","name":"resize","args":{"scale":"0.5","kernel":"lanczos3"}}
```

```json
{"format":"vips","name":"webpsave","args":{"Q":"85","lossless":"false"}}
```

## 能力边界

默认使用 Windows x64 All 版。从“设置”进入“关于”页的依赖管理可检测或补装。`imag2 deps` 显示实际路径和扩展注册状态。指定自定义 DLL 后，以该库提供的操作和参数为准。

随包运行库共枚举出 352 个原生操作。文件工作流合并流、缓冲区和 MIME 等接口，按文件用途拆分 Netpbm 输出。每项任务只跟踪一个源文件，因此暂不开放成对文件、OpenSlide 切片集和通用 ImageMagick 加载入口。外部命令、由参数指定其他路径或任意选项串的入口也不开放。缩略图使用 `thumbnail_image`。

### 策略与显示边界

- 元数据由独立有界解析器从源文件读取并在编码后写回，而不是把任意 libvips 字段原样复制到输出。保留单位、方向和 GPS 删除的保守条件与普通像素路径相同；方向在进入原生动作前归一化，输出主 Orientation 为 1。
- `preserve_icc` 保留原始 profile 字节并独立回读核验；`tag_srgb` 为无 profile 的输入嵌入程序内置的标准 sRGB profile，不改变样本或位深，要求最终为未编码 RGB/RGB16；`convert_srgb` 在用户动作前把带 profile 的输入转换到 sRGB，动作后再确保输出通道和 profile 一致。无 profile 的输入按 sRGB 解释，只有 `tag_srgb` 或 `convert_srgb` 才附加 sRGB profile。
- 原生图的内存准入会额外计入 ICC 与元数据副本。超过预算、输入布局不受支持、目标容器没有对应槽位或动作未经色彩空间验证时，任务在该阶段拒绝并保留源文件。
