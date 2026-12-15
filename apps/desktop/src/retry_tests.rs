//! Exercise the real worker command channel without opening a GPUI window.
use super::{
    AdapterConfig, BackendPreference, BatchEvent, BatchReport, BatchRequest, CancellationToken,
    CollisionPolicy, ColorPolicy, Command, Duration, ExportSpec, JobState, MetadataPolicy, Node,
    NodeKind, PathBuf, Receiver, SCHEMA_VERSION, SchedulerConfig, Sender, WorkerEvent, Workflow,
    mpsc, worker,
};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "imag2-worker-retry-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        // This path is created and owned exclusively by this test.
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct WorkerHarness {
    commands: Option<Sender<Command>>,
    events: Receiver<WorkerEvent>,
    handle: Option<JoinHandle<()>>,
}
impl WorkerHarness {
    fn new() -> Self {
        let (commands, receiver) = mpsc::channel();
        let (events, results) = mpsc::channel();
        let handle = thread::spawn(move || worker(AdapterConfig::default(), receiver, events));
        let harness = Self {
            commands: Some(commands),
            events: results,
            handle: Some(handle),
        };
        assert!(matches!(harness.next(), WorkerEvent::Ready { .. }));
        harness
    }
    fn send(&self, command: Command) {
        assert!(self.commands.as_ref().unwrap().send(command).is_ok());
    }
    fn next(&self) -> WorkerEvent {
        loop {
            let event = self
                .events
                .recv_timeout(Duration::from_secs(15))
                .expect("worker must respond within 15 seconds");
            if !matches!(event, WorkerEvent::Recent(_, _)) {
                return event;
            }
        }
    }
    fn finished(&self, retry: bool, expected_id: usize) -> BatchReport {
        let mut saw_plan = false;
        loop {
            match self.next() {
                WorkerEvent::Planned(Ok(view)) if !retry => {
                    assert_eq!(view.rows.len(), 2);
                    saw_plan = true;
                }
                WorkerEvent::RetryPlanned(view) if retry => {
                    assert_eq!(view.rows.len(), 1);
                    assert_eq!(view.rows[0].id, expected_id);
                    saw_plan = true;
                }
                WorkerEvent::Progress(BatchEvent::JobStateChanged { job_id, .. }) if retry => {
                    assert_eq!(
                        job_id, expected_id,
                        "retry must not emit events for successful jobs"
                    );
                }
                WorkerEvent::Progress(_) => {}
                WorkerEvent::Finished(report) => {
                    assert!(
                        saw_plan,
                        "worker must publish the applicable plan before completion"
                    );
                    return report;
                }
                WorkerEvent::Failed(error) | WorkerEvent::Fatal(error) => {
                    panic!("unexpected worker failure: {error}");
                }
                _ => panic!("unexpected worker response"),
            }
        }
    }
}
impl Drop for WorkerHarness {
    fn drop(&mut self) {
        self.commands.take();
        if let Some(handle) = self.handle.take() {
            handle
                .join()
                .expect("worker must exit cleanly when command channel closes");
        }
    }
}

