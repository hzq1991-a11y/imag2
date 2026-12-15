//! Exercise the extended libvips graph through the same planning and preview
//! interfaces as the desktop. Inspect the committed files with Rust decoders.
use imag2_app::*;
use image::{ImageDecoder, ImageEncoder, ImageReader, RgbImage, imageops};
use std::{
    fs,
    path::{Path, PathBuf},
};

const P3: &[u8] = include_bytes!("../../imag2-adapters/tests/fixtures/icc/DisplayP3.icc");
const XMP: &[u8] = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about=""/></rdf:RDF></x:xmpmeta>"#;

fn pixels() -> RgbImage {
    RgbImage::from_fn(48, 32, |x, y| {
        image::Rgb([(x * 5) as u8, (y * 7) as u8, (x + 3 * y) as u8])
    })
}

fn fixture(mut encoder: impl ImageEncoder) {
    encoder.set_icc_profile(P3.to_vec()).unwrap();
    let rgb = pixels();
    encoder
        .write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
}

// IFD0 has ImageDescription, Orientation=6 and a GPS IFD with an external
// latitude. The expected layout is fixed independently of the EXIF writer.
fn exif() -> Vec<u8> {
    let mut bytes = b"II\x2a\0\x08\0\0\0\x03\0".to_vec();
    let entry = |bytes: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: u32| {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(kind.to_le_bytes());
        bytes.extend(count.to_le_bytes());
        bytes.extend(value.to_le_bytes());
    };
    entry(&mut bytes, 0x010e, 2, 10, 50);
    entry(&mut bytes, 0x0112, 3, 1, 6);
    entry(&mut bytes, 0x8825, 4, 1, 60);
    bytes.extend(b"\0\0\0\0vips test\0");
    bytes.extend(2u16.to_le_bytes());
    entry(&mut bytes, 1, 2, 2, u32::from(b'N'));
    entry(&mut bytes, 2, 5, 3, 90);
    bytes.extend(0u32.to_le_bytes());
    for n in [31u32, 1, 13, 1, 4537, 100] {
        bytes.extend(n.to_le_bytes());
    }
    bytes
}

fn jpeg(path: &Path, xmp: bool) {
    let mut encoded = vec![];
    fixture(image::codecs::jpeg::JpegEncoder::new_with_quality(
        &mut encoded,
        98,
    ));
    let mut tagged = encoded[..2].to_vec();
    let mut app1 = |prefix: &[u8], data: &[u8]| {
        tagged.extend(b"\xff\xe1");
        tagged.extend(
            u16::try_from(2 + prefix.len() + data.len())
                .unwrap()
                .to_be_bytes(),
        );
        tagged.extend(prefix);
        tagged.extend(data);
    };
    app1(b"Exif\0\0", &exif());
    if xmp {
        app1(b"http://ns.adobe.com/xap/1.0/\0", XMP);
    }
    tagged.extend(&encoded[2..]);
    fs::write(path, tagged).unwrap();
}

fn saver(name: &str) -> EncoderConfig {
    EncoderConfig::Vips {
        name: name.into(),
        args: Default::default(),
    }
}

fn batch(
    source: &Path,
    folder: &str,
    action: &str,
    encoder: EncoderConfig,
    metadata: MetadataPolicy,
    color: ColorPolicy,
) -> BatchRequest {
    let mut nodes = vec![Node {
        id: "source".into(),
        inputs: vec![],
        kind: NodeKind::Source,
    }];
    if !action.is_empty() {
        let mut args = vips::Args::new();
        if action == "flip" {
            args.insert("direction".into(), "horizontal".into());
        }
        nodes.push(Node {
            id: "action".into(),
            inputs: vec!["source".into()],
            kind: NodeKind::Operation {
                operation: Operation::Vips {
                    name: action.into(),
                    args,
                },
            },
        });
    }
    nodes.push(Node {
        id: "output".into(),
        inputs: vec![nodes.last().unwrap().id.clone()],
        kind: NodeKind::Export {
            export: ExportSpec {
                encoder,
                metadata,
                color,
                backend: BackendPreference::Vips,
                naming: "{stem}.{ext}".into(),
            },
        },
    });
    BatchRequest {
        workflow: Workflow {
            schema_version: SCHEMA_VERSION,
            name: "native policy".into(),
            nodes,
        },
        inputs: vec![source.into()],
        output_dir: source.parent().unwrap().join(folder),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    }
}

