# imag2

流程优先的原生批量图像工作站：Rust 核心、GPUI 桌面与命令行共用同一套工作流引擎。支持普通像素转换、逐字节 JPEG ↔ JPEG XL 重构、DNG 显影与实验性 CFA 无损归档、AVIF/HEIC 硬件编解码，以及 libvips 原生操作。

## 下载

最新版：请前往 [GitHub Releases](https://github.com/hzq1991-a11y/imag2/releases/latest) 下载 Windows x64 便携包和对应的源码归档。

当前 **v27** 重点：

- 新增 imag2 专用 Bayer CFA 无损归档（`dng_cfa_jxl`）与逐字节恢复（`dng_cfa_restore`）。
- 归档 DNG 可在程序内直接重新输入、快速预览、工作流预览及显影，无需外部解包工具。
- 归档和恢复都会校验 SHA-256；损坏或不兼容的外部 CFA JXL 会明确拒绝。
- 保留原片是推荐做法；该归档是 imag2 自有实验格式，不保证第三方 RAW 软件可读取。

## 快速开始

Windows x64 便携包解压后直接运行 `imag2-desktop.exe` 或 `imag2.exe`，无需管理员权限。请保留同级的 `third_party/`、`licenses/` 和 `examples/` 目录。首次使用可运行：

```powershell
.\imag2.exe doctor
.\imag2.exe run --workflow examples/srgb-png.json .\photos --output .\converted --report report.json
```

CFA 归档与恢复：

```powershell
.\imag2.exe run --workflow examples/dng-cfa-jxl.json source.dng --output archived --report archive.json
.\imag2.exe run --workflow examples/srgb-png.json archived\source_imag2_cfa.dng --output rendered --report render.json
.\imag2.exe run --workflow examples/dng-cfa-restore.json archived\source_imag2_cfa.dng --output restored --report restore.json
```

示例工作流在 [`examples/`](examples)，参数和边界见 [`docs/`](docs)，桌面操作见 [`apps/desktop/README.md`](apps/desktop/README.md)。

## 从源码构建

要求 Windows x64、Rust 1.90+ 与 MSVC 构建工具。GPU 所需的头文件已随仓库提供；运行库二进制不存入 Git，可由发布包或 `imag2 deps --install` 获取。

```powershell
cargo build --release -p imag2-cli -p imag2-desktop
.\target\release\imag2.exe deps --install

# 运行测试
cargo test --workspace
```

`cargo build --offline` 仅在本地 Cargo 缓存和 vendored 依赖完整时使用。打包脚本 `scripts/package_release.py` 面向已准备好本机运行库和 Release 二进制的发布流程，具体输入路径见脚本。

## 项目结构

| 路径 | 内容 |
| --- | --- |
| `crates/imag2-core` | 工作流、参数、错误和后端契约 |
| `crates/imag2-engine` | DAG 编译、规划、调度和原子提交 |
| `crates/imag2-adapters` | libvips、libjxl、元数据、DNG 与硬件适配 |
| `crates/imag2-app` | 导入、预设、预览、缓存和共享服务 |
| `apps/cli` | 诊断、预检、批处理与报告 |
| `apps/desktop` | GPUI Kit 桌面界面 |
| `examples/`、`docs/`、`scripts/` | 预设、文档和验收脚本 |

## 许可证

本项目源代码按 **GNU GPL v3.0 或更高版本（GPL-3.0-or-later）** 发布，见 [COPYING](COPYING)。

完整 Windows 运行包包含 libvips x64 All 中的 GPL/LGPL 组件（例如 Poppler、FFTW、libimagequant、libheif 和 libde265），以及 Apache-2.0、BSD、MIT、zlib 等组件。为保持完整功能并满足兼容性，项目整体采用 GPL-3.0-or-later；第三方组件继续保留各自许可证和版权声明。详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 和 [SOURCE-OFFER.md](SOURCE-OFFER.md)。

本软件按“原样”提供，不附带任何明示或暗示担保。硬件编解码、HEVC 专利和第三方库的适用性由使用者自行评估。
