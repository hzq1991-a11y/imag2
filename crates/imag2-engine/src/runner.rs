use crate::{
    BackendRegistry, BatchPlan, PlannedJob, paths,
    planning::{memory_budget, milliseconds, validate_info},
};
use imag2_core::{CancellationToken, Error, ErrorKind, Result, Verification};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Condvar, Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Planned,
    Running,
    Succeeded,
    Failed,
    Skipped,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobError {
    pub code: ErrorKind,
    pub message: String,
}

impl From<&Error> for JobError {
    fn from(error: &Error) -> Self {
        Self {
            code: error.kind(),
            message: error.to_string(),
        }
    }
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct JobTimings {
    pub probe_ms: u64,
    pub queue_ms: u64,
    pub source_check_ms: u64,
    /// Adapter encoding and independent output verification, measured together.
    pub execute_ms: u64,
    pub execute_us: u64,
    pub hash_ms: u64,
    pub commit_ms: u64,
    pub commit_us: u64,
    pub total_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobReport {
    pub job_id: usize,
    pub source: PathBuf,
    pub output: PathBuf,
    pub branch: String,
    pub state: JobState,
    pub backend: Option<String>,
    pub backend_version: Option<String>,
    pub source_hash: String,
    /// SHA-256 of the committed output; absent for every unsuccessful job.
    pub hash: Option<String>,
    pub timings: JobTimings,
    pub verification: Option<Verification>,
    pub error: Option<JobError>,
}

impl JobReport {
    fn new(job: &PlannedJob) -> Self {
        Self {
            job_id: job.job_id,
            source: job.source.clone(),
            output: job.output.clone(),
            branch: job.branch.clone(),
            state: JobState::Planned,
            backend: None,
            backend_version: None,
            source_hash: job
                .source_fingerprint
                .as_ref()
                .map(|fingerprint| fingerprint.sha256.clone())
                .unwrap_or_default(),
            hash: None,
            timings: JobTimings {
                probe_ms: job.probe_elapsed_ms,
                ..JobTimings::default()
            },
            verification: None,
            error: None,
        }
    }
    fn fail(&mut self, error: &Error) {
        self.state = if error.kind() == ErrorKind::Cancelled {
            JobState::Cancelled
        } else {
            JobState::Failed
        };
        self.error = Some(JobError::from(error));
    }
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct BatchSummary {
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub skipped: usize,
    pub cancelled: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchReport {
    /// Input/branch order is stable, regardless of completion order.
    pub jobs: Vec<JobReport>,
    pub summary: BatchSummary,
    pub elapsed_ms: u64,
    pub peak_memory_bytes: u64,
    /// Observer panics are isolated from processing and counted here.
    pub callback_panics: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BatchEvent {
    BatchStarted {
        jobs: usize,
        workers: usize,
        memory_budget_bytes: u64,
    },
    JobStateChanged {
        job_id: usize,
        source: PathBuf,
        output: PathBuf,
        branch: String,
        state: JobState,
        backend: Option<String>,
        error: Option<JobError>,
    },
    BatchFinished {
        summary: BatchSummary,
        elapsed_ms: u64,
    },
}

/// Run an already probed plan with bounded scoped threads and byte admission.
/// Callbacks can run concurrently and should be brief. Cancellation is checked
/// while waiting for memory, around the backend, and immediately before commit.
/// Jobs committed before a cancellation check remain successful.
pub fn run_batch(
    plan: BatchPlan,
    registry: &BackendRegistry,
    cancel: &CancellationToken,
    callback: impl Fn(BatchEvent) + Sync,
) -> BatchReport {
    run_with_journal(plan, registry, cancel, callback, None)
}

pub(crate) fn run_with_journal(
    plan: BatchPlan,
    registry: &BackendRegistry,
    cancel: &CancellationToken,
    callback: impl Fn(BatchEvent) + Sync,
    journal: Option<&crate::journal::Journal>,
) -> BatchReport {
    let start = Instant::now();
    let budget_bytes = memory_budget(&plan.scheduler).unwrap_or(0);
    let budget = ByteBudget::new(budget_bytes);
    let observer_panics = AtomicUsize::new(0);
    let emit = |event| {
        if catch_unwind(AssertUnwindSafe(|| callback(event))).is_err() {
            observer_panics.fetch_add(1, Ordering::Relaxed);
        }
    };
    let workers = plan
        .scheduler
        .file_workers
        .min(plan.jobs.len())
        .clamp(1, 64);
    emit(BatchEvent::BatchStarted {
        jobs: plan.jobs.len(),
        workers,
        memory_budget_bytes: budget_bytes,
    });
    for job in &plan.jobs {
        let mut report = JobReport::new(job);
        report.state = job.state;
        report.error = job.preflight_error.clone();
        emit(state_event(&report));
    }
    let setup_error = validate_plan(&plan)
        .and_then(|()| {
            if cancel.is_cancelled() || !plan.jobs.iter().any(|job| job.state == JobState::Planned)
            {
                return Ok(());
            }
            let Some(root) = plan.output_roots.shared() else {
                // Source parents already exist. Check them per job so a missing
                // or unwritable parent cannot block unrelated directories.
                return Ok(());
            };
            check_output_root(root)?;
            fs::create_dir_all(root).map_err(|err| output_error(root, err))?;
            check_output_root(root)
        })
        .err();
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<JobReport>>> = Mutex::new(vec![None; plan.jobs.len()]);
    thread::scope(|scope| {
        for _ in 0..workers {
            let plan = &plan;
            let next = &next;
            let results = &results;
            let budget = &budget;
            let emit = &emit;
            let setup_error = &setup_error;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = plan.jobs.get(index) else {
                        break;
                    };
                    let job_start = Instant::now();
                    let mut report = JobReport::new(job);
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        if job.state == JobState::Skipped {
                            report.state = JobState::Skipped;
                            report.error = job.skip_reason.as_ref().map(|message| JobError {
                                code: ErrorKind::CollisionSkip,
                                message: message.clone(),
                            });
                        } else if job.state == JobState::Failed {
                            report.state = JobState::Failed;
                            report.error = job.preflight_error.clone();
                        } else if cancel.is_cancelled() {
                            report.fail(&Error::Cancelled);
                        } else if let Some(error) = setup_error {
                            report.fail(error);
                        } else {
                            let result = execute_job(
                                job,
                                plan,
                                registry,
                                cancel,
                                budget,
                                &mut report,
                                emit,
                                job_start,
                                journal,
                            );
                            if let Err(error) = result {
                                report.fail(&error);
                            }
                        }
                    }));
                    if let Err(payload) = result {
                        let message = payload
                            .downcast_ref::<&str>()
                            .map(|value| (*value).to_owned())
                            .or_else(|| payload.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "unknown panic payload".into());
                        report.state = JobState::Failed;
                        report.error = Some(JobError {
                            code: ErrorKind::BackendPanic,
                            message,
                        });
                    }
                    report.timings.total_ms = milliseconds(job_start.elapsed());
                    if let Some(log) = journal
                        && log.finish(&report).is_err()
                    {
                        cancel.cancel();
                    }
                    emit(state_event(&report));
                    lock(results)[index] = Some(report);
                }
            });
        }
    });
    let jobs = lock(&results)
        .iter_mut()
        .map(|slot| slot.take().expect("scoped worker produced a report"))
        .collect::<Vec<_>>();
    let mut summary = BatchSummary {
        total: jobs.len(),
        ..BatchSummary::default()
    };
    for job in &jobs {
        match job.state {
            JobState::Succeeded => summary.succeeded += 1,
            JobState::Failed => summary.failed += 1,
            JobState::Skipped => summary.skipped += 1,
            JobState::Cancelled => summary.cancelled += 1,
            JobState::Planned | JobState::Running => {
                unreachable!("workers always produce terminal states")
            }
        }
    }
    let elapsed_ms = milliseconds(start.elapsed());
    emit(BatchEvent::BatchFinished {
        summary: summary.clone(),
        elapsed_ms,
    });
    BatchReport {
        jobs,
        summary,
        elapsed_ms,
        peak_memory_bytes: lock(&budget.state).peak,
        callback_panics: observer_panics.load(Ordering::Relaxed),
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_job(
    job: &PlannedJob,
    plan: &BatchPlan,
    registry: &BackendRegistry,
    cancel: &CancellationToken,
    budget: &ByteBudget,
    report: &mut JobReport,
    emit: &impl Fn(BatchEvent),
    start: Instant,
    journal: Option<&crate::journal::Journal>,
) -> Result<()> {
    let _permit = budget.acquire(job.estimated_memory_bytes, cancel)?;
    report.timings.queue_ms = milliseconds(start.elapsed());
    cancel.check()?;
    report.state = JobState::Running;
    let image_job = job.image_job();
    let backend_id = job
        .backend_id
        .as_deref()
        .ok_or_else(|| Error::Invalid("planned job has no backend".into()))?;
    let fingerprint = job
        .source_fingerprint
        .as_ref()
        .ok_or_else(|| Error::Invalid("planned job has no source fingerprint".into()))?;
    let source_check_start = Instant::now();
    paths::check_fingerprint(&job.source, fingerprint, plan.scheduler.max_input_bytes)?;
    report.timings.source_check_ms += milliseconds(source_check_start.elapsed());
    let backend = registry.selected(backend_id, &image_job)?;
    report.backend = Some(backend.id().to_owned());
    report.backend_version = Some(backend.version());
    if let Some(log) = journal {
        log.running(job.job_id)?;
    }
    emit(state_event(report));
    cancel.check()?;
    let root = plan.output_roots.for_job(job)?;
    check_output_root(root)?;
    paths::protect_source(&job.output, &plan.source_keys)?;
    if paths::is_occupied(&job.output)? {
        return Err(Error::coded(
            ErrorKind::OutputConflict,
            format!(
                "output appeared after preflight; refusing to overwrite: {}",
                job.output.display()
            ),
        ));
    }
    let suffix = format!(".{}", job.export.encoder.extension());
    let temporary = tempfile::Builder::new()
        .prefix(".imag2-")
        .suffix(&suffix)
        .tempfile_in(root)
        .map_err(|err| output_error(root, err))?;
    cancel.check()?;
    let execution_start = Instant::now();
    let result = backend.execute(&image_job, temporary.path(), &plan.scheduler, cancel);
    let elapsed = execution_start.elapsed();
    report.timings.execute_ms = milliseconds(elapsed);
    report.timings.execute_us = elapsed.as_micros().try_into().unwrap_or(u64::MAX);
    let verification = result?;
    cancel.check()?;
    if verification.method.trim().is_empty()
        || verification.width == Some(0)
        || verification.height == Some(0)
    {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "backend returned an invalid output verification record",
        ));
    }
    let verification_error =
        |error: std::io::Error| Error::coded(ErrorKind::VerificationFailed, error.to_string());
    let path_metadata = fs::symlink_metadata(temporary.path()).map_err(verification_error)?;
    let handle_metadata = temporary.as_file().metadata().map_err(verification_error)?;
    if !path_metadata.is_file()
        || path_metadata.len() == 0
        || path_metadata.len() != handle_metadata.len()
    {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "backend output is empty, not a regular file, or replaced its temporary file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if path_metadata.dev() != handle_metadata.dev()
            || path_metadata.ino() != handle_metadata.ino()
        {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "backend replaced its temporary file",
            ));
        }
    }
    #[cfg(windows)]
    verify_windows_temporary_identity(&temporary)?;
    let source_check_start = Instant::now();
    paths::check_fingerprint(&job.source, fingerprint, plan.scheduler.max_input_bytes)?;
    report.timings.source_check_ms += milliseconds(source_check_start.elapsed());
    let hash_start = Instant::now();
    let mut output_reader = temporary.reopen()?;
    let hash = paths::hash_reader(&mut output_reader, u64::MAX)?;
    temporary.as_file().sync_all()?;
    report.timings.hash_ms = milliseconds(hash_start.elapsed());
    if let Some(log) = journal {
        log.prepare(job.job_id, &hash)?;
    }
    check_output_root(root)?;
    paths::protect_source(&job.output, &plan.source_keys)?;
    cancel.check()?;
    let commit_start = Instant::now();
    // This is the only final-path mutation. The tempfile crate uses an atomic
    // no-clobber operation; a concurrent creator can never be overwritten.
    let committed = temporary.persist_noclobber(&job.output).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::coded(ErrorKind::OutputConflict, error.error.to_string())
        } else {
            output_error(&job.output, error.error)
        }
    })?;
    let elapsed = commit_start.elapsed();
    report.timings.commit_ms = milliseconds(elapsed);
    report.timings.commit_us = elapsed.as_micros().try_into().unwrap_or(u64::MAX);
    drop(committed);
    report.hash = Some(hash);
    report.verification = Some(verification);
    report.state = JobState::Succeeded;
    Ok(())
}

