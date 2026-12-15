use imag2_app::*;
use imag2_engine::JobState;
use image::ImageEncoder;
use std::path::Path;

fn workflow(encoder: EncoderConfig, color: ColorPolicy, operations: Vec<Operation>) -> Workflow {
    let mut nodes = vec![Node {
        id: "input".into(),
        inputs: vec![],
        kind: NodeKind::Source,
    }];
    let mut previous = "input".to_owned();
    for (index, operation) in operations.into_iter().enumerate() {
        let id = format!("op-{index}");
        nodes.push(Node {
            id: id.clone(),
            inputs: vec![previous],
            kind: NodeKind::Operation { operation },
        });
        previous = id;
    }
    nodes.push(Node {
        id: "output".into(),
        inputs: vec![previous],
        kind: NodeKind::Export {
            export: ExportSpec {
                encoder,
                color,
                metadata: MetadataPolicy::Strip,
                backend: BackendPreference::Auto,
                naming: "{stem}.{ext}".into(),
            },
        },
    });
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "JXL pixels".into(),
        nodes,
    }
}
fn request(source: &Path, output: &Path, workflow: Workflow) -> BatchRequest {
    BatchRequest {
        workflow,
        inputs: vec![source.into()],
        output_dir: output.into(),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    }
}
fn jxl() -> EncoderConfig {
    EncoderConfig::Jxl {
        quality: 90,
        lossless: true,
        effort: 2,
    }
}
fn png() -> EncoderConfig {
    EncoderConfig::Png {
        compression: PngCompression::Fast,
    }
}
fn native(name: &str, args: &[(&str, &str)]) -> Operation {
    Operation::Vips {
        name: name.into(),
        args: args.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
    }
}
fn native_png() -> EncoderConfig {
    EncoderConfig::Vips {
        name: "pngsave".into(),
        args: [("compression".into(), "3".into())].into(),
    }
}
fn fixture(path: &Path) -> image::RgbaImage {
    let pixels = image::RgbaImage::from_fn(41, 29, |x, y| {
        image::Rgba([
            (x * 7 + y * 11) as u8,
            (x * 23 + y) as u8,
            (x + y * 3) as u8,
            [0, 1, 127, 254, 255][((x + y) % 5) as usize],
        ])
    });
    pixels.save(path).unwrap();
    pixels
}
fn run(service: &AppService, request: &BatchRequest) -> std::path::PathBuf {
    let report = service
        .run(request, &CancellationToken::default(), |_| {})
        .unwrap();
    assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
    assert_eq!(report.jobs[0].state, JobState::Succeeded);
    report.jobs[0].output.clone()
}

#[test]
fn missing_jxl_pixel_codec_keeps_diagnostic_and_other_pixels_work() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.png");
    fixture(&source);
    let original = std::fs::read(&source).unwrap();
    let service = AppService::new(AdapterConfig {
        jxl_library: Some(directory.path().join("missing-pixel-jxl.dll")),
        ..AdapterConfig::default()
    });
    let rejected = request(
        &source,
        &directory.path().join("bad"),
        workflow(jxl(), ColorPolicy::Unmanaged, vec![]),
    );
    let plan = service.plan(&rejected).unwrap();
    let error = plan.jobs[0].preflight_error.as_ref().unwrap();
    assert_eq!(error.code, ErrorKind::BackendUnavailable);
    assert!(error.message.contains("missing-pixel-jxl.dll"));
    assert!(!rejected.output_dir.exists());
    let ordinary = request(
        &source,
        &directory.path().join("ordinary"),
        workflow(png(), ColorPolicy::Unmanaged, vec![]),
    );
    run(&service, &ordinary);
    assert_eq!(std::fs::read(source).unwrap(), original);
}

#[test]
#[ignore = "requires bundled libjxl 0.13.0 and libvips"]
fn lossless_jxl_roundtrip_reuses_memory_operations_and_preserves_invisible_rgb() {
    for native_pixels in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("透明 α.png");
        let original = fixture(&source);
        let bytes = std::fs::read(&source).unwrap();
        let service = AppService::new(AdapterConfig {
            vips_library: if native_pixels {
                None
            } else {
                Some(directory.path().join("missing-vips.dll"))
            },
            ..AdapterConfig::default()
        });
        if !native_pixels {
            let job = request(
                &source,
                &directory.path().join("missing"),
                workflow(jxl(), ColorPolicy::Unmanaged, vec![]),
            );
            let plan = service.plan(&job).unwrap();
            let error = plan.jobs[0].preflight_error.as_ref().unwrap();
            assert_eq!(error.code, ErrorKind::BackendUnavailable);
            assert!(error.message.contains("libvips"));
            assert!(!job.output_dir.exists());
            continue;
        }
        let encoded = run(
            &service,
            &request(
                &source,
                &directory.path().join("encoded"),
                workflow(jxl(), ColorPolicy::Unmanaged, vec![]),
            ),
        );
        let operations = vec![
            Operation::Crop {
                x: 3,
                y: 2,
                width: 20,
                height: 17,
            },
            Operation::Rotate { degrees: 90 },
            Operation::Flip {
                axis: Axis::Horizontal,
            },
        ];
        let restored = run(
            &service,
            &request(
                &encoded,
                &directory.path().join("restored"),
                workflow(png(), ColorPolicy::Unmanaged, operations),
            ),
        );
        let expected = image::DynamicImage::ImageRgba8(original)
            .crop_imm(3, 2, 20, 17)
            .rotate90()
            .fliph()
            .to_rgba8();
        assert_eq!(image::open(&restored).unwrap().to_rgba8(), expected);
        assert_eq!(std::fs::read(source).unwrap(), bytes);
    }
}

