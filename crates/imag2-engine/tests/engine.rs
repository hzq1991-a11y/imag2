use imag2_core::*;
use imag2_engine::*;
use std::{
    fs,
    path::Path,
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use tempfile::TempDir;

type Action = dyn Fn(&ImageJob, &Path, &CancellationToken) -> Result<Verification> + Send + Sync;

struct FakeBackend {
    id: String,
    rejected: bool,
    check_signature: bool,
    memory: u64,
    executing: AtomicUsize,
    peak: AtomicUsize,
    calls: AtomicUsize,
    action: Arc<Action>,
}

impl FakeBackend {
    fn new(memory: u64) -> Self {
        Self {
            id: "fake".into(),
            rejected: false,
            check_signature: false,
            memory,
            executing: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
            action: Arc::new(|_, output, cancel| {
                cancel.check()?;
                fs::write(output, b"independently verified fake image")?;
                Ok(verified())
            }),
        }
    }
    fn registry(self: &Arc<Self>) -> BackendRegistry {
        BackendRegistry::new(vec![self.clone()])
    }
}

impl ProcessingBackend for FakeBackend {
    fn id(&self) -> &str {
        &self.id
    }
    fn version(&self) -> String {
        "fake-1".into()
    }
    fn supports(&self, job: &ImageJob) -> Result<()> {
        if self.check_signature && fs::read(&job.source)? != b"original source 0" {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "source signature changed",
            ));
        }
        if self.rejected {
            Err(Error::coded(
                ErrorKind::UnsupportedOperation,
                "unsupported configuration",
            ))
        } else {
            Ok(())
        }
    }
    fn probe(&self, _: &Path, _: &SchedulerConfig) -> Result<ImageInfo> {
        Ok(ImageInfo {
            width: 10,
            height: 10,
            channels: 3,
            bits_per_channel: 8,
            frames: 1,
            format: "fake".into(),
            has_alpha: false,
        })
    }
    fn estimate_memory(&self, _: &ImageJob, _: &ImageInfo) -> Result<u64> {
        Ok(self.memory)
    }
    fn execute(
        &self,
        job: &ImageJob,
        output: &Path,
        _: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let current = self.executing.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(current, Ordering::SeqCst);
        let result = (self.action)(job, output, cancel);
        self.executing.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

fn verified() -> Verification {
    Verification {
        width: Some(10),
        height: Some(10),
        method: "fake independent decode".into(),
    }
}
fn source() -> Node {
    Node {
        id: "source".into(),
        inputs: vec![],
        kind: NodeKind::Source,
    }
}
fn operation(id: &str, parent: &str) -> Node {
    Node {
        id: id.into(),
        inputs: vec![parent.into()],
        kind: NodeKind::Operation {
            operation: Operation::Grayscale,
        },
    }
}
fn export(id: &str, parent: &str) -> Node {
    Node {
        id: id.into(),
        inputs: vec![parent.into()],
        kind: NodeKind::Export {
            export: ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                backend: BackendPreference::Auto,
                naming: "{stem}_{branch}.{ext}".into(),
            },
        },
    }
}
fn workflow(nodes: Vec<Node>) -> Workflow {
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "test".into(),
        nodes,
    }
}
fn basic_workflow() -> Workflow {
    workflow(vec![
        source(),
        operation("gray", "source"),
        export("out", "gray"),
    ])
}
fn request(root: &Path, count: usize) -> BatchRequest {
    let inputs = (0..count)
        .map(|index| {
            let source = root.join(format!("source{index}.fake"));
            fs::write(&source, format!("original source {index}")).unwrap();
            source
        })
        .collect();
    BatchRequest {
        workflow: basic_workflow(),
        inputs,
        output_dir: root.join("outputs"),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    }
}
fn naming(request: &mut BatchRequest, template: &str) {
    for node in &mut request.workflow.nodes {
        if let NodeKind::Export { export } = &mut node.kind {
            export.naming = template.into();
        }
    }
}
fn registry() -> (Arc<FakeBackend>, BackendRegistry) {
    let backend = Arc::new(FakeBackend::new(1024));
    let registry = backend.registry();
    (backend, registry)
}
fn assert_empty(directory: &Path) {
    assert!(
        fs::read_dir(directory).unwrap().next().is_none(),
        "temporary files leaked in {}",
        directory.display()
    );
}

