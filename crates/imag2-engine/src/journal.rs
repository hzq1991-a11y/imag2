//! A locked, append-only batch journal. Only resume manifests you created.
//! Checksums detect damaged records, they do not authenticate a workflow.
use crate::{
    BackendRegistry, BatchEvent, BatchPlan, BatchReport, JobReport, JobState, PlannedJob,
    compile_workflow, paths,
    planning::{OutputRoots, milliseconds, preflight_job},
    runner,
};
use imag2_core::{BatchRequest, CancellationToken, Error, ErrorKind, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

const MAX_HEADER: u64 = 128 << 20;
const MAX_EVENT: u64 = 4096;
const FORMAT: &str = "imag2-batch-v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    format: String,
    request: BatchRequest,
    jobs: Vec<Target>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    output: PathBuf,
    source_sha256: Option<String>,
    backend: Option<String>,
    skip: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    Running,
    Prepared { sha256: String },
    Succeeded,
    Failed,
    Cancelled,
}
#[derive(Serialize, Deserialize)]
struct Event {
    job_id: usize,
    #[serde(flatten)]
    step: Step,
}
#[derive(Default)]
struct Progress {
    hash: Option<String>,
    committed: bool,
}
struct Writer {
    file: File,
    previous: [u8; 32],
    error: Option<String>,
}
pub(crate) struct Journal(Mutex<Writer>);

fn invalid() -> Error {
    Error::Invalid("invalid, damaged or incompatible imag2 batch manifest".into())
}
fn conflict(message: impl Into<String>) -> Error {
    Error::coded(ErrorKind::OutputConflict, message)
}
fn digest(previous: &[u8; 32], record: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(previous)
        .chain_update(record)
        .finalize()
        .into()
}
// Hash the exact payload bytes, so JSON key ordering and numeric formatting
// never depend on a subsequent parser round trip.
fn write_record(
    file: &mut File,
    previous: &[u8; 32],
    value: &impl Serialize,
    limit: u64,
) -> Result<[u8; 32]> {
    let payload = serde_json::to_vec(value)?;
    let hash = digest(previous, &payload);
    let mut line = format!(
        "{{\"sha256\":\"{:x}\",\"record\":",
        sha2::digest::Output::<Sha256>::from(hash)
    )
    .into_bytes();
    line.extend_from_slice(&payload);
    line.extend_from_slice(b"}\n");
    if line.len() as u64 > limit {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "manifest record too large",
        ));
    }
    file.write_all(&line)?;
    Ok(hash)
}
fn decode<T: DeserializeOwned>(line: &[u8], previous: &mut [u8; 32]) -> Result<T> {
    let rest = line.strip_prefix(b"{\"sha256\":\"").ok_or_else(invalid)?;
    let (expected, rest) = rest.split_at_checked(64).ok_or_else(invalid)?;
    let payload = rest
        .strip_prefix(b"\",\"record\":")
        .and_then(|r| r.strip_suffix(b"}\n"))
        .ok_or_else(invalid)?;
    *previous = digest(previous, payload);
    if format!("{:x}", sha2::digest::Output::<Sha256>::from(*previous)).as_bytes() != expected {
        return Err(invalid());
    }
    Ok(serde_json::from_slice(payload)?)
}

fn decode_header(line: &[u8], previous: &mut [u8; 32]) -> Result<Header> {
    let mut header: Header = decode(line, previous)?;
    if header.format != FORMAT || header.jobs.is_empty() {
        return Err(invalid());
    }
    header.request.scheduler.validate()?;
    // Re-read only the embedded workflow from the authenticated record. The
    // typed pass catches duplicate keys but serde discards extra fields on
    // tagged unit variants. Skip the potentially large jobs/inputs arrays.
    #[derive(Deserialize)]
    struct Envelope {
        record: Record,
    }
    #[derive(Deserialize)]
    struct Record {
        request: Request,
    }
    #[derive(Deserialize)]
    struct Request {
        workflow: serde_json::Value,
    }
    let envelope: Envelope = serde_json::from_slice(line)?;
    // Upgrade older manifests in memory only, preserving the original chain.
    header.request.workflow =
        imag2_core::migrate_workflow_json(&serde_json::to_vec(&envelope.record.request.workflow)?)?;
    Ok(header)
}