#[test]
#[ignore = "requires bundled libjxl 0.13.0 and libvips/LCMS"]
fn jxl_profile_transport_and_display_preview_match_real_export() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("p3.png");
    let pixels = fixture(&source);
    let profile = include_bytes!("../../imag2-adapters/tests/fixtures/icc/DisplayP3.icc");
    let mut encoder = image::codecs::png::PngEncoder::new(std::fs::File::create(&source).unwrap());
    encoder.set_icc_profile(profile.to_vec()).unwrap();
    encoder
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    let service = AppService::new(AdapterConfig::default());
    let encoded_workflow = workflow(jxl(), ColorPolicy::PreserveIcc, vec![]);
    let encoded = run(
        &service,
        &request(
            &source,
            &directory.path().join("encoded"),
            encoded_workflow.clone(),
        ),
    );
    let restored = run(
        &service,
        &request(
            &encoded,
            &directory.path().join("restored"),
            workflow(png(), ColorPolicy::PreserveIcc, vec![]),
        ),
    );
    assert_eq!(
        imag2_adapters::icc::read_profile(&restored, &SchedulerConfig::default())
            .unwrap()
            .as_deref(),
        Some(profile.as_slice())
    );
    assert_eq!(image::open(restored).unwrap().to_rgba8(), pixels);
    // The native graph on either side of a raw libjxl handoff must retain
    // both the profile and the hidden color samples under transparent alpha.
    let rotated = run(
        &service,
        &request(
            &source,
            &directory.path().join("native-encoded"),
            workflow(
                jxl(),
                ColorPolicy::PreserveIcc,
                vec![native("rot", &[("angle", "d90")])],
            ),
        ),
    );
    let native_restored = run(
        &service,
        &request(
            &rotated,
            &directory.path().join("native-restored"),
            workflow(
                native_png(),
                ColorPolicy::PreserveIcc,
                vec![native("rot", &[("angle", "d270")])],
            ),
        ),
    );
    assert_eq!(
        imag2_adapters::icc::read_profile(&native_restored, &SchedulerConfig::default())
            .unwrap()
            .as_deref(),
        Some(profile.as_slice())
    );
    assert_eq!(image::open(native_restored).unwrap().to_rgba8(), pixels);
    let converted = run(
        &service,
        &request(
            &encoded,
            &directory.path().join("converted"),
            workflow(png(), ColorPolicy::ConvertSrgb, vec![]),
        ),
    );
    let expected = image::open(converted).unwrap().to_rgba8();
    let preview = PreviewService::new(
        service,
        PreviewConfig {
            directory: directory.path().join("preview-cache"),
            capacity_bytes: 1 << 20,
        },
    )
    .unwrap();
    let preview_request = PreviewRequest {
        source,
        workflow: encoded_workflow,
        branch: "output".into(),
        maximum_edge: 128,
        scheduler: SchedulerConfig::default(),
    };
    let first = preview
        .render(&preview_request, &CancellationToken::default())
        .unwrap();
    assert_eq!((first.width, first.height), expected.dimensions());
    assert_eq!(first.rgba.as_ref(), expected.as_raw());
    let hit = preview
        .render(&preview_request, &CancellationToken::default())
        .unwrap();
    assert!(hit.cache_hit);
    assert_eq!(hit.key, first.key);
}

#[test]
#[ignore = "requires bundled libjxl 0.13.0 and libvips"]
fn native_operations_and_encoder_roundtrip_through_jxl_pixels() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let source = root.join("source.png");
    let original = fixture(&source);
    let service = AppService::new(AdapterConfig::default());
    let encode = request(
        &source,
        &root.join("encoded"),
        workflow(
            jxl(),
            ColorPolicy::Unmanaged,
            vec![native("rot", &[("angle", "d90")])],
        ),
    );
    let encoded = run(&service, &encode);
    let decode = request(
        &encoded,
        &root.join("decoded"),
        workflow(native_png(), ColorPolicy::Unmanaged, vec![]),
    );
    let plan = service.plan(&decode).unwrap();
    assert_eq!(plan.jobs[0].backend_id.as_deref(), Some("jxl"));
    let rotated = run(&service, &decode);
    assert_eq!(
        image::open(rotated).unwrap().to_rgba8(),
        image::imageops::rotate90(&original)
    );
    let restored = run(
        &service,
        &request(
            &encoded,
            &root.join("restored"),
            workflow(
                png(),
                ColorPolicy::Unmanaged,
                vec![native("rot", &[("angle", "d270")])],
            ),
        ),
    );
    assert_eq!(image::open(restored).unwrap().to_rgba8(), original);

    let unavailable = AppService::new(AdapterConfig {
        vips_library: Some(root.join("missing-vips.dll")),
        ..AdapterConfig::default()
    });
    for mut job in [encode, decode] {
        job.output_dir = root.join("rejected");
        let plan = unavailable.plan(&job).unwrap();
        let failure = plan.jobs[0].preflight_error.as_ref().unwrap();
        assert_eq!(failure.code, ErrorKind::BackendUnavailable);
        assert!(failure.message.contains("libvips"));
        assert!(!job.output_dir.exists());
    }
}

