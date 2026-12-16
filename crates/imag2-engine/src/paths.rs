use imag2_core::{Error, ErrorKind, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, File, Metadata},
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SourceFingerprint {
    pub bytes: u64,
    pub modified_unix_nanos: Option<u64>,
    pub sha256: String,
}

pub(crate) fn fingerprint(source: &Path, max_bytes: u64) -> Result<SourceFingerprint> {
    let mut file = File::open(source).map_err(source_unreadable)?;
    let before = file.metadata().map_err(source_unreadable)?;
    validate_source_metadata(source, &before, max_bytes)?;
    let hash = hash_reader(&mut file, max_bytes)
        .map_err(|error| error.with_kind(ErrorKind::SourceUnreadable))?;
    let after = file.metadata().map_err(source_unreadable)?;
    let current = fs::metadata(source).map_err(source_unreadable)?;
    if before.len() != after.len()
        || modified(&before) != modified(&after)
        || before.len() != current.len()
        || modified(&before) != modified(&current)
    {
        return Err(Error::coded(
            ErrorKind::SourceChanged,
            format!("source changed while reading: {}", source.display()),
        ));
    }
    Ok(SourceFingerprint {
        bytes: after.len(),
        modified_unix_nanos: modified(&after),
        sha256: hash,
    })
}

/// Revalidate a planned source before publishing a derived result.
pub fn check_fingerprint(
    source: &Path,
    expected: &SourceFingerprint,
    max_bytes: u64,
) -> Result<()> {
    let actual = fingerprint(source, max_bytes)?;
    if &actual != expected {
        return Err(Error::coded(
            ErrorKind::SourceChanged,
            format!(
                "source fingerprint changed since preflight: {}",
                source.display()
            ),
        ));
    }
    Ok(())
}

fn validate_source_metadata(source: &Path, metadata: &Metadata, max_bytes: u64) -> Result<()> {
    if !metadata.is_file() {
        return Err(Error::coded(
            ErrorKind::SourceUnreadable,
            format!("input is not a regular file: {}", source.display()),
        ));
    }
    if metadata.len() > max_bytes {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            format!(
                "input {} exceeds max_input_bytes ({max_bytes})",
                source.display()
            ),
        ));
    }
    Ok(())
}

fn modified(metadata: &Metadata) -> Option<u64> {
    metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos()
        .try_into()
        .ok()
}

pub(crate) fn hash_reader(reader: &mut impl Read, max_bytes: u64) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut bytes = 0u64;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes = bytes
            .checked_add(count as u64)
            .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "file size overflow"))?;
        if bytes > max_bytes {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                format!("file exceeds byte limit {max_bytes}"),
            ));
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Render and validate an output filename without touching the filesystem.
/// Frontends use this same function for their live naming previews.
pub fn render_name(
    template: &str,
    stem: &str,
    branch: &str,
    index: usize,
    extension: &str,
) -> Result<String> {
    let rendered = expand_template(template, stem, branch, index, extension)?;
    validate_filename(&rendered)?;
    Ok(rendered)
}

pub(crate) fn validate_template(template: &str) -> Result<()> {
    render_name(template, "source", "branch", 1, "png").map(|_| ())
}

fn expand_template(
    template: &str,
    stem: &str,
    branch: &str,
    index: usize,
    extension: &str,
) -> Result<String> {
    let mut output = String::new();
    let mut chars = template.chars();
    while let Some(character) = chars.next() {
        match character {
            '{' => {
                let mut key = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some('{') | None => {
                            return Err(Error::Invalid(
                                "unclosed or nested naming placeholder".into(),
                            ));
                        }
                        Some(value) => key.push(value),
                    }
                }
                match key.as_str() {
                    "stem" => output.push_str(stem),
                    "branch" => output.push_str(branch),
                    "index" => output.push_str(&index.to_string()),
                    "ext" => output.push_str(extension),
                    _ => {
                        return Err(Error::Invalid(format!(
                            "unknown naming placeholder {{{key}}}"
                        )));
                    }
                }
            }
            '}' => {
                return Err(Error::Invalid(
                    "unmatched closing brace in naming template".into(),
                ));
            }
            value => output.push(value),
        }
    }
    Ok(output)
}

pub(crate) fn validate_filename(name: &str) -> Result<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.encode_utf16().count() > 255
        || name.ends_with(['.', ' '])
        || name.chars().any(|character| {
            character.is_control()
                || matches!(
                    character,
                    '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*'
                )
        })
    {
        return Err(Error::Invalid(format!("unsafe output filename: {name:?}")));
    }
    // Win32 devices remain reserved with any extension and with spaces before
    // the extension. Check them on every platform so saved plans are portable.
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches([' ', '.'])
        .to_uppercase();
    let device = matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    if device {
        return Err(Error::Invalid(format!(
            "reserved Windows output filename: {name:?}"
        )));
    }
    Ok(())
}