#[test]
fn retry_preserves_original_mapping_and_only_executes_selected_failed_branch() {
    let root = TempDir::new().unwrap();
    let mut backend = FakeBackend::new(1024);
    let fail_once = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let failure = fail_once.clone();
    backend.action = Arc::new(move |job, output, _| {
        if job.source.file_name().unwrap() == "source1.fake"
            && job.export.naming.contains("second")
            && failure.swap(false, Ordering::SeqCst)
        {
            return Err(Error::Processing("transient failure".into()));
        }
        fs::write(output, b"verified image")?;
        Ok(verified())
    });
    let backend = Arc::new(backend);
    let registry = backend.registry();
    let mut request = request(root.path(), 2);
    request.workflow = workflow(vec![
        source(),
        export("first", "source"),
        export("second", "source"),
    ]);
    for node in &mut request.workflow.nodes {
        if let NodeKind::Export { export } = &mut node.kind {
            export.naming = format!("{{index}}_{{branch}}_{}.{{ext}}", node.id);
        }
    }
    request.collision = CollisionPolicy::Number;
    request.scheduler = SchedulerConfig {
        file_workers: 3,
        backend_threads: 5,
        memory_budget_mb: 16,
        max_pixels: 12345,
        max_input_bytes: 45678,
        max_files: 17,
    };
    fs::create_dir_all(&request.output_dir).unwrap();
    fs::write(request.output_dir.join("2_second_second.png"), b"existing").unwrap();
    let original = plan_batch(&request, &registry).unwrap();
    let expected = original.jobs[3].clone();
    let report = run_batch(
        original.clone(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    assert_eq!(report.summary.succeeded, 3);
    assert_eq!(report.jobs[3].state, JobState::Failed);
    let successes: Vec<_> = report
        .jobs
        .iter()
        .filter(|job| job.state == JobState::Succeeded)
        .map(|job| (job.output.clone(), fs::read(&job.output).unwrap()))
        .collect();
    let retry = plan_job_retry(&original, &report, 3, &registry).unwrap();
    assert_eq!(retry.jobs.len(), 1);
    assert_eq!(retry.jobs[0].job_id, 3);
    assert_eq!(retry.jobs[0].input_index, 2);
    assert_eq!(retry.jobs[0].output, expected.output);
    assert!(retry.jobs[0].output.ends_with("2_second_second_2.png"));
    assert_eq!(
        serde_json::to_value(&retry.jobs[0].operations).unwrap(),
        serde_json::to_value(&expected.operations).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&retry.jobs[0].export).unwrap(),
        serde_json::to_value(&expected.export).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&retry.scheduler).unwrap(),
        serde_json::to_value(&original.scheduler).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&retry.workflow).unwrap(),
        serde_json::to_value(&original.workflow).unwrap()
    );
    let result = run_batch(retry, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(result.summary.total, 1);
    assert_eq!(result.summary.succeeded, 1);
    assert_eq!(backend.calls.load(Ordering::SeqCst), 5);
    assert_eq!(result.jobs[0].job_id, 3);
    for (path, bytes) in successes {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert_eq!(
        fs::read(request.output_dir.join("2_second_second.png")).unwrap(),
        b"existing"
    );
    assert!(plan_job_retry(&original, &result, 3, &registry).is_err());
}

#[test]
fn retry_repairs_preflight_failure_but_rejects_output_that_appears_before_or_during_retry() {
    let root = TempDir::new().unwrap();
    let (backend, registry) = registry();
    let request = request(root.path(), 1);
    fs::remove_file(&request.inputs[0]).unwrap();
    let original = plan_batch(&request, &registry).unwrap();
    assert_eq!(original.jobs[0].state, JobState::Failed);
    let failed = run_batch(
        original.clone(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    fs::write(&request.inputs[0], b"repaired source").unwrap();
    let retry = plan_job_retry(&original, &failed, 0, &registry).unwrap();
    assert_eq!(retry.jobs[0].state, JobState::Planned);
    assert_ne!(
        retry.jobs[0].source_fingerprint,
        original.jobs[0].source_fingerprint
    );
    fs::create_dir_all(&request.output_dir).unwrap();
    fs::write(&retry.jobs[0].output, b"raced creator").unwrap();
    let result = run_batch(retry, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(
        result.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::OutputConflict
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
    for collision in [
        CollisionPolicy::Error,
        CollisionPolicy::Number,
        CollisionPolicy::Skip,
    ] {
        let mut policy_plan = original.clone();
        policy_plan.collision = collision;
        let retry = plan_job_retry(&policy_plan, &result, 0, &registry).unwrap();
        assert_eq!(retry.jobs[0].state, JobState::Failed);
        assert_eq!(retry.jobs[0].output, original.jobs[0].output);
        assert_eq!(
            retry.jobs[0].preflight_error.as_ref().unwrap().code,
            ErrorKind::OutputConflict
        );
        assert_eq!(fs::read(&retry.jobs[0].output).unwrap(), b"raced creator");
    }
}

#[test]
fn retry_rejects_success_cancelled_skipped_unknown_and_mismatched_jobs() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let request = request(root.path(), 1);
    let original = plan_batch(&request, &registry).unwrap();
    let successful = run_batch(
        original.clone(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    for state in [
        JobState::Succeeded,
        JobState::Skipped,
        JobState::Cancelled,
        JobState::Planned,
        JobState::Running,
    ] {
        let mut report = successful.clone();
        report.jobs[0].state = state;
        assert!(plan_job_retry(&original, &report, 0, &registry).is_err());
    }
    let mut failed = successful.clone();
    failed.jobs[0].state = JobState::Failed;
    assert!(plan_job_retry(&original, &failed, 99, &registry).is_err());
    failed.jobs[0].branch = "different branch".into();
    assert!(plan_job_retry(&original, &failed, 0, &registry).is_err());
    failed.jobs[0].branch = successful.jobs[0].branch.clone();
    failed.jobs.push(failed.jobs[0].clone());
    assert!(plan_job_retry(&original, &failed, 0, &registry).is_err());
}

#[test]
fn retry_refreshes_source_checks_and_keeps_the_selected_backend() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let request = request(root.path(), 1);
    let original = plan_batch(&request, &registry).unwrap();
    let cancelled = CancellationToken::default();
    cancelled.cancel();
    let mut failed = run_batch(original.clone(), &registry, &cancelled, |_| {});
    failed.jobs[0].state = JobState::Failed;
    let mut alternative = FakeBackend::new(1024);
    alternative.id = "alternative".into();
    let alternative = Arc::new(alternative);
    let only_alternative = BackendRegistry::new(vec![alternative.clone()]);
    let retry = plan_job_retry(&original, &failed, 0, &only_alternative).unwrap();
    assert_eq!(retry.jobs[0].state, JobState::Failed);
    assert_eq!(alternative.calls.load(Ordering::SeqCst), 0);
    let retry = plan_job_retry(&original, &failed, 0, &registry).unwrap();
    fs::write(&request.inputs[0], b"changed after retry preflight").unwrap();
    let result = run_batch(retry, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(
        result.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::SourceChanged
    );
    assert!(!result.jobs[0].output.exists());
}

#[test]
fn retry_preserves_protection_for_sources_outside_the_selected_job() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let mut request = request(root.path(), 2);
    request.output_dir = root.path().into();
    let mut original = plan_batch(&request, &registry).unwrap();
    let cancel = CancellationToken::default();
    cancel.cancel();
    let mut failed = run_batch(original.clone(), &registry, &cancel, |_| {});
    failed.jobs[0].state = JobState::Failed;
    let mut retry = plan_job_retry(&original, &failed, 0, &registry).unwrap();
    retry.jobs[0].output = original.jobs[1].source.clone();
    let protected = run_batch(retry, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(
        protected.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::SourceProtected
    );
    original.jobs[0].output = original.jobs[1].source.clone();
    failed.jobs[0].output = original.jobs[0].output.clone();
    assert!(plan_job_retry(&original, &failed, 0, &registry).is_err());
    assert_eq!(fs::read(&request.inputs[1]).unwrap(), b"original source 1");
}

#[test]
fn retry_uses_a_fresh_cancel_token_and_rechecks_changed_resource_estimates() {
    let root = TempDir::new().unwrap();
    let mut backend = FakeBackend::new(1024);
    backend.action = Arc::new(|_, _, _| Err(Error::Processing("transient".into())));
    let backend = Arc::new(backend);
    let registry = backend.registry();
    let request = request(root.path(), 1);
    let original = plan_batch(&request, &registry).unwrap();
    let failed = run_batch(
        original.clone(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    let retry = plan_job_retry(&original, &failed, 0, &registry).unwrap();
    let cancel = CancellationToken::default();
    cancel.cancel();
    let cancelled = run_batch(retry, &registry, &cancel, |_| {});
    assert_eq!(cancelled.summary.cancelled, 1);
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
    assert_empty(&request.output_dir);
    assert_eq!(failed.summary.failed, 1);
    let too_large = Arc::new(FakeBackend::new(
        request.scheduler.memory_budget_mb * 1024 * 1024 + 1,
    ));
    let retry = plan_job_retry(&original, &failed, 0, &too_large.registry()).unwrap();
    assert_eq!(retry.jobs[0].state, JobState::Failed);
    assert_eq!(
        retry.jobs[0].preflight_error.as_ref().unwrap().code,
        ErrorKind::BudgetExceeded
    );
    assert_eq!(too_large.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn five_k_jxl_fits_by_default_and_explicit_small_budget_still_rejects_it() {
    let root = TempDir::new().unwrap();
    let registry = Arc::new(FakeBackend::new(1_817_226_268)).registry();
    let mut req = request(root.path(), 1);
    assert_eq!(
        plan_batch(&req, &registry).unwrap().jobs[0].state,
        JobState::Planned
    );
    req.scheduler.memory_budget_mb = 1024;
    let plan = plan_batch(&req, &registry).unwrap();
    let error = plan.jobs[0].preflight_error.as_ref().unwrap();
    assert_eq!(error.code, ErrorKind::BudgetExceeded);
    assert!(error.message.contains("1734 MiB") && error.message.contains("1024 MiB"));
}

#[test]
fn compiles_out_of_order_shared_branches_in_document_export_order() {
    let workflow = workflow(vec![
        export("second", "tail"),
        operation("tail", "prefix"),
        source(),
        operation("prefix", "source"),
        export("first", "prefix"),
    ]);
    let compiled = compile_workflow(&workflow).unwrap();
    assert_eq!(compiled.source_id, "source");
    assert_eq!(
        compiled
            .branches
            .iter()
            .map(|branch| branch.id.as_str())
            .collect::<Vec<_>>(),
        ["second", "first"]
    );
    assert_eq!(compiled.branches[0].operations.len(), 2);
    assert_eq!(compiled.branches[1].operations.len(), 1);
}

#[test]
fn rejects_every_invalid_topology_including_dead_cycles() {
    let mut cases = Vec::new();
    let mut wrong_version = basic_workflow();
    wrong_version.schema_version += 1;
    cases.push(wrong_version);
    cases.push(workflow(vec![source(), source(), export("out", "source")]));
    let mut source_input = source();
    source_input.inputs.push("gray".into());
    cases.push(workflow(vec![
        source_input,
        operation("gray", "source"),
        export("out", "gray"),
    ]));
    cases.push(workflow(vec![source(), export("out", "missing")]));
    cases.push(workflow(vec![
        source(),
        operation("a", "b"),
        operation("b", "a"),
        export("out", "source"),
    ]));
    cases.push(workflow(vec![
        source(),
        operation("dead", "source"),
        export("out", "source"),
    ]));
    cases.push(workflow(vec![
        source(),
        export("out", "source"),
        export("nested", "out"),
    ]));
    let mut merged = operation("merge", "source");
    merged.inputs.push("source".into());
    cases.push(workflow(vec![source(), merged, export("out", "merge")]));
    let mut zero = export("out", "source");
    zero.inputs.clear();
    cases.push(workflow(vec![source(), zero]));
    cases.push(workflow(vec![source()]));
    cases.push(workflow(vec![operation("op", "op"), export("out", "op")]));
    for (index, workflow) in cases.iter().enumerate() {
        assert!(
            compile_workflow(workflow).is_err(),
            "accepted invalid graph {index}"
        );
    }
}

#[test]
fn validates_operation_and_encoder_parameters_before_execution() {
    let mut bad_operation = basic_workflow();
    bad_operation.nodes[1].kind = NodeKind::Operation {
        operation: Operation::Gamma { value: f32::NAN },
    };
    assert!(compile_workflow(&bad_operation).is_err());
    let mut bad_encoder = basic_workflow();
    if let NodeKind::Export { export } = &mut bad_encoder.nodes[2].kind {
        export.encoder = EncoderConfig::Jpeg {
            quality: 0,
            background: [0; 3],
        };
    }
    assert!(compile_workflow(&bad_encoder).is_err());
}

#[test]
fn cfa_archive_and_restore_require_the_dedicated_dng_backend() {
    let first = Arc::new(FakeBackend::new(1));
    let mut archive = FakeBackend::new(1);
    archive.id = "dng-jxl".into();
    let mut rejected = FakeBackend::new(1);
    rejected.id = "dng-jxl".into();
    rejected.rejected = true;
    let available = BackendRegistry::new(vec![first.clone(), Arc::new(archive)]);
    let denied = BackendRegistry::new(vec![first.clone(), Arc::new(rejected)]);
    for encoder in [
        EncoderConfig::DngCfaJxl { effort: 7 },
        EncoderConfig::DngCfaRestore,
    ] {
        let job = ImageJob {
            source: "original.dng".into(),
            operations: vec![],
            export: ExportSpec {
                encoder,
                metadata: MetadataPolicy::Preserve,
                color: ColorPolicy::PreserveIcc,
                backend: BackendPreference::Auto,
                naming: "{stem}_{branch}.{ext}".into(),
            },
        };
        assert_eq!(available.select(&job).unwrap().id(), "dng-jxl");
        assert_eq!(
            denied.select(&job).err().unwrap().kind(),
            ErrorKind::UnsupportedOperation
        );
        assert_eq!(
            first.registry().select(&job).err().unwrap().kind(),
            ErrorKind::BackendUnavailable
        );
    }
}

fn manifest_header(record: &serde_json::Value) -> String {
    use sha2::{Digest, Sha256};
    let payload = serde_json::to_string(record).unwrap();
    let hash = Sha256::new()
        .chain_update([0u8; 32])
        .chain_update(&payload)
        .finalize();
    format!("{{\"sha256\":\"{hash:x}\",\"record\":{payload}}}\n")
}

#[test]
fn resume_migrates_v3_workflows_without_rewriting_the_hashed_header() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let path = root.path().join("batch.jsonl");
    let req = request(root.path(), 1);
    drop(RecoverableBatch::create(&path, &req, false, &registry).unwrap());
    let mut header: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    header["record"]["request"]["workflow"]["schema_version"] = 3.into();
    let legacy = manifest_header(&header["record"]);
    fs::write(&path, &legacy).unwrap();
    for expected in [JobState::Succeeded, JobState::Skipped] {
        let report = RecoverableBatch::open(&path)
            .unwrap()
            .execute(&registry, &CancellationToken::default(), |_| {})
            .unwrap();
        assert_eq!(report.jobs[0].state, expected);
        assert!(fs::read(&path).unwrap().starts_with(legacy.as_bytes()));
    }
}

#[test]
fn resume_rejects_cfa_in_legacy_workflows_and_extra_restore_parameters() {
    use serde_json::json;
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let path = root.path().join("batch.jsonl");
    let req = request(root.path(), 1);
    drop(RecoverableBatch::create(&path, &req, false, &registry).unwrap());
    let mut header: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (version, encoder, expected) in [
        (
            3,
            json!({"format":"dng_cfa_jxl", "effort": 7}),
            "schema version 4",
        ),
        (
            4,
            json!({"format":"dng_cfa_restore", "effort": 1}),
            "unknown field",
        ),
    ] {
        let workflow = &mut header["record"]["request"]["workflow"];
        workflow["schema_version"] = json!(version);
        workflow["nodes"][2]["kind"]["export"]["encoder"] = encoder;
        let signed = manifest_header(&header["record"]);
        fs::write(&path, &signed).unwrap();
        let error = RecoverableBatch::open(&path).err().unwrap();
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), signed);
    }
}

#[test]
fn registry_uses_ordered_support_fallback_and_rejects_duplicate_ids() {
    let mut reject = FakeBackend::new(1);
    reject.id = "first".into();
    reject.rejected = true;
    let mut accept = FakeBackend::new(1);
    accept.id = "second".into();
    let registry = BackendRegistry::new(vec![Arc::new(reject), Arc::new(accept)]);
    let branch = compile_workflow(&basic_workflow())
        .unwrap()
        .branches
        .remove(0);
    let job = ImageJob {
        source: "ignored".into(),
        operations: branch.operations,
        export: branch.export,
    };
    assert_eq!(registry.select(&job).unwrap().id(), "second");
    assert_eq!(registry.statuses().len(), 2);
    let duplicate = BackendRegistry::new(vec![
        Arc::new(FakeBackend::new(1)),
        Arc::new(FakeBackend::new(1)),
    ]);
    assert!(duplicate.select(&job).is_err());
}

#[test]
fn unsafe_templates_and_windows_devices_are_rejected() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let mut request = request(root.path(), 1);
    for template in [
        "../escape.png",
        "sub/escape.png",
        "sub\\escape.png",
        "C:stream",
        "CON.png",
        "nul",
        "COM1.png",
        "lpt¹.png",
        "CON .png",
        "bad?.png",
        "trailing.",
        "trailing ",
        "{unknown}.png",
        "{stem.png",
        "{stem}}.png",
    ] {
        naming(&mut request, template);
        assert!(
            plan_batch(&request, &registry).is_err(),
            "accepted {template:?}"
        );
    }
    naming(&mut request, "{stem}_{branch}_{index}.{ext}");
    let plan = plan_batch(&request, &registry).unwrap();
    assert!(plan.jobs[0].output.ends_with("source0_out_1.png"));
    assert!(
        !request.output_dir.exists(),
        "dry run created an output directory"
    );
}

#[test]
fn beside_sources_reserves_every_input_and_retries_in_the_original_folder() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let mut req = request(root.path(), 0);
    let a = root.path().join("甲");
    let b = root.path().join("乙");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    req.inputs = vec![a.join("same.png"), b.join("same.png"), a.join("same_2.png")];
    for path in &req.inputs[..2] {
        fs::write(path, b"original").unwrap();
    }
    naming(&mut req, "{stem}.{ext}");
    assert_eq!(
        plan_batch_beside_sources(&req, &registry)
            .unwrap_err()
            .kind(),
        ErrorKind::SourceProtected
    );
    req.collision = CollisionPolicy::Number;
    let plan = plan_batch_beside_sources(&req, &registry).unwrap();
    assert_eq!(
        plan.jobs[0].output,
        a.canonicalize().unwrap().join("same_3.png")
    );
    assert_eq!(
        plan.jobs[1].output,
        b.canonicalize().unwrap().join("same_2.png")
    );
    assert!(!req.output_dir.exists());
    let mut altered = plan.clone();
    altered.jobs[0].output = b.canonicalize().unwrap().join("other.png");
    let run = |p| run_batch(p, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(run(altered).summary.succeeded, 0);
    let report = run(plan.clone());
    assert_eq!(report.summary.succeeded, 2, "{report:?}");
    assert!(!req.inputs[2].exists());
    fs::write(&req.inputs[2], b"repaired").unwrap();
    let retry = plan_job_retry(&plan, &report, 2, &registry).unwrap();
    assert_eq!(retry.jobs[0].output, plan.jobs[2].output);
    assert_eq!(run(retry).summary.succeeded, 1);
    assert_eq!(fs::read(&req.inputs[0]).unwrap(), b"original");
    assert_eq!(fs::read(&req.inputs[2]).unwrap(), b"repaired");
    assert!(!req.output_dir.exists());
}

#[test]
fn collisions_error_skip_and_number_protect_existing_bytes() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let mut request = request(root.path(), 2);
    naming(&mut request, "same.png");
    fs::create_dir_all(&request.output_dir).unwrap();
    let existing = request.output_dir.join("same.png");
    fs::write(&existing, b"untouched").unwrap();
    assert!(plan_batch(&request, &registry).is_err());
    request.collision = CollisionPolicy::Skip;
    let plan = plan_batch(&request, &registry).unwrap();
    assert!(plan.jobs.iter().all(|job| job.state == JobState::Skipped));
    let report = run_batch(plan, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.skipped, 2);
    assert_eq!(
        report.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::CollisionSkip
    );
    request.collision = CollisionPolicy::Number;
    let plan = plan_batch(&request, &registry).unwrap();
    assert!(plan.jobs[0].output.ends_with("same_2.png"));
    assert!(plan.jobs[1].output.ends_with("same_3.png"));
    let report = run_batch(plan, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.succeeded, 2);
    assert_eq!(fs::read(existing).unwrap(), b"untouched");
}

#[test]
fn collisions_between_jobs_and_case_variants_are_reserved() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let mut request = request(root.path(), 2);
    naming(&mut request, "same.png");
    assert!(plan_batch(&request, &registry).is_err());
    request.collision = CollisionPolicy::Skip;
    let plan = plan_batch(&request, &registry).unwrap();
    assert_eq!(plan.jobs[0].state, JobState::Planned);
    assert_eq!(plan.jobs[1].state, JobState::Skipped);
    fs::create_dir_all(&request.output_dir).unwrap();
    fs::write(request.output_dir.join("SAME.PNG"), b"different case").unwrap();
    request.collision = CollisionPolicy::Error;
    assert!(plan_batch(&request, &registry).is_err());
}

#[test]
fn source_protection_is_case_insensitive_and_applies_to_all_collision_modes() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let mut request = request(root.path(), 1);
    request.output_dir = root.path().to_path_buf();
    naming(&mut request, "SOURCE0.FAKE");
    for policy in [
        CollisionPolicy::Error,
        CollisionPolicy::Skip,
        CollisionPolicy::Number,
    ] {
        request.collision = policy;
        assert_eq!(
            plan_batch(&request, &registry).unwrap_err().kind(),
            ErrorKind::SourceProtected
        );
    }
    assert_eq!(fs::read(&request.inputs[0]).unwrap(), b"original source 0");
}

#[test]
fn source_hardlink_alias_is_never_overwritten() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let request = request(root.path(), 1);
    fs::create_dir_all(&request.output_dir).unwrap();
    let alias = request.output_dir.join("source0_out.png");
    fs::hard_link(&request.inputs[0], &alias).unwrap();
    assert!(plan_batch(&request, &registry).is_err());
    assert_eq!(fs::read(&request.inputs[0]).unwrap(), b"original source 0");
}

#[test]
fn new_destination_after_preflight_is_preserved_and_failure_is_reported() {
    let root = TempDir::new().unwrap();
    let (backend, registry) = registry();
    let request = request(root.path(), 1);
    let plan = plan_batch(&request, &registry).unwrap();
    fs::create_dir_all(&request.output_dir).unwrap();
    fs::write(&plan.jobs[0].output, b"raced creator").unwrap();
    let report = run_batch(plan, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.failed, 1);
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        report.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::OutputConflict
    );
    assert_eq!(fs::read(&report.jobs[0].output).unwrap(), b"raced creator");
}

#[test]
fn no_clobber_commit_handles_destination_created_during_encode() {
    let root = TempDir::new().unwrap();
    let mut backend = FakeBackend::new(1024);
    let request = request(root.path(), 1);
    let destination = request.output_dir.join("source0_out.png");
    let destination_for_backend = destination.clone();
    backend.action = Arc::new(move |_, temporary, _| {
        fs::write(temporary, b"new output")?;
        fs::write(&destination_for_backend, b"concurrent creator")?;
        Ok(verified())
    });
    let backend = Arc::new(backend);
    let registry = backend.registry();
    let report = run_batch(
        plan_batch(&request, &registry).unwrap(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    assert_eq!(report.summary.failed, 1);
    assert_eq!(
        report.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::OutputConflict
    );
    assert_eq!(fs::read(destination).unwrap(), b"concurrent creator");
    assert_eq!(fs::read_dir(&request.output_dir).unwrap().count(), 1);
}

#[test]
fn pre_cancelled_batch_creates_no_outputs_and_never_calls_backend() {
    let root = TempDir::new().unwrap();
    let (backend, registry) = registry();
    let request = request(root.path(), 3);
    let plan = plan_batch(&request, &registry).unwrap();
    let cancel = CancellationToken::default();
    cancel.cancel();
    let report = run_batch(plan, &registry, &cancel, |_| {});
    assert_eq!(report.summary.cancelled, 3);
    assert_eq!(
        report.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::Cancelled
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
    assert!(!request.output_dir.exists());
}

#[test]
fn cancellation_during_execute_cleans_tempfiles_and_cancels_waiters() {
    let root = TempDir::new().unwrap();
    let mut backend = FakeBackend::new(1024 * 1024);
    backend.action = Arc::new(|_, temporary, cancel| {
        fs::write(temporary, b"incomplete")?;
        cancel.cancel();
        Ok(verified())
    });
    let backend = Arc::new(backend);
    let registry = backend.registry();
    let mut request = request(root.path(), 8);
    request.scheduler.memory_budget_mb = 1;
    request.scheduler.file_workers = 4;
    let report = run_batch(
        plan_batch(&request, &registry).unwrap(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    assert_eq!(report.summary.cancelled, 8);
    assert_eq!(report.summary.succeeded, 0);
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
    assert_empty(&request.output_dir);
}

#[test]
fn failures_and_panics_are_isolated_and_release_memory_permits() {
    let root = TempDir::new().unwrap();
    let mut backend = FakeBackend::new(1024 * 1024);
    backend.action = Arc::new(|job, temporary, _| {
        fs::write(temporary, b"encoded")?;
        if job.source.file_name().unwrap() == "source0.fake" {
            return Err(Error::Processing("intentional failure".into()));
        }
        if job.source.file_name().unwrap() == "source1.fake" {
            panic!("intentional backend panic");
        }
        Ok(verified())
    });
    let backend = Arc::new(backend);
    let registry = backend.registry();
    let mut request = request(root.path(), 4);
    request.scheduler.memory_budget_mb = 1;
    request.scheduler.file_workers = 4;
    let report = run_batch(
        plan_batch(&request, &registry).unwrap(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    assert_eq!(report.summary.failed, 2);
    assert_eq!(report.summary.succeeded, 2);
    assert_eq!(
        report.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::ProcessingFailed
    );
    assert_eq!(
        report.jobs[1].error.as_ref().unwrap().code,
        ErrorKind::BackendPanic
    );
    assert_eq!(fs::read_dir(&request.output_dir).unwrap().count(), 2);
    assert_eq!(report.peak_memory_bytes, 1024 * 1024);
}

#[test]
fn memory_admission_rejects_oversized_jobs_before_any_output() {
    let root = TempDir::new().unwrap();
    let backend = Arc::new(FakeBackend::new(1024 * 1024 + 1));
    let mut request = request(root.path(), 1);
    request.scheduler.memory_budget_mb = 1;
    let plan = plan_batch(&request, &backend.registry()).unwrap();
    assert_eq!(plan.jobs[0].state, JobState::Failed);
    assert_eq!(
        plan.jobs[0].preflight_error.as_ref().unwrap().code,
        ErrorKind::BudgetExceeded
    );
    let report = run_batch(
        plan,
        &backend.registry(),
        &CancellationToken::default(),
        |_| {},
    );
    assert_eq!(report.summary.failed, 1);
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
    assert!(!request.output_dir.exists());
}

#[test]
fn byte_budget_serializes_jobs_even_with_four_workers() {
    let root = TempDir::new().unwrap();
    let mut backend = FakeBackend::new(700 * 1024);
    backend.action = Arc::new(|_, output, _| {
        thread::sleep(Duration::from_millis(10));
        fs::write(output, b"encoded")?;
        Ok(verified())
    });
    let backend = Arc::new(backend);
    let mut request = request(root.path(), 6);
    request.scheduler.file_workers = 4;
    request.scheduler.memory_budget_mb = 1;
    let registry = backend.registry();
    let report = run_batch(
        plan_batch(&request, &registry).unwrap(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    assert_eq!(report.summary.succeeded, 6);
    assert_eq!(backend.peak.load(Ordering::SeqCst), 1);
    assert_eq!(report.peak_memory_bytes, 700 * 1024);
}

#[test]
fn worker_bound_allows_actual_parallel_execution() {
    let root = TempDir::new().unwrap();
    let mut backend = FakeBackend::new(1024);
    let barrier = Arc::new(Barrier::new(2));
    backend.action = Arc::new(move |_, output, _| {
        barrier.wait();
        fs::write(output, b"parallel output")?;
        Ok(verified())
    });
    let backend = Arc::new(backend);
    let registry = backend.registry();
    let mut request = request(root.path(), 4);
    request.scheduler.file_workers = 2;
    let report = run_batch(
        plan_batch(&request, &registry).unwrap(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    assert_eq!(report.summary.succeeded, 4);
    assert_eq!(backend.peak.load(Ordering::SeqCst), 2);
}

#[test]
fn source_mutation_after_plan_prevents_backend_execution() {
    let root = TempDir::new().unwrap();
    let mut backend = FakeBackend::new(1024);
    backend.check_signature = true;
    let backend = Arc::new(backend);
    let registry = backend.registry();
    let request = request(root.path(), 1);
    let plan = plan_batch(&request, &registry).unwrap();
    fs::write(&request.inputs[0], b"changed after preflight").unwrap();
    let report = run_batch(plan, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.failed, 1);
    assert_eq!(
        report.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::SourceChanged
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
    assert_empty(&request.output_dir);
}

#[test]
fn source_mutation_during_execute_rejects_commit() {
    let root = TempDir::new().unwrap();
    let mut backend = FakeBackend::new(1024);
    backend.action = Arc::new(|job, output, _| {
        fs::write(output, b"encoded")?;
        fs::write(&job.source, b"source changed by another process")?;
        Ok(verified())
    });
    let backend = Arc::new(backend);
    let registry = backend.registry();
    let request = request(root.path(), 1);
    let report = run_batch(
        plan_batch(&request, &registry).unwrap(),
        &registry,
        &CancellationToken::default(),
        |_| {},
    );
    assert_eq!(report.summary.failed, 1);
    assert!(
        report.jobs[0]
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("fingerprint changed")
    );
    assert_empty(&request.output_dir);
}

#[test]
fn success_records_backend_hash_verification_and_serializable_events() {
    use sha2::{Digest, Sha256};

    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let request = request(root.path(), 1);
    let plan = plan_batch(&request, &registry).unwrap();
    assert!(serde_json::to_value(&plan).unwrap()["jobs"].is_array());
    let events = Mutex::new(Vec::new());
    let report = run_batch(plan, &registry, &CancellationToken::default(), |event| {
        events.lock().unwrap().push(event);
    });
    assert_eq!(report.summary.succeeded, 1);
    assert_eq!(report.jobs[0].backend.as_deref(), Some("fake"));
    assert_eq!(report.jobs[0].backend_version.as_deref(), Some("fake-1"));
    assert_eq!(report.jobs[0].hash.as_ref().unwrap().len(), 64);
    assert_eq!(
        report.jobs[0].hash.as_ref().unwrap(),
        &format!(
            "{:x}",
            Sha256::digest(fs::read(&report.jobs[0].output).unwrap())
        )
    );
    assert_eq!(
        report.jobs[0].verification.as_ref().unwrap().method,
        "fake independent decode"
    );
    assert_eq!(
        serde_json::to_value(&report).unwrap()["jobs"][0]["state"],
        "succeeded"
    );
    let events = events.into_inner().unwrap();
    assert_eq!(events.len(), 5);
    for event in events {
        assert!(serde_json::to_value(event).unwrap()["type"].is_string());
    }
}

#[test]
fn observer_panics_cannot_interrupt_execution() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let request = request(root.path(), 1);
    let report = run_batch(
        plan_batch(&request, &registry).unwrap(),
        &registry,
        &CancellationToken::default(),
        |_| {
            panic!("observer failed");
        },
    );
    assert_eq!(report.summary.succeeded, 1);
    assert_eq!(report.callback_panics, 5);
}

#[test]
fn adapter_success_requires_nonempty_file_and_verification_method() {
    let root = TempDir::new().unwrap();
    let request = request(root.path(), 1);
    for mode in [0, 1, 2] {
        let mut backend = FakeBackend::new(1024);
        backend.action = Arc::new(move |_, output, _| {
            let mut verification = verified();
            if mode == 0 {
                fs::write(output, b"")?;
            } else if mode == 1 {
                fs::write(output, b"encoded")?;
                verification.method.clear();
            } else {
                fs::remove_file(output)?;
            }
            Ok(verification)
        });
        let backend = Arc::new(backend);
        let registry = backend.registry();
        let report = run_batch(
            plan_batch(&request, &registry).unwrap(),
            &registry,
            &CancellationToken::default(),
            |_| {},
        );
        assert_eq!(report.summary.failed, 1);
        assert_eq!(
            report.jobs[0].error.as_ref().unwrap().code,
            ErrorKind::VerificationFailed
        );
        assert_empty(&request.output_dir);
    }
}

#[test]
fn same_length_temporary_replacement_is_rejected_before_commit() {
    for recoverable in [false, true] {
        let root = TempDir::new().unwrap();
        let request = request(root.path(), 1);
        let original = root.path().join("original-temporary-file");
        let moved = original.clone();
        let mut backend = FakeBackend::new(1024);
        backend.action = Arc::new(move |_, output, _| {
            // Both handles remain readable and have equal lengths. Replacing
            // the path synchronously avoids any timing dependency in the test.
            fs::write(output, b"AAAA")?;
            fs::rename(output, &moved)?;
            fs::write(output, b"BBBB")?;
            Ok(verified())
        });
        let backend = Arc::new(backend);
        let registry = backend.registry();
        let report = if recoverable {
            RecoverableBatch::create(&root.path().join("batch.jsonl"), &request, false, &registry)
                .unwrap()
                .execute(&registry, &CancellationToken::default(), |_| {})
                .unwrap()
        } else {
            run_batch(
                plan_batch(&request, &registry).unwrap(),
                &registry,
                &CancellationToken::default(),
                |_| {},
            )
        };
        assert_eq!(fs::read(&original).unwrap(), b"AAAA");
        assert_eq!(report.summary.failed, 1, "recoverable={recoverable}");
        assert_eq!(
            report.jobs[0].error.as_ref().unwrap().code,
            ErrorKind::VerificationFailed
        );
        assert!(report.jobs[0].hash.is_none());
        assert!(!report.jobs[0].output.exists());
        assert_empty(&request.output_dir);
    }
}

#[test]
fn batch_source_index_protects_original_and_edited_job_sources() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let mut request = request(root.path(), 2);
    request.output_dir = root.path().to_owned();
    let plan = plan_batch(&request, &registry).unwrap();
    for original in [true, false] {
        let mut changed = plan.clone();
        if original {
            changed.jobs[0].output = changed.jobs[1].source.clone();
            changed.jobs.pop(); // Even a one-job subset must protect every original source.
        } else {
            changed.jobs[0].source = changed.jobs[0].output.clone();
        }
        let report = run_batch(changed, &registry, &CancellationToken::default(), |_| {});
        assert_eq!(
            report.jobs[0].error.as_ref().unwrap().code,
            ErrorKind::SourceProtected
        );
        assert_eq!(fs::read(&request.inputs[1]).unwrap(), b"original source 1");
        assert!(!plan.jobs[0].output.exists());
    }
}

#[test]
fn edited_source_alias_still_protects_current_source() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let mut request = request(root.path(), 1);
    request.output_dir = root.path().to_owned();
    let plan = plan_batch(&request, &registry).unwrap();
    let directory = plan.jobs[0].output.parent().unwrap().to_owned();
    let target = directory.join("target.fake");
    fs::write(&target, b"precious current source").unwrap();
    let alias = directory.join("alias");
    fs::create_dir(&alias).unwrap();
    let mut changed = plan.clone();
    changed.jobs[0].output = target.clone();
    changed.jobs[0].source = alias.join("..").join("target.fake");
    let report = run_batch(changed, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(
        report.jobs[0].error.as_ref().unwrap().code,
        ErrorKind::SourceProtected,
        "{:?}",
        report.jobs[0].error
    );
    assert_eq!(fs::read(&target).unwrap(), b"precious current source");
}

#[test]
fn output_path_mutation_after_dry_run_is_rejected() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let request = request(root.path(), 1);
    let mut plan = plan_batch(&request, &registry).unwrap();
    plan.jobs[0].output = root.path().join("outside.png");
    let report = run_batch(plan, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.failed, 1);
    assert!(!root.path().join("outside.png").exists());
}

#[test]
fn scheduler_and_probe_limits_are_enforced_before_processing() {
    let root = TempDir::new().unwrap();
    let (_, registry) = registry();
    let mut request = request(root.path(), 2);
    request.scheduler.file_workers = 0;
    assert!(plan_batch(&request, &registry).is_err());
    request.scheduler.file_workers = 2;
    request.scheduler.max_pixels = 99;
    assert!(
        plan_batch(&request, &registry)
            .unwrap()
            .jobs
            .iter()
            .all(|job| job.state == JobState::Failed)
    );
    request.scheduler.max_pixels = 100;
    request.scheduler.max_files = 1;
    assert!(plan_batch(&request, &registry).is_err());
    request.scheduler.max_files = 2;
    request.scheduler.max_input_bytes = 1;
    assert!(
        plan_batch(&request, &registry)
            .unwrap()
            .jobs
            .iter()
            .all(|job| job.state == JobState::Failed)
    );
}

#[test]
fn unreadable_and_corrupt_sources_fail_individually_while_valid_input_runs() {
    struct CorruptBackend(FakeBackend);
    impl ProcessingBackend for CorruptBackend {
        fn id(&self) -> &str {
            self.0.id()
        }
        fn version(&self) -> String {
            self.0.version()
        }
        fn supports(&self, job: &ImageJob) -> Result<()> {
            self.0.supports(job)
        }
        fn probe(&self, source: &Path, limits: &SchedulerConfig) -> Result<ImageInfo> {
            if source.file_name().unwrap() == "corrupt.fake" {
                return Err(Error::Processing("corrupt image header".into()));
            }
            self.0.probe(source, limits)
        }
        fn estimate_memory(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
            self.0.estimate_memory(job, info)
        }
        fn execute(
            &self,
            job: &ImageJob,
            output: &Path,
            limits: &SchedulerConfig,
            cancel: &CancellationToken,
        ) -> Result<Verification> {
            self.0.execute(job, output, limits, cancel)
        }
    }
    let root = TempDir::new().unwrap();
    let mut request = request(root.path(), 1);
    let corrupt = root.path().join("corrupt.fake");
    fs::write(&corrupt, b"corrupt").unwrap();
    request.inputs.push(corrupt);
    request.inputs.push(root.path().join("missing.fake"));
    let backend = Arc::new(CorruptBackend(FakeBackend::new(1024)));
    let registry = BackendRegistry::new(vec![backend]);
    let plan = plan_batch(&request, &registry).unwrap();
    assert_eq!(
        plan.jobs.iter().map(|job| job.state).collect::<Vec<_>>(),
        [JobState::Planned, JobState::Failed, JobState::Failed]
    );
    let report = run_batch(plan, &registry, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.succeeded, 1);
    assert_eq!(report.summary.failed, 2);
    assert_eq!(
        report.jobs[1].error.as_ref().unwrap().code,
        ErrorKind::SourceUnreadable
    );
    assert!(
        report.jobs[1]
            .error
            .as_ref()
            .unwrap()
            .message
            .contains("corrupt image header")
    );
    assert_eq!(
        report.jobs[2].error.as_ref().unwrap().code,
        ErrorKind::SourceUnreadable
    );
}

#[test]
fn callback_cancellation_before_backend_execution_releases_permit() {
    let root = TempDir::new().unwrap();
    let (backend, registry) = registry();
    let request = request(root.path(), 4);
    let cancel = CancellationToken::default();
    let report = run_batch(
        plan_batch(&request, &registry).unwrap(),
        &registry,
        &cancel,
        |event| {
            if matches!(
                event,
                BatchEvent::JobStateChanged {
                    state: JobState::Running,
                    ..
                }
            ) {
                cancel.cancel();
            }
        },
    );
    assert_eq!(report.summary.cancelled, 4);
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
    assert_empty(&request.output_dir);
}