impl Journal {
    fn append(&self, job_id: usize, step: Step) -> Result<()> {
        let mut w = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = &w.error {
            return Err(Error::Processing(e.clone()));
        }
        let sync = matches!(step, Step::Prepared { .. } | Step::Succeeded);
        let previous = w.previous;
        let result = write_record(&mut w.file, &previous, &Event { job_id, step }, MAX_EVENT)
            .and_then(|hash| {
                if sync {
                    w.file.sync_data()?;
                }
                Ok(hash)
            });
        match result {
            Ok(hash) => {
                w.previous = hash;
                Ok(())
            }
            Err(error) => {
                w.error = Some(format!("cannot update batch manifest: {error}"));
                Err(error)
            }
        }
    }
    pub(crate) fn running(&self, id: usize) -> Result<()> {
        self.append(id, Step::Running)
    }
    pub(crate) fn prepare(&self, id: usize, hash: &str) -> Result<()> {
        self.append(
            id,
            Step::Prepared {
                sha256: hash.into(),
            },
        )
    }
    pub(crate) fn finish(&self, report: &JobReport) -> Result<()> {
        let step = match report.state {
            JobState::Succeeded => Step::Succeeded,
            JobState::Failed => Step::Failed,
            JobState::Cancelled => Step::Cancelled,
            _ => return Ok(()),
        };
        self.append(report.job_id, step)
    }
}

