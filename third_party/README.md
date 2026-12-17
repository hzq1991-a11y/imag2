# 原生依赖与来源

2026-12-12 已核对上游最新稳定发行版，并实际通过 ABI、ICC 与 JPEG 字节重构测试。运行库与源码均已下载，机器可读记录见 [dependencies.lock.json](dependencies.lock.json)。以后升级先查最新稳定版，验收后更新锁定版本，不能只沿用历史交接版本。

| 组件 | 当前版本 | 运行库目录 | 源码 |
| --- | --- | --- | --- |
| libvips | 8.19.0 | [官方 x64 All 包](libvips-all-8.19.0/vips-dev-8.19/) | [完整发行源码](sources/vips-8.19.0/) |
| libjxl | 0.13.0 | [官方 Windows x64 包](libjxl-0.13.0/x64-windows/) | [源码树](sources/libjxl-0.13.0/) |
| Little CMS | 2.20 | 随 libvips 包的 `bin/liblcms2-2.dll` | [完整发行源码](sources/lcms2-2.20/) |
| Compact ICC Profiles | bdd84663061bc4ae95ca70decff54f581e27f702 | 只作 CC0 测试夹具 | [profiles 与许可](sources/Compact-ICC-Profiles-bdd84663061bc4ae95ca70decff54f581e27f702/) |
| NVIDIA codec headers | n13.1.15.0 / SDK 13.1.15 | 系统驱动 DLL，要求 610.0+ | [原始 MIT 头文件](nv-codec-headers/include/ffnvcodec/) |
| Intel oneVPL headers | 2.17.0 | 系统 libvpl.dll，本机 2.16.0.0 | [公开头文件](libvpl/include/vpl/) / [MIT](libvpl/LICENSE) |

完整源码归档和原始二进制归档保留在 [downloads](downloads/)。锁文件逐项记录 URL、SHA-256、哈希来自上游还是本地计算，以及解压目录。libvips 的底层 codec/GLib 版本另见发行包内 [versions.json](libvips-all-8.19.0/vips-dev-8.19/versions.json)。

## 搜索根与用户级安装（2026-12-14）

v11 已复核 libvips、libjxl 的发布归档和哈希。按需安装使用编译时内嵌的清单，外置清单只作诊断。先实际探测，再对缺失项搜索各运行库根的 `downloads`，没有通过 SHA-256 的本地归档时才按设置联网。只读检测不执行 FFmpeg。显式路径无效时请修正或取消该覆盖。代理用法见 [README](../README.md)。

