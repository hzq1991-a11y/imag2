//! Program-directory settings: resource limits and dependency download options
//! survive restarts. The file sits next to the executable so portable builds
//! keep their own settings and nothing is written to a machine-wide store.
//!
//! The workflow document stays the source of truth for pipeline fields
//! (format, operations, metadata...). Only the Settings tab values live here.

use imag2_core::SchedulerConfig;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub const FILE_NAME: &str = "imag2-settings.json";

/// Values shared between the Settings tab and the About tab's download knobs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SavedSettings {
    pub file_workers: usize,
    pub backend_threads: usize,
    pub memory_budget_mb: u64,
    pub max_pixels: u64,
    /// Shown in MiB in the Settings tab; converted to bytes by [`Self::scheduler`].
    pub max_input_mb: u64,
    pub max_files: usize,
    pub deps_proxy: String,
    pub deps_offline: bool,
}

impl Default for SavedSettings {
    fn default() -> Self {
        let scheduler = SchedulerConfig::default();
        Self {
            file_workers: scheduler.file_workers,
            backend_threads: scheduler.backend_threads,
            memory_budget_mb: scheduler.memory_budget_mb,
            max_pixels: scheduler.max_pixels,
            max_input_mb: scheduler.max_input_bytes / 1_048_576,
            max_files: scheduler.max_files,
            deps_proxy: String::new(),
            deps_offline: false,
        }
    }
}

impl SavedSettings {
    /// Field-by-field validation. Hand-edited files with out-of-range values
    /// fall back to the defaults for those fields instead of bricking startup.
    pub fn sanitized(mut self) -> (Self, Vec<&'static str>) {
        let defaults = Self::default();
        let mut rejected = Vec::new();
        if !(1..=64).contains(&self.file_workers) {
            self.file_workers = defaults.file_workers;
            rejected.push("文件并发");
        }
        if !(1..=64).contains(&self.backend_threads) {
            self.backend_threads = defaults.backend_threads;
            rejected.push("后端线程");
        }
        if !(1..=1_048_576).contains(&self.memory_budget_mb) {
            self.memory_budget_mb = defaults.memory_budget_mb;
            rejected.push("调度内存预算");
        }
        if self.max_pixels == 0 {
            self.max_pixels = defaults.max_pixels;
            rejected.push("单图像素上限");
        }
        if !(1..=u64::MAX / 1_048_576).contains(&self.max_input_mb) {
            self.max_input_mb = defaults.max_input_mb;
            rejected.push("单输入文件上限");
        }
        if self.max_files == 0 {
            self.max_files = defaults.max_files;
            rejected.push("输入文件数量上限");
        }
        if self.deps_proxy.len() > 2048 || self.deps_proxy.chars().any(char::is_control) {
            self.deps_proxy = defaults.deps_proxy;
            rejected.push("下载代理");
        }
        (self, rejected)
    }

    /// Rebuild the scheduler the way the Settings tab would.
    pub fn scheduler(&self) -> SchedulerConfig {
        SchedulerConfig {
            file_workers: self.file_workers,
            backend_threads: self.backend_threads,
            memory_budget_mb: self.memory_budget_mb,
            max_pixels: self.max_pixels,
            max_input_bytes: self.max_input_mb.saturating_mul(1_048_576),
            max_files: self.max_files,
        }
    }
}

/// Where the settings file lives: always beside the running executable.
pub fn settings_path() -> Result<PathBuf, String> {
    let executable =
        std::env::current_exe().map_err(|error| format!("无法定位程序目录：{error}"))?;
    let directory = executable
        .parent()
        .ok_or_else(|| "无法定位程序目录".to_string())?;
    Ok(directory.join(FILE_NAME))
}

#[derive(Clone, Debug, Default)]
pub struct Loaded {
    /// `None` when the executable directory could not be resolved.
    pub path: Option<PathBuf>,
    pub settings: SavedSettings,
    /// Startup notice shown once in the status bar (unreadable or clamped file).
    pub notice: Option<String>,
}

/// Read `path`. `Ok(None)` means the file does not exist yet (first run).
pub fn load_from(path: &Path) -> Result<Option<(SavedSettings, Vec<&'static str>)>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let parsed: SavedSettings = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let (settings, rejected) = parsed.sanitized();
    Ok(Some((settings, rejected)))
}

