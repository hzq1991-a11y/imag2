use imag2_app::*;
use std::path::Path;

fn preset(name: &str, sampling: Chroma) -> Workflow {
    let mut workflow = load_workflow(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name),
    )
    .unwrap();
    let NodeKind::Export { export } = &mut workflow.nodes[1].kind else {
        panic!("expected gpu export")
    };
    match &mut export.encoder {
        EncoderConfig::Avif { chroma, .. } | EncoderConfig::Heic { chroma, .. } => {
            assert_eq!(*chroma, Chroma::Cs420);
            *chroma = sampling;
        }
        _ => panic!("expected hardware encoder"),
    }
    workflow
}

#[test]
fn hardware_chroma_changes_exact_preview_key() {
    let schema = workflow_schema();
    let modes = schema["definitions"]["Chroma"]["enum"].as_array().unwrap();
    for mode in ["cs420", "cs420_hq", "cs444"] {
        assert!(modes.iter().any(|value| value == mode));
    }
    for name in ["nvidia-avif.json", "intel-heic-10.json"] {
        let key = |mode| {
            PreviewKey::new("source".into(), &preset(name, mode), 256, "gpu".into())
                .unwrap()
                .digest()
                .unwrap()
        };
        assert_ne!(key(Chroma::Cs420), key(Chroma::Cs420Hq));
    }
}

#[test]
#[ignore = "requires AV1/HEVC NVENC, NVDEC, libvips and both output verifiers"]
fn nvidia_hq_export_preview_and_passthrough() {
    check_hq("nvidia-avif.json");
    check_hq("nvidia-heic-10.json");
}

#[test]
#[ignore = "requires Intel oneVPL AV1/HEVC, libvips and both output verifiers"]
fn intel_hq_export_preview_and_passthrough() {
    check_hq("intel-heic.json");
    check_hq("intel-avif-10.json");
}

fn check_hq(name: &str) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.png");
    image::RgbImage::from_fn(512, 320, |x, y| {
        image::Rgb(if (x + y) % 9 < 3 {
            [255, 0, 0]
        } else {
            [0, 0, 255]
        })
    })
    .save(&source)
    .unwrap();
    let app = AppService::new(AdapterConfig::default());
    let token = CancellationToken::default();
    let mut request = BatchRequest {
        workflow: preset(name, Chroma::Cs420),
        inputs: vec![source.clone()],
        output_dir: dir.path().join("encoded"),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    };
    let estimate = |batch: &BatchRequest| {
        let plan = app.plan(batch).unwrap();
        let job = &plan.jobs[0];
        assert!(job.preflight_error.is_none(), "{job:?}");
        job.estimated_memory_bytes
    };
    let standard_memory = estimate(&request);
    let mut preview = PreviewRequest {
        source,
        workflow: request.workflow.clone(),
        branch: "gpu".into(),
        maximum_edge: 512,
        scheduler: request.scheduler.clone(),
    };
    request.workflow = preset(name, Chroma::Cs420Hq);
    assert_eq!(estimate(&request), standard_memory);
    let run = |batch: &BatchRequest| {
        let report = app.run(batch, &token, |_| {}).unwrap();
        assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
        report.jobs.into_iter().next().unwrap()
    };
    let encoded = run(&request);
    let method = encoded.verification.unwrap().method;
    assert!(
        method.contains("from RGB8") && method.contains("cs420_hq"),
        "{method}"
    );
    request.inputs = vec![encoded.output];
    request.output_dir = dir.path().join("transcoded");
    let method = run(&request).verification.unwrap().method;
    let ffmpeg = name.starts_with("nvidia")
        && (std::env::var_os("IMAG2_FFMPEG").is_some()
            || !cfg!(all(
                target_os = "windows",
                target_arch = "x86_64",
                target_env = "msvc"
            )));
    if ffmpeg {
        assert!(method.contains("cs420_hq"), "{method}");
    } else {
        assert!(
            method.contains("no chroma resampling") && !method.contains("RGB8"),
            "{method}"
        );
    }

    let service = PreviewService::new(
        app,
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let standard = service.render(&preview, &token).unwrap();
    assert!(service.render(&preview, &token).unwrap().cache_hit);
    preview.workflow = request.workflow;
    let high = service.render(&preview, &token).unwrap();
    assert!(!high.cache_hit);
    assert_ne!(standard.key, high.key);
    assert_eq!((high.width, high.height), (512, 320));
    assert!(service.render(&preview, &token).unwrap().cache_hit);
}
