//! Hardware input decoders followed by ordinary software JXL/libvips encoders.
use imag2_app::*;
use image::ImageEncoder;
use std::{
    fs,
    path::{Path, PathBuf},
};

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
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                backend,
                naming: "{stem}.{ext}".into(),
            },
        },
    });
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "Hardware decode and software encode".into(),
        nodes,
    }
}

fn export(workflow: &mut Workflow) -> &mut ExportSpec {
    let NodeKind::Export { export } = &mut workflow.nodes.last_mut().unwrap().kind else {
        unreachable!()
    };
    export
}

fn png() -> EncoderConfig {
    EncoderConfig::Png {
        compression: PngCompression::Fast,
    }
}

fn jxl() -> EncoderConfig {
    EncoderConfig::Jxl {
        quality: 90,
        lossless: true,
        effort: 2,
    }
}

fn webp() -> EncoderConfig {
    EncoderConfig::Vips {
        name: "webpsave".into(),
        // WebP lossless still permits replacing RGB under zero alpha unless
        // exact is enabled. Test preservation of those samples explicitly.
        args: [
            ("lossless".into(), "true".into()),
            ("exact".into(), "true".into()),
        ]
        .into(),
    }
}

fn loader() -> Operation {
    Operation::Vips {
        name: "jpegload".into(),
        args: Default::default(),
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

fn run(app: &AppService, request: &BatchRequest, backend: &str, decoder: &str) -> PathBuf {
    let plan = app.plan(request).unwrap();
    assert!(plan.jobs[0].preflight_error.is_none(), "{plan:#?}");
    assert_eq!(plan.jobs[0].backend_id.as_deref(), Some(backend));
    assert!(
        !request.output_dir.exists(),
        "planning must not write outputs"
    );
    let report = app.execute_plan(plan, &CancellationToken::default(), |_| {});
    assert_eq!(report.summary.succeeded, 1, "{report:#?}");
    assert_eq!(report.jobs[0].backend.as_deref(), Some(backend));
    let method = &report.jobs[0].verification.as_ref().unwrap().method;
    assert!(method.contains(decoder), "{method}");
    assert!(
        !method.contains("libheif CPU"),
        "fixture must exercise the hardware decoder: {method}"
    );
    report.jobs[0].output.clone()
}

fn rejected(app: &AppService, request: &BatchRequest, code: ErrorKind) {
    let plan = app.plan(request).unwrap();
    let error = plan.jobs[0]
        .preflight_error
        .as_ref()
        .expect("expected preflight rejection");
    assert_eq!(error.code, code, "{error:#?}");
    assert!(!request.output_dir.exists());
}

#[test]
fn hardware_software_policy_and_loader_guards_run_before_device_loading() {
    let directory = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig {
        vips_library: Some(directory.path().join("missing-vips.dll")),
        jxl_library: Some(directory.path().join("missing-jxl.dll")),
        ..Default::default()
    });
    for (backend, name, bytes) in [
        (
            BackendPreference::Nvidia,
            "source.avif",
            &include_bytes!("../../imag2-adapters/src/hardware/red-blue.avif")[..],
        ),
        (
            BackendPreference::Intel,
            "source.heic",
            &include_bytes!("../../imag2-adapters/src/hardware/red-blue.heic")[..],
        ),
        (
            BackendPreference::Intel,
            "source.jpg",
            &include_bytes!("../../imag2-adapters/src/hardware/jpeg-baseline-420.jpg")[..],
        ),
        (
            BackendPreference::Nvidia,
            "nvidia-source.jpg",
            &include_bytes!("../../imag2-adapters/src/hardware/jpeg-baseline-420.jpg")[..],
        ),
    ] {
        let source = directory.path().join(name);
        fs::write(&source, bytes).unwrap();
        for (label, metadata, color) in [
            ("metadata", MetadataPolicy::Preserve, ColorPolicy::Unmanaged),
            ("tag", MetadataPolicy::Strip, ColorPolicy::TagSrgb),
        ] {
            let mut graph = workflow(backend, jxl(), vec![]);
            export(&mut graph).metadata = metadata;
            export(&mut graph).color = color;
            rejected(
                &app,
                &request(
                    &source,
                    &directory.path().join(format!("{name}-{label}")),
                    graph,
                ),
                ErrorKind::UnsupportedPolicy,
            );
        }
        for (label, encoder) in [("jxl", jxl()), ("vips", webp())] {
            let req = request(
                &source,
                &directory.path().join(format!("{name}-{label}-loader")),
                workflow(backend, encoder, vec![loader()]),
            );
            rejected(
                &app,
                &req,
                if name.ends_with(".jpg") {
                    ErrorKind::UnsupportedFormat
                } else {
                    ErrorKind::InvalidRequest
                },
            );
        }
        assert_eq!(fs::read(&source).unwrap(), bytes);
    }
}

// Reopen the output through a separate decoder invocation. WebP uses the image
// crate; JXL uses the public libjxl decode workflow and then the image PNG reader.
fn reopen(app: &AppService, output: &Path, directory: &Path, is_jxl: bool) -> image::RgbaImage {
    if !is_jxl {
        return image::open(output).unwrap().into_rgba8();
    }
    let decoded = run(
        app,
        &request(
            output,
            directory,
            workflow(BackendPreference::Auto, png(), vec![]),
        ),
        "jxl",
        "libjxl",
    );
    image::open(decoded).unwrap().into_rgba8()
}

fn operations() -> Vec<Operation> {
    vec![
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
    ]
}

fn exercise(
    app: &AppService,
    root: &Path,
    source: &Path,
    backend: BackendPreference,
    id: &str,
    decoder: &str,
) {
    let original = fs::read(source).unwrap();
    let baseline = run(
        app,
        &request(
            source,
            &root.join("baseline"),
            workflow(backend, png(), vec![]),
        ),
        id,
        decoder,
    );
    // The baseline includes container/EXIF orientation. Apply user operations
    // independently to catch a second orientation or a duplicated pixel graph.
    let baseline = image::open(baseline).unwrap();
    if baseline.color().has_alpha() {
        let rgba = baseline.to_rgba8();
        assert!(rgba.pixels().any(|p| p[3] == 0));
        assert!(rgba.pixels().any(|p| p[3] == 255));
        assert!(
            rgba.pixels()
                .any(|p| p[3] == 0 && p.0[..3].iter().any(|&v| v != 0)),
            "alpha fixture must retain nonblack invisible RGB"
        );
    }
    if source.file_name().unwrap() == "rotated.heic" {
        assert_eq!((baseline.width(), baseline.height()), (192, 256));
    } else if source.file_name().unwrap() == "oriented.jpg" {
        assert_eq!((baseline.width(), baseline.height()), (288, 512));
    }
    let expected = baseline
        .rotate90()
        .fliph()
        .crop_imm(3, 5, 151, 177)
        .into_rgba8();
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: root.join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    for (label, encoder, is_jxl) in [("jxl", jxl(), true), ("webp", webp(), false)] {
        let graph = workflow(backend, encoder, operations());
        let output = run(
            app,
            &request(source, &root.join(label), graph.clone()),
            id,
            decoder,
        );
        assert_eq!(
            reopen(
                app,
                &output,
                &root.join(format!("{label}-readback")),
                is_jxl
            ),
            expected
        );
        let view = PreviewRequest {
            source: source.into(),
            workflow: graph.clone(),
            branch: "output".into(),
            maximum_edge: 512,
            scheduler: SchedulerConfig::default(),
        };
        let fast = previews
            .render_interactive(&view, &CancellationToken::default())
            .unwrap();
        let exact = previews
            .render(&view, &CancellationToken::default())
            .unwrap();
        for preview in [&fast, &exact] {
            assert_eq!((preview.width, preview.height), expected.dimensions());
            assert_eq!(preview.backend_id, id);
            assert_eq!(preview.rgba.as_ref(), expected.as_raw());
        }
        assert!(
            previews
                .render(&view, &CancellationToken::default())
                .unwrap()
                .cache_hit
        );
        // All admission limits apply before the small output/display crop.
        let mut low_memory = request(source, &root.join(format!("{label}-memory")), graph.clone());
        low_memory.scheduler.memory_budget_mb = 1;
        rejected(app, &low_memory, ErrorKind::BudgetExceeded);
        let mut low_pixels = request(source, &root.join(format!("{label}-pixels")), graph.clone());
        low_pixels.scheduler.max_pixels = 100;
        rejected(app, &low_pixels, ErrorKind::BudgetExceeded);
        let mut low_bytes = request(source, &root.join(format!("{label}-bytes")), graph.clone());
        low_bytes.scheduler.max_input_bytes = original.len() as u64 - 1;
        rejected(app, &low_bytes, ErrorKind::BudgetExceeded);
        let mut preview_limited = view.clone();
        preview_limited.scheduler.memory_budget_mb = 1;
        assert_eq!(
            previews
                .render_interactive(&preview_limited, &CancellationToken::default())
                .unwrap_err()
                .kind(),
            ErrorKind::BudgetExceeded
        );
        assert_eq!(
            previews
                .render(&preview_limited, &CancellationToken::default())
                .unwrap_err()
                .kind(),
            ErrorKind::BudgetExceeded
        );
        let token = CancellationToken::default();
        token.cancel();
        let report = app
            .run(
                &request(source, &root.join(format!("{label}-cancelled")), graph),
                &token,
                |_| {},
            )
            .unwrap();
        assert_eq!(report.summary.cancelled, 1, "{report:#?}");
        assert_eq!(fs::read(source).unwrap(), original);
    }
}

#[test]
#[ignore = "requires native NVIDIA/Intel AV1+HEVC decode, libvips, libjxl and WebP"]
fn both_vendors_decode_heif_into_lossless_jxl_and_native_webp() {
    let directory = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    for (backend, prefix, decoder) in [
        (BackendPreference::Nvidia, "nvidia", "NVDEC SDK"),
        (BackendPreference::Intel, "intel", "oneVPL HW decode"),
    ] {
        for (name, codec, bytes) in [
            (
                "8.avif",
                "avif",
                &include_bytes!("../../imag2-adapters/src/hardware/red-blue.avif")[..],
            ),
            (
                "10.avif",
                "avif",
                &include_bytes!("../../imag2-adapters/src/hardware/red-blue-10.avif")[..],
            ),
            (
                "8.heic",
                "heic",
                &include_bytes!("../../imag2-adapters/src/hardware/red-blue.heic")[..],
            ),
            (
                "10.heic",
                "heic",
                &include_bytes!("../../imag2-adapters/src/hardware/red-blue-10.heic")[..],
            ),
            (
                "rotated.heic",
                "heic",
                &include_bytes!("../../imag2-adapters/src/hardware/rotated-256x192.heic")[..],
            ),
        ] {
            let root = directory.path().join(format!("{prefix}-{name}"));
            fs::create_dir(&root).unwrap();
            let source = root.join(name);
            fs::write(&source, bytes).unwrap();
            exercise(
                &app,
                &root,
                &source,
                backend,
                &format!("{prefix}-{codec}"),
                decoder,
            );
        }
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

#[test]
#[ignore = "requires Intel oneVPL and NVIDIA JPEG Hybrid decode, libvips, libjxl and WebP"]
fn intel_and_nvidia_jpeg_decode_to_software_encoders_keeps_exif_and_user_orientation_once() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("oriented.jpg");
    let bytes = include_bytes!("../../imag2-adapters/src/hardware/jpeg-baseline-420.jpg");
    fs::write(&source, oriented_jpeg(bytes)).unwrap();
    // A software JPEG decoder supplies a separate orientation/color oracle.
    let software = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
        .unwrap()
        .rotate90();
    let expected = software
        .rotate90()
        .fliph()
        .crop_imm(3, 5, 151, 177)
        .into_rgba8();
    for (backend, id, decoder) in [
        (
            BackendPreference::Intel,
            "intel-jpeg",
            "oneVPL HW JPEG decode",
        ),
        (
            BackendPreference::Nvidia,
            "nvidia-jpeg",
            "NVIDIA JPEG Hybrid (CUDA+CPU) decode",
        ),
    ] {
        let root = directory.path().join(id);
        fs::create_dir(&root).unwrap();
        let app = AppService::new(AdapterConfig::default());
        exercise(&app, &root, &source, backend, id, decoder);
        let actual = image::open(root.join("webp/oriented.webp"))
            .unwrap()
            .into_rgba8();
        assert_eq!(actual.dimensions(), expected.dimensions());
        let mae = actual
            .as_raw()
            .iter()
            .zip(expected.as_raw())
            .map(|(a, b)| f64::from(a.abs_diff(*b)))
            .sum::<f64>()
            / actual.as_raw().len() as f64;
        assert!(
            mae <= 3.0,
            "{id} JPEG vs independent software oracle MAE={mae}"
        );
    }
}

#[test]
#[ignore = "requires native NVIDIA/Intel HEVC alpha, libvips/LCMS, libjxl and exact WebP"]
fn heic_alpha_and_icc_survive_hardware_decode_into_software_encoders() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("tagged.png");
    let profile = include_bytes!("../../imag2-adapters/tests/fixtures/icc/DisplayP3.icc");
    let pixels = image::RgbaImage::from_fn(512, 320, |x, y| {
        image::Rgba([
            (x * 255 / 511) as u8,
            (y * 255 / 319) as u8,
            ((x + y) * 255 / 830) as u8,
            match x {
                0..64 => 0,
                64..128 => 255,
                _ => ((x - 128) % 256) as u8,
            },
        ])
    });
    let mut writer = image::codecs::png::PngEncoder::new(fs::File::create(&input).unwrap());
    writer.set_icc_profile(profile.to_vec()).unwrap();
    writer
        .write_image(pixels.as_raw(), 512, 320, image::ExtendedColorType::Rgba8)
        .unwrap();
    let original = fs::read(&input).unwrap();
    let app = AppService::new(AdapterConfig::default());
    for (backend, prefix, encoder, decoder) in [
        (
            BackendPreference::Nvidia,
            "nvidia",
            "NVENC SDK",
            "NVDEC SDK",
        ),
        (
            BackendPreference::Intel,
            "intel",
            "oneVPL HW encode",
            "oneVPL HW decode",
        ),
    ] {
        let root = directory.path().join(prefix);
        fs::create_dir(&root).unwrap();
        let id = format!("{prefix}-heic");
        let mut graph = workflow(
            backend,
            EncoderConfig::Heic {
                quality: 90,
                bit_depth: 8,
                chroma: Chroma::Cs420,
                speed: Speed::Balanced,
                quantization: Quantization::Standard,
            },
            vec![],
        );
        export(&mut graph).color = ColorPolicy::PreserveIcc;
        let source = run(
            &app,
            &request(&input, &root.join("heic"), graph),
            &id,
            encoder,
        );
        let source_bytes = fs::read(&source).unwrap();
        assert!(source_bytes.windows(profile.len()).any(|p| p == profile));
        // The ordinary roundtrip checks every RGBA sample, including hidden RGB,
        // against a hardware-decoded PNG baseline and covers both preview modes.
        exercise(&app, &root, &source, backend, &id, decoder);

        let mut baselines = Vec::new();
        for (label, color) in [
            ("preserved", ColorPolicy::PreserveIcc),
            ("converted", ColorPolicy::ConvertSrgb),
        ] {
            let mut graph = workflow(backend, png(), vec![]);
            export(&mut graph).color = color;
            let output = run(
                &app,
                &request(&source, &root.join(format!("{label}-baseline")), graph),
                &id,
                decoder,
            );
            let actual_profile =
                imag2_adapters::icc::read_profile(&output, &SchedulerConfig::default()).unwrap();
            if color == ColorPolicy::PreserveIcc {
                assert_eq!(actual_profile.as_deref(), Some(profile.as_slice()));
            } else {
                assert_ne!(actual_profile.as_deref(), Some(profile.as_slice()));
            }
            baselines.push(
                image::open(output)
                    .unwrap()
                    .rotate90()
                    .fliph()
                    .crop_imm(3, 5, 151, 177)
                    .into_rgba8(),
            );
        }
        assert_ne!(
            baselines[0], baselines[1],
            "DisplayP3 conversion must affect RGB samples"
        );
        let previews = PreviewService::new(
            app.clone(),
            PreviewConfig {
                directory: root.join("color-cache"),
                ..Default::default()
            },
        )
        .unwrap();
        for (index, (label, color)) in [
            ("preserved", ColorPolicy::PreserveIcc),
            ("converted", ColorPolicy::ConvertSrgb),
        ]
        .into_iter()
        .enumerate()
        {
            for (format, target, is_jxl) in [("jxl", jxl(), true), ("webp", webp(), false)] {
                let mut graph = workflow(backend, target, operations());
                export(&mut graph).color = color;
                let output = run(
                    &app,
                    &request(
                        &source,
                        &root.join(format!("{label}-{format}")),
                        graph.clone(),
                    ),
                    &id,
                    decoder,
                );
                assert_eq!(
                    reopen(
                        &app,
                        &output,
                        &root.join(format!("{label}-{format}-pixels")),
                        is_jxl
                    ),
                    baselines[index]
                );
                // Read JXL's actual data profile through a fresh decode that
                // preserves it into PNG. WebP's ICC chunk can be read directly.
                let profile_file = if is_jxl {
                    let mut readback = workflow(BackendPreference::Auto, png(), vec![]);
                    export(&mut readback).color = ColorPolicy::PreserveIcc;
                    run(
                        &app,
                        &request(
                            &output,
                            &root.join(format!("{label}-jxl-profile")),
                            readback,
                        ),
                        "jxl",
                        "libjxl",
                    )
                } else {
                    output.clone()
                };
                let actual_profile =
                    imag2_adapters::icc::read_profile(&profile_file, &SchedulerConfig::default())
                        .unwrap();
                if color == ColorPolicy::PreserveIcc {
                    assert_eq!(actual_profile.as_deref(), Some(profile.as_slice()));
                } else {
                    assert_ne!(actual_profile.as_deref(), Some(profile.as_slice()));
                }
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
                    assert!(preview.source_info.has_alpha);
                    assert_eq!((preview.width, preview.height), baselines[1].dimensions());
                    assert_eq!(preview.rgba.as_ref(), baselines[1].as_raw());
                }
            }
        }
        assert_eq!(fs::read(&source).unwrap(), source_bytes);
    }
    assert_eq!(fs::read(input).unwrap(), original);
}