/// Atomic write: a temporary sibling is replaced into place so a crash never
/// leaves a half-written settings file.
pub fn save_to(path: &Path, settings: &SavedSettings) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(settings).map_err(|error| error.to_string())?;
    text.push('\n');
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, text.as_bytes())
        .map_err(|error| format!("{}：{error}", temporary.display()))?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("{}：{error}", path.display()));
    }
    Ok(())
}

/// Load the settings beside this executable. Any problem degrades to defaults
/// with a notice; startup never fails because of a settings file.
pub fn load_default() -> Loaded {
    let path = match settings_path() {
        Ok(path) => path,
        Err(error) => {
            return Loaded {
                path: None,
                settings: SavedSettings::default(),
                notice: Some(error),
            };
        }
    };
    match load_from(&path) {
        Ok(Some((settings, rejected))) => Loaded {
            path: Some(path),
            settings,
            notice: (!rejected.is_empty()).then(|| {
                format!(
                    "设置文件中的 {} 超出范围，已改用默认值。",
                    rejected.join("、")
                )
            }),
        },
        Ok(None) => Loaded {
            path: Some(path),
            settings: SavedSettings::default(),
            notice: None,
        },
        Err(error) => Loaded {
            path: Some(path),
            settings: SavedSettings::default(),
            notice: Some(format!(
                "设置文件无法读取（{error}），本次使用默认设置；修改后会自动覆盖它。"
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_scheduler_defaults() {
        let saved = SavedSettings::default();
        let scheduler = saved.scheduler();
        let default = SchedulerConfig::default();
        assert_eq!(scheduler.file_workers, default.file_workers);
        assert_eq!(scheduler.backend_threads, default.backend_threads);
        assert_eq!(scheduler.memory_budget_mb, default.memory_budget_mb);
        assert_eq!(scheduler.max_pixels, default.max_pixels);
        assert_eq!(scheduler.max_input_bytes, default.max_input_bytes);
        assert_eq!(scheduler.max_files, default.max_files);
        assert_eq!(SavedSettings::default().max_input_mb, 512);
    }

    #[test]
    fn round_trip_through_program_directory_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        assert_eq!(load_from(&path).unwrap(), None);

        let custom = SavedSettings {
            file_workers: 6,
            backend_threads: 8,
            memory_budget_mb: 2048,
            max_pixels: 40_000_000,
            max_input_mb: 64,
            max_files: 250,
            deps_proxy: "http://127.0.0.1:7890".into(),
            deps_offline: true,
        };
        save_to(&path, &custom).unwrap();
        let (loaded, rejected) = load_from(&path).unwrap().unwrap();
        assert!(rejected.is_empty());
        assert_eq!(loaded, custom);
        assert_eq!(loaded.scheduler().max_input_bytes, 64 * 1_048_576);
        assert_eq!(loaded.scheduler().backend_threads, 8);
        assert!(!directory.path().join("imag2-settings.json.tmp").exists());
        // Rewriting an existing file replaces it atomically.
        save_to(&path, &SavedSettings::default()).unwrap();
        assert_eq!(
            load_from(&path).unwrap().unwrap().0,
            SavedSettings::default()
        );
    }

    #[test]
    fn missing_fields_use_defaults_and_bad_values_are_clamped() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        fs::write(
            &path,
            r#"{"file_workers": 3, "backend_threads": 0, "max_pixels": 0}"#,
        )
        .unwrap();
        let (loaded, rejected) = load_from(&path).unwrap().unwrap();
        assert_eq!(loaded.file_workers, 3);
        assert!(loaded.backend_threads <= 64);
        assert_eq!(loaded.max_files, SchedulerConfig::default().max_files);
        assert_eq!(rejected, vec!["后端线程", "单图像素上限"]);
    }

    #[test]
    fn corrupt_or_unknown_content_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        fs::write(&path, "{ not json").unwrap();
        assert!(load_from(&path).is_err());
        fs::write(&path, r#"{"unknown_field": 1}"#).unwrap();
        assert!(load_from(&path).is_err());
    }

    #[test]
    fn settings_path_is_beside_the_current_executable() {
        let path = settings_path().unwrap();
        assert_eq!(path.file_name().unwrap(), FILE_NAME);
        assert_eq!(
            path.parent().unwrap(),
            std::env::current_exe().unwrap().parent().unwrap()
        );
    }
}