#[test]
#[ignore = "requires bundled libjxl 0.13.0 and libvips"]
fn jxl_probe_uses_native_loader_and_checks_intermediate_pixel_limits() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let source = root.join("source.svg");
    std::fs::write(
        &source,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1in" height="0.5in"><rect width="100%" height="100%" fill="red"/></svg>"#,
    )
    .unwrap();
    let service = AppService::new(AdapterConfig::default());
    let loader = native("svgload", &[("dpi", "144")]);
    let encode = request(
        &source,
        &root.join("encoded"),
        workflow(jxl(), ColorPolicy::Unmanaged, vec![loader.clone()]),
    );
    let plan = service.plan(&encode).unwrap();
    let info = plan.jobs[0].image_info.as_ref().unwrap();
    assert_eq!((info.width, info.height), (144, 72));
    let encoded = run(&service, &encode);
    let mut expand = request(
        &encoded,
        &root.join("expanded"),
        workflow(
            jxl(),
            ColorPolicy::Unmanaged,
            vec![native("replicate", &[("across", "2"), ("down", "3")])],
        ),
    );
    let plan = service.plan(&expand).unwrap();
    let info = plan.jobs[0].image_info.as_ref().unwrap();
    assert_eq!((info.width, info.height), (144, 72));
    assert!(plan.jobs[0].estimated_memory_bytes >= 192 * 1024 * 1024 + 144 * 72 * 6 * 104);
    expand.scheduler.max_pixels = 144 * 72;
    let plan = service.plan(&expand).unwrap();
    assert_eq!(
        plan.jobs[0].preflight_error.as_ref().unwrap().code,
        ErrorKind::BudgetExceeded
    );
    assert!(!expand.output_dir.exists());
    let invalid_loader = request(
        &encoded,
        &root.join("invalid-loader"),
        workflow(png(), ColorPolicy::Unmanaged, vec![loader]),
    );
    let plan = service.plan(&invalid_loader).unwrap();
    assert_eq!(
        plan.jobs[0].preflight_error.as_ref().unwrap().code,
        ErrorKind::UnsupportedOperation
    );
    assert!(!invalid_loader.output_dir.exists());
}

#[test]
#[ignore = "requires bundled libjxl 0.13.0 and libvips"]
fn jxl_policies_budgets_and_strict_reconstruction_stay_separate() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.png");
    fixture(&source);
    let service = AppService::new(AdapterConfig::default());
    let mut rejected = request(
        &source,
        &directory.path().join("reject"),
        workflow(jxl(), ColorPolicy::Unmanaged, vec![]),
    );
    if let NodeKind::Export { export } = &mut rejected.workflow.nodes.last_mut().unwrap().kind {
        export.metadata = MetadataPolicy::Preserve;
    }
    assert_eq!(
        service.plan(&rejected).unwrap().jobs[0]
            .preflight_error
            .as_ref()
            .unwrap()
            .code,
        ErrorKind::UnsupportedPolicy
    );
    assert!(!rejected.output_dir.exists());
    let encoded = run(
        &service,
        &request(
            &source,
            &directory.path().join("encoded"),
            workflow(jxl(), ColorPolicy::Unmanaged, vec![]),
        ),
    );
    let mut strict = request(
        &encoded,
        &directory.path().join("strict"),
        workflow(EncoderConfig::JxlToJpeg, ColorPolicy::PreserveIcc, vec![]),
    );
    if let NodeKind::Export { export } = &mut strict.workflow.nodes.last_mut().unwrap().kind {
        export.metadata = MetadataPolicy::Preserve;
    }
    let report = service
        .run(&strict, &CancellationToken::default(), |_| {})
        .unwrap();
    assert_eq!(report.summary.failed, 1);
    assert!(!strict.output_dir.join("source.jpg").exists());
    let mut low = request(
        &encoded,
        &directory.path().join("low"),
        workflow(png(), ColorPolicy::Unmanaged, vec![]),
    );
    low.scheduler.max_pixels = 100;
    assert_eq!(
        service.plan(&low).unwrap().jobs[0]
            .preflight_error
            .as_ref()
            .unwrap()
            .code,
        ErrorKind::BudgetExceeded
    );
    assert!(!low.output_dir.exists());
}