fn fixture(path: &Path) {
    use image::ImageEncoder;
    image::codecs::png::PngEncoder::new(fs::File::create(path).unwrap())
        .write_image(
            &[255, 0, 0, 0, 255, 0],
            2,
            1,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
}

#[test]
fn worker_plans_and_executes_beside_each_input() {
    let scratch = Scratch::new();
    let mut inputs = Vec::new();
    for folder in ["album-a", "album-b"] {
        let parent = scratch.0.join(folder);
        fs::create_dir(&parent).unwrap();
        let path = parent.join("same.png");
        fixture(&path);
        inputs.push(path);
    }
    let request = BatchRequest {
        workflow: Workflow::example(),
        inputs,
        output_dir: scratch.0.join("unused"),
        collision: CollisionPolicy::Number,
        scheduler: SchedulerConfig::default(),
    };
    let harness = WorkerHarness::new();
    harness.send(Command::Plan(request.clone(), true));
    let WorkerEvent::Planned(Ok(view)) = harness.next() else {
        panic!("missing plan")
    };
    assert!(view.rows.iter().all(|row| !row.output.exists()));
    harness.send(Command::Run {
        request,
        beside_sources: true,
        cancel: CancellationToken::default(),
    });
    let result = harness.finished(false, 0);
    assert_eq!(result.summary.succeeded, 2, "{result:?}");
    for (job, row) in result.jobs.iter().zip(view.rows) {
        assert_eq!(job.output, row.output);
        assert_eq!(job.source.parent(), job.output.parent());
        assert!(job.output.is_file());
    }
    assert!(!scratch.0.join("unused").exists());
}

#[test]
fn worker_retries_only_repaired_failure_and_rejects_replaying_an_old_failed_report() {
    let scratch = Scratch::new();
    let good = scratch.0.join("good.png");
    let broken = scratch.0.join("broken.png");
    fixture(&good);
    fs::write(&broken, b"not an image").unwrap();
    let request = BatchRequest {
        workflow: Workflow {
            schema_version: SCHEMA_VERSION,
            name: "worker retry regression".into(),
            nodes: vec![
                Node {
                    id: "source".into(),
                    inputs: vec![],
                    kind: NodeKind::Source,
                },
                Node {
                    id: "out".into(),
                    inputs: vec!["source".into()],
                    kind: NodeKind::Export {
                        export: ExportSpec {
                            encoder: imag2_app::EncoderConfig::WebpLossless,
                            metadata: MetadataPolicy::Strip,
                            color: ColorPolicy::Unmanaged,
                            backend: BackendPreference::Auto,
                            naming: "{index}_{branch}_{stem}.{ext}".into(),
                        },
                    },
                },
            ],
        },
        inputs: vec![good, broken.clone()],
        output_dir: scratch.0.join("outputs"),
        collision: CollisionPolicy::Number,
        scheduler: SchedulerConfig::default(),
    };
    let harness = WorkerHarness::new();
    harness.send(Command::Run {
        request,
        beside_sources: false,
        cancel: CancellationToken::default(),
    });
    let original = harness.finished(false, 1);
    assert_eq!(original.summary.total, 2);
    assert_eq!(original.summary.succeeded, 1);
    assert_eq!(original.summary.failed, 1);
    assert_eq!(original.jobs[1].state, JobState::Failed);
    let successful_path = original.jobs[0].output.clone();
    let successful_bytes = fs::read(&successful_path).unwrap();
    let successful_hash = original.jobs[0].hash.clone().unwrap();
    let original_json = serde_json::to_value(&original).unwrap();
    fixture(&broken);
    harness.send(Command::Retry {
        job_id: 1,
        cancel: CancellationToken::default(),
    });
    let retried = harness.finished(true, 1);
    assert_eq!(retried.summary.total, 1);
    assert_eq!(retried.summary.succeeded, 1);
    assert_eq!(retried.jobs[0].job_id, 1);
    assert_eq!(retried.jobs[0].output, original.jobs[1].output);
    assert!(retried.jobs[0].output.ends_with("2_out_broken.webp"));
    assert_eq!(fs::read(&successful_path).unwrap(), successful_bytes);
    assert_eq!(
        original.jobs[0].hash.as_deref(),
        Some(successful_hash.as_str())
    );
    assert_eq!(serde_json::to_value(&original).unwrap(), original_json);

    // Viewing/exporting report zero must not replace the worker's latest job states.
    // Retry carries only a stable job ID, never the selected report or its index.
    let history = [original.clone(), retried];
    let viewed_report_index = 0;
    assert_eq!(history[viewed_report_index].jobs[1].state, JobState::Failed);
    let report_path = scratch.0.join("old-report.json");
    harness.send(Command::SaveReport {
        path: report_path.clone(),
        report: history[viewed_report_index].clone(),
    });
    assert!(matches!(harness.next(), WorkerEvent::Saved(Ok(path)) if path == report_path));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&report_path).unwrap()).unwrap(),
        original_json
    );
    harness.send(Command::Retry {
        job_id: 1,
        cancel: CancellationToken::default(),
    });
    assert!(
        matches!(harness.next(), WorkerEvent::Failed(error) if error.contains("only failed jobs may be retried"))
    );
    harness.send(Command::Retry {
        job_id: 0,
        cancel: CancellationToken::default(),
    });
    assert!(
        matches!(harness.next(), WorkerEvent::Failed(error) if error.contains("only failed jobs may be retried"))
    );
    assert_eq!(fs::read(&successful_path).unwrap(), successful_bytes);
    assert_eq!(
        fs::read_dir(successful_path.parent().unwrap())
            .unwrap()
            .count(),
        2
    );
}