#[test]
#[ignore = "requires NVIDIA/Intel HEIF and Intel JPEG decode, libvips and libjxl"]
fn quick_hardware_preview_does_not_require_the_jxl_encoder_or_its_memory_budget() {
    const MIB: u64 = 1024 * 1024;
    let directory = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let missing_jxl = AppService::new(AdapterConfig {
        jxl_library: Some(directory.path().join("missing-preview-jxl.dll")),
        ..Default::default()
    });
    for (backend, name, id, bytes) in [
        (
            BackendPreference::Nvidia,
            "source.avif",
            "nvidia-avif",
            &include_bytes!("../../imag2-adapters/src/hardware/red-blue.avif")[..],
        ),
        (
            BackendPreference::Intel,
            "source.heic",
            "intel-heic",
            &include_bytes!("../../imag2-adapters/src/hardware/red-blue.heic")[..],
        ),
        (
            BackendPreference::Intel,
            "source.jpg",
            "intel-jpeg",
            &include_bytes!("../../imag2-adapters/src/hardware/jpeg-baseline-420.jpg")[..],
        ),
    ] {
        let root = directory.path().join(name);
        fs::create_dir(&root).unwrap();
        let source = root.join(name);
        fs::write(&source, bytes).unwrap();
        let decode_graph = workflow(backend, png(), operations());
        let encode_graph = workflow(backend, jxl(), operations());
        let decode_plan = app
            .plan(&request(
                &source,
                &root.join("decode-plan"),
                decode_graph.clone(),
            ))
            .unwrap();
        let encode_plan = app
            .plan(&request(
                &source,
                &root.join("encode-plan"),
                encode_graph.clone(),
            ))
            .unwrap();
        assert!(
            decode_plan.jobs[0].preflight_error.is_none(),
            "{decode_plan:#?}"
        );
        assert!(
            encode_plan.jobs[0].preflight_error.is_none(),
            "{encode_plan:#?}"
        );
        let decode_bytes = decode_plan.jobs[0].estimated_memory_bytes;
        let encode_bytes = encode_plan.jobs[0].estimated_memory_bytes;
        // Derive the boundary from admission estimates instead of hardcoding
        // a machine-dependent amount. Leave one MiB for integer rounding.
        let budget_mb = decode_bytes.div_ceil(MIB) + 1;
        assert!(
            budget_mb * MIB < encode_bytes,
            "fixture must distinguish decode and encode reservations"
        );
        let previews = PreviewService::new(
            app.clone(),
            PreviewConfig {
                directory: root.join("budget-cache"),
                ..Default::default()
            },
        )
        .unwrap();
        let mut view = PreviewRequest {
            source: source.clone(),
            workflow: decode_graph,
            branch: "output".into(),
            maximum_edge: 512,
            scheduler: SchedulerConfig {
                memory_budget_mb: budget_mb,
                ..Default::default()
            },
        };
        let expected = previews
            .render_interactive(&view, &CancellationToken::default())
            .unwrap();
        view.workflow = encode_graph.clone();
        let quick = previews
            .render_interactive(&view, &CancellationToken::default())
            .unwrap();
        assert_eq!(quick.backend_id, id);
        assert_eq!(
            (quick.width, quick.height),
            (expected.width, expected.height)
        );
        assert_eq!(quick.rgba, expected.rgba);
        assert_eq!(
            previews
                .render(&view, &CancellationToken::default())
                .unwrap_err()
                .kind(),
            ErrorKind::BudgetExceeded
        );

        let previews = PreviewService::new(
            missing_jxl.clone(),
            PreviewConfig {
                directory: root.join("missing-cache"),
                ..Default::default()
            },
        )
        .unwrap();
        view.scheduler = SchedulerConfig::default();
        let quick = previews
            .render_interactive(&view, &CancellationToken::default())
            .unwrap();
        assert_eq!(quick.backend_id, id);
        assert_eq!(quick.rgba, expected.rgba);
        let error = previews
            .render(&view, &CancellationToken::default())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BackendUnavailable);
        assert!(
            error.to_string().contains("missing-preview-jxl.dll"),
            "{error}"
        );
        assert!(!root.join("decode-plan").exists());
        assert!(!root.join("encode-plan").exists());
        assert_eq!(fs::read(source).unwrap(), bytes);
    }
}