fn standard_batch(
    source: &Path,
    folder: &str,
    operations: Vec<Operation>,
    encoder: EncoderConfig,
    metadata: MetadataPolicy,
    color: ColorPolicy,
) -> BatchRequest {
    let mut nodes = vec![Node {
        id: "source".into(),
        inputs: vec![],
        kind: NodeKind::Source,
    }];
    for (index, operation) in operations.into_iter().enumerate() {
        let id = format!("operation-{index}");
        let input = nodes.last().unwrap().id.clone();
        nodes.push(Node {
            id,
            inputs: vec![input],
            kind: NodeKind::Operation { operation },
        });
    }
    nodes.push(Node {
        id: "output".into(),
        inputs: vec![nodes.last().unwrap().id.clone()],
        kind: NodeKind::Export {
            export: ExportSpec {
                encoder,
                metadata,
                color,
                backend: BackendPreference::Vips,
                naming: "{stem}.{ext}".into(),
            },
        },
    });
    BatchRequest {
        workflow: Workflow {
            schema_version: SCHEMA_VERSION,
            name: "standard policy".into(),
            nodes,
        },
        inputs: vec![source.into()],
        output_dir: source.parent().unwrap().join(folder),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    }
}

fn run(app: &AppService, request: &BatchRequest) -> PathBuf {
    let report = app
        .run(request, &CancellationToken::default(), |_| {})
        .unwrap();
    assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
    let job = &report.jobs[0];
    assert_eq!(job.backend.as_deref(), Some("vips"));
    assert!(job.verification.is_some());
    job.output.clone()
}

fn decoder(path: &Path) -> impl ImageDecoder {
    ImageReader::open(path)
        .unwrap()
        .with_guessed_format()
        .unwrap()
        .into_decoder()
        .unwrap()
}

#[test]
#[ignore = "requires bundled libvips and LCMS"]
fn native_flip_normalizes_orientation_and_keeps_metadata_independent_of_icc() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    for (metadata, color) in [
        (MetadataPolicy::Preserve, ColorPolicy::Unmanaged),
        (MetadataPolicy::Strip, ColorPolicy::PreserveIcc),
        (MetadataPolicy::RemoveGps, ColorPolicy::PreserveIcc),
    ] {
        let source = dir.path().join(format!("相片-{metadata:?}.jpg"));
        jpeg(&source, metadata != MetadataPolicy::RemoveGps);
        let original = fs::read(&source).unwrap();
        let output = run(
            &app,
            &batch(
                &source,
                &format!("{metadata:?}"),
                "flip",
                saver("pngsave"),
                metadata,
                color,
            ),
        );
        assert_eq!(fs::read(&source).unwrap(), original);
        let mut reader = decoder(&output);
        let mut expected = exif();
        expected[30] = 1;
        if metadata == MetadataPolicy::RemoveGps {
            expected[8] = 2;
            expected[34..50].fill(0);
            expected[60..].fill(0);
        }
        assert_eq!(
            reader.exif_metadata().unwrap(),
            (metadata != MetadataPolicy::Strip).then_some(expected)
        );
        assert_eq!(
            reader.xmp_metadata().unwrap().as_deref(),
            (metadata == MetadataPolicy::Preserve).then_some(XMP)
        );
        assert_eq!(
            reader.icc_profile().unwrap().as_deref(),
            (color == ColorPolicy::PreserveIcc).then_some(P3)
        );
        let reference = imageops::flip_horizontal(&imageops::rotate90(
            &image::open(&source).unwrap().into_rgb8(),
        ));
        let actual = image::open(&output).unwrap().into_rgb8();
        assert_eq!(actual.dimensions(), reference.dimensions());
        // JPEG IDCT rounding differs between the Rust and native decoders.
        assert!(
            actual
                .as_raw()
                .iter()
                .zip(reference.as_raw())
                .all(|(a, b)| a.abs_diff(*b) <= 3)
        );
    }
}

