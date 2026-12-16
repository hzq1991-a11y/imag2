use imag2_app::*;
use imag2_engine::JobState;
use std::{io::Write, path::Path};

fn workflow(encoder: EncoderConfig) -> Workflow {
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "End-to-end".into(),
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
                        encoder,
                        metadata: MetadataPolicy::Strip,
                        color: ColorPolicy::Unmanaged,
                        backend: BackendPreference::Auto,
                        naming: "{stem}_{branch}.{ext}".into(),
                    },
                },
            },
        ],
    }
}
fn fixture(path: &Path) {
    // 2x1 RGB PNG, produced through the same public raster encoder support library.
    let bytes: [u8; 6] = [255, 0, 0, 0, 255, 0];
    use image::ImageEncoder;
    image::codecs::png::PngEncoder::new(std::fs::File::create(path).unwrap())
        .write_image(&bytes, 2, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
}
#[test]
fn import_deduplicates_and_preset_save_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("测试.png");
    fixture(&source);
    let imported = import_paths(&[source.clone(), dir.path().into()], false, 10).unwrap();
    assert_eq!(imported.files.len(), 1);
    let preset = dir.path().join("preset.json");
    let w = workflow(EncoderConfig::WebpLossless);
    save_workflow(&preset, &w).unwrap();
    assert!(save_workflow(&preset, &w).is_err());
    assert_eq!(load_workflow(&preset).unwrap().name, w.name);
}
#[test]
fn directory_import_skips_interrupted_temporary_images() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("photo.png");
    fixture(&source);
    let temporary = dir.path().join(".imag2-abc123.png");
    std::fs::write(&temporary, b"partial").unwrap();
    let imported = import_paths(&[dir.path().into()], false, 10).unwrap();
    assert_eq!(imported.files, vec![source.canonicalize().unwrap()]);
    assert!(
        imported
            .skipped
            .iter()
            .any(|line| line.contains(".imag2-abc123.png"))
    );
    // An explicitly chosen input is not silently dropped by the directory filter.
    let selected = import_paths(std::slice::from_ref(&temporary), false, 10).unwrap();
    assert_eq!(selected.files, vec![temporary.canonicalize().unwrap()]);
}

#[test]
fn directory_import_counts_filtered_entries_toward_traversal_budget() {
    for temporary_files in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..999 {
            let path = dir.path().join(format!(".imag2-{index}.png"));
            if temporary_files {
                std::fs::write(path, b"partial").unwrap();
            } else {
                std::fs::create_dir(path).unwrap();
            }
        }
        // The explicit root plus 999 directory entries fits the minimum budget.
        let inputs = [dir.path().to_owned()];
        let imported = import_paths(&inputs, false, 1).unwrap();
        assert!(imported.files.is_empty());
        assert_eq!(
            imported.skipped.len(),
            if temporary_files { 999 } else { 0 }
        );
        std::fs::write(dir.path().join(".imag2-over-limit.png"), b"partial").unwrap();
        assert_eq!(
            import_paths(&inputs, false, 1)
                .map(|_| ())
                .expect_err("filtered entries must count toward the traversal limit")
                .kind(),
            ErrorKind::BudgetExceeded
        );
    }
}

#[test]
fn import_rejects_excess_initial_paths_before_accessing_them() {
    let dir = tempfile::tempdir().unwrap();
    let inputs = vec![dir.path().join("missing.png"); 1001];
    assert_eq!(
        import_paths(&inputs, false, 1).unwrap_err().kind(),
        ErrorKind::BudgetExceeded
    );
}

