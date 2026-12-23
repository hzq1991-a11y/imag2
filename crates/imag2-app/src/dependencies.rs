//! Native dependency inventory. `check` only inspects; `install` is the sole
//! path that may download, and only after the user explicitly asks for it.
use crate::AdapterConfig;
use imag2_adapters::{JxlBackend, VipsBackend, hardware};
use imag2_core::{ProcessingBackend, native_path};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const LOCK: &str = "dependencies.lock.json";
const EMBEDDED_LOCK: &str = include_str!("../../../third_party/dependencies.lock.json");
const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct InstallOptions {
    pub offline: bool,
    /// None reads the environment, "off" forces a direct connection.
    pub proxy: Option<String>,
    pub with_ffmpeg: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DependencyStatus {
    pub name: String,
    pub version: String,
    pub path: Option<PathBuf>,
    pub available: bool,
    /// The installer can obtain this item itself.
    pub installable: bool,
    /// Loaded from the per-user runtime directory rather than beside the app.
    pub installed: bool,
    /// Needed for the ordinary JPEG/PNG/WebP/TIFF pipeline.
    pub required: bool,
    pub detail: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct DependencyReport {
    pub items: Vec<DependencyStatus>,
    pub runtime_dir: Option<PathBuf>,
    pub lock: Option<PathBuf>,
    pub message: Option<String>,
}
impl DependencyReport {
    pub fn ok(&self) -> bool {
        self.items
            .iter()
            .all(|item| !item.required || item.available)
    }
    pub fn item(&self, name: &str) -> Option<&DependencyStatus> {
        self.items.iter().find(|item| item.name == name)
    }
}
#[derive(Deserialize)]
struct Lock {
    dependencies: Vec<LockEntry>,
}
#[derive(Deserialize)]
struct LockEntry {
    name: String,
    binary: Option<LockBinary>,
}
#[derive(Deserialize)]
struct LockBinary {
    archive: Option<String>,
    url: Option<String>,
    sha256: Option<String>,
    runtime: Option<String>,
}
/// Extraction layout is part of the accepted bundle, so it is pinned here
/// while the hashes and URLs stay in the lock file.
struct Spec {
    lock_name: &'static str,
    top: &'static str,
    target: &'static str,
}
const SPECS: [Spec; 3] = [
    Spec {
        lock_name: "libvips",
        top: "vips-dev-8.19",
        target: "libvips-all-8.19.0/vips-dev-8.19",
    },
    Spec {
        lock_name: "libjxl",
        top: "x64-windows",
        target: "libjxl-0.13.0/x64-windows",
    },
    Spec {
        lock_name: "ffmpeg",
        top: "ffmpeg-9.1-essentials_build",
        target: "ffmpeg-9.1",
    },
];

fn runtime_dir() -> Option<PathBuf> {
    imag2_adapters::runtime::user_root()
}
fn lock_path() -> Option<PathBuf> {
    imag2_adapters::runtime::roots()
        .into_iter()
        .map(|root| root.join(LOCK))
        .find(|path| path.is_file())
}
fn parse_lock(path: Option<&Path>) -> std::result::Result<Lock, String> {
    let text = match path {
        Some(path) => {
            fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?
        }
        None => EMBEDDED_LOCK.to_owned(),
    };
    serde_json::from_str(&text).map_err(|error| format!("invalid {LOCK}: {error}"))
}
fn entry<'a>(lock: &'a Lock, name: &str) -> Option<&'a LockEntry> {
    lock.dependencies.iter().find(|item| item.name == name)
}
fn binary<'a>(lock: &'a Lock, name: &str) -> Option<&'a LockBinary> {
    entry(lock, name)?.binary.as_ref()
}
/// Inspect every dependency without changing the process environment or
/// touching the disk outside read-only probes.
pub fn check(config: &AdapterConfig) -> DependencyReport {
    let runtime = runtime_dir();
    let lock = lock_path();
    let parsed = parse_lock(lock.as_deref());
    let under_runtime = |path: &Path| runtime.as_ref().is_some_and(|root| path.starts_with(root));
    let mut items = Vec::new();
    match VipsBackend::load(
        config.vips_library.as_deref(),
        config.backend_threads.max(1),
    ) {
        Ok(backend) => items.push(DependencyStatus {
            name: "libvips".into(),
            version: backend.version(),
            path: Some(backend.library_path().to_owned()),
            available: true,
            installable: true,
            installed: under_runtime(backend.library_path()),
            required: true,
            detail: format!(
                "JPEG/PNG/WebP/TIFF 像素、ICC/LCMS 转换与元数据。{}",
                backend.extension_status()
            ),
        }),
        Err(error) => items.push(DependencyStatus {
            name: "libvips".into(),
            version: String::new(),
            path: None,
            available: false,
            installable: true,
            installed: false,
            required: true,
            detail: format!("不可用：{}", brief(&error.to_string())),
        }),
    }
    match JxlBackend::load(config.jxl_library.as_deref()) {
        Ok(backend) => items.push(DependencyStatus {
            name: "libjxl".into(),
            version: backend.version(),
            path: Some(backend.library_path().to_owned()),
            available: true,
            installable: true,
            installed: under_runtime(backend.library_path()),
            required: true,
            detail: "JPEG ↔ JXL 字节重构与普通 JXL 像素".into(),
        }),
        Err(error) => items.push(DependencyStatus {
            name: "libjxl".into(),
            version: String::new(),
            path: None,
            available: false,
            installable: true,
            installed: false,
            required: true,
            detail: format!("不可用：{}", brief(&error.to_string())),
        }),
    }
    {
        // The jpegli bridge ships inside imag2's own third_party tree (no
        // download). The probe is explicit: dependency checks are allowed to
        // load it; registration and ordinary JPEG jobs never do.
        let jpegli = imag2_adapters::LazyJpegli::new(config.jpegli_library.as_deref());
        let status = jpegli.probe_component();
        let path = jpegli.library_path().map(Path::to_path_buf);
        items.push(DependencyStatus {
            name: "jpegli".into(),
            version: status.version.unwrap_or_default(),
            installed: path.as_deref().is_some_and(under_runtime),
            path,
            available: status.available,
            installable: false,
            required: true,
            detail: if status.available {
                "JPEG 编码（jpegli 0.12.0，RGB8 → JPEG；随程序附带，首次 jpegli 编码时懒加载）".into()
            } else if config.jpegli_library.is_some() || std::env::var_os("IMAG2_JPEGLI_DLL").is_some() {
                format!("不可用：{}", brief(&status.detail))
            } else {
                format!(
                    "不可用：{}；随程序附带 third_party/jpegli-0.12.0/bin/jpegli.dll，请重新解压完整包",
                    brief(&status.detail)
                )
            },
        });
    }
    items.push(match hardware::probe_heif() {
        Ok(path) => DependencyStatus {
            name: "heif-verify".into(),
            version: "1.23.7".into(),
            installed: under_runtime(&path),
            path: Some(path),
            available: true,
            installable: false,
            required: false,
            detail: "HEIC 独立读回（硬件编码验证）".into(),
        },
        Err(error) => DependencyStatus {
            name: "heif-verify".into(),
            version: String::new(),
            path: None,
            available: false,
            installable: false,
            installed: false,
            required: false,
            detail: format!(
                "不可用：{}；随完整测试包分发，需源码构建才能重新生成",
                brief(&error)
            ),
        },
    });
    items.push(match hardware::ffmpeg_path() {
        Ok(path) => DependencyStatus {
            name: "ffmpeg".into(),
            version: String::new(),
            installed: under_runtime(&path),
            path: Some(path),
            available: true,
            installable: true,
            required: false,
            detail: "已定位程序，未执行。仅显式设置 IMAG2_FFMPEG 时使用兼容桥。".into(),
        },
        Err(error) => DependencyStatus {
            name: "ffmpeg".into(),
            version: String::new(),
            path: None,
            available: false,
            installable: true,
            installed: false,
            required: false,
            detail: format!(
                "未发现：{}（可选，不影响直连硬件路径）",
                brief(&error.to_string())
            ),
        },
    });
    items.push(match system_tar() {
        Ok(path) => DependencyStatus {
            name: "tar".into(),
            version: String::new(),
            installed: false,
            path: Some(path),
            available: true,
            installable: false,
            required: false,
            detail: "Windows 自带 bsdtar，用于解压官方运行库包".into(),
        },
        Err(error) => DependencyStatus {
            name: "tar".into(),
            version: String::new(),
            path: None,
            available: false,
            installable: false,
            installed: false,
            required: false,
            detail: error,
        },
    });
    for item in &mut items {
        let overridden = match item.name.as_str() {
            "libvips" => {
                config.vips_library.is_some() || std::env::var_os("IMAG2_VIPS_DLL").is_some()
            }
            "libjxl" => config.jxl_library.is_some() || std::env::var_os("IMAG2_JXL_DLL").is_some(),
            "jpegli" => {
                config.jpegli_library.is_some() || std::env::var_os("IMAG2_JPEGLI_DLL").is_some()
            }
            "ffmpeg" => std::env::var_os("IMAG2_FFMPEG").is_some(),
            _ => false,
        };
        if overridden && !item.available {
            item.installable = false;
            item.detail = format!("请先修正或取消显式路径。{}", item.detail);
        }
    }
    let message = parsed.err();
    DependencyReport {
        items,
        runtime_dir: runtime,
        lock,
        message,
    }
}