#[test]
#[ignore = "requires bundled libvips and LCMS"]
fn native_and_standard_encoders_preserve_p3_across_raster_formats() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let mut source = dir.path().join("source.png");
    fixture(image::codecs::png::PngEncoder::new(
        fs::File::create(&source).unwrap(),
    ));
    for (index, encoder) in [
        saver("jpegsave"),
        saver("webpsave"),
        saver("tiffsave"),
        saver("pngsave"),
        EncoderConfig::Jpeg {
            quality: 92,
            background: [255; 3],
        },
        EncoderConfig::WebpLossless,
        EncoderConfig::Tiff,
        EncoderConfig::Png {
            compression: PngCompression::Fast,
        },
    ]
    .into_iter()
    .enumerate()
    {
        let request = batch(
            &source,
            &format!("out-{index}"),
            "invert",
            encoder,
            MetadataPolicy::Strip,
            ColorPolicy::PreserveIcc,
        );
        source = run(&app, &request);
        let mut reader = decoder(&source);
        assert_eq!(reader.dimensions(), pixels().dimensions());
        // image's TIFF decoder does not expose the ICC tag. Read the
        // little-endian classic IFD directly, independent of our ICC parser.
        if source.extension().unwrap() == "tiff" {
            let bytes = fs::read(&source).unwrap();
            assert_eq!(&bytes[..4], b"II*\0");
            let word = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
            let start = word(4);
            let n = u16::from_le_bytes(bytes[start..start + 2].try_into().unwrap()) as usize;
            let tag = (0..n)
                .map(|i| start + 2 + i * 12)
                .find(|&i| bytes[i..i + 2] == 34675u16.to_le_bytes())
                .unwrap();
            let offset = word(tag + 8);
            assert_eq!(&bytes[offset..offset + word(tag + 4)], P3);
        } else {
            assert_eq!(
                reader.icc_profile().unwrap().as_deref(),
                Some(P3),
                "{source:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires bundled libvips and LCMS"]
fn native_previews_convert_p3_at_the_correct_side_of_invert() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            capacity_bytes: 1 << 20,
        },
    )
    .unwrap();
    let source = dir.path().join("p3.png");
    fixture(image::codecs::png::PngEncoder::new(
        fs::File::create(&source).unwrap(),
    ));
    // Reference conversion uses the standard path without a native graph.
    let convert = |input: &Path| {
        run(
            &app,
            &batch(
                input,
                "display",
                "",
                EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                MetadataPolicy::Strip,
                ColorPolicy::ConvertSrgb,
            ),
        )
    };
    let srgb = convert(&source);
    let srgb_profile = decoder(&srgb).icc_profile().unwrap().unwrap();
    assert_ne!(srgb_profile, P3);
    let mut converted = image::open(&srgb).unwrap().into_rgb8();
    imageops::invert(&mut converted);
    let mut inverted = pixels();
    imageops::invert(&mut inverted);
    assert_ne!(converted, inverted);
    for color in [ColorPolicy::PreserveIcc, ColorPolicy::ConvertSrgb] {
        let request = batch(
            &source,
            &format!("{color:?}"),
            "invert",
            saver("pngsave"),
            MetadataPolicy::Strip,
            color,
        );
        let output = run(&app, &request);
        let profile = decoder(&output).icc_profile().unwrap().unwrap();
        let actual = image::open(&output).unwrap().into_rgb8();
        let expected = if color == ColorPolicy::PreserveIcc {
            assert_eq!(profile, P3);
            assert_eq!(actual, inverted);
            let displayed = image::open(convert(&output)).unwrap().into_rgb8();
            assert_ne!(displayed, inverted);
            assert_ne!(displayed, converted);
            displayed
        } else {
            assert_eq!(profile, srgb_profile);
            assert_eq!(actual, converted);
            converted.clone()
        };
        let expected = image::DynamicImage::ImageRgb8(expected).into_rgba8();
        let preview = PreviewRequest {
            source: source.clone(),
            workflow: request.workflow,
            branch: "output".into(),
            maximum_edge: 128,
            scheduler: request.scheduler,
        };
        let cancel = CancellationToken::default();
        let quick = previews.render_interactive(&preview, &cancel).unwrap();
        let exact = previews.render(&preview, &cancel).unwrap();
        for image in [quick, exact] {
            assert_eq!((image.width, image.height), expected.dimensions());
            assert!(
                image.rgba.as_ref() == expected.as_raw(),
                "{color:?} preview differs from sRGB reference"
            );
        }
    }
}

