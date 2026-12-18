# 大图 JPEG：预算、JXL 重构与 AVIF 硬编

v44 本机验证使用 `Machi 馬吉 - The Herta Swimsuit (1).jpg`：49,095,241 B，8742×11656，101,896,752 像素，8 位 RGB，progressive JPEG，带 3144 B RGB ICC。原图 SHA-256 为 `2f85c5f8f15d5ce5280481c834a50356507d5dd63d0d3f5f95aade21f6dc644b`。样本不随源码或发布包分发。

## 为什么多个路径都失败

1. **输入像素预算**：默认 `max_pixels=100000000`。本图超出 1,896,752 像素，因此 JXL、NVIDIA AVIF、Intel AVIF，甚至先缩小再导出的工作流，都会先被输入准入拒绝。源尺寸检查用于限制原图读取和处理中间帧；输出较小不代表原图成本消失。桌面在设置中调整“像素上限”，CLI 用 `--max-pixels 120000000`。
2. **JXL 内存准入**：提高像素预算后，严格 JPEG→JXL **编码**估计约需 9768 MiB，仍高于默认 4096 MiB，需要 `--memory-mb 12288`；编码估算为 `像素数×96 + JPEG源字节数×8 + 64MiB`。v46 起 **JXL→JPEG 恢复**使用独立的 `像素数×32 + JXL源字节数×8 + 64MiB`：本图的 41,745,098B 严格 JXL 估计 3492.1MiB，提高像素上限后在默认 4096MiB 下即可恢复（实测约 4.15s，提交约 1980MiB）。这些估算与真实峰值不等同，CLI 报告的 `peak_memory_bytes` 是调度预约峰值，不是工作集测量。
3. **AVIF/HEIC 硬编尺寸**：当前单帧硬件路径要求处理后宽高均为 256–8192 的偶数，另受设备限制。本图原尺寸两轴均超限，提高资源预算不会改变硬编尺寸。需要显式缩放/裁剪；保持原尺寸的硬件网格输出尚未实现。
4. **Intel 大图 AV1 level**：即使显式缩到 6144×8192（50,331,648 像素），本机 oneVPL 自动选 level 7.3，写出 `seq_level_idx=23`；libaom 拒绝：`Value 23 of seq_level_idx[0] is not yet defined`。这与源 JPEG 是否 progressive、ICC 或中文文件名无关：合成 NV12 大图也可复现。v44 在本地 Intel AV1 编码/显存转码之后、生成 av1C 之前，将超出 Level 6.x 最大单帧像素数 35,651,584 且 level 为 20–23 的受限 Main 单关键帧规范化为 `31`（Maximum parameters）。只改 level 位，保留 tier、尺寸、颜色和压缩图像数据；不重写外部输入，不影响小图或 NVIDIA/HEVC，仍必须通过独立完整回读。

