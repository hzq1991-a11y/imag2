# DNG 1.7 无损 JPEG XL 压缩

在桌面加载 [工作流](../examples/dng-jxl.json)，或清空动作后在输出页选「DNG · JPEG XL 无损压缩」。预检通过后执行。输出保留 `.dng` 扩展名，阅读器需要支持 DNG 1.7 Compression=52546。建议保留原片，尤其要先确认自己的 RAW 软件能读回主图。可见缩略图只能说明预览可读。

## imag2 CFA 无损归档与自动解码（v27）

在本程序的输入页或命令行中，压缩后的 `.dng` 可直接作为普通 RAW 源使用：识别归档后先在内存中验证并解码回原始 DNG 字节，再交给现有 LibRaw 显影路径。因此快速缩略图、手动预览、普通 PNG/JPEG/TIFF/JXL 导出和按相机方向的编辑无需手动解包。缺失 libjxl 时明确报缺少后端；归档损坏、被修改、尺寸不符或不支持的外部 CFA JXL 会在预检或读取时失败，不静默显示旧图或调用其他显影器。预览缓存键包含源文件长度与时间；编辑归档会触发重新解码与校验。

### 桌面操作

- 加载 [CFA 归档预设](../examples/dng-cfa-jxl.json) 或清空动作后，输出页选择「DNG CFA · JXL 无损归档（实验）」：保留源相机标签，将无压缩 16 位 2×2 Bayer 的四个位置重排后以 JPEG XL 无损压缩。仅接受单主 RAW、经典 TIFF、未压缩、连续条带至文件末尾、偶宽偶高；BigTIFF、浮点、8/12 位、其他 CFA、带独立栅格尾部的文件预检拒绝。保持自动识别输入、自动后端、空动作链、Preserve 与 PreserveIcc；元数据没有被剥离。
- 加载 [恢复预设](../examples/dng-cfa-restore.json)，输出页选择「DNG CFA · 恢复原片（实验）」：验证归档标记及内部 SHA-256，解码并逆重排，恢复原首目录指针，返回与压缩前逐字节相同的 DNG。写入前核对恢复 SHA-256，提交后回读验证。不能恢复其他工作流生成的普通 DNG 或未识别的外部 CFA JXL。
- 恢复只创建新文件，不覆盖原片或归档；请仍保留最早的原片。压缩不会额外去马赛克、显影、转色或降低位深。兼容 v26 已生成的两份 vivo 实验副本，包括原始排列和四象限排列；兼容读取由项目随包 libjxl 提供的实现，不承诺 Adobe/第三方 RAW 软件能打开自定义归档。

### 命令行操作

```powershell
.\imag2.exe run --workflow examples/dng-cfa-jxl.json IMG_20250412_122548.dng --output archived --report archive.json
.\imag2.exe run --workflow examples/srgb-png.json archived/IMG_20250412_122548_imag2_cfa.dng --output rendered --report render.json
.\imag2.exe run --workflow examples/dng-cfa-restore.json archived/IMG_20250412_122548_imag2_cfa.dng --output restored --report restore.json
```

第一条将 25,191,896 B 原片归档为 12,592,307 B 的 imag2 自有格式（减少 50.01%）；第二条直接读取该归档并输出普通 PNG；第三条输出原片大小的 DNG，其 SHA-256 应为 `327c78e2858cd3e9226fd107c1058914a6bc2e776a120a8efc0b2ffdd0980322`。独立 Python 恢复器 [restore_vivo.py](../scripts/restore_vivo.py) 只处理上一轮特定实验副本，不替代通用 CLI 恢复。

### v26 原始实验（2026-12-15）

`IMG_20250412_122548.dng` 为 4096×3072 的 16 位 BGGR，原片 25,191,896 B。实测三份副本都能还原 12,582,912 个传感器值及全部原始文件字节。这里只针对该文件。[报告](../out/v27-vivo-79unv9zk/report.json)和[实验脚本](../scripts/vivo_cfa_probe.py)可用于复核。