#[cfg(windows)]
fn verify_windows_temporary_identity(temporary: &tempfile::NamedTempFile) -> Result<()> {
    use std::{
        ffi::c_void,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };

    // Stable Win32 API: std's Windows file-index metadata accessors are unstable.
    #[repr(C)]
    #[derive(Default)]
    struct FileInformation {
        attributes: u32,
        creation_time: [u32; 2],
        last_access_time: [u32; 2],
        last_write_time: [u32; 2],
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(file: *mut c_void, information: *mut FileInformation) -> i32;
    }
    fn information(file: &fs::File) -> std::io::Result<FileInformation> {
        let mut information = FileInformation::default();
        // SAFETY: file owns a live handle and information has the Win32
        // BY_HANDLE_FILE_INFORMATION layout and remains writable for this call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(information)
    }
    let verification_error =
        |error: std::io::Error| Error::coded(ErrorKind::VerificationFailed, error.to_string());
    // Open the path itself, not its reparse target. Without BACKUP_SEMANTICS
    // directories cannot be opened; also reject either attribute explicitly.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let path_file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(temporary.path())
        .map_err(verification_error)?;
    let path = information(&path_file).map_err(verification_error)?;
    let handle = information(temporary.as_file()).map_err(verification_error)?;
    if path.attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || path.volume_serial_number != handle.volume_serial_number
        || path.file_index_high != handle.file_index_high
        || path.file_index_low != handle.file_index_low
    {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "backend replaced its temporary file",
        ));
    }
    Ok(())
}

