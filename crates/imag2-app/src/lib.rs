//! Shared orchestration for desktop and CLI. Frontends never encode images.
pub mod dependencies;
pub mod presets;
pub mod preview;
pub mod workflows;
pub use imag2_adapters::AdapterConfig;
pub use imag2_core::*;
use imag2_engine::{BackendRegistry, plan_batch, run_batch};
pub use imag2_engine::{BatchEvent, BatchPlan, BatchReport, RecoverableBatch};
pub use presets::{PresetDiagnostic, PresetEntry, PresetLibrary};
pub use preview::{PreviewConfig, PreviewImage, PreviewRequest, PreviewService};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
pub use workflows::{WorkflowFile, WorkflowFileStore};

#[derive(Clone)]
pub struct AppService {
    registry: Arc<BackendRegistry>,
    components: Vec<ComponentStatus>,
}
impl AppService {
    pub fn new(config: AdapterConfig) -> Self {
        Self::from_discovery(imag2_adapters::discover(&config))
    }
    /// Doctor opts into loading and validating optional native codec libraries.
    pub fn new_with_probe(config: AdapterConfig) -> Self {
        Self::from_discovery(imag2_adapters::discover_with_probe(&config))
    }
    fn from_discovery(found: imag2_adapters::DiscoveredAdapters) -> Self {
        Self {
            registry: Arc::new(BackendRegistry::new(found.backends)),
            components: found.components,
        }
    }
    /// Component snapshot at construction; normal startup does not probe libjxl.
    pub fn components(&self) -> &[ComponentStatus] {
        &self.components
    }
    pub fn plan(&self, request: &BatchRequest) -> Result<BatchPlan> {
        plan_batch(request, &self.registry)
    }
    /// Keep all inputs in one plan, resolving each job beside its own source.
    /// The common output directory in `request` is ignored in this mode.
    pub fn plan_beside_sources(&self, request: &BatchRequest) -> Result<BatchPlan> {
        imag2_engine::plan_batch_beside_sources(request, &self.registry)
    }
    /// Prepare a fresh attempt for one failed job, preserving its original
    /// workflow, scheduler and actual output mapping. Retain earlier reports;
    /// execute the returned plan with `execute_plan` for an attempt-only report.
    pub fn plan_job_retry(
        &self,
        original: &BatchPlan,
        previous: &BatchReport,
        job_id: usize,
    ) -> Result<BatchPlan> {
        imag2_engine::plan_job_retry(original, previous, job_id, &self.registry)
    }
    pub fn run(
        &self,
        request: &BatchRequest,
        cancel: &CancellationToken,
        callback: impl Fn(BatchEvent) + Sync,
    ) -> Result<BatchReport> {
        let plan = self.plan(request)?;
        Ok(run_batch(plan, &self.registry, cancel, callback))
    }
    pub fn execute_plan(
        &self,
        plan: BatchPlan,
        cancel: &CancellationToken,
        callback: impl Fn(BatchEvent) + Sync,
    ) -> BatchReport {
        run_batch(plan, &self.registry, cancel, callback)
    }
    pub fn create_batch_manifest(
        &self,
        path: &Path,
        request: &BatchRequest,
        beside_sources: bool,
    ) -> Result<RecoverableBatch> {
        RecoverableBatch::create(path, request, beside_sources, &self.registry)
    }
    pub fn execute_manifest(
        &self,
        batch: RecoverableBatch,
        cancel: &CancellationToken,
        callback: impl Fn(BatchEvent) + Sync,
    ) -> Result<BatchReport> {
        batch.execute(&self.registry, cancel, callback)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportReport {
    pub files: Vec<PathBuf>,
    pub skipped: Vec<String>,
}

/// Stable discovery with no symlink traversal. Limit applies to visited entries too.
pub fn import_paths(paths: &[PathBuf], recursive: bool, max_files: usize) -> Result<ImportReport> {
    if max_files == 0 {
        return Err(Error::Invalid("max_files must be positive".into()));
    }
    let traversal_limit = max_files.saturating_mul(10).max(1000);
    let traversal_error =
        || Error::coded(ErrorKind::BudgetExceeded, "import traversal limit exceeded");
    if paths.len() > traversal_limit {
        return Err(traversal_error());
    }
    // Charge paths when discovered, before storing or filtering them. Charging
    // only popped entries lets one wide directory allocate an unbounded queue,
    // and never counts skipped temporary files or non-recursive directories.
    let mut discovered = paths.len();
    let mut queue: Vec<_> = paths.iter().map(native_path).collect();
    let mut files = BTreeSet::new();
    let mut directories = BTreeSet::new();
    let mut skipped = Vec::new();
    while let Some(path) = queue.pop() {
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| Error::coded(ErrorKind::SourceUnreadable, error.to_string()))?;
        if metadata.file_type().is_symlink() {
            skipped.push(format!("{}: symlink skipped", path.display()));
            continue;
        }
        if metadata.is_dir() {
            let canonical = path.canonicalize()?;
            if !directories.insert(canonical) {
                continue;
            }
            for entry in std::fs::read_dir(&path)? {
                if discovered == traversal_limit {
                    return Err(traversal_error());
                }
                discovered += 1;
                let entry = entry?;
                if entry.file_type()?.is_dir() && !recursive {
                    continue;
                }
                if entry.file_name().to_string_lossy().starts_with(".imag2-") {
                    skipped.push(format!(
                        "{}: interrupted temporary file skipped",
                        entry.path().display()
                    ));
                    continue;
                }
                queue.push(entry.path());
            }
        } else if metadata.is_file() {
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(
                ext.as_str(),
                "jpg"
                    | "jpeg"
                    | "png"
                    | "webp"
                    | "tif"
                    | "tiff"
                    | "jxl"
                    | "dng"
                    | "avif"
                    | "heic"
                    | "heif"
            ) || imag2_core::is_jpeg_filename(&path)
                || vips::needs_native_loader(&path)
            {
                files.insert(path.canonicalize()?);
                if files.len() > max_files {
                    return Err(Error::coded(
                        ErrorKind::BudgetExceeded,
                        format!("import exceeds {max_files} files"),
                    ));
                }
            } else {
                skipped.push(format!("{}: unsupported extension", path.display()));
            }
        }
    }
    Ok(ImportReport {
        files: files.into_iter().collect(),
        skipped,
    })
}

pub fn load_workflow(path: &Path) -> Result<Workflow> {
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut data)?;
    if data.len() > 4 * 1024 * 1024 {
        return Err(Error::Invalid("preset exceeds 4 MiB".into()));
    }
    // Notepad and several Windows tools prepend a UTF-8 BOM. JSON itself has no
    // BOM, so strip exactly one before parsing rather than rejecting the preset.
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&data);
    let workflow = migrate_workflow_json(data)
        .map_err(|error| Error::Invalid(format!("{}: {error}", native_path(path).display())))?;
    imag2_engine::compile_workflow(&workflow)?;
    Ok(workflow)
}
pub fn save_workflow(path: &Path, workflow: &Workflow) -> Result<()> {
    imag2_engine::compile_workflow(workflow)?;
    save_json_new(path, workflow)
}
/// User files are create-new by default. A typo never truncates an existing file.
pub fn save_json_new(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut temporary, value)?;
    temporary.write_all(b"\n")?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(path).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::coded(ErrorKind::OutputConflict, e.error.to_string())
        } else {
            Error::Io(e.error)
        }
    })?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewKey {
    pub source_sha256: String,
    pub workflow_sha256: String,
    pub maximum_edge: u32,
    pub backend_version: String,
}
impl PreviewKey {
    pub fn new(
        source_sha256: String,
        workflow: &Workflow,
        maximum_edge: u32,
        backend_version: String,
    ) -> Result<Self> {
        if maximum_edge == 0 {
            return Err(Error::Invalid("preview edge must be nonzero".into()));
        }
        Ok(Self {
            source_sha256,
            workflow_sha256: format!("{:x}", Sha256::digest(serde_json::to_vec(workflow)?)),
            maximum_edge,
            backend_version,
        })
    }
    pub fn digest(&self) -> Result<String> {
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;

    #[test]
    fn import_accepts_common_jpeg_filename_aliases_case_insensitively() {
        let directory = tempfile::tempdir().unwrap();
        let names = ["a.jpg", "b.JPEG", "c.jpe", "d.JIF", "e.jfi", "f.JFIF"];
        for name in names {
            std::fs::write(directory.path().join(name), b"").unwrap();
        }
        std::fs::write(directory.path().join("not-jpeg.bin"), b"").unwrap();
        let report = import_paths(&[directory.path().to_path_buf()], false, 16).unwrap();
        assert_eq!(report.files.len(), names.len());
        assert!(
            report
                .skipped
                .iter()
                .any(|line| line.contains("not-jpeg.bin"))
        );
        for name in names {
            assert!(
                report
                    .files
                    .iter()
                    .any(|path| path.extension().unwrap() == name.rsplit('.').next().unwrap())
            );
        }
    }
}