pub(crate) fn numbered_name(name: &str, number: usize) -> Result<String> {
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(name);
    let output = match path.extension().and_then(|value| value.to_str()) {
        Some(extension) => format!("{stem}_{number}.{extension}"),
        None => format!("{stem}_{number}"),
    };
    validate_filename(&output)?;
    Ok(output)
}

/// Resolve existing ancestors, including symlinks, without creating directories
/// during a dry run. All appended components are actual filenames, never `..`.
pub(crate) fn resolve_directory(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        use std::path::Component;
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    let mut cursor = normalized.as_path();
    let mut missing: Vec<OsString> = Vec::new();
    let mut result = loop {
        match fs::canonicalize(cursor) {
            Ok(value) => break value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let component = cursor.file_name().ok_or_else(|| {
                    Error::Invalid(format!("invalid output directory: {}", path.display()))
                })?;
                missing.push(component.to_os_string());
                cursor = cursor.parent().ok_or_else(|| {
                    Error::Invalid("output directory has no existing ancestor".into())
                })?;
            }
            Err(error) => return Err(error.into()),
        }
    };
    if !fs::metadata(&result)?.is_dir() {
        return Err(Error::Invalid(format!(
            "output ancestor is not a directory: {}",
            result.display()
        )));
    }
    for part in missing.into_iter().rev() {
        result.push(part);
    }
    Ok(result)
}

pub(crate) fn path_key(path: &Path) -> String {
    // Reservations are case-insensitive on all platforms. Only Windows has
    // alternate separators and extended drive / UNC aliases.
    let text = path.to_string_lossy().to_lowercase();
    #[cfg(windows)]
    {
        let text = if text.contains('/') {
            text.replace('/', "\\")
        } else {
            text
        };
        if let Some(rest) = text.strip_prefix(r"\\?\unc\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return rest.to_owned();
        }
        text
    }
    #[cfg(not(windows))]
    text
}

pub(crate) fn is_occupied(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Validate an auxiliary report without creating directories or reserving a
/// final path. Publication must still use a no-clobber operation.
pub(crate) fn validate_report_path<'a>(
    path: &Path,
    mut protected: impl Iterator<Item = &'a Path>,
) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::Invalid("invalid report filename".into()))?;
    validate_filename(name)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let destination = resolve_directory(parent)?.join(name);
    let key = path_key(&destination);
    let separator = std::path::MAIN_SEPARATOR;
    if is_occupied(&destination)?
        || protected.any(|p| {
            let other = path_key(p);
            key == other
                || key.starts_with(&format!("{other}{separator}"))
                || other.starts_with(&format!("{key}{separator}"))
        })
    {
        return Err(Error::coded(
            ErrorKind::OutputConflict,
            "report path exists or conflicts with a batch source/output; choose a distinct new path",
        ));
    }
    Ok(())
}

pub(crate) fn protect_source(output: &Path, source_keys: &HashSet<String>) -> Result<()> {
    protect_source_including(output, source_keys, None)
}

/// A public job's source may have changed since preflight. Check that one
/// additional key without cloning the immutable batch index for every job.
pub(crate) fn protect_source_including(
    output: &Path,
    source_keys: &HashSet<String>,
    current_source: Option<&Path>,
) -> Result<()> {
    let current = current_source.map(path_key);
    let current_canonical = current_source
        .and_then(|path| fs::canonicalize(path).ok())
        .map(|path| path_key(&path));
    let protected = |path: &Path| {
        let key = path_key(path);
        current.as_ref() == Some(&key)
            || current_canonical.as_ref() == Some(&key)
            || source_keys.contains(&key)
    };
    if protected(output) {
        return Err(Error::coded(
            ErrorKind::SourceProtected,
            format!("output would overwrite a source file: {}", output.display()),
        ));
    }
    match fs::canonicalize(output) {
        Ok(canonical) if protected(&canonical) => Err(Error::coded(
            ErrorKind::SourceProtected,
            format!("output aliases a source file: {}", output.display()),
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn source_unreadable(error: std::io::Error) -> Error {
    Error::coded(ErrorKind::SourceUnreadable, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_keys_distinguish_native_names_and_fold_windows_aliases() {
        let key = |path: &str| path_key(Path::new(path));
        #[cfg(windows)]
        {
            assert_eq!(key(r"\\?\C:\A\文件"), key(r"c:/a\文件"));
            assert_eq!(key(r"\\?\UNC\Server\Share\A"), key(r"//server/share\a"));
            assert_ne!(key(r"\\?\UNC\Server\Share\A"), key(r"UNC\Server\Share\A"));
        }
        #[cfg(not(windows))]
        assert_ne!(key(r"a\b"), key("a/b"));
    }
}