#[test]
#[ignore = "requires bundled libvips and LCMS"]
fn standard_previews_convert_p3_at_the_correct_side_of_gamma() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            capacity_bytes: 1 << 20,
        },
    )
    .unwrap();
    let source = dir.path().join("p3.png");
    fixture(image::codecs::png::PngEncoder::new(
        fs::File::create(&source).unwrap(),
    ));
    let encoder = EncoderConfig::Png {
        compression: PngCompression::Fast,
    };
    let convert = |input: &Path| {
        run(
            &app,
            &standard_batch(
                input,
                "display",
                vec![],
                encoder.clone(),
                MetadataPolicy::Strip,
                ColorPolicy::ConvertSrgb,
            ),
        )
    };
    let converted_source = image::open(convert(&source)).unwrap().into_rgb8();
    let gamma = |pixels: &RgbImage| {
        RgbImage::from_fn(pixels.width(), pixels.height(), |x, y| {
            let pixel = pixels.get_pixel(x, y);
            image::Rgb(pixel.0.map(|v| {
                (((v as f32 / 255.0).powf(1.0 / 2.2) * 255.0)
                    .round()
                    .clamp(0.0, 255.0)) as u8
            }))
        })
    };
    let expected_convert = gamma(&converted_source);
    let preserve_export = run(
        &app,
        &standard_batch(
            &source,
            "preserve-export",
            vec![Operation::Gamma { value: 2.2 }],
            encoder.clone(),
            MetadataPolicy::Strip,
            ColorPolicy::PreserveIcc,
        ),
    );
    assert_eq!(
        decoder(&preserve_export).icc_profile().unwrap().as_deref(),
        Some(P3)
    );
    let preserved = image::open(&preserve_export).unwrap().into_rgb8();
    assert_eq!(preserved, gamma(&image::open(&source).unwrap().into_rgb8()));
    let preserve_display = image::open(convert(&preserve_export)).unwrap().into_rgb8();
    assert_ne!(preserve_display, expected_convert);
    for (color, expected, folder) in [
        (
            ColorPolicy::PreserveIcc,
            preserve_display,
            "preserve-preview",
        ),
        (
            ColorPolicy::ConvertSrgb,
            expected_convert,
            "convert-preview",
        ),
    ] {
        let request = standard_batch(
            &source,
            folder,
            vec![Operation::Gamma { value: 2.2 }],
            encoder.clone(),
            MetadataPolicy::Strip,
            color,
        );
        let output = run(&app, &request);
        let profile = decoder(&output).icc_profile().unwrap().unwrap();
        let actual = image::open(&output).unwrap().into_rgb8();
        if color == ColorPolicy::PreserveIcc {
            assert_eq!(profile, P3);
            assert_eq!(actual, preserved);
        } else {
            assert_ne!(profile, P3);
            assert_eq!(actual, expected);
        }
        let expected = image::DynamicImage::ImageRgb8(expected).into_rgba8();
        let preview = PreviewRequest {
            source: source.clone(),
            workflow: request.workflow,
            branch: "output".into(),
            maximum_edge: 128,
            scheduler: request.scheduler,
        };
        let cancel = CancellationToken::default();
        let quick = previews.render_interactive(&preview, &cancel).unwrap();
        let exact = previews.render(&preview, &cancel).unwrap();
        for image in [quick, exact] {
            assert_eq!((image.width, image.height), expected.dimensions());
            assert_eq!(image.rgba.as_ref(), expected.as_raw(), "{color:?}");
        }
    }
}