#[test]
fn app_service_runs_real_images_and_leaves_source_intact() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("photo.png");
    fixture(&source);
    let before = std::fs::read(&source).unwrap();
    let request = BatchRequest {
        workflow: workflow(EncoderConfig::WebpLossless),
        inputs: vec![source.clone()],
        output_dir: dir.path().join("converted"),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    };
    let app = AppService::new(AdapterConfig::default());
    let plan = app.plan(&request).unwrap();
    assert!(
        !request.output_dir.exists(),
        "dry-run must not mutate the filesystem"
    );
    let report = app.execute_plan(plan, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
    assert_eq!(report.jobs[0].state, JobState::Succeeded);
    assert_eq!(std::fs::read(source).unwrap(), before);
    assert!(report.jobs[0].hash.is_some());
    assert_eq!(std::fs::read_dir(request.output_dir).unwrap().count(), 1);
}
#[test]
fn changed_source_after_dry_run_is_rejected_before_commit() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("photo.png");
    fixture(&source);
    let request = BatchRequest {
        workflow: workflow(EncoderConfig::WebpLossless),
        inputs: vec![source.clone()],
        output_dir: dir.path().join("converted"),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    };
    let app = AppService::new(AdapterConfig::default());
    let plan = app.plan(&request).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(source)
        .unwrap();
    file.write_all(b"changed").unwrap();
    drop(file);
    let report = app.execute_plan(plan, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.failed, 1);
    assert!(!request.output_dir.join("photo_out.webp").exists());
}
#[test]
fn app_retry_repairs_one_source_and_exports_the_same_report_shape() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("repaired.png");
    let request = BatchRequest {
        workflow: workflow(EncoderConfig::WebpLossless),
        inputs: vec![source.clone()],
        output_dir: dir.path().join("converted"),
        collision: CollisionPolicy::Number,
        scheduler: SchedulerConfig::default(),
    };
    let app = AppService::new(AdapterConfig::default());
    let original = app.plan(&request).unwrap();
    let previous = app.execute_plan(original.clone(), &CancellationToken::default(), |_| {});
    assert_eq!(previous.summary.failed, 1);
    fixture(&source);
    let retry = app.plan_job_retry(&original, &previous, 0).unwrap();
    assert!(
        !request.output_dir.exists(),
        "retry planning must not create outputs"
    );
    let report = app.execute_plan(retry, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.succeeded, 1);
    assert_eq!(report.jobs[0].output, previous.jobs[0].output);
    assert!(report.jobs[0].hash.is_some());
    let before = serde_json::to_value(&previous).unwrap();
    let after = serde_json::to_value(&report).unwrap();
    assert_eq!(
        before.as_object().unwrap().keys().collect::<Vec<_>>(),
        after.as_object().unwrap().keys().collect::<Vec<_>>()
    );
    assert_eq!(
        before["jobs"][0]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        after["jobs"][0]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>()
    );
    let saved = dir.path().join("retry-report.json");
    save_json_new(&saved, &report).unwrap();
    assert!(save_json_new(&saved, &previous).is_err());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(saved).unwrap()).unwrap(),
        after
    );
    assert!(app.plan_job_retry(&original, &report, 0).is_err());
    assert_eq!(
        previous.summary.failed, 1,
        "previous attempt stays unchanged"
    );
}

#[test]
fn windows_utf8_bom_presets_are_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let preset = dir.path().join("notepad.json");
    let json = serde_json::to_vec(&workflow(EncoderConfig::Png {
        compression: PngCompression::Fast,
    }))
    .unwrap();
    let mut with_bom = b"\xEF\xBB\xBF".to_vec();
    with_bom.extend_from_slice(&json);
    std::fs::write(&preset, with_bom).unwrap();
    assert_eq!(
        load_workflow(&preset).unwrap().schema_version,
        SCHEMA_VERSION
    );
}
#[test]
fn preview_keys_invalidate_parameters_size_and_backend_version() {
    let w = workflow(EncoderConfig::WebpLossless);
    let a = PreviewKey::new("source".into(), &w, 1024, "raster1".into())
        .unwrap()
        .digest()
        .unwrap();
    let b = PreviewKey::new("source".into(), &w, 512, "raster1".into())
        .unwrap()
        .digest()
        .unwrap();
    let c = PreviewKey::new("source".into(), &w, 1024, "raster2".into())
        .unwrap()
        .digest()
        .unwrap();
    assert_ne!(a, b);
    assert_ne!(a, c);
}