可选的 [Gyan FFmpeg 9.1 essentials](https://github.com/GyanD/codexffmpeg/releases/tag/9.1) 归档为 119,467,219 字节，不放进测试包。`imag2 deps --install --with-ffmpeg` 可补装至 `ffmpeg-9.1/bin/ffmpeg.exe`，保留随包的许可文件。仅在需要 NVIDIA 兼容桥时将 `IMAG2_FFMPEG` 设为检测报告中的绝对路径。默认仍走显卡驱动。HEIC 验证库由测试包提供，系统 tar 和显卡驱动由系统或厂商提供。

三个受管根依次为 exe 旁的 `third_party/` → `%LOCALAPPDATA%\imag2\runtime\` → 仅当 exe 位于项目 `target/` 下时的本仓库 `third_party/`。libvips 和 libjxl 也识别这些根下的 `bin`。FFmpeg 另查 `ffmpeg/bin` 和系统 PATH。DLL 不从图片父目录、cwd 或 PATH 查找。

- 便携包：把发行 zip 里的 `third_party/` 与 exe 放在同一目录即可，无需安装、无需管理员。
- 用户级安装：`imag2 deps --install`（桌面在“关于”页）把归档校验后解到 `%LOCALAPPDATA%\imag2\runtime\`，归档缓存在其 `downloads/`；删掉 `%LOCALAPPDATA%\imag2` 即卸载。`--offline` 只复用已验证的本地归档。
- 只读检测：`imag2 deps` 真正加载 libvips/libjxl/HEIC 后再报告版本与路径，缺必需库时退出 1；它不联网。
- 安装器只接受 `https://`，按本文件锁定的 SHA-256 逐档校验；下载写 `.part` 后原子改名，解压先落 staging 再整体 rename，失败不会覆盖已工作的安装。`IMAG2_VIPS_DLL`、`IMAG2_JXL_DLL`、`IMAG2_HEIF_DLL` 与 `--vips-library`/`--jxl-library` 仍是权威覆盖。

## 加载约定

- **libvips 是核心启动组件**，保持进程级一次初始化与固定线程数。优先使用当前可执行文件或源码工程旁的已验收版本，再考虑 `VIPSHOME`/系统；`--vips-library` / `IMAG2_VIPS_DLL` 始终是权威覆盖。
- **libjxl 延迟加载**：普通服务/桌面启动与 JPEG/PNG/WebP/TIFF 像素任务只注册代理。首次 JPEG/JXL 重构预检、探测或执行才解析符号，`OnceLock` 缓存成功或失败，库句柄跟随后端存活。`doctor` 是用户主动要求完整诊断，会触发加载。
- **Little CMS** 的校验符号在首次 ICC 能力检查时解析并缓存。它也是官方 libvips 构建的直接 DLL 依赖，因此 Windows 会随核心库映射它；独立 `libloading` 无法把发行包的直接导入改成真正首次任务加载。若要进一步拆分，需单独构建 libvips。GLib/基础 codec 同理。
- Windows 使用 `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS`，只添加 DLL 所在目录的依赖搜索语义，不修改全局 PATH。保持整个 `bin` 目录及配套依赖，不能只拷一个 DLL。
- 可选组件未探测时报告 `available=false`、无版本与 `not probed; loaded on first ...`。注册不等于能力可用。`AppService.components()` 是构造时的探测快照；注册表的 `statuses()` 可查询代理当前缓存状态。
- **GPU SDK 直连**（2026-12-13）：两套头文件均核对最新稳定 tag 后固定；归档和哈希在锁文件中。适配器的 `build.rs` 用已锁定的 `cc` 编译两份 C++17 原生桥，不链接 CUDA/oneVPL 导入库，不需要 CUDA Toolkit。运行时仅从 System32 延迟加载驱动库，普通任务不加载；失败缓存到重启。Intel 使用硬件实现，NVIDIA 默认直连、显式 `IMAG2_FFMPEG` 才选兼容桥。两家 AV1/HEVC 8/10 位编解码共 16 项通过，详见 [验收](../docs/GPU-DIRECT.md)。
- **HEIC 独立读回**（2026-12-13）。从 [libheif 1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7) 与 [libde265 1.1.3](https://github.com/strukturag/libde265/releases/tag/v1.1.3) 的官方发行源码构建 [heif.dll](heif-verify/bin/heif.dll) 和 [libde265.dll](heif-verify/bin/libde265.dll)。仅 HEIC 编码验证会加载，`IMAG2_HEIF_DLL` 可指定 `heif.dll` 的绝对路径。该构建内置 HEVC 解码后端，动态链接 libde265，关闭外部插件发现。Windows 仅从 DLL 所在目录和 System32 查找其依赖。保持 libvips 包中的 `libheif.dll` 不变，AVIF 仍由它验证。Intel 和 DNG 写入尚未开放。

### 重建 HEIC 验证库

使用 Python 3.12、CMake 4.3.1、VS 2022 x64 Release。在项目根目录运行 `python scripts/build_heif_verify.py`，仅核验用 `python scripts/build_heif_verify.py --verify-only`。脚本检查发行归档 SHA-256，已有源码目录会复用。验证时检查库版本、唯一 HEVC 解码器及 [上游样图](sources/libheif-1.23.7/examples/example.heic) 的整帧解码。本次 1280×854 RGB8 去除行填充后 SHA-256 为 `e724f687fa08242f0242ecaea6fdf27c285c69acc8be7e7b69f8f1727a6560f2`。两库均为 LGPL-3.0-or-later，许可声明见 [libheif](sources/libheif-1.23.7/libheif/api/libheif/heif.h) 和 [libde265](sources/libde265-1.1.3/libde265/de265.h)。发布前还需核查 HEVC 专利许可和 MSVC 运行时。

## 解压与构建事实

libjxl 官方 ZIP 使用 Deflate64，Windows 自带 `Expand-Archive` 不能完整读取；安装器使用同一发行版的官方 `.7z`。本机 `%SystemRoot%\System32\tar.exe`（bsdtar）实测可直接列出并解压该 7z，因此 imag2 不依赖 [7zr.exe](https://www.7-zip.org/a/7zr.exe)（历史手工步骤仍保留该工具，它不是运行依赖）。

```powershell
.\third_party\downloads\7zr.exe x .\third_party\downloads\libjxl-v0.13.0-win-x64.7z -o.\third_party\libjxl-0.13.0 -y
```

libjxl 源码 tar.gz 保留了全部归档内容；本机 tar 不能创建 `tools/benchmark/metrics/` 中的 12 个 POSIX shell 脚本符号链接。头文件、codec 源码均已解出；该树没有递归取得上游 git submodule，不能声称已经具备从零构建整个上游工具链的全部依赖。imag2 本轮使用官方预编译 DLL，并用下载的对应版本头文件核对接口。

历史 `libjxl-0.11.1`、Sharp/libvips 8.18.7 与相关旧下载保留用于追溯，不进入当前默认搜索；最低验收版本为 libjxl 0.13.0、libvips 8.19.0、LCMS 2.20。

## 许可证

libjxl 为 BSD-3-Clause，完整发行包携带 [licenses](libjxl-0.13.0/x64-windows/licenses/)（含 brotli/highway 等）；libvips 为 LGPL-2.1-or-later，原文随 [vips 源码](sources/vips-8.19.0/)；LCMS 为 MIT，原文随 [LCMS 源码](sources/lcms2-2.20/)；ICC 夹具为 CC0-1.0，见 [上游 license](sources/Compact-ICC-Profiles-bdd84663061bc4ae95ca70decff54f581e27f702/license)。

这些是本地开发依赖。2026-12-14 起已有可移植测试包（`scripts/package_release.py`，固定 79 个 DLL 清单），但 M6-08 仍欠完整传递依赖许可清单、可替换动态库与对应源码获取说明、代码签名与干净机验收。不要把当前开发目录直接当作已经审完的发行包。