#[test]
#[ignore = "requires bundled libvips and LCMS"]
fn native_policy_rejections_are_preflight_errors_without_output() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let source = dir.path().join("tagged.jpg");
    jpeg(&source, true);
    let original = fs::read(&source).unwrap();
    for (saver_name, metadata, color) in [
        (
            "pngsave",
            MetadataPolicy::RemoveGps,
            ColorPolicy::PreserveIcc,
        ),
        ("tiffsave", MetadataPolicy::Preserve, ColorPolicy::Unmanaged),
        ("gifsave", MetadataPolicy::Preserve, ColorPolicy::Unmanaged),
        ("qoisave", MetadataPolicy::Strip, ColorPolicy::ConvertSrgb),
    ] {
        let request = batch(
            &source,
            saver_name,
            "invert",
            saver(saver_name),
            metadata,
            color,
        );
        let plan = app.plan(&request).unwrap();
        let error = plan.jobs[0].preflight_error.as_ref().expect(saver_name);
        assert_eq!(
            error.code,
            ErrorKind::UnsupportedPolicy,
            "{saver_name}: {error:?}"
        );
        let report = app.execute_plan(plan, &CancellationToken::default(), |_| {});
        assert_eq!(report.summary.failed, 1);
        assert!(!report.jobs[0].output.exists());
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[test]
#[ignore = "requires bundled libvips and LCMS"]
fn native_policy_checks_actions_tiff_options_budget_and_untagged_input() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let source = dir.path().join("untagged.png");
    pixels().save(&source).unwrap();
    for (action, target) in [
        ("avg", saver("pngsave")),
        (
            "invert",
            EncoderConfig::Vips {
                name: "tiffsave".into(),
                args: vips::Args::from([("pyramid".into(), "true".into())]),
            },
        ),
    ] {
        let request = batch(
            &source,
            "invalid",
            action,
            target,
            MetadataPolicy::Strip,
            ColorPolicy::PreserveIcc,
        );
        let plan = app.plan(&request).unwrap();
        assert_eq!(
            plan.jobs[0].preflight_error.as_ref().unwrap().code,
            ErrorKind::UnsupportedPolicy
        );
    }
    for color in [ColorPolicy::PreserveIcc, ColorPolicy::ConvertSrgb] {
        let mut request = batch(
            &source,
            &format!("{color:?}"),
            "pngload",
            saver("pngsave"),
            MetadataPolicy::Preserve,
            color,
        );
        let report = app
            .run(&request, &CancellationToken::default(), |_| {})
            .unwrap();
        let result = &report.jobs[0];
        assert_eq!(report.summary.succeeded, 1, "{result:?}");
        assert!(
            result
                .verification
                .as_ref()
                .unwrap()
                .method
                .contains("no-profile")
        );
        assert_eq!(
            decoder(&result.output).icc_profile().unwrap().is_some(),
            color == ColorPolicy::ConvertSrgb
        );
        request.output_dir = dir.path().join("budget");
        request.scheduler.memory_budget_mb = 128;
        let plan = app.plan(&request).unwrap();
        assert_eq!(
            plan.jobs[0].preflight_error.as_ref().unwrap().code,
            ErrorKind::BudgetExceeded
        );
    }
}

#[test]
#[ignore = "requires bundled libvips and LCMS"]
fn native_strip_tiff_removes_synthesized_directory_tags() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let source = dir.path().join("untagged.png");
    pixels().save(&source).unwrap();
    let request = batch(
        &source,
        "strip-tiff",
        "pngload",
        saver("tiffsave"),
        MetadataPolicy::Strip,
        ColorPolicy::Unmanaged,
    );
    let output = run(&app, &request);
    let bytes = fs::read(output).unwrap();
    let little = &bytes[..2] == b"II";
    let u16 = |at: usize| {
        let value = [bytes[at], bytes[at + 1]];
        if little {
            u16::from_le_bytes(value)
        } else {
            u16::from_be_bytes(value)
        }
    };
    let u32 = |at: usize| {
        let value = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        if little {
            u32::from_le_bytes(value)
        } else {
            u32::from_be_bytes(value)
        }
    };
    let offset = u32(4) as usize;
    let count = u16(offset) as usize;
    for index in 0..count {
        let tag = u16(offset + 2 + index * 12);
        assert!(
            !matches!(
                tag,
                269..=272
                    | 285
                    | 305
                    | 306
                    | 315
                    | 316
                    | 274
                    | 700
                    | 33723
                    | 34377
                    | 33432
                    | 34665
                    | 34853
                    | 40965
                    | 40091..=40095
            ),
            "TIFF strip left metadata tag {tag}"
        );
    }
}