/// Download and unpack the pinned official runtime archives into the per-user
/// directory. Existing verified copies are reused; nothing is fetched in
/// `offline` mode and a failed verification never replaces a working install.
pub fn install(config: &AdapterConfig, offline: bool, log: impl FnMut(&str)) -> DependencyReport {
    manage_with_options(
        config,
        true,
        &InstallOptions {
            offline,
            ..Default::default()
        },
        log,
    )
}

pub fn manage_with_options(
    config: &AdapterConfig,
    install_dependencies: bool,
    options: &InstallOptions,
    mut log: impl FnMut(&str),
) -> DependencyReport {
    let mut initial = check(config);
    if !install_dependencies {
        return initial;
    }
    let mut message = Vec::new();
    let mut missing = Vec::new();
    for spec in SPECS {
        if spec.lock_name == "ffmpeg" && !options.with_ffmpeg {
            continue;
        }
        let status = initial.item(spec.lock_name).expect("known dependency");
        if status.available {
            log(&format!("{} 已可用，跳过", spec.lock_name));
        } else if !status.installable {
            message.push(format!(
                "{} 显式路径无效，请修正或取消后重试",
                spec.lock_name
            ));
        } else {
            missing.push(spec);
        }
    }
    if missing.is_empty() {
        if !message.is_empty() {
            initial.message = Some(message.join("；"));
        }
        return initial;
    }
    let runtime = match runtime_dir() {
        Some(path) => path,
        None => {
            let mut report = check(config);
            report.message = Some("无法确定应用数据目录（LOCALAPPDATA 未设置）".into());
            return report;
        }
    };
    // External manifests are informational. Only the compiled manifest can
    // authorize a download, digest or extraction path.
    let lock = match parse_lock(None) {
        Ok(lock) => lock,
        Err(error) => {
            let mut report = check(config);
            report.message = Some(error);
            return report;
        }
    };
    let tar = match system_tar() {
        Ok(path) => path,
        Err(error) => {
            let mut report = check(config);
            report.message = Some(error);
            return report;
        }
    };
    if let Err(error) = fs::create_dir_all(&runtime) {
        let mut report = check(config);
        report.message = Some(format!("无法创建 {}：{error}", runtime.display()));
        return report;
    }
    for spec in missing {
        let Some(binary) = binary(&lock, spec.lock_name) else {
            message.push(format!("锁文件缺少 {} 的运行库记录", spec.lock_name));
            continue;
        };
        let Some(archive_name) = binary
            .archive
            .as_deref()
            .and_then(|path| Path::new(path).file_name())
        else {
            message.push(format!("锁文件缺少 {} 的归档名", spec.lock_name));
            continue;
        };
        let Some(sha256) = binary.sha256.as_deref() else {
            message.push(format!("锁文件缺少 {} 的 SHA-256", spec.lock_name));
            continue;
        };
        let url = binary.url.as_deref();
        let installed_dll = runtime.join(native_path(
            binary.runtime.as_deref().expect("pinned runtime"),
        ));
        let target = native_path(spec.target);
        let archive = runtime.join("downloads").join(archive_name);
        let source = find_archive(&archive, archive_name, sha256);
        let archive = match source {
            Some(path) => path,
            None => {
                let Some(url) = url else {
                    message.push(format!("{}：无可用下载地址", spec.lock_name));
                    continue;
                };
                if options.offline {
                    message.push(format!("{}：离线模式下没有可用的本地归档", spec.lock_name));
                    continue;
                }
                log(&format!("下载 {} → {}", url, archive.display()));
                match download(url, &archive, sha256, options.proxy.as_deref(), &mut log) {
                    Ok(()) => archive,
                    Err(error) => {
                        message.push(format!("{}：{error}", spec.lock_name));
                        continue;
                    }
                }
            }
        };
        log(&format!(
            "解压 {} → {}",
            archive.display(),
            runtime.join(&target).display()
        ));
        if let Err(error) = unpack(
            &tar,
            &archive,
            &runtime,
            spec.top,
            &target,
            sha256,
            &installed_dll,
        ) {
            message.push(format!("{}：{error}", spec.lock_name));
        }
    }
    let mut report = check(config);
    if options.with_ffmpeg
        && report.item("ffmpeg").is_some_and(|item| !item.available)
        && message.is_empty()
    {
        message.push("未找到可用的 FFmpeg 程序".to_owned());
    }
    report.message = (!message.is_empty()).then(|| message.join("；"));
    report
}

