//! NVIDIA JPEG Hybrid decode-only workflows. Device calls are opt-in ignored tests.
use imag2_app::*;
use image::{DynamicImage, RgbImage};
use std::{fs, path::Path};

const SAMPLE: &[u8] = include_bytes!("../../imag2-adapters/src/hardware/jpeg-baseline-420.jpg");

fn workflow(
    backend: BackendPreference,
    encoder: EncoderConfig,
    operations: Vec<Operation>,
) -> Workflow {
    let mut nodes = vec![Node {
        id: "source".into(),
        inputs: vec![],
        kind: NodeKind::Source,
    }];
    let mut previous = "source".to_owned();
    for (i, operation) in operations.into_iter().enumerate() {
        let id = format!("op-{i}");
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
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                backend,
                naming: "{stem}_nvidia.{ext}".into(),
            },
        },
    });
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "NVIDIA JPEG Hybrid integration".into(),
        nodes,
    }
}
fn png() -> EncoderConfig {
    EncoderConfig::Png {
        compression: PngCompression::Fast,
    }
}
fn jpeg() -> EncoderConfig {
    EncoderConfig::Jpeg {
        quality: 95,
        background: [255, 255, 255],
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
fn oriented_jpeg(bytes: &[u8]) -> Vec<u8> {
    let mut exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0".to_vec();
    exif.extend(0x0112u16.to_le_bytes());
    exif.extend(3u16.to_le_bytes());
    exif.extend(1u32.to_le_bytes());
    exif.extend(6u32.to_le_bytes());
    exif.extend(0u32.to_le_bytes());
    let mut tagged = bytes[..2].to_vec();
    tagged.extend(b"\xff\xe1");
    tagged.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
    tagged.extend(exif);
    tagged.extend(&bytes[2..]);
    tagged
}
fn run_ok(app: &AppService, request: &BatchRequest, route: &str) -> (std::path::PathBuf, String) {
    let report = app
        .run(request, &CancellationToken::default(), |_| {})
        .unwrap();
    assert_eq!(report.summary.succeeded, 1, "{report:#?}");
    let job = &report.jobs[0];
    assert_eq!(job.backend.as_deref(), Some("nvidia-jpeg"));
    let method = job.verification.as_ref().unwrap().method.clone();
    assert!(method.contains(route), "{method}");
    assert!(
        method.contains("NVIDIA JPEG Hybrid (CUDA+CPU) decode"),
        "{method}"
    );
    assert!(!method.contains("oneVPL"), "{method}");
    (job.output.clone(), method)
}
fn mean_absolute_error(actual: &RgbImage, expected: &RgbImage) -> f64 {
    assert_eq!(actual.dimensions(), expected.dimensions());
    let mut sum = 0u64;
    for (&a, &b) in actual.as_raw().iter().zip(expected.as_raw()) {
        sum += u64::from(a.abs_diff(b));
    }
    sum as f64 / actual.as_raw().len() as f64
}

#[test]
fn nvidia_jpeg_rejects_invalid_profile_and_keeps_policies_or_software_in_bounds() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.jpg");
    fs::write(&source, SAMPLE).unwrap();
    // Missing vips proves these validations happen before any pixel or device load.
    let missing = AppService::new(AdapterConfig {
        vips_library: Some(directory.path().join("missing-vips.dll")),
        jxl_library: Some(directory.path().join("missing-jxl.dll")),
        ..Default::default()
    });
    for (label, metadata, color) in [
        ("metadata", MetadataPolicy::Preserve, ColorPolicy::Unmanaged),
        ("color", MetadataPolicy::Strip, ColorPolicy::TagSrgb),
    ] {
        let mut graph = workflow(BackendPreference::Nvidia, png(), vec![]);
        if let NodeKind::Export { export } = &mut graph.nodes.last_mut().unwrap().kind {
            export.metadata = metadata;
            export.color = color;
        }
        let req = request(
            &source,
            &directory.path().join(format!("reject-{label}")),
            graph,
        );
        let error = missing.plan(&req).unwrap().jobs[0]
            .preflight_error
            .clone()
            .unwrap();
        assert_eq!(error.code, ErrorKind::UnsupportedPolicy, "{error:#?}");
        assert!(!req.output_dir.exists());
    }
    let loader = Operation::Vips {
        name: "jpegload".into(),
        args: Default::default(),
    };
    let req = request(
        &source,
        &directory.path().join("reject-loader"),
        workflow(BackendPreference::Nvidia, png(), vec![loader]),
    );
    let error = missing.plan(&req).unwrap().jobs[0]
        .preflight_error
        .clone()
        .unwrap();
    assert_eq!(error.code, ErrorKind::UnsupportedFormat, "{error:#?}");
    assert!(!req.output_dir.exists());

    // Progressive input has a JPEG extension and signature but violates the
    // strict baseline profile; no software fallback is allowed on this route.
    let progressive = SAMPLE
        .windows(2)
        .position(|bytes| bytes == [0xff, 0xc0])
        .unwrap();
    let mut invalid = SAMPLE.to_vec();
    invalid[progressive + 1] = 0xc2;
    let invalid_source = directory.path().join("progressive.jpg");
    fs::write(&invalid_source, invalid).unwrap();
    let app = AppService::new(AdapterConfig::default());
    let req = request(
        &invalid_source,
        &directory.path().join("reject-progressive"),
        workflow(BackendPreference::Nvidia, png(), vec![]),
    );
    let error = app.plan(&req).unwrap().jobs[0]
        .preflight_error
        .clone()
        .unwrap();
    assert_eq!(error.code, ErrorKind::UnsupportedFormat, "{error:#?}");
    assert!(!req.output_dir.exists());

    // NVIDIA JPEG Hybrid is decode-only. Explicit NVIDIA with a pixel source
    // and JPEG target has no hardware decoder or encoder involved, so it is
    // rejected instead of silently relabelling a software-only job.
    let pixels = directory.path().join("pixels.png");
    RgbImage::from_fn(32, 24, |x, y| image::Rgb([x as u8 * 5, y as u8 * 8, 127]))
        .save(&pixels)
        .unwrap();
    let req = request(
        &pixels,
        &directory.path().join("png-to-jpeg"),
        workflow(BackendPreference::Nvidia, jpeg(), vec![]),
    );
    let plan = app.plan(&req).unwrap();
    assert!(plan.jobs[0].preflight_error.is_some(), "{plan:#?}");
    assert_eq!(plan.jobs[0].backend_id, None);
    assert_ne!(plan.jobs[0].backend_id.as_deref(), Some("nvidia-jpeg"));
    assert!(!req.output_dir.exists());
}

#[test]
#[ignore = "requires NVIDIA JPEG Hybrid (CUDA+CPU), NVIDIA drivers, libvips and actual export/preview"]
fn nvidia_jpeg_decode_soft_encode_geometry_previews_and_guards() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source.jpg");
    fs::write(&source, SAMPLE).unwrap();
    let original = SAMPLE.to_vec();
    let software = image::load_from_memory_with_format(SAMPLE, image::ImageFormat::Jpeg)
        .unwrap()
        .into_rgb8();
    let app = AppService::new(AdapterConfig::default());

    // RGB8 host conversion and independent software oracle agree within the
    // declared gross color gate; nearest chroma replication can differ at edges.
    let (decoded, method) = run_ok(
        &app,
        &request(
            &source,
            &directory.path().join("png"),
            workflow(BackendPreference::Nvidia, png(), vec![]),
        ),
        "libvips",
    );
    assert!(!method.contains("libvips software JPEG encode"));
    let actual = image::open(&decoded).unwrap().into_rgb8();
    assert_eq!(actual.dimensions(), (512, 288));
    let mae = mean_absolute_error(&actual, &software);
    assert!(mae <= 3.0, "NVIDIA JPEG decode RGB MAE={mae}");

    // The target is JPEG, but NVIDIA supplies only Decode. The report names
    // both the NVIDIA Hybrid decoder and the libvips software encoder.
    let (encoded, _method) = run_ok(
        &app,
        &request(
            &source,
            &directory.path().join("jpeg"),
            workflow(BackendPreference::Nvidia, jpeg(), vec![]),
        ),
        "libvips software JPEG encode",
    );
    let encoded_bytes = fs::read(&encoded).unwrap();
    assert!(encoded_bytes.starts_with(&[0xff, 0xd8]) && encoded_bytes.ends_with(&[0xff, 0xd9]));
    assert_ne!(encoded_bytes, original);
    let jpeg_out = image::open(&encoded).unwrap().into_rgb8();
    assert_eq!(jpeg_out.dimensions(), (512, 288));
    let mae = mean_absolute_error(&jpeg_out, &software);
    assert!(mae <= 8.0, "NVIDIA JPEG->libvips JPEG RGB MAE={mae}");

    // A 151×177 odd crop is legal for the software JPEG saver even though the
    // NVIDIA input prologue requires even source dimensions. It also exercises
    // both preview modes: fast skips JPEG encoding, exact exports then reopens.
    let operations = vec![
        Operation::Rotate { degrees: 90 },
        Operation::Flip {
            axis: Axis::Horizontal,
        },
        Operation::Crop {
            x: 3,
            y: 5,
            width: 151,
            height: 177,
        },
    ];
    let graph = workflow(BackendPreference::Nvidia, jpeg(), operations);
    let (cropped, _) = run_ok(
        &app,
        &request(&source, &directory.path().join("odd-jpeg"), graph.clone()),
        "libvips software JPEG encode",
    );
    let actual = image::open(&cropped).unwrap().into_rgb8();
    let expected = DynamicImage::ImageRgb8(software.clone())
        .rotate90()
        .fliph()
        .crop_imm(3, 5, 151, 177)
        .into_rgb8();
    assert_eq!(actual.dimensions(), (151, 177));
    let mae = mean_absolute_error(&actual, &expected);
    assert!(mae <= 8.0, "odd NVIDIA JPEG libvips encode RGB MAE={mae}");
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: directory.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let view = PreviewRequest {
        source: source.clone(),
        workflow: graph,
        branch: "output".into(),
        maximum_edge: 512,
        scheduler: SchedulerConfig::default(),
    };
    for preview in [
        previews
            .render_interactive(&view, &CancellationToken::default())
            .unwrap(),
        previews
            .render(&view, &CancellationToken::default())
            .unwrap(),
    ] {
        assert_eq!((preview.width, preview.height), (151, 177));
        assert_eq!(preview.backend_id, "nvidia-jpeg");
        assert!(!preview.rgba.is_empty());
    }

    // EXIF orientation is applied once before the user's clockwise rotation.
    let oriented = directory.path().join("oriented.jpg");
    fs::write(&oriented, oriented_jpeg(SAMPLE)).unwrap();
    let (oriented_out, _) = run_ok(
        &app,
        &request(
            &oriented,
            &directory.path().join("oriented-output"),
            workflow(
                BackendPreference::Nvidia,
                png(),
                vec![Operation::Rotate { degrees: 90 }],
            ),
        ),
        "libvips",
    );
    let actual = image::open(oriented_out).unwrap().into_rgb8();
    let expected = image::imageops::rotate180(&software);
    assert_eq!(actual.dimensions(), expected.dimensions());
    let mae = mean_absolute_error(&actual, &expected);
    assert!(mae <= 3.0, "oriented NVIDIA JPEG RGB MAE={mae}");

    // Checked geometry and pixel/memory budgets fail during planning.
    let mut pixels = request(
        &source,
        &directory.path().join("pixel-limit"),
        workflow(
            BackendPreference::Nvidia,
            png(),
            vec![Operation::Resize {
                width: 1024,
                height: 640,
                fit: Fit::Inside,
                upscale: true,
            }],
        ),
    );
    pixels.scheduler.max_pixels = 200000;
    let error = app.plan(&pixels).unwrap().jobs[0]
        .preflight_error
        .clone()
        .unwrap();
    assert_eq!(error.code, ErrorKind::BudgetExceeded, "{error:#?}");
    assert!(!pixels.output_dir.exists());
    let mut budget = request(
        &source,
        &directory.path().join("budget"),
        workflow(BackendPreference::Nvidia, png(), vec![]),
    );
    budget.scheduler.memory_budget_mb = 1;
    let error = app.plan(&budget).unwrap().jobs[0]
        .preflight_error
        .clone()
        .unwrap();
    assert_eq!(error.code, ErrorKind::BudgetExceeded, "{error:#?}");

    let cancelled = CancellationToken::default();
    cancelled.cancel();
    let report = app
        .run(
            &request(
                &source,
                &directory.path().join("cancelled"),
                workflow(BackendPreference::Nvidia, png(), vec![]),
            ),
            &cancelled,
            |_| {},
        )
        .unwrap();
    assert_eq!(report.summary.cancelled, 1);
    let duplicate = app
        .run(
            &request(
                &source,
                &directory.path().join("jpeg"),
                workflow(BackendPreference::Nvidia, jpeg(), vec![]),
            ),
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap_err();
    assert_eq!(duplicate.kind(), ErrorKind::OutputConflict);
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(fs::read(&encoded).unwrap(), encoded_bytes);
}
