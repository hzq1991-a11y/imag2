//! Complete workflow documents with optimistic, revision-checked file saves.
use crate::{Error, ErrorKind, Result, Workflow, load_workflow};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

const MAX_WORKFLOW_BYTES: usize = 4 * 1024 * 1024;
const RECENT_LIMIT: usize = 10;
// Serialize our own commits, including different store instances. External edits
// are checked again immediately before the atomic replacement.
static FILE_COMMIT: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowFile {
    pub path: PathBuf,
    pub workflow: Workflow,
    /// SHA-256 of the exact file bytes, including whitespace and any UTF-8 BOM.
    pub revision: String,
    /// Recoverable recent-list problem; the workflow operation itself succeeded.
    pub diagnostic: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WorkflowFileStore {
    recent_path: PathBuf,
}

impl WorkflowFileStore {
    /// Inject the recent-list file without creating directories or reading it.
    pub fn new(recent_path: impl Into<PathBuf>) -> Self {
        Self {
            recent_path: crate::native_path(recent_path),
        }
    }

    pub fn from_app_data() -> Result<Self> {
        let app_data = std::env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                Error::Invalid("APPDATA is unavailable; specify a recent-workflows path".into())
            })?;
        Ok(Self::new(
            PathBuf::from(app_data)
                .join("imag2")
                .join("recent-workflows.json"),
        ))
    }

    pub fn recent_path(&self) -> &Path {
        &self.recent_path
    }

    /// Most recent first. Missing, malformed, oversized and inaccessible records
    /// are an empty list; stale/non-file entries are discarded independently.
    pub fn recent(&self) -> Vec<PathBuf> {
        self.recent_with_diagnostic().0
    }

    pub fn recent_with_diagnostic(&self) -> (Vec<PathBuf>, Option<String>) {
        let bytes = match read_bounded(&self.recent_path) {
            Ok(bytes) => bytes,
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return (Vec::new(), None);
            }
            Err(error) => {
                return (
                    Vec::new(),
                    Some(format!("cannot read recent workflows: {error}")),
                );
            }
        };
        let entries = match serde_json::from_slice(&bytes) {
            Ok(serde_json::Value::Array(entries)) => entries,
            Ok(_) => {
                return (
                    Vec::new(),
                    Some("recent workflows must be a JSON array".into()),
                );
            }
            Err(error) => {
                return (
                    Vec::new(),
                    Some(format!("invalid recent workflows: {error}")),
                );
            }
        };
        let mut paths = Vec::new();
        let mut discarded = false;
        for entry in entries {
            let Some(path) = entry.as_str().map(crate::native_path) else {
                discarded = true;
                continue;
            };
            if !path.is_absolute() {
                discarded = true;
                continue;
            }
            let Ok(path) = path.canonicalize() else {
                discarded = true;
                continue;
            };
            if path.is_file() && !paths.contains(&path) {
                paths.push(path);
                if paths.len() == RECENT_LIMIT {
                    break;
                }
            } else {
                discarded = true;
            }
        }
        (
            paths,
            discarded.then(|| "discarded invalid, duplicate or stale recent workflows".into()),
        )
    }

    /// Reuse BOM handling, schema migration and complete graph validation. The
    /// two hashes keep a document changed during loading from acquiring a token
    /// for content other than the workflow returned to the caller.
    pub fn open(&self, path: &Path) -> Result<WorkflowFile> {
        self.check_document_path(path)?;
        regular_workflow_file(path)?;
        let path = path.canonicalize()?;
        let revision = file_revision(&path)?;
        let workflow = load_workflow(&path)?;
        if file_revision(&path)? != revision {
            return Err(conflict(&path));
        }
        let document = WorkflowFile {
            path,
            workflow,
            revision,
            diagnostic: None,
        };
        let _commit = FILE_COMMIT
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let diagnostic = self.update_recent(&document.path);
        Ok(WorkflowFile {
            diagnostic,
            ..document
        })
    }

    /// `None` creates a new file and never overwrites. Updating an existing file
    /// requires the revision from open/the last successful save. A deleted or
    /// externally changed file is an output conflict. No force-overwrite mode.
    ///
    /// The full document is validated and bounded before touching the target,
    /// then written and synced in its directory and atomically persisted. Recent
    /// list failures never turn a successful workflow commit into a failure.
    pub fn save(
        &self,
        path: &Path,
        workflow: &Workflow,
        expected_revision: Option<&str>,
    ) -> Result<WorkflowFile> {
        self.check_document_path(path)?;
        imag2_engine::compile_workflow(workflow)?;
        let mut bytes = serde_json::to_vec_pretty(workflow)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_WORKFLOW_BYTES {
            return Err(Error::Invalid("workflow exceeds 4 MiB".into()));
        }
        if path.file_name().is_none() {
            return Err(Error::Invalid("workflow path must name a file".into()));
        }
        let _commit = FILE_COMMIT
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = if let Some(expected) = expected_revision {
            check_revision(path, expected)?;
            path.canonicalize().map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    conflict(path)
                } else {
                    error.into()
                }
            })?
        } else {
            let parent = parent_directory(path);
            fs::create_dir_all(parent)?;
            parent.canonicalize()?.join(path.file_name().unwrap())
        };
        if let Some(expected) = expected_revision {
            check_revision(&path, expected)?;
        } else if fs::symlink_metadata(&path).is_ok() {
            return Err(conflict(&path));
        }
        let mut temporary = tempfile::NamedTempFile::new_in(parent_directory(&path))?;
        temporary.write_all(&bytes)?;
        temporary.as_file().sync_all()?;
        if let Some(expected) = expected_revision {
            // Check after staging too: a long write must not ignore a newer edit.
            check_revision(&path, expected)?;
            temporary
                .persist(&path)
                .map_err(|error| Error::Io(error.error))?;
        } else {
            temporary.persist_noclobber(&path).map_err(|error| {
                if error.error.kind() == io::ErrorKind::AlreadyExists {
                    conflict(&path)
                } else {
                    Error::Io(error.error)
                }
            })?;
        }
        let document = WorkflowFile {
            path,
            workflow: workflow.clone(),
            revision: revision(&bytes),
            diagnostic: None,
        };
        let diagnostic = self.update_recent(&document.path);
        Ok(WorkflowFile {
            diagnostic,
            ..document
        })
    }

    fn check_document_path(&self, path: &Path) -> Result<()> {
        if document_path_key(path)? == document_path_key(&self.recent_path)? {
            return Err(Error::coded(
                ErrorKind::SourceProtected,
                "the recent-workflows bookkeeping path cannot be used as a workflow document",
            ));
        }
        Ok(())
    }

    fn update_recent(&self, path: &Path) -> Option<String> {
        let (recent, read_diagnostic) = self.recent_with_diagnostic();
        let write_diagnostic = self
            .record_recent(path, recent)
            .err()
            .map(|error| format!("cannot save recent workflows: {error}"));
        match (read_diagnostic, write_diagnostic) {
            (Some(read), Some(write)) => Some(format!("{read}; {write}")),
            (read, write) => read.or(write),
        }
    }

    fn record_recent(&self, path: &Path, mut recent: Vec<PathBuf>) -> Result<()> {
        self.check_document_path(path)?;
        // Older versions allowed saving a document at this reserved path. Do
        // not treat such a valid document as a corrupt recent list and replace
        // it when another workflow is opened. Ordinary damaged lists remain
        // recoverable through the existing diagnostic-and-rewrite behavior.
        if load_workflow(&self.recent_path).is_ok() {
            return Err(Error::coded(
                ErrorKind::SourceProtected,
                "recent-workflows path contains a valid workflow; move the document before updating recents",
            ));
        }
        recent.retain(|other| other != path);
        recent.insert(0, path.to_path_buf());
        recent.truncate(RECENT_LIMIT);
        let parent = parent_directory(&self.recent_path);
        fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temporary, &recent)?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(&self.recent_path)
            .map_err(|error| Error::Io(error.error))?;
        Ok(())
    }
}

