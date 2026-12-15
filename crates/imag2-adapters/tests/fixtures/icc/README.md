# ICC 测试夹具

三个 profile 均直接来自 [saucecontrol/Compact-ICC-Profiles](https://github.com/saucecontrol/Compact-ICC-Profiles/tree/bdd84663061bc4ae95ca70decff54f581e27f702)，固定 commit `bdd84663061bc4ae95ca70decff54f581e27f702`，许可 **CC0-1.0**。未自行修改其 ICC 字节。

| 本地文件 | 上游路径 | SHA-256 |
| --- | --- | --- |
| [sRGB.icc](sRGB.icc) | `profiles/sRGB-v4.icc` | `c56e1685d888f5edb92fe07f2750f387f8fe8e91b32ff8fb0b56bfbbb9458353` |
| [DisplayP3.icc](DisplayP3.icc) | `profiles/DisplayP3-v4.icc` | `cb51de38e482ee974c0c76b9689e16aad04bad16e226fed2f30c842d15ff3a3d` |
| [sGrey.icc](sGrey.icc) | `profiles/sGrey-v4.icc` | `00c0f94e09127520a17dc0e1d9264b5702081d96dbdb1549ee88e3631ce42a9d` |

原始仓库归档、解压后的完整 profile 集与上游 license 随工程保存在 `third_party/downloads/`、`third_party/sources/Compact-ICC-Profiles-bdd84663061bc4ae95ca70decff54f581e27f702/`。来源与归档哈希另见 [原生依赖锁文件](../../../../../third_party/dependencies.lock.json)。

测试在内存生成色块与源容器，不依赖外部照片。`icc_raster.rs` 覆盖有界提取、32 个有 profile 跨格式组合与拒绝边界；`icc_native.rs` 用独立 RGB/XYZ/Lab 公式和经过公开参考值校验的 CIEDE2000 比较 512 个 Display P3 色块到 sRGB 的转换，同时核验输出 profile 色度矩阵、Alpha、操作顺序和真实 GRAY 通道兼容性。