fn output_error(path: &std::path::Path, error: std::io::Error) -> Error {
    let hint = if error.kind() == std::io::ErrorKind::PermissionDenied {
        "。请在输出页选择有写入权限的目录，并确认目标文件未被占用。"
    } else {
        ""
    };
    Error::coded(
        ErrorKind::Io,
        format!("无法写入 {}：{error}{hint}", path.display()),
    )
}

pub(crate) fn validate_plan(plan: &BatchPlan) -> Result<()> {
    plan.scheduler.validate()?;
    if paths::path_key(&plan.output_dir)
        != plan
            .output_roots
            .shared()
            .map(paths::path_key)
            .unwrap_or_default()
    {
        return Err(Error::Invalid(
            "plan output directory changed after preflight".into(),
        ));
    }
    let budget = memory_budget(&plan.scheduler)?;
    let mut ids = HashSet::new();
    let mut outputs = HashSet::new();
    for job in &plan.jobs {
        if !ids.insert(job.job_id) {
            return Err(Error::Invalid("duplicate job ID in plan".into()));
        }
        if !matches!(
            job.state,
            JobState::Planned | JobState::Skipped | JobState::Failed
        ) {
            return Err(Error::Invalid(
                "plan contains a non-planning job state".into(),
            ));
        }
        if job.state == JobState::Planned {
            if job.estimated_memory_bytes == 0 || job.estimated_memory_bytes > budget {
                return Err(Error::coded(
                    ErrorKind::BudgetExceeded,
                    "planned job no longer fits the memory budget",
                ));
            }
            let info = job
                .image_info
                .as_ref()
                .ok_or_else(|| Error::Invalid("planned job has no image probe".into()))?;
            validate_info(info, &plan.scheduler)?;
            if job.backend_id.is_none()
                || job.source_fingerprint.is_none()
                || job.preflight_error.is_some()
            {
                return Err(Error::Invalid(
                    "planned job has incomplete preflight data".into(),
                ));
            }
        }
        if job.state == JobState::Failed && job.preflight_error.is_none() {
            return Err(Error::Invalid(
                "preflight failure has no error record".into(),
            ));
        }
        job.export.encoder.validate()?;
        for operation in &job.operations {
            operation.validate()?;
        }
        let filename = job
            .output
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| Error::Invalid("invalid planned output filename".into()))?;
        paths::validate_filename(filename)?;
        let root = paths::path_key(plan.output_roots.for_job(job)?);
        if job.output.parent().map(paths::path_key).as_ref() != Some(&root)
            || (plan.output_roots.shared().is_none()
                && job.source.parent().map(paths::path_key).as_ref() != Some(&root))
        {
            return Err(Error::Invalid(
                "planned output is outside the preflight output directory".into(),
            ));
        }
        if job.state == JobState::Planned && !outputs.insert(paths::path_key(&job.output)) {
            return Err(Error::Invalid(
                "duplicate runnable output path in plan".into(),
            ));
        }
        paths::protect_source_including(&job.output, &plan.source_keys, Some(&job.source))?;
    }
    Ok(())
}

