//! Public Intel JPEG workflows; actual device calls are opt-in ignored tests.
use imag2_app::*;
use image::{RgbImage, RgbaImage};
use std::{fs, path::Path};

fn workflow(encoder: EncoderConfig, operations: Vec<Operation>) -> Workflow {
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
                backend: BackendPreference::Intel,
                naming: "{stem}_intel.{ext}".into(),
            },
        },
    });
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "Intel JPEG integration".into(),
        nodes,
    }
}
fn jpeg() -> EncoderConfig {
    EncoderConfig::Jpeg {
        quality: 95,
        background: [255, 255, 255],
    }
}
fn png() -> EncoderConfig {
    EncoderConfig::Png {
        compression: PngCompression::Fast,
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
fn fixture() -> RgbImage {
    RgbImage::from_fn(512, 320, |x, y| {
        image::Rgb([
            (x * 255 / 511) as u8,
            (y * 255 / 319) as u8,
            ((x + y) * 255 / 830) as u8,
        ])
    })
}
fn succeeded(app: &AppService, request: &BatchRequest, route: &str) -> std::path::PathBuf {
    let report = app
        .run(request, &CancellationToken::default(), |_| {})
        .unwrap();
    assert_eq!(report.summary.succeeded, 1, "{report:#?}");
    assert_eq!(report.jobs[0].backend.as_deref(), Some("intel-jpeg"));
    assert!(
        report.jobs[0]
            .verification
            .as_ref()
            .unwrap()
            .method
            .contains(route),
        "{report:#?}"
    );
    report.jobs[0].output.clone()
}
#[test]
#[ignore = "requires Intel oneVPL JPEG hardware, libvips and actual export/preview"]
fn intel_jpeg_encode_decode_geometry_previews_and_guards() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("彩色.png");
    let reference = fixture();
    reference.save(&source).unwrap();
    let original = fs::read(&source).unwrap();
    let app = AppService::new(AdapterConfig::default());
    let encoded = succeeded(
        &app,
        &request(
            &source,
            &dir.path().join("encode"),
            workflow(jpeg(), vec![]),
        ),
        "oneVPL HW JPEG encode",
    );
    let encoded_bytes = fs::read(&encoded).unwrap();
    let software = image::open(&encoded).unwrap().into_rgb8();
    assert_eq!(software.dimensions(), reference.dimensions());
    let decode_graph = workflow(png(), vec![Operation::Rotate { degrees: 90 }]);
    let decoded = succeeded(
        &app,
        &request(&encoded, &dir.path().join("decode"), decode_graph.clone()),
        "oneVPL HW JPEG decode",
    );
    let actual = image::open(decoded).unwrap().into_rgb8();
    let expected = image::imageops::rotate90(&software);
    let max = actual
        .as_raw()
        .iter()
        .zip(expected.as_raw())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(max <= 5, "JPEG hardware vs independent decode max={max}");
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let view = PreviewRequest {
        source: encoded.clone(),
        workflow: decode_graph,
        branch: "output".into(),
        maximum_edge: 512,
        scheduler: SchedulerConfig::default(),
    };
    for image in [
        previews
            .render_interactive(&view, &CancellationToken::default())
            .unwrap(),
        previews
            .render(&view, &CancellationToken::default())
            .unwrap(),
    ] {
        assert_eq!((image.width, image.height), (320, 512));
    }
    // A PNG-only display stage must not retain an inapplicable Intel selection.
    let encode_view = PreviewRequest {
        source: source.clone(),
        workflow: workflow(jpeg(), vec![]),
        branch: "output".into(),
        maximum_edge: 512,
        scheduler: SchedulerConfig::default(),
    };
    for image in [
        previews
            .render_interactive(&encode_view, &CancellationToken::default())
            .unwrap(),
        previews
            .render(&encode_view, &CancellationToken::default())
            .unwrap(),
    ] {
        assert_eq!((image.width, image.height), (512, 320));
    }
    let roundtrip = succeeded(
        &app,
        &request(
            &encoded,
            &dir.path().join("roundtrip"),
            workflow(jpeg(), vec![Operation::Rotate { degrees: 90 }]),
        ),
        "direct D3D11 NV12 surface",
    );
    assert_eq!(
        image::open(roundtrip).unwrap().into_rgb8().dimensions(),
        (320, 512)
    );
    // Apply EXIF orientation exactly once, before the user operation.
    let mut exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0".to_vec();
    exif.extend(0x0112u16.to_le_bytes());
    exif.extend(3u16.to_le_bytes());
    exif.extend(1u32.to_le_bytes());
    exif.extend(6u32.to_le_bytes());
    exif.extend(0u32.to_le_bytes());
    let mut tagged = encoded_bytes[..2].to_vec();
    tagged.extend(b"\xff\xe1");
    tagged.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
    tagged.extend(exif);
    tagged.extend(&encoded_bytes[2..]);
    let oriented = dir.path().join("oriented.jpg");
    fs::write(&oriented, tagged).unwrap();
    let decoded = succeeded(
        &app,
        &request(
            &oriented,
            &dir.path().join("oriented"),
            workflow(png(), vec![Operation::Rotate { degrees: 90 }]),
        ),
        "oneVPL HW JPEG decode",
    );
    let actual = image::open(decoded).unwrap().into_rgb8();
    let expected = image::imageops::rotate180(&software);
    assert_eq!(actual.dimensions(), expected.dimensions());
    assert!(
        actual
            .as_raw()
            .iter()
            .zip(expected.as_raw())
            .all(|(a, b)| a.abs_diff(*b) <= 5)
    );
    // Checked libvips geometry also applies to the JPEG encoder output.
    let mut args = imag2_core::vips::Args::new();
    args.insert("scale".into(), "0.5".into());
    let scaled = succeeded(
        &app,
        &request(
            &source,
            &dir.path().join("vips-resize"),
            workflow(
                jpeg(),
                vec![Operation::Vips {
                    name: "resize".into(),
                    args,
                }],
            ),
        ),
        "oneVPL HW JPEG encode",
    );
    assert_eq!(
        image::open(scaled).unwrap().into_rgb8().dimensions(),
        (256, 160)
    );
    // Extensionless ordinary input still selects the explicitly chosen encoder.
    let unnamed = dir.path().join("extensionless");
    fs::write(&unnamed, &original).unwrap();
    succeeded(
        &app,
        &request(
            &unnamed,
            &dir.path().join("unnamed"),
            workflow(jpeg(), vec![]),
        ),
        "oneVPL HW JPEG encode",
    );
    // JPEG background is explicit and must not silently discard transparent RGB.
    let alpha = dir.path().join("transparent.png");
    RgbaImage::from_pixel(512, 320, image::Rgba([255, 0, 0, 0]))
        .save(&alpha)
        .unwrap();
    let flattened = succeeded(
        &app,
        &request(
            &alpha,
            &dir.path().join("flatten"),
            workflow(jpeg(), vec![]),
        ),
        "oneVPL HW JPEG encode",
    );
    assert!(
        image::open(flattened)
            .unwrap()
            .into_rgb8()
            .pixels()
            .all(|p| p.0.iter().all(|v| *v >= 250))
    );
    // Unverified JPEG layout and active policies must fail before execution.
    let rgb444 = dir.path().join("444.jpg");
    reference.save(&rgb444).unwrap();
    let check = app
        .plan(&request(
            &rgb444,
            &dir.path().join("reject-444"),
            workflow(png(), vec![]),
        ))
        .unwrap();
    assert!(check.jobs[0].preflight_error.is_some());
    // Renaming must not silently switch a rejected JPEG to software decoding.
    let disguised = dir.path().join("disguised.png");
    fs::copy(&rgb444, &disguised).unwrap();
    let check = app
        .plan(&request(
            &disguised,
            &dir.path().join("reject-disguised"),
            workflow(jpeg(), vec![]),
        ))
        .unwrap();
    assert_eq!(
        check.jobs[0].preflight_error.as_ref().unwrap().code,
        ErrorKind::UnsupportedFormat
    );
    let mut pixels = request(
        &encoded,
        &dir.path().join("pixel-limit"),
        workflow(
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
    let check = app.plan(&pixels).unwrap();
    assert_eq!(
        check.jobs[0].preflight_error.as_ref().unwrap().code,
        ErrorKind::BudgetExceeded
    );
    assert!(!pixels.output_dir.exists());
    let mut policy = workflow(jpeg(), vec![]);
    if let NodeKind::Export { export } = &mut policy.nodes.last_mut().unwrap().kind {
        export.color = ColorPolicy::PreserveIcc;
    }
    let check = app
        .plan(&request(&source, &dir.path().join("reject-policy"), policy))
        .unwrap();
    assert_eq!(
        check.jobs[0].preflight_error.as_ref().unwrap().code,
        ErrorKind::UnsupportedPolicy
    );
    let mut budget = request(
        &source,
        &dir.path().join("budget"),
        workflow(jpeg(), vec![]),
    );
    budget.scheduler.memory_budget_mb = 1;
    let check = app.plan(&budget).unwrap();
    assert_eq!(
        check.jobs[0].preflight_error.as_ref().unwrap().code,
        ErrorKind::BudgetExceeded
    );
    let cancelled = CancellationToken::default();
    cancelled.cancel();
    let check = app
        .run(
            &request(
                &source,
                &dir.path().join("cancelled"),
                workflow(jpeg(), vec![]),
            ),
            &cancelled,
            |_| {},
        )
        .unwrap();
    assert_eq!(check.summary.cancelled, 1);
    let duplicate = app
        .run(
            &request(
                &source,
                &dir.path().join("encode"),
                workflow(jpeg(), vec![]),
            ),
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap_err();
    assert_eq!(duplicate.kind(), ErrorKind::OutputConflict);
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(fs::read(encoded).unwrap(), encoded_bytes);
}

#[test]
#[ignore = "requires Intel oneVPL JPEG hardware; verifies orthogonal EXIF and pixel transforms on VPP surfaces"]
fn intel_jpeg_direct_transcode_handles_orthogonal_exif_and_operations() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("gradient.png");
    fixture().save(&source).unwrap();
    let app = AppService::new(AdapterConfig::default());
    let encoded = succeeded(
        &app,
        &request(
            &source,
            &dir.path().join("encoded"),
            workflow(jpeg(), vec![]),
        ),
        "oneVPL HW JPEG encode",
    );
    let original = fs::read(&encoded).unwrap();
    let software = image::open(&encoded).unwrap().into_rgb8();
    let direct = succeeded(
        &app,
        &request(
            &encoded,
            &dir.path().join("direct"),
            workflow(jpeg(), vec![]),
        ),
        "direct D3D11 NV12 surface",
    );
    assert_eq!(fs::read(&encoded).unwrap(), original);
    let decoded = image::open(direct).unwrap().into_rgb8();
    assert_eq!(decoded.dimensions(), software.dimensions());
    let mae = decoded
        .as_raw()
        .iter()
        .zip(software.as_raw())
        .map(|(&a, &b)| f64::from(a.abs_diff(b)))
        .sum::<f64>()
        / decoded.as_raw().len() as f64;
    assert!(mae < 5.0, "direct JPEG transcode RGB MAE {mae}");

    fn tagged(original: &[u8], orientation: u8, path: &Path) {
        let mut exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0".to_vec();
        exif.extend(0x0112u16.to_le_bytes());
        exif.extend(3u16.to_le_bytes());
        exif.extend(1u32.to_le_bytes());
        exif.extend(u32::from(orientation).to_le_bytes());
        exif.extend(0u32.to_le_bytes());
        let mut bytes = original[..2].to_vec();
        bytes.extend(b"\xff\xe1");
        bytes.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
        bytes.extend(exif);
        bytes.extend(&original[2..]);
        fs::write(path, bytes).unwrap();
    }
    fn expected_after(
        source: &RgbImage,
        orientation: image::metadata::Orientation,
        operations: &[Operation],
    ) -> RgbImage {
        let mut image = image::DynamicImage::ImageRgb8(source.clone());
        image.apply_orientation(orientation);
        let mut rgb = image.into_rgb8();
        for operation in operations {
            rgb = match operation {
                Operation::Crop {
                    x,
                    y,
                    width,
                    height,
                } => image::imageops::crop_imm(&rgb, *x, *y, *width, *height).to_image(),
                Operation::Rotate { degrees } => match degrees {
                    90 => image::imageops::rotate90(&rgb),
                    180 => image::imageops::rotate180(&rgb),
                    270 => image::imageops::rotate270(&rgb),
                    _ => unreachable!(),
                },
                Operation::Flip { axis } => match axis {
                    Axis::Horizontal => image::imageops::flip_horizontal(&rgb),
                    Axis::Vertical => image::imageops::flip_vertical(&rgb),
                },
                _ => unreachable!(),
            };
        }
        rgb
    }
    let crop = Operation::Crop {
        x: 6,
        y: 8,
        width: 240,
        height: 260,
    };
    let cases: Vec<(u8, Vec<Operation>)> = (1..=8)
        .map(|orientation| (orientation, vec![]))
        .chain([
            (1, vec![crop.clone()]),
            (6, vec![crop.clone(), Operation::Rotate { degrees: 90 }]),
            (
                5,
                vec![
                    Operation::Flip {
                        axis: Axis::Vertical,
                    },
                    crop.clone(),
                    Operation::Rotate { degrees: 270 },
                ],
            ),
            (
                7,
                vec![
                    Operation::Rotate { degrees: 180 },
                    Operation::Flip {
                        axis: Axis::Horizontal,
                    },
                    crop,
                ],
            ),
        ])
        .collect();
    for (case, (orientation_number, operations)) in cases.into_iter().enumerate() {
        let orientation = image::metadata::Orientation::from_exif(orientation_number).unwrap();
        let oriented = dir
            .path()
            .join(format!("oriented-{orientation_number}.jpg"));
        tagged(&original, orientation_number, &oriented);
        let route = if orientation_number == 1 && operations.is_empty() {
            "direct D3D11 NV12 surface to oneVPL HW JPEG encode"
        } else {
            "direct D3D11 NV12 surface cropped/rotated/mirrored by oneVPL VPP"
        };
        let actual = succeeded(
            &app,
            &request(
                &oriented,
                &dir.path()
                    .join(format!("output-{case}-{orientation_number}")),
                workflow(jpeg(), operations.clone()),
            ),
            route,
        );
        let actual = image::open(actual).unwrap().into_rgb8();
        let expected = expected_after(&software, orientation, &operations);
        assert_eq!(
            actual.dimensions(),
            expected.dimensions(),
            "EXIF {orientation_number} with {operations:?}"
        );
        let mae = actual
            .as_raw()
            .iter()
            .zip(expected.as_raw())
            .map(|(&a, &b)| f64::from(a.abs_diff(b)))
            .sum::<f64>()
            / actual.as_raw().len() as f64;
        assert!(
            mae < 8.0,
            "EXIF {orientation_number} with {operations:?}: VPP direct RGB MAE {mae}"
        );
        assert!(fs::read(&oriented).unwrap().len() > original.len());
        assert_eq!(fs::read(&encoded).unwrap(), original);
    }

    // Non-geometric operations still take the RGB pipeline, without pretending
    // that they ran in VPP. The result is intentionally not checked as direct.
    let grayscale = succeeded(
        &app,
        &request(
            &encoded,
            &dir.path().join("grayscale-fallback"),
            workflow(jpeg(), vec![Operation::Grayscale]),
        ),
        "oneVPL HW JPEG decode; oneVPL HW JPEG encode",
    );
    assert!(
        image::open(grayscale)
            .unwrap()
            .into_rgb8()
            .pixels()
            .all(|p| p[0] == p[1] && p[1] == p[2])
    );
}
