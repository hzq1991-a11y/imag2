//! A create-new preset library. Library names are file stems, independent of
//! `Workflow::name`; workflows keep their node and export/branch IDs verbatim.
use crate::{Error, ErrorKind, Result, Workflow, load_workflow, save_workflow};
use serde::Serialize;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAX_PRESET_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct PresetDiagnostic {
    pub kind: ErrorKind,
    pub message: String,
}

/// A malformed preset remains visible with a diagnostic and no workflow name.
#[derive(Debug, Clone, Serialize)]
pub struct PresetEntry {
    /// File stem used by library actions, without the appended `.json` suffix.
    pub name: String,
    pub path: PathBuf,
    pub workflow_name: Option<String>,
    pub diagnostic: Option<PresetDiagnostic>,
}

#[derive(Debug, Clone)]
pub struct PresetLibrary {
    root: PathBuf,
}

impl PresetLibrary {
    /// Select a root without creating it. Relative roots follow the caller's cwd.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: crate::native_path(root),
        }
    }

    /// Use `%APPDATA%\imag2\presets`; an unavailable APPDATA is an explicit error.
    pub fn from_app_data() -> Result<Self> {
        let app_data = std::env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                Error::Invalid("APPDATA is unavailable; specify a preset root".into())
            })?;
        Ok(Self::new(
            PathBuf::from(app_data).join("imag2").join("presets"),
        ))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// List immediate JSON entries in a stable order. Missing roots are empty;
    /// invalid JSON, graphs, names and non-regular entries get local diagnostics.
    /// Errors opening/enumerating the root itself are returned to the caller.
    pub fn list(&self) -> Result<Vec<PresetEntry>> {
        self.check_root()?;
        let directory = match fs::read_dir(&self.root) {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut entries = Vec::new();
        for entry in directory {
            let path = entry?.path();
            if !is_json(&path) {
                continue;
            }
            let name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            entries.push(inspect(name, path));
        }
        entries.sort_by(|left, right| {
            left.name
                .to_lowercase()
                .cmp(&right.name.to_lowercase())
                .then_with(|| left.name.cmp(&right.name))
        });
        Ok(entries)
    }

    /// Validate and create a new `<name>.json`, never replacing an existing entry.
    /// Neither this method nor rename changes the workflow's internal name/IDs.
    pub fn create(&self, name: &str, workflow: &Workflow) -> Result<PresetEntry> {
        let path = self.available_path(name)?;
        validate_saved_size(workflow)?;
        save_workflow(&path, workflow)?;
        Ok(PresetEntry {
            name: name.into(),
            path,
            workflow_name: Some(workflow.name.clone()),
            diagnostic: None,
        })
    }

    /// Reuse the application's BOM handling, version migration and graph checks.
    /// Library entries must be regular files; symlinks are never followed.
    pub fn load(&self, name: &str) -> Result<Workflow> {
        let path = self.existing_path(name)?;
        regular_file(&path)?;
        load_workflow(&path)
    }

    /// Preserve the original bytes, including an invalid preset, under a new name.
    /// The destination is committed create-new before removing the source. If
    /// source removal fails, both files remain and the error names the new file.
    /// Identical names are a no-op; a case-only change conflicts on Windows.
    pub fn rename(&self, name: &str, new_name: &str) -> Result<PresetEntry> {
        let source = self.existing_path(name)?;
        regular_file(&source)?;
        validate_name(new_name)?;
        if name == new_name {
            return Ok(inspect(new_name.into(), source));
        }
        let destination = self.available_path(new_name)?;
        let mut input = fs::File::open(&source)?;
        let mut temporary = tempfile::NamedTempFile::new_in(&self.root)?;
        io::copy(&mut input, &mut temporary)?;
        temporary.flush()?;
        temporary.as_file().sync_all()?;
        drop(input);
        temporary
            .persist_noclobber(&destination)
            .map_err(|error| conflict_or_io(error.error, &destination))?;
        fs::remove_file(&source).map_err(|error| {
            Error::coded(
                ErrorKind::Io,
                format!(
                    "preset copied to {} but could not remove {}: {error}",
                    destination.display(),
                    source.display()
                ),
            )
        })?;
        Ok(inspect(new_name.into(), destination))
    }

    /// Remove only the selected directory entry, even when its JSON is damaged.
    /// A symlink is unlinked without following it; directories are never recursed.
    pub fn delete(&self, name: &str) -> Result<()> {
        fs::remove_file(self.existing_path(name)?)?;
        Ok(())
    }

    /// Migrate/validate a selected workflow file, then save a current-version copy.
    /// The selected file and its workflow name/IDs are left intact.
    pub fn import(&self, name: &str, source: &Path) -> Result<PresetEntry> {
        validate_name(name)?;
        let workflow = load_workflow(source)?;
        self.create(name, &workflow)
    }

    /// Export a validated current-version workflow without clobbering a user file.
    pub fn export(&self, name: &str, destination: &Path) -> Result<()> {
        let workflow = self.load(name)?;
        validate_saved_size(&workflow)?;
        save_workflow(destination, &workflow)
    }

    fn named_path(&self, name: &str) -> Result<PathBuf> {
        validate_name(name)?;
        self.check_root()?;
        Ok(self.root.join(format!("{name}.json")))
    }

    fn check_root(&self) -> Result<()> {
        if self.root.as_os_str().is_empty() {
            return Err(Error::Invalid("preset root must not be empty".into()));
        }
        let absolute = if self.root.is_absolute() {
            self.root.clone()
        } else {
            std::env::current_dir()?.join(&self.root)
        };
        let mut current = PathBuf::new();
        for component in absolute.components() {
            current.push(component.as_os_str());
            let metadata = match fs::symlink_metadata(&current) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            if is_link(&metadata) {
                return Err(Error::coded(
                    ErrorKind::SourceProtected,
                    format!(
                        "preset root must not traverse a link: {}",
                        current.display()
                    ),
                ));
            }
            if !metadata.is_dir() {
                return Err(Error::Invalid(format!(
                    "preset root component is not a directory: {}",
                    current.display()
                )));
            }
        }
        Ok(())
    }

    fn available_path(&self, name: &str) -> Result<PathBuf> {
        let path = self.named_path(name)?;
        match fs::symlink_metadata(&path) {
            Ok(_) => return Err(conflict(&path)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        // Also avoid ASCII case aliases on case-sensitive development systems.
        // The final persist_noclobber independently prevents exact-path races.
        match fs::read_dir(&self.root) {
            Ok(directory) => {
                let filename = format!("{name}.json");
                for entry in directory {
                    let entry = entry?;
                    if entry
                        .file_name()
                        .to_str()
                        .is_some_and(|other| other.eq_ignore_ascii_case(&filename))
                    {
                        return Err(conflict(&entry.path()));
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(path)
    }

    fn existing_path(&self, name: &str) -> Result<PathBuf> {
        let path = self.named_path(name)?;
        match fs::symlink_metadata(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        // Files copied into the library may use an uppercase .JSON extension.
        // Resolve that extension (and Windows-style ASCII case) consistently.
        let mut found = None;
        for entry in fs::read_dir(&self.root)? {
            let candidate = entry?.path();
            if is_json(&candidate)
                && candidate
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(name))
            {
                if found.is_some() {
                    return Err(Error::Invalid(format!("ambiguous preset name: {name}")));
                }
                found = Some(candidate);
            }
        }
        found.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("preset does not exist: {}", path.display()),
            )
            .into()
        })
    }
}

fn validate_saved_size(workflow: &Workflow) -> Result<()> {
    // save_workflow appends one newline; compact input can grow when pretty
    // printed. Reject it before creating any directory or destination file.
    if serde_json::to_vec_pretty(workflow)?.len() >= MAX_PRESET_BYTES {
        return Err(Error::Invalid("preset exceeds 4 MiB".into()));
    }
    Ok(())
}

fn inspect(name: String, path: PathBuf) -> PresetEntry {
    let loaded = validate_name(&name)
        .and_then(|()| regular_file(&path))
        .and_then(|()| load_workflow(&path));
    let (workflow_name, diagnostic) = match loaded {
        Ok(workflow) => (Some(workflow.name), None),
        Err(error) => (
            None,
            Some(PresetDiagnostic {
                kind: error.kind(),
                message: format!("{}: {error}", path.display()),
            }),
        ),
    };
    PresetEntry {
        name,
        path,
        workflow_name,
        diagnostic,
    }
}

fn is_json(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn regular_file(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if is_link(&metadata) || !metadata.is_file() {
        return Err(Error::coded(
            ErrorKind::SourceProtected,
            format!(
                "preset must be a regular file, not a link/directory: {}",
                path.display()
            ),
        ));
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<()> {
    // Reserve five bytes/code units for the .json suffix on portable filesystems.
    if name.is_empty()
        || name.trim() != name
        || name == "."
        || name == ".."
        || name.ends_with('.')
        || name.len() > 250
        || name.encode_utf16().count() > 250
        || name
            .chars()
            .any(|character| character.is_control() || "<>:\"/\\|?*".contains(character))
    {
        return Err(Error::Invalid(format!("unsafe preset name: {name:?}")));
    }
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let numbered_device = device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    if matches!(
        device.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) || numbered_device
    {
        return Err(Error::Invalid(format!(
            "reserved Windows preset name: {name:?}"
        )));
    }
    Ok(())
}

fn conflict(path: &Path) -> Error {
    Error::coded(
        ErrorKind::OutputConflict,
        format!("preset destination already exists: {}", path.display()),
    )
}

fn conflict_or_io(error: io::Error, path: &Path) -> Error {
    if error.kind() == io::ErrorKind::AlreadyExists {
        conflict(path)
    } else {
        error.into()
    }
}
