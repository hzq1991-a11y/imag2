use crate::{
    BackendRegistry, CompiledWorkflow, JobError, JobState, SourceFingerprint, compile_workflow,
    paths,
};
use imag2_core::{
    BatchRequest, CollisionPolicy, Error, ErrorKind, ExportSpec, ImageInfo, ImageJob, Operation,
    Result, SchedulerConfig,
};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

#[derive(Debug, Clone, Serialize)]
pub struct PlannedJob {
    pub job_id: usize,
    /// One-based input position, used by the `{index}` naming placeholder.
    pub input_index: usize,
    pub source: PathBuf,
    pub output: PathBuf,
    pub branch: String,
    pub operations: Vec<Operation>,
    pub export: ExportSpec,
    pub backend_id: Option<String>,
    pub image_info: Option<ImageInfo>,
    pub estimated_memory_bytes: u64,
    pub source_fingerprint: Option<SourceFingerprint>,
    pub probe_elapsed_ms: u64,
    pub state: JobState,
    pub skip_reason: Option<String>,
    pub preflight_error: Option<JobError>,
}

impl PlannedJob {
    pub(crate) fn image_job(&self) -> ImageJob {
        ImageJob {
            source: self.source.clone(),
            operations: self.operations.clone(),
            export: self.export.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchPlan {
    pub workflow: CompiledWorkflow,
    pub jobs: Vec<PlannedJob>,
    /// Shared destination, or empty for beside-source plans. Each job's
    /// `output` always carries the complete resolved destination.
    pub output_dir: PathBuf,
    pub scheduler: SchedulerConfig,
    pub collision: CollisionPolicy,
    pub planning_elapsed_ms: u64,
    // Private snapshots protect the original output roots and every source.
    #[serde(skip)]
    pub(crate) output_roots: OutputRoots,
    #[serde(skip)]
    pub(crate) source_keys: Arc<HashSet<String>>,
}

impl BatchPlan {
    /// Check a report destination against all planned sources and outputs.
    /// This is read-only; the final report must still be published no-clobber.
    pub fn validate_report_path(&self, path: &Path) -> Result<()> {
        paths::validate_report_path(
            path,
            self.jobs
                .iter()
                .flat_map(|job| [job.source.as_path(), job.output.as_path()]),
        )
    }
}

#[derive(Debug, Clone)]
pub(crate) enum OutputRoots {
    Shared(PathBuf),
    // Indexed by original job ID, including in a single-job retry.
    BesideSources(Vec<PathBuf>),
}

impl OutputRoots {
    pub(crate) fn shared(&self) -> Option<&Path> {
        match self {
            Self::Shared(root) => Some(root),
            Self::BesideSources(_) => None,
        }
    }

    pub(crate) fn for_job(&self, job: &PlannedJob) -> Result<&Path> {
        match self {
            Self::Shared(root) => Ok(root),
            Self::BesideSources(roots) => roots
                .get(job.job_id)
                .map(PathBuf::as_path)
                .ok_or_else(|| Error::Invalid("unknown job ID in output plan".into())),
        }
    }
}

struct PlannedSource {
    source: PathBuf,
    stem: String,
    fingerprint: Option<SourceFingerprint>,
    error: Option<JobError>,
}

/// No output directories or temporary files are created. Graph/path/collision
/// failures reject the request; input/probe/capability/resource failures become
/// individual Failed jobs, allowing unaffected inputs and branches to run.
pub fn plan_batch(request: &BatchRequest, registry: &BackendRegistry) -> Result<BatchPlan> {
    plan_batch_with_directory(request, registry, Some(&request.output_dir))
}

/// Plan one batch beside the resolved sources, ignoring `request.output_dir`.
/// Numbering skips every input path, including missing sources. Error and Skip
/// retain the source-protection error if a template targets an input directly.
pub fn plan_batch_beside_sources(
    request: &BatchRequest,
    registry: &BackendRegistry,
) -> Result<BatchPlan> {
    plan_batch_with_directory(request, registry, None)
}

fn plan_batch_with_directory(
    request: &BatchRequest,
    registry: &BackendRegistry,
    directory: Option<&Path>,
) -> Result<BatchPlan> {
    let start = Instant::now();
    request.scheduler.validate()?;
    registry.validate_ids()?;
    let workflow = compile_workflow(&request.workflow)?;
    if request.inputs.is_empty() {
        return Err(Error::Invalid("batch requires at least one input".into()));
    }
    if request.inputs.len() > request.scheduler.max_files {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            format!("batch exceeds max_files ({})", request.scheduler.max_files),
        ));
    }
    let job_count = request
        .inputs
        .len()
        .checked_mul(workflow.branches.len())
        .ok_or_else(|| Error::Invalid("batch job count overflow".into()))?;
    memory_budget(&request.scheduler)?;
    let mut output_roots = match directory {
        Some(path) => {
            OutputRoots::Shared(paths::resolve_directory(&imag2_core::native_path(path))?)
        }
        None => OutputRoots::BesideSources(Vec::with_capacity(job_count)),
    };
    let mut sources = Vec::with_capacity(request.inputs.len());
    for input in request.inputs.iter().map(imag2_core::native_path) {
        let stem = input
            .file_stem()
            .and_then(|value| value.to_str())
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "input filename is not valid Unicode: {}",
                    input.display()
                ))
            })?
            .to_owned();
        let (mut source, mut error) = match fs::canonicalize(&input) {
            Ok(path) => (path, None),
            Err(error) => (
                std::path::absolute(input)?,
                Some(JobError::from(&Error::coded(
                    ErrorKind::SourceUnreadable,
                    error.to_string(),
                ))),
            ),
        };
        // A missing file may still have an existing parent reached through
        // an alias (e.g. an 8.3 TEMP path). Reserve its resolved name too.
        if directory.is_none()
            && error.is_some()
            && let (Some(parent), Some(name)) = (source.parent(), source.file_name())
        {
            source = paths::resolve_directory(parent)?.join(name);
        }
        let fingerprint = if error.is_none() {
            match paths::fingerprint(&source, request.scheduler.max_input_bytes) {
                Ok(fingerprint) => Some(fingerprint),
                Err(failure) => {
                    error = Some(JobError::from(&failure));
                    None
                }
            }
        } else {
            None
        };
        sources.push(PlannedSource {
            source,
            stem,
            fingerprint,
            error,
        });
    }
    let source_keys: HashSet<_> = sources
        .iter()
        .map(|source| paths::path_key(&source.source))
        .collect();
    let number_sources = directory.is_none() && request.collision == CollisionPolicy::Number;
    let mut occupied = HashSet::new();
    let reserved = |path: &Path, occupied: &HashSet<String>| {
        let key = paths::path_key(path);
        occupied.contains(&key) || (number_sources && source_keys.contains(&key))
    };
    let mut scanned = HashSet::new();
    let mut jobs = Vec::with_capacity(job_count);
    for (input_index, source) in sources.iter().enumerate() {
        let output_dir = match &mut output_roots {
            OutputRoots::Shared(root) => root.clone(),
            OutputRoots::BesideSources(roots) => {
                let parent = source.source.parent().ok_or_else(|| {
                    Error::Invalid(format!("input has no parent: {}", source.source.display()))
                })?;
                let root = paths::resolve_directory(parent)?;
                roots.extend(std::iter::repeat_n(root.clone(), workflow.branches.len()));
                root
            }
        };
        if scanned.insert(output_dir.clone()) && paths::is_occupied(&output_dir)? {
            for entry in fs::read_dir(&output_dir)? {
                occupied.insert(paths::path_key(&entry?.path()));
            }
        }
        for branch in &workflow.branches {
            let name = paths::render_name(
                &branch.export.naming,
                &source.stem,
                &branch.id,
                input_index + 1,
                branch.export.encoder.extension(),
            )?;
            let mut output = output_dir.join(&name);
            if !number_sources {
                paths::protect_source(&output, &source_keys)?;
            }
            let mut skip_reason = None;
            let collision = reserved(&output, &occupied) || paths::is_occupied(&output)?;
            if collision {
                match request.collision {
                    CollisionPolicy::Error => {
                        return Err(Error::coded(
                            ErrorKind::OutputConflict,
                            format!("output collision: {}", output.display()),
                        ));
                    }
                    CollisionPolicy::Skip => {
                        skip_reason = Some(format!(
                            "output exists or is reserved by another job: {}",
                            output.display()
                        ))
                    }
                    CollisionPolicy::Number => {
                        let mut found = false;
                        for number in 2..=1_000_000usize {
                            let candidate = output_dir.join(paths::numbered_name(&name, number)?);
                            if !number_sources {
                                paths::protect_source(&candidate, &source_keys)?;
                            }
                            if !reserved(&candidate, &occupied) && !paths::is_occupied(&candidate)?
                            {
                                output = candidate;
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            return Err(Error::coded(
                                ErrorKind::OutputConflict,
                                "exhausted numbered output names",
                            ));
                        }
                    }
                }
            }
            if number_sources {
                paths::protect_source(&output, &source_keys)?;
            }
            occupied.insert(paths::path_key(&output));
            let mut job = PlannedJob {
                job_id: jobs.len(),
                input_index: input_index + 1,
                source: source.source.clone(),
                output,
                branch: branch.id.clone(),
                operations: branch.operations.clone(),
                export: branch.export.clone(),
                backend_id: None,
                image_info: None,
                estimated_memory_bytes: 0,
                source_fingerprint: source.fingerprint.clone(),
                probe_elapsed_ms: 0,
                state: JobState::Planned,
                skip_reason,
                preflight_error: source.error.clone(),
            };
            preflight_job(&mut job, &request.scheduler, registry, None)?;
            jobs.push(job);
        }
    }
    for source in &sources {
        if let Some(fingerprint) = &source.fingerprint
            && let Err(error) = paths::check_fingerprint(
                &source.source,
                fingerprint,
                request.scheduler.max_input_bytes,
            )
        {
            for job in jobs
                .iter_mut()
                .filter(|job| job.source == source.source && job.state == JobState::Planned)
            {
                job.preflight_error = Some(JobError::from(&error));
                job.state = JobState::Failed;
            }
        }
    }
    Ok(BatchPlan {
        workflow,
        jobs,
        output_dir: output_roots
            .shared()
            .map(Path::to_owned)
            .unwrap_or_default(),
        output_roots,
        scheduler: request.scheduler.clone(),
        collision: request.collision,
        planning_elapsed_ms: milliseconds(start.elapsed()),
        source_keys: Arc::new(source_keys),
    })
}

