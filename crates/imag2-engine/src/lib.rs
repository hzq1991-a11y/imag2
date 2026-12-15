//! Workflow compilation, preflight planning and bounded, transactional execution.
//!
//! Plans are serializable for dry runs. Execution uses the backend selected during
//! preflight; a processing failure never silently retries a different backend.
mod graph;
mod journal;
mod paths;
mod planning;
mod registry;
mod retry;
mod runner;

pub use graph::{BranchPlan, CompiledWorkflow, compile_workflow};
pub use journal::RecoverableBatch;
pub use paths::{SourceFingerprint, check_fingerprint, render_name};
pub use planning::{BatchPlan, PlannedJob, plan_batch, plan_batch_beside_sources};
pub use registry::BackendRegistry;
pub use retry::plan_job_retry;
pub use runner::{
    BatchEvent, BatchReport, BatchSummary, JobError, JobReport, JobState, JobTimings, run_batch,
};
