//! Explicit retries retain the original job mapping and create a fresh attempt.
use crate::{
    BackendRegistry, BatchPlan, BatchReport, JobError, JobState, paths,
    planning::{milliseconds, preflight_job},
    runner::validate_plan,
};
use imag2_core::{Error, ErrorKind, Result};
use std::time::Instant;

/// Prepare one failed input/branch from its original plan, without replanning
/// other jobs or rendering output names again. `previous` may be the original
/// batch report or the most recent single-job attempt report.
///
/// A retry establishes a fresh source fingerprint so a repaired input can run.
/// It retains a previously selected backend, every scheduler limit, the original
/// output root and all source protections. An occupied output is a failed attempt
/// even when the original collision policy was Number or Skip. No output is made.
/// The returned plan runs through `run_batch` and produces an ordinary BatchReport
/// for this attempt only; callers retain earlier reports as history.
pub fn plan_job_retry(
    original: &BatchPlan,
    previous: &BatchReport,
    job_id: usize,
    registry: &BackendRegistry,
) -> Result<BatchPlan> {
    let start = Instant::now();
    original.scheduler.validate()?;
    registry.validate_ids()?;
    let mut reports = previous.jobs.iter().filter(|job| job.job_id == job_id);
    let report = reports
        .next()
        .ok_or_else(|| Error::Invalid(format!("retry report has no job {job_id}")))?;
    if reports.next().is_some() {
        return Err(Error::Invalid("duplicate job ID in retry report".into()));
    }
    if report.state != JobState::Failed {
        return Err(Error::Invalid("only failed jobs may be retried".into()));
    }
    let mut templates = original.jobs.iter().filter(|job| job.job_id == job_id);
    let template = templates
        .next()
        .ok_or_else(|| Error::Invalid(format!("original plan has no job {job_id}")))?;
    if templates.next().is_some() {
        return Err(Error::Invalid("duplicate job ID in original plan".into()));
    }
    if report.source != template.source
        || report.output != template.output
        || report.branch != template.branch
    {
        return Err(Error::Invalid(
            "retry report does not match the original job mapping".into(),
        ));
    }
    if template.state == JobState::Skipped {
        return Err(Error::Invalid("skipped jobs may not be retried".into()));
    }
    let mut job = template.clone();
    let pinned_backend = template.backend_id.as_deref().or(report.backend.as_deref());
    job.state = JobState::Planned;
    job.skip_reason = None;
    job.preflight_error = None;
    job.backend_id = None;
    job.image_info = None;
    job.estimated_memory_bytes = 0;
    job.source_fingerprint = None;
    job.probe_elapsed_ms = 0;
    let source_start = Instant::now();
    let source_result = paths::fingerprint(&job.source, original.scheduler.max_input_bytes);
    match source_result {
        Ok(fingerprint) => job.source_fingerprint = Some(fingerprint),
        Err(error) => job.preflight_error = Some(JobError::from(&error)),
    }
    preflight_job(&mut job, &original.scheduler, registry, pinned_backend)?;
    if job.preflight_error.is_none() {
        let fingerprint = job
            .source_fingerprint
            .as_ref()
            .expect("fingerprint succeeded");
        if let Err(error) =
            paths::check_fingerprint(&job.source, fingerprint, original.scheduler.max_input_bytes)
        {
            job.preflight_error = Some(JobError::from(&error));
            job.state = JobState::Failed;
        }
    }
    job.probe_elapsed_ms = milliseconds(source_start.elapsed());
    let root = original.output_roots.for_job(&job)?;
    if paths::path_key(&paths::resolve_directory(root)?) != paths::path_key(root) {
        return Err(Error::Invalid(
            "output directory changed since original preflight".into(),
        ));
    }
    paths::protect_source(&job.output, &original.source_keys)?;
    if paths::is_occupied(&job.output)? {
        job.state = JobState::Failed;
        job.preflight_error = Some(JobError::from(&Error::coded(
            ErrorKind::OutputConflict,
            format!(
                "retry output already exists; refusing to overwrite: {}",
                job.output.display()
            ),
        )));
    }
    let plan = BatchPlan {
        workflow: original.workflow.clone(),
        jobs: vec![job],
        output_dir: original.output_dir.clone(),
        scheduler: original.scheduler.clone(),
        collision: original.collision,
        planning_elapsed_ms: milliseconds(start.elapsed()),
        output_roots: original.output_roots.clone(),
        source_keys: original.source_keys.clone(),
    };
    validate_plan(&plan)?;
    Ok(plan)
}