/// Owns the exclusive manifest lease from inspection through the last commit.
pub struct RecoverableBatch {
    header: Header,
    progress: Vec<Progress>,
    journal: Journal,
    initial: Option<BatchPlan>,
}
impl RecoverableBatch {
    pub fn create(
        path: &Path,
        request: &BatchRequest,
        beside: bool,
        registry: &BackendRegistry,
    ) -> Result<Self> {
        let plan = if beside {
            crate::plan_batch_beside_sources(request, registry)?
        } else {
            crate::plan_batch(request, registry)?
        };
        runner::validate_plan(&plan)?;
        // A resumable job must have an immutable input identity. A normal
        // batch may still report unreadable files individually.
        if let Some(job) = plan.jobs.iter().find(|j| j.source_fingerprint.is_none()) {
            return Err(Error::coded(
                ErrorKind::SourceUnreadable,
                format!(
                    "cannot snapshot input for recovery: {}",
                    job.source.display()
                ),
            ));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let parent = paths::resolve_directory(parent)?;
        let path = parent.join(path.file_name().ok_or_else(invalid)?);
        paths::validate_filename(
            path.file_name()
                .and_then(|v| v.to_str())
                .ok_or_else(invalid)?,
        )?;
        paths::protect_source(&path, &plan.source_keys)?;
        let key = paths::path_key(&path);
        if plan
            .jobs
            .iter()
            .any(|job| paths::path_key(&job.output) == key)
            || paths::is_occupied(&path)?
        {
            return Err(conflict(
                "manifest already exists or conflicts with an output",
            ));
        }
        let mut snapshot = request.clone();
        snapshot.inputs = plan
            .jobs
            .iter()
            .step_by(plan.workflow.branches.len())
            .map(|j| j.source.clone())
            .collect();
        snapshot.output_dir = plan.output_dir.clone();
        let header = Header {
            format: FORMAT.into(),
            request: snapshot,
            jobs: plan
                .jobs
                .iter()
                .map(|j| Target {
                    output: j.output.clone(),
                    source_sha256: j.source_fingerprint.as_ref().map(|s| s.sha256.clone()),
                    backend: j.backend_id.clone(),
                    skip: j.state == JobState::Skipped,
                })
                .collect(),
        };
        fs::create_dir_all(&parent)?;
        if paths::resolve_directory(&parent)? != parent {
            return Err(conflict("manifest directory changed"));
        }
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        let previous = write_record(temp.as_file_mut(), &[0; 32], &header, MAX_HEADER)?;
        temp.as_file().sync_all()?;
        temp.as_file()
            .try_lock()
            .map_err(|e| conflict(e.to_string()))?;
        let file = temp
            .persist_noclobber(path)
            .map_err(|e| Error::Io(e.error))?;
        Ok(Self {
            header,
            progress: Vec::new(),
            journal: Journal(Mutex::new(Writer {
                file,
                previous,
                error: None,
            })),
            initial: Some(plan),
        })
    }
    pub fn open(path: &Path) -> Result<Self> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(invalid());
        }
        let mut file = File::options().read(true).write(true).open(path)?;
        file.try_lock()
            .map_err(|e| conflict(format!("manifest locked or inaccessible: {e}")))?;
        let mut reader = BufReader::new(&mut file);
        let mut line = Vec::new();
        let mut previous = [0; 32];
        let mut valid = reader
            .by_ref()
            .take(MAX_HEADER)
            .read_until(b'\n', &mut line)? as u64;
        let header = decode_header(&line, &mut previous)?;
        let mut progress: Vec<_> = header.jobs.iter().map(|_| Progress::default()).collect();
        loop {
            line.clear();
            let read = reader
                .by_ref()
                .take(MAX_EVENT)
                .read_until(b'\n', &mut line)? as u64;
            if read == 0 {
                break;
            }
            if !line.ends_with(b"\n") {
                if read == MAX_EVENT {
                    return Err(invalid());
                }
                // Only an incomplete final append may be discarded.
                break;
            }
            let event: Event = decode(&line, &mut previous)?;
            let state = progress.get_mut(event.job_id).ok_or_else(invalid)?;
            if state.committed || header.jobs[event.job_id].skip {
                return Err(invalid());
            }
            match event.step {
                Step::Prepared { sha256 } => state.hash = Some(sha256),
                Step::Succeeded if state.hash.is_some() => state.committed = true,
                Step::Succeeded => return Err(invalid()),
                Step::Running | Step::Failed | Step::Cancelled => state.hash = None,
            }
            valid += read;
        }
        drop(reader);
        if valid != file.metadata()?.len() {
            file.set_len(valid)?;
        }
        file.seek(SeekFrom::Start(valid))?;
        Ok(Self {
            header,
            progress,
            journal: Journal(Mutex::new(Writer {
                file,
                previous,
                error: None,
            })),
            initial: None,
        })
    }
    pub fn backend_threads(&self) -> usize {
        self.header.request.scheduler.backend_threads
    }
    /// Check report paths before executing or reconciling any recorded job.
    pub fn validate_report_path(&self, path: &Path) -> Result<()> {
        paths::validate_report_path(
            path,
            self.header
                .request
                .inputs
                .iter()
                .map(PathBuf::as_path)
                .chain(self.header.jobs.iter().map(|job| job.output.as_path())),
        )
    }
    fn restore(&self, registry: &BackendRegistry, cancel: &CancellationToken) -> Result<BatchPlan> {
        let start = Instant::now();
        let req = &self.header.request;
        let workflow = compile_workflow(&req.workflow)?;
        if req.inputs.is_empty()
            || req.inputs.len() > req.scheduler.max_files
            || req.inputs.len().checked_mul(workflow.branches.len()) != Some(self.header.jobs.len())
        {
            return Err(invalid());
        }
        let beside = req.output_dir.as_os_str().is_empty();
        let mut roots = Vec::new();
        let mut jobs = Vec::with_capacity(self.header.jobs.len());
        let mut sources = HashSet::new();
        let mut outputs = HashSet::new();
        for (i, source) in req.inputs.iter().enumerate() {
            cancel.check()?;
            if !source.is_absolute() || fs::canonicalize(source)? != *source {
                return Err(Error::coded(
                    ErrorKind::SourceChanged,
                    format!("source path changed: {}", source.display()),
                ));
            }
            sources.insert(paths::path_key(source));
            let root = if beside {
                source.parent().ok_or_else(invalid)?
            } else {
                &req.output_dir
            };
            if !root.is_absolute() || paths::resolve_directory(root)? != root {
                return Err(conflict("output root changed since manifest creation"));
            }
            let fingerprint = paths::fingerprint(source, req.scheduler.max_input_bytes)?;
            for branch in &workflow.branches {
                let id = jobs.len();
                let target = &self.header.jobs[id];
                let progress = &self.progress[id];
                if target.output.parent() != Some(root)
                    || (!target.skip && !outputs.insert(paths::path_key(&target.output)))
                {
                    return Err(invalid());
                }
                if target.source_sha256.as_ref() != Some(&fingerprint.sha256) {
                    return Err(Error::coded(
                        ErrorKind::SourceChanged,
                        format!("source content changed: {}", source.display()),
                    ));
                }
                let recovered = if target.skip {
                    false
                } else if paths::is_occupied(&target.output)? {
                    if !fs::symlink_metadata(&target.output)?.is_file()
                        || progress.hash.is_none()
                        || Some(paths::fingerprint(&target.output, u64::MAX)?.sha256)
                            != progress.hash
                    {
                        return Err(conflict(format!(
                            "output is occupied or changed: {}",
                            target.output.display()
                        )));
                    }
                    true
                } else if progress.committed {
                    return Err(conflict(format!(
                        "completed output is missing: {}",
                        target.output.display()
                    )));
                } else {
                    false
                };
                let skip_reason = if recovered {
                    Some("already committed, SHA-256 verified".into())
                } else if target.skip {
                    Some("original collision skip".into())
                } else {
                    None
                };
                let mut job = PlannedJob {
                    job_id: id,
                    input_index: i + 1,
                    source: source.clone(),
                    output: target.output.clone(),
                    branch: branch.id.clone(),
                    operations: branch.operations.clone(),
                    export: branch.export.clone(),
                    backend_id: target.backend.clone(),
                    image_info: None,
                    estimated_memory_bytes: 0,
                    source_fingerprint: Some(fingerprint.clone()),
                    probe_elapsed_ms: 0,
                    state: JobState::Skipped,
                    skip_reason,
                    preflight_error: None,
                };
                if job.skip_reason.is_none() {
                    preflight_job(
                        &mut job,
                        &req.scheduler,
                        registry,
                        target.backend.as_deref(),
                    )?;
                }
                if beside {
                    roots.push(root.to_owned());
                }
                jobs.push(job);
            }
        }
        let plan = BatchPlan {
            workflow,
            jobs,
            output_dir: req.output_dir.clone(),
            scheduler: req.scheduler.clone(),
            collision: req.collision,
            planning_elapsed_ms: milliseconds(start.elapsed()),
            source_keys: Arc::new(sources),
            output_roots: if beside {
                OutputRoots::BesideSources(roots)
            } else {
                OutputRoots::Shared(req.output_dir.clone())
            },
        };
        runner::validate_plan(&plan)?;
        // If the process died after rename but before writing Succeeded,
        // persist reconciliation so later deletion cannot trigger a new export.
        for job in &plan.jobs {
            if job.state == JobState::Skipped
                && !self.header.jobs[job.job_id].skip
                && !self.progress[job.job_id].committed
            {
                self.journal.append(job.job_id, Step::Succeeded)?;
            }
        }
        Ok(plan)
    }
    pub fn execute(
        mut self,
        registry: &BackendRegistry,
        cancel: &CancellationToken,
        callback: impl Fn(BatchEvent) + Sync,
    ) -> Result<BatchReport> {
        let plan = match self.initial.take() {
            Some(plan) => plan,
            None => self.restore(registry, cancel)?,
        };
        let result =
            runner::run_with_journal(plan, registry, cancel, callback, Some(&self.journal));
        let writer = self
            .journal
            .0
            .into_inner()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(error) = writer.error {
            return Err(Error::Processing(error));
        }
        writer.file.sync_all()?;
        Ok(result)
    }
}