/// UI/CLI entry point: check by default, install only when asked.
pub fn manage(
    config: &AdapterConfig,
    install_dependencies: bool,
    offline: bool,
    log: impl FnMut(&str),
) -> DependencyReport {
    if install_dependencies {
        install(config, offline, log)
    } else {
        check(config)
    }
}

fn brief(message: &str) -> String {
    const LIMIT: usize = 320;
    if message.chars().count() <= LIMIT {
        return message.to_owned();
    }
    format!("{}…", message.chars().take(LIMIT).collect::<String>())
}
fn find_archive(cached: &Path, name: &std::ffi::OsStr, sha256: &str) -> Option<PathBuf> {
    std::iter::once(cached.to_owned())
        .chain(
            imag2_adapters::runtime::roots()
                .into_iter()
                .map(|root| root.join("downloads").join(name))
                .filter(|path| path != cached),
        )
        .find(|path| sha_matches(path, sha256))
}
fn sha_matches(path: &Path, expected: &str) -> bool {
    file_sha256(path).is_ok_and(|digest| digest.eq_ignore_ascii_case(expected))
}
fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}
#[cfg(all(windows, target_arch = "x86_64"))]
fn download_proxy(
    value: Option<&str>,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<ureq::Proxy>, String> {
    let setting = value.map(str::to_owned).or_else(|| {
        ["IMAG2_PROXY", "HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"]
            .into_iter()
            .filter_map(env)
            .find(|v| !v.trim().is_empty())
    });
    let Some(value) = setting else {
        return Ok(None);
    };
    let value = value.trim();
    if value.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    // ureq otherwise silently maps invalid port strings to port 80. Never
    // include the original value in errors, as it may contain credentials.
    let invalid = "代理格式无效，请使用 http://主机:端口（支持 HTTP CONNECT）或 off 直连";
    let address = value
        .strip_prefix("http://")
        .unwrap_or(value)
        .trim_end_matches('/');
    if address.contains(['/', '\\', '?', '#'])
        || address.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid.into());
    }
    let host_port = address.rsplit('@').next().unwrap_or_default();
    let (host, port) = host_port.split_once(':').unwrap_or((host_port, "80"));
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        || !port.parse::<u16>().is_ok_and(|n| n > 0)
    {
        return Err(invalid.into());
    }
    ureq::Proxy::new(address)
        .map(Some)
        .map_err(|_| invalid.into())
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn download(
    url: &str,
    archive: &Path,
    sha256: &str,
    proxy: Option<&str>,
    log: &mut impl FnMut(&str),
) -> std::result::Result<(), String> {
    if !url.starts_with("https://") {
        return Err(format!("拒绝非 HTTPS 下载地址：{url}"));
    }
    let parent = archive.parent().ok_or("归档路径缺少父目录")?;
    fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(TIMEOUT)
        .timeout_read(TIMEOUT)
        .timeout_write(TIMEOUT)
        .redirects(5)
        .https_only(true)
        .try_proxy_from_env(false);
    if let Some(proxy) = download_proxy(proxy, |key| std::env::var(key).ok())? {
        log("通过 HTTP 代理下载");
        builder = builder.proxy(proxy);
    } else {
        log("直连下载");
    }
    let response = builder
        .build()
        .get(url)
        .set("User-Agent", concat!("imag2/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(code, _) => format!("下载失败 HTTP {code}"),
            ureq::Error::Transport(error) => {
                format!("下载失败（{:?}），请检查网络和代理设置", error.kind())
            }
        })?;
    let mut file = tempfile::Builder::new()
        .suffix(".part")
        .tempfile_in(parent)
        .map_err(|e| e.to_string())?;
    let mut reader = response.into_reader().take(MAX_ARCHIVE + 1);
    let mut written = 0;
    let mut buf = [0u8; 64 * 1024];
    const STEP: u64 = 4 * 1024 * 1024;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        if (written + n as u64) / STEP > written / STEP {
            log(&format!(
                "已下载 {} MiB",
                (written + n as u64) / (1024 * 1024)
            ));
        }
        written += n as u64;
    }
    file.flush().map_err(|error| error.to_string())?;
    if written > MAX_ARCHIVE {
        return Err("归档超过 512 MiB 上限".into());
    }
    if !sha_matches(file.path(), sha256) {
        return Err("下载完成但 SHA-256 与锁文件不一致，已丢弃".into());
    }
    file.persist(archive)
        .map_err(|error| format!("{}: {error}", archive.display()))?;
    log(&format!("已校验 {}（{} 字节）", archive.display(), written));
    Ok(())
}
#[cfg(not(all(windows, target_arch = "x86_64")))]
fn download(
    _url: &str,
    _archive: &Path,
    _sha256: &str,
    _proxy: Option<&str>,
    _log: &mut impl FnMut(&str),
) -> std::result::Result<(), String> {
    Err("自动下载仅支持 Windows x64；请手动放置官方运行库".into())
}
fn move_directory(from: &Path, to: &Path) -> std::io::Result<()> {
    // Windows can briefly keep a freshly extracted directory busy.
    for delay in [60, 160, 400] {
        match fs::rename(from, to) {
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32)) => {
                std::thread::sleep(Duration::from_millis(delay));
            }
            result => return result,
        }
    }
    fs::rename(from, to)
}
fn unpack(
    tar: &Path,
    archive: &Path,
    runtime: &Path,
    top: &str,
    target: &Path,
    sha256: &str,
    dll: &Path,
) -> std::result::Result<(), String> {
    if !sha_matches(archive, sha256) {
        return Err("归档 SHA-256 不匹配".into());
    }
    let temp = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(runtime)
        .map_err(|e| e.to_string())?;
    let staging = temp.path();
    let mut command = Command::new(tar);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let status = command
        .args(["-xf"])
        .arg(archive)
        .arg("-C")
        .arg(staging)
        .status()
        .map_err(|error| format!("启动 tar 失败：{error}"))?;
    if !status.success() {
        return Err(format!("tar 解压失败（退出码 {:?}）", status.code()));
    }
    let extracted = staging.join(top);
    if !extracted.is_dir() {
        return Err(format!("归档中没有预期目录 {top}"));
    }
    let destination = runtime.join(target);
    if !destination.starts_with(runtime)
        || fs::symlink_metadata(&destination).is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(format!("拒绝替换可疑目标 {}", destination.display()));
    }
    let relative = dll
        .strip_prefix(&destination)
        .map_err(|_| "目标文件不在安装目录内")?;
    if !extracted.join(relative).is_file() {
        return Err(format!("解压后缺少 {}", relative.display()));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
        if !parent
            .canonicalize()
            .map_err(|e| e.to_string())?
            .starts_with(runtime.canonicalize().map_err(|e| e.to_string())?)
        {
            return Err("目标父目录指向运行库目录之外".into());
        }
    }
    let backup = staging.join("previous");
    let replaced = destination.exists();
    if replaced {
        move_directory(&destination, &backup)
            .map_err(|e| format!("{}: {e}", destination.display()))?;
    }
    if let Err(error) = move_directory(&extracted, &destination) {
        if replaced && move_directory(&backup, &destination).is_err() {
            let _ = temp.keep();
            return Err(format!(
                "安装失败，原目录保留在 {}：{error}",
                backup.display()
            ));
        }
        return Err(format!("{}: {error}", destination.display()));
    }
    Ok(())
}
fn system_tar() -> std::result::Result<PathBuf, String> {
    let path = imag2_adapters::runtime::system32()
        .map(|root| root.join("tar.exe"))
        .ok_or("SystemRoot 未设置")?;
    if !path.is_file() {
        return Err(format!("缺少 {}，无法解压官方运行库包", path.display()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn proxy_precedence_direct_mode_and_redaction() {
        let auto = |key: &str| {
            Some(
                if key == "HTTPS_PROXY" {
                    "localhost:3128"
                } else if key == "IMAG2_PROXY" {
                    ""
                } else {
                    "invalid://"
                }
                .to_owned(),
            )
        };
        assert_eq!(
            download_proxy(None, auto).unwrap(),
            Some(ureq::Proxy::new("localhost:3128").unwrap())
        );
        assert_eq!(download_proxy(Some("off"), auto).unwrap(), None);
        assert_eq!(
            download_proxy(Some("http://127.0.0.1:7890"), auto).unwrap(),
            Some(ureq::Proxy::new("127.0.0.1:7890").unwrap())
        );
        for invalid in [
            "http://",
            "http://user:secret@host:bad",
            "host:0",
            "host:65536",
            "socks5://host:1080",
            "https://host:443",
            "host/path",
        ] {
            let error = download_proxy(Some(invalid), auto).unwrap_err();
            assert!(!error.contains("secret"));
        }
    }

    #[test]
    fn embedded_lock_pins_all_installable_archives() {
        let lock = parse_lock(None).unwrap();
        assert_eq!(
            binary(&lock, "libvips").unwrap().runtime.as_deref(),
            Some(imag2_adapters::runtime::VIPS)
        );
        assert_eq!(
            binary(&lock, "libjxl").unwrap().runtime.as_deref(),
            Some(imag2_adapters::runtime::JXL)
        );
        for spec in SPECS {
            let binary = binary(&lock, spec.lock_name).unwrap();
            let sha = binary.sha256.as_deref().unwrap();
            assert_eq!(sha.len(), 64, "{}", spec.lock_name);
            assert!(binary.archive.is_some() && binary.url.is_some());
            let runtime = native_path(binary.runtime.as_deref().unwrap());
            assert!(
                runtime.starts_with(native_path(spec.target))
                    && runtime.extension().unwrap()
                        == if spec.lock_name == "ffmpeg" {
                            "exe"
                        } else {
                            "dll"
                        },
                "{runtime:?}"
            );
            #[cfg(windows)]
            assert!(!runtime.as_os_str().as_encoded_bytes().contains(&b'/'));
        }
    }
    #[test]
    fn checksum_rejects_missing_and_truncated_archives() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.zip");
        assert!(!sha_matches(&file, &"0".repeat(64)));
        fs::write(&file, b"not the archive").unwrap();
        assert!(!sha_matches(&file, &"0".repeat(64)));
        let good = file_sha256(&file).unwrap();
        assert!(sha_matches(&file, &good));
    }
    #[test]
    fn check_marks_missing_explicit_override_unavailable() {
        let report = check(&AdapterConfig {
            vips_library: Some("missing-vips.dll".into()),
            jxl_library: Some("missing-jxl.dll".into()),
            jpegli_library: None,
            backend_threads: 2,
        });
        let vips = report.item("libvips").unwrap();
        assert!(!vips.available && !vips.installable && vips.required);
        assert!(!report.ok());
        let heif = report.item("heif-verify").unwrap();
        assert!(!heif.required);
    }
}
