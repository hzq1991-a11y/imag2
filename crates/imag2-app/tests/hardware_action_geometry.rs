//! Hardware regressions for native action geometry and generated-output budgets.
use imag2_app::*;
use image::ImageEncoder;
use std::path::Path;

fn workflow(backend: BackendPreference, operations: Vec<Operation>) -> Workflow {
    let mut nodes = vec![Node {
        id: "source".into(),
        inputs: vec![],
        kind: NodeKind::Source,
    }];
    let mut previous = "source".to_owned();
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
                encoder: EncoderConfig::Heic {
                    quality: 90,
                    bit_depth: 8,
                    chroma: Chroma::Cs420,
                    speed: Speed::Balanced,
                    quantization: Quantization::Standard,
                },
                backend,
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                naming: "{stem}_{branch}.{ext}".into(),
            },
        },
    });
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "hardware action admission".into(),
        nodes,
    }
}

fn native(name: &str, args: &[(&str, &str)]) -> Operation {
    Operation::Vips {
        name: name.into(),
        args: args
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect(),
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

#[test]
#[ignore = "requires native NVIDIA/Intel HEVC alpha and libvips/libheif"]
fn native_geometry_agrees_across_interactive_exact_and_export() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.png");
    image::RgbaImage::from_fn(512, 320, |x, y| {
        image::Rgba([x as u8, y as u8, 90, (x / 2) as u8])
    })
    .save(&source)
    .unwrap();
    let app = AppService::new(AdapterConfig::default());
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let cancel = CancellationToken::default();
    for backend in [BackendPreference::Nvidia, BackendPreference::Intel] {
        let graph = workflow(
            backend,
            vec![
                native("resize", &[("scale", "2")]),
                native("rot", &[("angle", "d90")]),
                Operation::Crop {
                    x: 0,
                    y: 0,
                    width: 512,
                    height: 768,
                },
                native(
                    "extract_area",
                    &[
                        ("left", "0"),
                        ("top", "0"),
                        ("width", "256"),
                        ("height", "512"),
                    ],
                ),
            ],
        );
        let req = request(
            &source,
            &dir.path().join(format!("{backend:?}")),
            graph.clone(),
        );
        let plan = app.plan(&req).unwrap();
        assert!(plan.jobs[0].preflight_error.is_none(), "{plan:#?}");
        let report = app.run(&req, &cancel, |_| {}).unwrap();
        assert_eq!(report.summary.succeeded, 1, "{report:#?}");
        let preview = PreviewRequest {
            source: source.clone(),
            workflow: graph,
            branch: "output".into(),
            maximum_edge: 512,
            scheduler: SchedulerConfig::default(),
        };
        for view in [
            previews.render_interactive(&preview, &cancel).unwrap(),
            previews.render(&preview, &cancel).unwrap(),
        ] {
            assert_eq!((view.width, view.height), (256, 512));
            assert!(view.rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 250));
        }
        let mut limited = req.clone();
        limited.output_dir = dir.path().join(format!("limited-{backend:?}"));
        limited.scheduler.max_pixels = 600_000;
        let report = app.run(&limited, &cancel, |_| {}).unwrap();
        assert_eq!(report.summary.succeeded, 0, "{report:#?}");
        assert_eq!(
            report.jobs[0].error.as_ref().unwrap().code,
            ErrorKind::BudgetExceeded
        );
    }
}

#[test]
#[ignore = "requires native NVIDIA/Intel HEVC alpha and pinned libheif"]
fn alpha_output_can_exceed_source_byte_limit() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("compact.png");
    let pixels = image::RgbaImage::from_pixel(16, 16, image::Rgba([80, 160, 200, 128]));
    image::codecs::png::PngEncoder::new_with_quality(
        std::fs::File::create(&source).unwrap(),
        image::codecs::png::CompressionType::Best,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(pixels.as_raw(), 16, 16, image::ExtendedColorType::Rgba8)
    .unwrap();
    let source_bytes = source.metadata().unwrap().len();
    let app = AppService::new(AdapterConfig::default());
    let cancel = CancellationToken::default();
    for backend in [BackendPreference::Nvidia, BackendPreference::Intel] {
        let mut req = request(
            &source,
            &dir.path().join(format!("{backend:?}")),
            workflow(
                backend,
                vec![Operation::Resize {
                    width: 256,
                    height: 256,
                    fit: Fit::Exact,
                    upscale: true,
                }],
            ),
        );
        req.scheduler.max_input_bytes = source_bytes;
        let plan = app.plan(&req).unwrap();
        assert!(plan.jobs[0].preflight_error.is_none(), "{plan:#?}");
        let report = app.run(&req, &cancel, |_| {}).unwrap();
        assert_eq!(report.summary.succeeded, 1, "{report:#?}");
        assert!(
            report.jobs[0].output.metadata().unwrap().len() > source_bytes,
            "fixture must exercise larger generated output"
        );
    }
}

#[test]
#[ignore = "requires native NVIDIA/Intel HEVC and libvips/libheif"]
fn explicit_jpeg_shrink_preserves_source_admission_and_output_geometry() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.jpg");
    image::RgbImage::from_fn(1024, 640, |x, y| image::Rgb([x as u8, y as u8, 90]))
        .save(&source)
        .unwrap();
    let app = AppService::new(AdapterConfig::default());
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let cancel = CancellationToken::default();
    for backend in [BackendPreference::Nvidia, BackendPreference::Intel] {
        let graph = workflow(
            backend,
            vec![
                native("jpegload", &[("shrink", "2")]),
                native("rot", &[("angle", "d90")]),
            ],
        );
        let req = request(
            &source,
            &dir.path().join(format!("{backend:?}")),
            graph.clone(),
        );
        let plan = app.plan(&req).unwrap();
        assert!(plan.jobs[0].preflight_error.is_none(), "{plan:#?}");
        let info = plan.jobs[0].image_info.as_ref().unwrap();
        assert_eq!((info.width, info.height), (512, 320));
        let report = app.run(&req, &cancel, |_| {}).unwrap();
        assert_eq!(report.summary.succeeded, 1, "{report:#?}");
        let preview = PreviewRequest {
            source: source.clone(),
            workflow: graph,
            branch: "output".into(),
            maximum_edge: 512,
            scheduler: SchedulerConfig::default(),
        };
        for view in [
            previews.render_interactive(&preview, &cancel).unwrap(),
            previews.render(&preview, &cancel).unwrap(),
        ] {
            assert_eq!((view.width, view.height), (320, 512));
        }
        let mut limited = req.clone();
        limited.output_dir = dir.path().join(format!("limited-{backend:?}"));
        limited.scheduler.max_pixels = 200_000;
        let plan = app.plan(&limited).unwrap();
        assert_eq!(
            plan.jobs[0].preflight_error.as_ref().unwrap().code,
            ErrorKind::BudgetExceeded
        );
    }
}