fn check_output_root(root: &std::path::Path) -> Result<()> {
    if paths::path_key(&paths::resolve_directory(root)?) != paths::path_key(root) {
        return Err(Error::Processing(
            "output directory changed since preflight".into(),
        ));
    }
    Ok(())
}

fn state_event(report: &JobReport) -> BatchEvent {
    BatchEvent::JobStateChanged {
        job_id: report.job_id,
        source: report.source.clone(),
        output: report.output.clone(),
        branch: report.branch.clone(),
        state: report.state,
        backend: report.backend.clone(),
        error: report.error.clone(),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct BudgetState {
    used: u64,
    peak: u64,
}
struct ByteBudget {
    limit: u64,
    state: Mutex<BudgetState>,
    changed: Condvar,
}

impl ByteBudget {
    fn new(limit: u64) -> Self {
        Self {
            limit,
            state: Mutex::new(BudgetState { used: 0, peak: 0 }),
            changed: Condvar::new(),
        }
    }
    fn acquire(&self, bytes: u64, cancel: &CancellationToken) -> Result<MemoryPermit<'_>> {
        if bytes == 0 || bytes > self.limit {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "job exceeds memory admission limit",
            ));
        }
        let mut state = lock(&self.state);
        loop {
            cancel.check()?;
            if state.used <= self.limit - bytes {
                state.used += bytes;
                state.peak = state.peak.max(state.used);
                return Ok(MemoryPermit {
                    budget: self,
                    bytes,
                });
            }
            // CancellationToken is intentionally runtime-independent. A short
            // timed Condvar wait observes cancellation without a polling thread.
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(25))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }
}

struct MemoryPermit<'a> {
    budget: &'a ByteBudget,
    bytes: u64,
}
impl Drop for MemoryPermit<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.budget.state);
        state.used -= self.bytes;
        self.budget.changed.notify_all();
    }
}