AV1 [Annex A](https://raw.githubusercontent.com/AOMediaCodec/av1-spec/master/annex.a.levels.md) 明确列出 Level 6.x 的 `MaxPicSize=35651584`；7.x 尚未定义，索引 31 用于不符合其他 level 的大尺寸静态图像。Maximum parameters 不保证所有外部读取器都能处理大图，需符合读取器自身的尺寸和内存能力。

## 使用方式

在项目根目录，原尺寸 JPEG → JXL 逐字节归档：

```powershell
.\target\release\imag2.exe run --workflow examples/jpeg-to-jxl.json 'Machi 馬吉 - The Herta Swimsuit (1).jpg' --output out/my-jxl --workers 1 --backend-threads 8 --max-pixels 120000000 --memory-mb 12288 --report out/my-jxl-report.json
```

恢复时用 `examples/jxl-to-jpeg.json`、输入上一步的 JXL，并同样传入像素上限；本图提高 `--max-pixels` 后默认 4096MiB 已足够恢复，不再需要编码时的 12288MiB。还原文件的 SHA-256 必须与原 JPEG 相同。严格归档不能加缩放、Strip 或色彩转换；需要改像素时另用普通 JXL 工作流。

### v45：少量大任务配内部多线程

v45 已将严格压缩、独立重构校验和 JPEG 恢复接上 libjxl 内部 runner。上面的 8 线程是单张大图的手动配置，12 线程也合适；v47 起未显式指定时每任务默认 4 个内部线程，不随 `--workers` 变化。v44 严格路径没有设置 runner，传线程数不会产生同样效果；普通像素 JXL 原已支持内部多线程。

本图三轮完整压缩与重构校验的墙钟中位数，1/4/8/12/24 内部线程分别为 9.565/6.416/5.906/5.785/5.609 秒。8→12 约再快 2%，12→24 约再快 3%；恢复在 12→24 时约 4.07 秒不变。因此不推荐仅为满核把每项一律设为 24。JPEG 解析和重构写出存在串行阶段，24 线程时完整压缩平均也仅约 2.20 核。

从 1 增到 24 线程，工作集峰值中位数约 3280–3293MiB，提交峰值约 6403→6477MiB，内部线程没有复制完整的大图工作区；但提交内存明显高于工作集，压缩方向仍保留原有约 9768MiB 的保守准入估计。本图用 12GiB 预算、1 文件 worker；多图应先按估计能同时容纳几项选择文件并发，再为每项选内部线程。v45/v46 实测点（每项 8–12 内部线程）仍可显式使用；v47 默认改为每任务 4 线程，面向用户自行提高文件并发的配置，不表示单张大图上 4 线程更快。4GiB 下的四份 3840×5120 样本实测，2 worker×8 线程已接近最佳吞吐，4 worker 仍只准入两项、没有额外收益。完整数据、口径和可复跑脚本见[基准](BENCHMARKS.md)。这不是把系统内存硬限制到该预算，也不构成其他图像/机器的保证。

### v46：恢复阶段独立估算，让有限内存容纳第二个任务

恢复的实测提交峰值远低于编码：101.9MP 原图 1/8/12 内部线程恢复约 1965–1980MiB，而严格 JXL 编码约 6403–6477MiB。v46 把恢复估算独立为 `像素数×32 + JXL源字节数×8 + 64MiB`（本图 3492.1MiB），编码估算不变（9767.5MiB）。因此本图提高像素上限后默认 4096MiB 能恢复；12288MiB 预算下 `--workers 2 --backend-threads 12` 可同时容纳两个大图恢复任务：三轮完整批次墙钟中位数 **8.126→4.323s（约1.88×）**，平均 CPU 由 1.37→2.71 核，调度预约峰值 9711.4→6984.3MiB，两个输出均逐字节还原。这里仍是保守准入估算；7 张真实照片的恢复提交峰值低于估算 1.76–2.29 倍，范围与证据见[基准](BENCHMARKS.md)。

### v47：默认每任务 4 个内部线程

v47 把桌面、CLI 和库默认 `backend_threads` 固定为 **4**，并取消按 CPU/worker 自动分摊。文件并发默认仍为 2：例如 `--workers 6` 且不传 `--backend-threads` 时，调度配置是 6 个文件 worker、每任务 4 个内部线程，是否同时运行仍由内存/像素准入决定。显式 `--backend-threads`（CLI）或 `--backend-threads N`（桌面启动）仍可覆盖为 1..64。这是按用户使用方式调整默认值，不是新的性能排序；单图实测的 8–12 线程点仍是 v45/v46 数据。

NVIDIA/Intel AVIF 分别加载 [NVIDIA 8K 示例](../examples/nvidia-avif-8k.json)或 [Intel 8K 示例](../examples/intel-avif-8k.json)：

```powershell
.\target\release\imag2.exe run --workflow examples/nvidia-avif-8k.json 'Machi 馬吉 - The Herta Swimsuit (1).jpg' --output out/my-avif --workers 1 --backend-threads 2 --max-pixels 120000000 --memory-mb 12288 --report out/my-avif-report.json
```

示例明确先转为 sRGB、等比例适配到 8192 方框，再以 Q88/8 位/4:2:0 硬编；这张 3:4 图得到 6144×8192。此路线的 JPEG 解码、ICC 转换与缩放由软件处理，AV1 编码由所选硬件执行。原 JPEG 为 progressive，不能直接交现有仅支持 baseline420 的 Intel/NVIDIA JPEG 专用硬解路径；AVIF 编码器的普通软件输入没有这个 baseline 限制。

8192 方框不是任意比例的自动偶数修正器：其他源可能四舍五入出奇数边长，或保留低于256的边长。此时预检仍拒绝；明确选择合规的偶数尺寸或加偶对齐裁剪。示例不静默改变用户的动作。若显卡不支持该尺寸，按实际报错选择更小的输出。

## 验证与边界

[验收脚本](../scripts/large_jpeg_acceptance.py)在新目录记录默认预算拒绝、仅增加像素后内存拒绝、两家原尺寸硬编拒绝，以及原图 JXL→JPEG 哈希还原和两家 6144×8192 AVIF 成功。生产独立 libheif 全图解码之外，Pillow 再完整读取两家 AVIF；源与 EXE 前后哈希核对。运行：

```powershell
python -B scripts/large_jpeg_acceptance.py 'Machi 馬吉 - The Herta Swimsuit (1).jpg' --out out/new-large-jpeg-check
```

合成大图 ignored 回归 `intel_large_portrait_avif_has_independent_full_decode` 覆盖 NV12/P010 8/10 位、主机输入硬编、同会话 D3D11 surface 转码和独立软件完整解码；字段单测检查仅一个字节的 level 位改变、av1C 同步、重复处理不变、损坏输入拒绝及小图字节不变。本机样本不是跨驱动/显卡/读取器的兼容保证。逐次耗时仅供诊断，不作为性能基准。默认像素、内存、路由和质量参数保持原有值。
