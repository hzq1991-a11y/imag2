//! Re-import, preview and restore coverage for imag2's explicitly experimental CFA archive.
use imag2_app::*;
use std::fs;
use std::path::{Path, PathBuf};

fn export(service: &AppService, workflow: &Workflow, source: &Path, output: &Path) -> PathBuf {
    let report = service
        .run(
            &BatchRequest {
                workflow: workflow.clone(),
                inputs: vec![source.to_owned()],
                output_dir: output.to_owned(),
                collision: CollisionPolicy::Error,
                scheduler: SchedulerConfig::default(),
            },
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap();
    assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
    report.jobs[0].output.clone()
}

#[test]
#[ignore = "requires the local vivo CFA sample, LibRaw and libjxl"]
fn archive_reimports_previews_and_restores_the_original_bytes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let original = root.join("IMG_20250412_122548.dng");
    if !original.is_file() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let service = AppService::new(AdapterConfig::default());
    let archive = export(
        &service,
        &load_workflow(&root.join("examples/dng-cfa-jxl.json")).unwrap(),
        &original,
        &temp.path().join("archive"),
    );
    let archive_bytes = fs::read(&archive).unwrap();
    assert!(archive_bytes.len() < fs::metadata(&original).unwrap().len() as usize);
    let restored = export(
        &service,
        &load_workflow(&root.join("examples/dng-cfa-restore.json")).unwrap(),
        &archive,
        &temp.path().join("restore"),
    );
    assert_eq!(fs::read(&restored).unwrap(), fs::read(&original).unwrap());

    let previews = PreviewService::new(
        service.clone(),
        PreviewConfig {
            directory: temp.path().join("previews"),
            ..Default::default()
        },
    )
    .unwrap();
    let cancel = CancellationToken::default();
    let png = load_workflow(&root.join("examples/srgb-png.json")).unwrap();
    let mut request = PreviewRequest {
        source: archive.clone(),
        workflow: png.clone(),
        branch: "srgb".into(),
        maximum_edge: 96,
        scheduler: SchedulerConfig {
            memory_budget_mb: 2048,
            ..Default::default()
        },
    };
    let archived_preview = previews.render_interactive(&request, &cancel).unwrap();
    assert_eq!((archived_preview.width, archived_preview.height), (96, 72));
    let original_preview = {
        request.source = original.clone();
        previews.render_interactive(&request, &cancel).unwrap()
    };
    assert_eq!(archived_preview.rgba, original_preview.rgba);
    request.source = archive.clone();
    let exact = previews.render(&request, &cancel).unwrap();
    assert_eq!((exact.width, exact.height), (96, 72));

    let direct = export(&service, &png, &original, &temp.path().join("original-png"));
    let decoded = export(&service, &png, &archive, &temp.path().join("archive-png"));
    assert_eq!(fs::read(direct).unwrap(), fs::read(decoded).unwrap());

    let mut damaged = archive_bytes.clone();
    let last = damaged.len() - 1;
    damaged[last] ^= 1;
    let bad = temp.path().join("damaged.dng");
    fs::write(&bad, damaged).unwrap();
    request.source = bad.clone();
    let failure = previews.render_interactive(&request, &cancel).unwrap_err();
    assert_eq!(failure.kind(), ErrorKind::VerificationFailed);
    let report = service
        .run(
            &BatchRequest {
                workflow: png,
                inputs: vec![bad],
                output_dir: temp.path().join("bad-png"),
                collision: CollisionPolicy::Error,
                scheduler: SchedulerConfig::default(),
            },
            &cancel,
            |_| {},
        )
        .unwrap();
    assert_eq!(report.summary.failed, 1);
    assert!(!report.jobs[0].output.exists());
}