// Resolve existing aliases without creating a missing destination or directory.
// Windows comparison also folds the spelling of a not-yet-created filename.
fn document_path_key(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut cursor = absolute.as_path();
    let mut missing = Vec::new();
    let mut resolved = loop {
        match cursor.canonicalize() {
            Ok(path) => break path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let name = cursor.file_name().ok_or_else(|| {
                    Error::Invalid("workflow path has no resolvable ancestor".into())
                })?;
                missing.push(name.to_owned());
                cursor = cursor.parent().ok_or_else(|| {
                    Error::Invalid("workflow path has no resolvable ancestor".into())
                })?;
            }
            // An inaccessible bookkeeping parent must remain a recent-list
            // diagnostic, not prevent opening or saving an unrelated document.
            Err(_) => {
                #[cfg(windows)]
                return Ok(PathBuf::from(absolute.to_string_lossy().to_lowercase()));
                #[cfg(not(windows))]
                return Ok(absolute);
            }
        }
    };
    for name in missing.into_iter().rev() {
        resolved.push(name);
    }
    #[cfg(windows)]
    return Ok(PathBuf::from(resolved.to_string_lossy().to_lowercase()));
    #[cfg(not(windows))]
    Ok(resolved)
}

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn read_bounded(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_WORKFLOW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_WORKFLOW_BYTES {
        return Err(Error::Invalid("workflow exceeds 4 MiB".into()));
    }
    Ok(bytes)
}

fn revision(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn regular_workflow_file(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    };
    #[cfg(not(windows))]
    let linked = metadata.file_type().is_symlink();
    if linked || !metadata.is_file() {
        return Err(Error::coded(
            ErrorKind::SourceProtected,
            format!(
                "workflow must be a regular file, not a link/directory: {}",
                path.display()
            ),
        ));
    }
    Ok(())
}

fn file_revision(path: &Path) -> Result<String> {
    regular_workflow_file(path)?;
    Ok(revision(&read_bounded(path)?))
}

fn check_revision(path: &Path, expected: &str) -> Result<()> {
    match file_revision(path) {
        Ok(actual) if actual == expected => Ok(()),
        Ok(_) | Err(Error::Invalid(_)) => Err(conflict(path)),
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => Err(conflict(path)),
        Err(error) => Err(error),
    }
}

fn conflict(path: &Path) -> Error {
    Error::coded(
        ErrorKind::OutputConflict,
        format!(
            "workflow exists or changed since opening/saving; reopen before updating: {}",
            path.display()
        ),
    )
}