/// Refresh backend/probe/resource facts without changing job identity or paths.
/// A pinned backend preserves a previous routing decision during an explicit retry.
pub(crate) fn preflight_job(
    job: &mut PlannedJob,
    scheduler: &SchedulerConfig,
    registry: &BackendRegistry,
    pinned_backend: Option<&str>,
) -> Result<()> {
    let budget = memory_budget(scheduler)?;
    let probe_start = Instant::now();
    if job.preflight_error.is_none() {
        let preflight = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
            let image_job = job.image_job();
            let backend = match pinned_backend {
                Some(id) => registry.selected(id, &image_job)?,
                None => registry.select(&image_job)?,
            };
            job.backend_id = Some(backend.id().to_owned());
            let info = backend
                .probe_job(&image_job, scheduler)
                .map_err(|error| error.with_kind(ErrorKind::SourceUnreadable))?;
            validate_info(&info, scheduler)?;
            let estimate = backend.estimate_memory(&image_job, &info)?;
            job.image_info = Some(info);
            job.estimated_memory_bytes = estimate;
            if estimate == 0 || estimate > budget {
                return Err(Error::coded(
                    ErrorKind::BudgetExceeded,
                    if estimate == 0 {
                        format!("job {} memory estimate must be positive", job.job_id)
                    } else {
                        scheduler.memory_shortfall(estimate)
                    },
                ));
            }
            Ok(())
        }));
        job.preflight_error = match preflight {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(JobError::from(&error)),
            Err(_) => Some(JobError {
                code: ErrorKind::BackendPanic,
                message: "backend panicked during preflight".into(),
            }),
        };
    }
    job.probe_elapsed_ms = milliseconds(probe_start.elapsed());
    job.state = if job.skip_reason.is_some() {
        JobState::Skipped
    } else if job.preflight_error.is_some() {
        JobState::Failed
    } else {
        JobState::Planned
    };
    Ok(())
}

pub(crate) fn memory_budget(config: &SchedulerConfig) -> Result<u64> {
    config
        .memory_budget_mb
        .checked_mul(1024 * 1024)
        .ok_or_else(|| Error::Invalid("memory budget byte count overflow".into()))
}

pub(crate) fn milliseconds(duration: std::time::Duration) -> u64 {
    duration.as_millis().try_into().unwrap_or(u64::MAX)
}

pub(crate) fn validate_info(info: &ImageInfo, config: &SchedulerConfig) -> Result<()> {
    if info.width == 0
        || info.height == 0
        || info.channels == 0
        || info.bits_per_channel == 0
        || info.frames == 0
    {
        return Err(Error::Invalid(
            "backend probe returned invalid zero image dimensions/channels/depth/frames".into(),
        ));
    }
    let pixels = u64::from(info.width)
        .checked_mul(u64::from(info.height))
        .and_then(|pixels| pixels.checked_mul(u64::from(info.frames)))
        .ok_or_else(|| Error::Invalid("image pixel count overflow".into()))?;
    if pixels > config.max_pixels {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            format!(
                "image has {pixels} frame-pixels; max_pixels is {}",
                config.max_pixels
            ),
        ));
    }
    Ok(())
}