| 单条带副本 | 整文件 B | 节省 | v26 直接显影 |
|---|---:|---:|---|
| 无损 JPEG SOF3 | 23,246,358 | 7.72% | 线性 RGB16 TIFF 与原片逐字节一致 |
| 实验 JXL，原排列 | 15,331,555 | 39.14% | LibRaw 拒绝 |
| 实验 JXL，按 Bayer 四位置分组 | 12,632,514 | 49.85% | LibRaw 拒绝 |

[Adobe DNG 1.7.1 第 21 页](https://helpx.adobe.com/content/dam/help/en/photoshop/pdf/DNG_Spec_1_7_1_0.pdf#page=21) 的 Compression 52546 允许列表仍缺少 CFA 32803。第 97 页介绍的行列交错因子 2 可将四种位置分别放到四个象限。该重排可逆，但文件仍属 imag2 自有实验归档，不能声称符合该允许列表。v27 的 imag2 自动解码不等同于外部软件兼容；保留原片，正式 LinearRaw DNG JXL 工作流保持原规则。

实验保留原始前 26,072 字节中的旧目录和标签，只改首目录指针并在后面建立新目录及数据。恢复时逆排传感器值并复原首目录指针。此法依赖本片原始条带连续且尾部无其他数据。分组副本可以用 [Python 标准库恢复工具](../scripts/restore_vivo.py) 与 djxl 0.13.0 单独恢复。工具先核对该副本的 SHA-256，写入新文件后回读并校验原始 SHA-256。不要修改压缩副本的元数据。项目根目录实测命令如下，目标需为新路径。

```powershell
python -B scripts/restore_vivo.py out/v27-vivo-79unv9zk/IMG_20250412_122548_experimental-jxl-planes.dng recovered.dng
```

## 适用范围

源为 classic TIFF，大小端均可，只有一个主 LinearRaw IFD，可位于 SubIFD。主图须为逐像素交错 RGB，三通道等位深无符号整数，Predictor=1、FillOrder=1，无额外通道。TIFF 是容器，主图、预览和蒙版可以各自使用不同的压缩方式。请选择主图的 `Compression` 判断适用性。

| 主图 Compression | 输入范围 | 验证标准 |
|---|---|---|
| 1 未压缩 | 8/12/16 位条带，12 位按 TIFF 高位优先打包，限偶数宽 | 每个 RAW 码值相等 |
| 7 无损 JPEG | DNG ≥1.1，8/12/16 位条带或分块，自包含 SOF3 | 每个 RAW 码值相等，不保证原 JPEG 的熵编码字节相同 |
| 34892 有损 JPEG | DNG ≥1.4，8 位条带或分块，自包含 SOF0 | 逐段还原原 JPEG 并比较全部字节，直接解码 RGB 可有差异 |

两种 JPEG 输入保留原分段，边缘分块包含完整填充。每段检查起止标记，头部最多 64 KiB，头部合计最多 64 MiB。SOF3 限单扫描、1–4 分量、1×1 采样、预测器 1–7、Pt=0、整行重启间隔、精度 8 至 TIFF 位深。允许内部形状不同但总样本数相同。SOF0 限三分量单扫描，检查尺寸、量化和 Huffman 表引用。共享 JPEGTables、渐进式和非自包含码流暂不支持。

- 标准 `dng_jxl` 拒绝 CFA、未压缩主图分块、BigTIFF 写入、浮点、分平面、JXL 主图、交错扩展和无法安全重定位的元数据。CFA 请显式使用单独的 `dng_cfa_jxl` / `dng_cfa_restore`。DNG 1.7 的 52546 光度类型限制见 [规范核对](COMPONENT-CONTRACTS.md)。写入器不做去马赛克、RAW 显影或旋正。
- `dng_jxl` 使用 `effort` 1–9，示例为 7。要求 `backend=auto`、`metadata=preserve`、`color=preserve_icc`、空操作链。色彩矩阵、白黑电平、Exif、GPS、ICC、Opcode 和受支持的其他标签均按源 payload 保留。不会清除定位信息。新文件与源文件的 TIFF 排布和 SHA-256 会不同。
- `inspect-dng` 检查容器及候选 JPEG 段的头尾。`eligible_layout` 是宽泛候选资格，`can_recompress` 还要求满足当前写入器范围。`doctor` 或首次合格任务会实测 libjxl 8/12/16 位样本往返。完整解码和重构在导出时验证。缺库、超预算、策略冲突会单独报错。

## 两份 JPEG 实拍样本 · 2026-12-14

样本由 [raw.pixls.us](https://raw.pixls.us/json/getrepository.php) 标注 CC0。使用示例工作流 effort 7，保留辅助图。下表按整份 DNG 计算，单张结果不能预测其他照片的节省比例。不会因文件变大而自动跳过。

| 样本 | 源 B | 输出 B | 整文件减少 | 主图减少 |
|---|---:|---:|---:|---:|
| [iPhone 12 Pro](https://raw.pixls.us/getfile.php/4264/nice/Apple%20-%20iPhone%2012%20Pro%20-%208bit%20%284%3A3%29.DNG)，SOF3 | 29,195,592 | 21,407,497 | 26.68% | 32.99% |
| [Adobe DNG Converter 9.8 转 Canon EOS 5D Mark III](https://raw.pixls.us/getfile.php/1033/nice/Adobe%20DNG%20Converter%20-%20Canon%20EOS%205D%20Mark%20III%20-%20Lossy%20JPEG%20compression%2C%20rgb%20%283%3A2%29.DNG)，SOF0 | 2,484,836 | 2,223,269 | 10.53% | 15.80% |

- iPhone 的大端主图为 4032×3024，64 块 504×378，12 位，预测器 7。主图 23,620,464 → 15,829,095 B。`imagecodecs.ljpeg_decode`、`jpegsof3_decode` 与输出 JXL 解码的 36,578,304 个原始样本全等。保留 LinearizationTable、增益表、JPEG 预览和语义蒙版。Apple iOS 大端 MakerNote 检查签名、相对偏移和类型后固定在原位。
- Canon 的小端主图为 3960×2640，40 块 496×528。主图 1,655,933 → 1,394,342 B。每块 JXL 均含 BMFF JPEG reconstruction 数据。`imagecodecs.jpegxl_decode_jpeg` 恢复的 40 份 JPEG 全部逐字节相等。保留 Adobe 单段 MakN 私有封装、OpcodeList2 和 3 张预览。扣除右边 8 列填充，直接比较 `jpeg_decode` 与 `jpegxl_decode`，31,363,200 个通道值中 13,914,229 个不同，平均绝对差 0.4604，最大 5（满量程 255）。不同解码器的 IDCT 和颜色转换结果可能不同。要求直接读出完全相同 RGB 的工作流应保留原片。
- IFD0 已有的 RawImageDigest / NewRawImageDigest 按压缩后的每段字节求 MD5，再对按顺序拼接的二进制摘要求 MD5，缺席时不补写。检查输出摘要，有损 JPEG 源也检查其输入摘要。未压缩和 SOF3 源按解码值比较，不验证源文件原有的像素摘要。OriginalRawFileDigest 保持原值。详见 [SDK 核对](COMPONENT-CONTRACTS.md)。当前未在 Adobe 软件中打开验收。

[导出及 SHA-256](../out/m4-ljpeg/final.json) · [七份样本交叉验证](../out/m4-ljpeg/final-crosscheck.json)。另有 20 组 JPEG 合成布局，覆盖双端序、短尾条带、填充分块和 12 位精度的 16 位容器，包含表缺失、混合编码、篡改数据和摘要的拒绝测试。

```powershell
.\target\debug\imag2.exe run --workflow examples/dng-jxl.json out/m4-ljpeg/camera/IMG_1361.DNG out/m4-ljpeg/camera/5G4A9395-compressed-lossy.DNG --output out/m4-ljpeg/recheck --report out/m4-ljpeg/recheck.json
python -B scripts/dng_crosscheck.py --tools out/m4-tools out/m4-ljpeg/recheck.json
```

## 相机参数与压缩 CFA 实测（v26）

```powershell
.\imag2.exe inspect-dng --camera photo.dng
```

原有 JSON 增加 `camera`。`ifd0` 包含厂商、型号、方向、AsShotNeutral 和 AsShotWhiteXY。`exif` 取 IFD0 直接指向的曝光时间、光圈、感光度和焦距。`raw` 只读唯一主 RAW 的 CFA、黑白电平、DefaultScale、DefaultCropOrigin、DefaultCropSize、ActiveArea。数值统一用数组，RATIONAL 每个值保留 `[分子, 分母]`，例如曝光时间 `[[1,125]]`。ASCII 名称保留尾部空格。缺失字段省略，异常见 `issues`。这些是文件声明值，不作完整语义校验。未指定 `--camera` 时输出不变。

白名单不提取 GPS、序列号、拍摄时间、MakerNote 或 XMP 的值。结构报告仍列出目录和标签，机型文本来自原片，分享前需自行检查。显影输出仍用 `metadata=strip`。CFA 归档限制不变。

### 两台相机的实际显影范围

下表尺寸均为宽×高。默认原点相对 ActiveArea，显影原点由传感器坐标估算。两份原片方向均为 1。随包 libvips 8.19.0 的全尺寸显影保留了默认裁切框之外的边缘。

| CC0 原片 | 主图 | 默认原点和尺寸 | 估计显影原点和实测尺寸 | 绿色梯度相关系数（最佳 / 次佳） |
|---|---|---|---|---|
| [Google Pixel 4 XL](https://raw.pixls.us/getfile.php/3502/nice/Google%20-%20Pixel%204%20XL%20-%2016bit%20%284%3A3%29.dng) | 小端 16 位，3700×2774，165 块 | (8,8) 3684×2758 | (0,0) 3700×2774 | 0.9781 / 0.7715 |
| [Pentax K-7](https://raw.pixls.us/getfile.php/827/nice/Pentax%20-%20K-7%20-%2012bit%20%283%3A2%29.DNG) | 大端 12 位，4736×3136，单条带 | (10,10) 4672×3104 | (0,2) 4684×3122 | 0.9803 / 0.1669 |

[验收脚本](../scripts/dng_camera_check.py)通过 imagecodecs 独立解码全部 166 段 SOF3，将副本改为同位深、同布局的无压缩数据，逐值复核传感器数组。两组各自用相同 LibRaw 显影，线性 RGB16 TIFF 逐通道差异均为 0，文件 SHA-256 也相同。在绿色 Bayer 位置每隔 32 像素采样，计算左右各 4 像素处的亮度差与线性绿色通道对应差值的 Pearson 相关系数。仅搜索偶数偏移，包含画面外 8 像素的错位对照。实际原点取最高分，未验证奇数或亚像素偏移。

### 白平衡对照与复跑

脚本在无压缩副本内按黑白电平、Bayer 排列与 AsShotNeutral 生成 128×128 的 15% 中性灰块。保持传感器数据不变，只把 AsShotNeutral 改为三个 1 作对照。取中心 64×64 的各通道中位数，以极差除以均值。Pixel 原标签为 0.0090%，单位对照为 44.41%。Pentax 原标签为 0.2046%，单位对照为 135.63%。结果验证这两份原片的白平衡响应。完整显影仍共用 LibRaw，尚需独立显影器与实拍色卡验证去马赛克和场景色准。

沿用下文四份本机样本和 Python 环境。将表中两份原片分别存为 `out/v26-camera/pixel4xl.dng`、`out/v26-camera/pentax-k7.dng`。脚本先核对两份 SHA-256，再在独立目录创建对照副本。另用 tifffile 核对全部六机型 89 个字段，含 Pentax 名称的原始空格填充。见[验收报告](../out/v26-check-8lc2mydh/summary.json)。

```powershell
python -B scripts/dng_camera_check.py --exe out/v26-portable/imag2.exe
```

## DNG 转普通图片（v25）

选择自动识别和 [sRGB PNG](../examples/srgb-png.json) 或 [网页 JPEG](../examples/web-images.json)。使用 `metadata=strip` 和 `color=unmanaged|tag_srgb|convert_srgb`，不复制相机标签或声称保留原始 ICC。`tag_srgb` 不转换像素，只为无 ICC 且已处于未编码 RGB/RGB16 sRGB 的结果嵌入标准 sRGB profile；自动显影已转换为 8 位 sRGB，随后可用它附 ICC。手动 `dcrawload` 时需自行完成 `CICP2scRGB` 与 `scRGB2sRGB`，且仅在这些转换动作下放行 `tag_srgb` 的 Strip 策略。普通导出使用主 RAW 全尺寸显影，先将 16 位线性 Rec.2020 转为 8 位 sRGB，再执行编辑与编码。动作和输出页可看精确导出。像素 JXL 的无损只指显影后的像素，且 JXL 像素工作流不接受 `tag_srgb`。归档 `dng_jxl` 的资格与独立校验规则保持不变。

### 16 位 TIFF

在桌面打开[随包预设](../examples/dng-srgb16-tiff.json)，保留读取器及两步颜色转换。`dcrawload` 使用相机白平衡和自动亮度，输出 16 位线性 Rec.2020。`CICP2scRGB` 和 `scRGB2sRGB(depth=16)` 将其转换为 16 位 sRGB。`tiffsave` 沿用输入位深，输出页的 `bitdepth` 请留空。预设使用 `strip` 和 `tag_srgb`，写出单页无压缩 RGB16 TIFF，并嵌入程序内置的标准 sRGB ICC（CC0 Compact ICC Profiles）；样本与位深不变。需要无 ICC 输出时把色彩策略改回 `unmanaged`，外部软件询问时指定 sRGB。普通编辑操作可能将像素降到 8 位，显示预览也只交付 RGBA8。保留原始 DNG 可供以后重新显影。

### 方向和压缩样本

随包 libvips 8.19 的 `dcrawload` 关闭 LibRaw 自动旋转，仅映射普通旋转。v24 从 IFD0 读取单个 SHORT Orientation，合法值为 1–8。若与读取器返回值不同，在独立图头恢复原标签，再调用一次 `autorot`，之后才做用户裁剪等编辑。方向缺失时沿用读取器值，非法值报错。底层仍可能打印 `dcrawload: unimplemented dcraw flip value`。自动识别和显式 `dcrawload` 都要求通过 DNG 目录检查、存在唯一主 RAW，并按完整传感器检查像素和内存预算，半尺寸读取也适用。原生参数仍由显式工作流控制。内嵌预览和归档规则不变。

[方向脚本](../scripts/dng_orientation_check.py)只修改 vivo 原片的临时副本。用 imagecodecs 生成单条带 16 位 SOF3 压缩 CFA，逐个核对 12,582,912 个传感器值。未压缩和压缩两组各写八种方向，将 PNG 与方向 1 的完整显影经 Pillow 翻转或转置的结果逐像素比较。[v23](../out/v24-orientation-n0287bl9/summary.json) 两组均在 2、4、5、7 出错，[v24](../out/v24-orientation-tzaq72sr/summary.json) 16/16 相同。压缩样本由脚本构造，真实相机的其他分块与压缩布局仍需验证。此处只测试显影，CFA 归档仍不开放。

### 四机型颜色转换对照

[颜色脚本](../scripts/dng_color_check.py)对每份原片导出自动 sRGB8 PNG、线性 Rec.2020 RGB16 TIFF 和预设 sRGB16 TIFF。用同一次实验的线性输出为参考输入，按两组原色色度和 D65 白点独立求双精度矩阵，裁切至 0–1，应用 sRGB 传递函数并按各位深取整。表内为各自量程上的平均绝对差。四份照片两种位深的最大差均为 1 个码值。各 TIFF 存在大量非 257 整倍数的值。[v24 报告](../out/v24-color-7v36hiav/summary.json)与 [v25 报告](../out/v25-color-azlyx8yr/summary.json)均记录 12 次导出、原片摘要、预设哈希和色域裁切数量；v25 报告另确认预设 `tag_srgb` 的 16 位输出包含内置标准 sRGB ICC（SHA-256 `c56e1685d888f5edb92fe07f2750f387f8fe8e91b32ff8fb0b56bfbbb9458353`），`unmanaged` 线性 TIFF 不含 ICC，表中像素误差不变。

| 样本 | 显影尺寸 | 8 位平均差 | 16 位平均差 | sRGB16 不同通道码值数 |
|---|---:|---:|---:|---:|
| vivo V2324HA | 4096×3072 | 0.16483 | 0.17819 | 62837 |
| Sigma sd Quattro | 5448×3616 | 0.16755 | 0.17476 | 61503 |
| Canon EOS 5D Mark III 经 Adobe 转换 | 3960×2640 | 0.14511 | 0.19232 | 34156 |
| iPhone 12 Pro | 3024×4032 | 0.17187 | 0.18215 | 62070 |

三条路径共用 LibRaw 显影。本次独立验证范围为显影后的色彩矩阵、传递函数和量化精度。白平衡、去马赛克、场景色准和相机直出风格仍需独立参考。复跑需要项目本机样本、Python 3.11+、NumPy、Pillow 和 `out/m4-tools` 中的 tifffile、imagecodecs。

```powershell
python -B scripts/dng_orientation_check.py --exe out/v25-portable/imag2.exe
python -B scripts/dng_color_check.py --exe out/v25-portable/imag2.exe
cargo test --offline -p imag2-app --test dng_orientation -- --include-ignored
```

## DNG 源图预览

v20 优先走下面的相机 JPEG 路径。没有合适的候选时，经过唯一主 RAW、像素和内存检查，调用随包 libvips All 的 `dcrawload`。按最长边选择半尺寸或完整解码，使用相机白平衡和自动亮度，16 位线性 Rec.2020 经 `CICP2scRGB` 和 `scRGB2sRGB` 转换到显示空间。Windows 非 ASCII 路径使用 `dcrawload_buffer` 与原生持有的文件副本，无需在源目录写文件。若已选 JPEG 损坏或超出预算，会直接显示错误。LibRaw 支持的机型及布局有限，快速显影的颜色和裁切可能与相机不同。

实测 vivo V2324HA 的 4096×3072、16 位单通道 CFA 原片没有内嵌 JPEG。列表和选中图分别为 96×72、512×384。此路径只供浏览，CFA 的 `dng_jxl` 写入限制保持不变。

导入 `.dng` 即可在输入页浏览。列表请求最长边 96，选中源图请求 512。没有合适 JPEG 时，列表可复用同一源、工作流和预算下的 512 像素快速显影。相机可能给不同大小的 JPEG 加黑边或使用不同裁切。源图浏览不应用工作流操作。无合适预览的原片仍可独立预检。反之，已经压缩的文件也可能有可用预览。

读取器复用 TIFF 区间和目录检查，要求唯一 RAW 主图。只选 NewSubfileType=1、Compression=7、8 位三通道 RGB 或 YCbCr、单 strip 自包含 JPEG。跳过依赖 JPEGTables、带 IFD ICC 或声明其他 PreviewColorSpace 的预览。2 表示 sRGB，缺省按 sRGB 解释。选中 JPEG 内另有 ICC 时拒绝。按预览 IFD 的 Orientation 旋正，缺省继承 IFD0，均无则按 1 处理。不会改写原图。

在预算内选长边足够的最小档，否则取最大可用档，不放大。单份 JPEG 上限 32 MiB，估算内存为 32 MiB 加 4 倍 JPEG 字节数和每个 JPEG 像素 24 B。RAW 和 JPEG 分别受像素上限约束。先核对 JPEG 头与 IFD 尺寸，再解码。选中数据损坏直接报错。检查目录、解码、缩放之间及分块读取时响应取消。只用快速内存缓存，无需 libjxl 或 libvips。

本机 dev、Sigma 原片与压缩副本的独立服务测试如下。各档两份 RGBA 逐字节一致，缓存命中均不足 1 ms。计时为单次服务调用，不含窗口调度和显示。

| 请求长边 | 内嵌 JPEG | 显示尺寸 | 原片 | 压缩副本 |
|---:|---:|---:|---:|---:|
| 96 | 160×120 | 96×72 | 7 ms | 5 ms |
| 512 | 640×480 | 512×384 | 69 ms | 70 ms |
| 1024 | 5424×3616 | 1024×683 | 4874 ms | 4863 ms |

64 MiB 预算下请求 1024 会得到 640×480。双端序方向及异常输入测试随 `dng_roundtrip` 执行。真实样本测试使用原有 `out/m4` 下的相机文件，复现窗口需新输出目录和 150% 缩放，截图见[桌面验收](DESKTOP-ACCEPTANCE.md)。

```powershell
cargo test --offline -p imag2-app --test dng_preview -- --include-ignored --nocapture
cargo build --offline -p imag2-desktop
python scripts/desktop_dng_preview.py out/m4-preview/recheck 180,695 180,757 180,630
python scripts/desktop_dng_preview.py out/m4-preview/recheck-batch 255,93 70,1195 255,93 195,1143,export 220,683 112,558
```

## CLI

```powershell
cargo build --offline -p imag2-cli
.\target\debug\imag2.exe doctor
.\target\debug\imag2.exe inspect-dng photo.dng
.\target\debug\imag2.exe run --workflow examples/dng-jxl.json photo.dng --output converted --dry-run
.\target\debug\imag2.exe run --workflow examples/dng-jxl.json photo.dng --output converted --report result.json
.\target\debug\imag2.exe verify-dng photo.dng converted/photo_jxl.dng
```

`verify-dng` 要求提供原始 DNG。独立命令使用默认 512 MiB 输入和 1 亿像素上限，内存估算上限 4096 MiB。批处理自动回读使用当次调度限制。验证失败不会提交正式输出。

## 实现和验证

1. 先解析并检查目录树、外置标签和图像区间。重排目录时按标签号排序，重定位 next、SubIFD、Exif、GPS、Interop 和显式 IFD 类型指针。普通未知数据按字节保留，未知 LONG、未经验证的 DNGPrivateData、旧式 JPEG 外置指针和一般 MakerNote 拒绝。不会复制未引用的填充区或尾随数据。
2. 针对已验收的 Sigma sd Quattro 小端布局，额外检查相机标识、MakerNote 签名和六份 ExtraCameraProfiles 内的独立目录、字段类型、长度及相对偏移。将这七段数据保留在原绝对位置，再安放新目录。回读核对位置和全部字节。没有解释 MakerNote 内每个私有字段，不保证其他机型或不同配置布局。
3. 未压缩和 SOF3 经 libjxl 0.13.0 的 `JxlEncoderSetFrameLossless` 写裸码流。12 位使用右对齐 UINT16 和 `JXL_BIT_DEPTH_FROM_CODESTREAM`，未压缩源回读后重新打包成 12 位字节比较。16 位仅解开编码器自产的已核对 Level 10 单码流包装。有损 JPEG 通过 `JxlEncoderAddJPEGFrame` 写带重构数据的 JXL 容器。保留 DNG 位深和光度类型。IFD0 的 DNGVersion 与 DNGBackwardVersion 均设为 1.7.0.0。更新主图 Compression、SampleFormat、必要的 RowsPerStrip，重新生成 LONG 条带或分块表。
4. 未压缩大单条带按整行拆为每条至多 2,097,152 像素。已有多条带保持边界，末条可短。调度估算为 256 MiB 加最大处理段每像素 160 B、两倍标签字节数和最大 JPEG 输入段的 8 倍字节数。JPEG 完整段不能直接拆开，超预算可提高 `--memory-mb`。单段编解码有 1 GiB 缓冲上限。估算不代表实测进程峰值。取消在分块、条带及原生调用前后响应。
5. 临时文件完成后重新解析，按遍历序号比对目录关系，逐标签、逐辅助图核对数据，解码所有主图段并按源类型验证样本或重构字节。沿用引擎源指纹复核和原子无覆盖提交。`rewrite_uncompressed` 只提供未压缩测试源的透传重排。

## 验收记录 · 2026-12-13

[raw.pixls.us 的 Sigma sd Quattro 样本](https://raw.pixls.us/getfile.php/6757/nice/Sigma%20-%20sd%20Quattro%20-%203%3A2.DNG) 由[样本库](https://raw.pixls.us/json/getrepository.php)标注 CC0，源 SHA-256 为 `f10b385c16dc00c87cf7ee4857d037b91b4640c427d054b4696de7e158179089`。原片 DNG 1.3，5888 × 3776，单条 12 位 LinearRaw，3 张 JPEG 预览，6 个 TIFF 目录。压缩后 11 条，主图从 100,048,896 B 减到 24,393,725 B。含预览的整文件减少 **67.52%**。本机 dev、effort 7、6 个后端线程、默认 1024 MiB 调度预算，单次编码与回读耗时 6.261 s。详见 [相机报告](../out/m4/sigma.json)。

| 样本 | 输入 B | 输出 B | RAW 样本全等数 |
|---|---:|---:|---:|
| Sigma sd Quattro | 112,046,774 | 36,396,656 | 66,699,264 |
| 合成 16 位低八位随机噪声 | 18,875,392 | 10,252,559 | 9,437,184 |
| 合成 16 位规则渐变 | 18,875,392 | 18,935 | 9,437,184 |
| 合成 16 位大端 SubIFD | 22,318 | 1,704 | 10,653 |
| 合成 8 位小端 | 11,598 | 1,582 | 10,653 |

[交叉验证结果](../out/m4/metadata-crosscheck.json) 使用独立的 TIFF 解析器 tifffile 2026.12.12 和 imagecodecs 2026.11.11 自带的 libjxl 0.13.0。两条验证路径使用同一版本的 JPEG XL 算法库。脚本核对源和输出哈希、版本、压缩标记、数据类型、全部主图码值、Exif、GPS、预览和 Sigma 配置。相机 Exif 的 InteroperabilityTag 从 9638 改指 26198，目标目录 30 字节全等。尚未用 Adobe 软件或 darktable 人工验收。单张相机样本和规则渐变不能预测其他照片的压缩率。

```powershell
cargo test --offline -p imag2-adapters --test dng_roundtrip -- --include-ignored
# 只在需要导出合成样本时设置，目录内不能有同名样本
$env:IMAG2_DNG_FIXTURES = Join-Path (Get-Location) 'out/m4-new/input'
cargo test --offline -p imag2-adapters --test dng_roundtrip synthetic_linear_raw_fixtures
Remove-Item Env:IMAG2_DNG_FIXTURES
# 本机已在 out/m4-tools 隔离安装 tifffile 和 imagecodecs，另需 numpy
python scripts/dng_crosscheck.py --tools out/m4-tools --noise out/m4-new/noise.dng out/m4-new/input/smooth16-le.dng
python scripts/dng_crosscheck.py --tools out/m4-tools out/m4/report.json out/m4/noise.json out/m4/sigma.json
```

自动化覆盖三个位深 × 两种端序 × 单条和多条共 12 种布局的未压缩透传和压缩往返，另测拆分后末条仅一行、末样本低位翻转、目录与条带损坏、Exif/GPS/私有字段和预览篡改、预算、取消、缺库及源保护。CLI 与桌面共用任务后端。桌面已验收输入预览切换、预设加载、预检、批处理、运行中关窗保护和报告查看。两份桌面输出分别解码 11 条和 1 条，全部 RAW 样本、元数据和辅助图均通过核对。
