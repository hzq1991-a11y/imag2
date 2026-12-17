//! Real-device coverage for the public HEIC alpha export and preview paths.
//! Run ignored cases serially: they deliberately share the machine's native GPUs.
use imag2_app::*;
use imag2_engine::JobState;
use image::{ImageEncoder, RgbaImage};
use std::{
    fs,
    path::{Path, PathBuf},
};

const ICC: &[u8] = include_bytes!("../../imag2-adapters/tests/fixtures/icc/DisplayP3.icc");
const XMP: &[u8] = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about=""/></rdf:RDF></x:xmpmeta>
<?xpacket end="w"?>"#;

fn fixture() -> RgbaImage {
    RgbaImage::from_fn(512, 320, |x, y| {
        let alpha = match x {
            0..64 => 0,
            64..128 => 255,
            128..384 => (x - 128) as u8,
            _ => {
                if (x / 8 + y / 8) % 2 == 0 {
                    0
                } else {
                    255
                }
            }
        };
        // Hidden RGB varies too: transparent black alone would miss plane swaps.
        image::Rgba([
            (x * 255 / 511) as u8,
            (y * 255 / 319) as u8,
            ((x + y) * 255 / 830) as u8,
            alpha,
        ])
    })
}

fn png() -> EncoderConfig {
    EncoderConfig::Png {
        compression: PngCompression::Fast,
    }
}

fn encoder(heic: bool, depth: u8) -> EncoderConfig {
    // A deliberately low primary quality catches accidental reuse for alpha.
    if heic {
        EncoderConfig::Heic {
            quality: 45,
            bit_depth: depth,
            chroma: Chroma::Cs420,
            speed: Speed::Balanced,
            quantization: Quantization::Standard,
        }
    } else {
        EncoderConfig::Avif {
            quality: 88,
            bit_depth: depth,
            chroma: Chroma::Cs420,
            speed: Speed::Balanced,
            quantization: Quantization::Standard,
        }
    }
}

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
                backend,
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                naming: "{stem}_{branch}.{ext}".into(),
            },
        },
    });
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "HEIC alpha integration".into(),
        nodes,
    }
}

fn spec(workflow: &mut Workflow) -> &mut ExportSpec {
    let NodeKind::Export { export } = &mut workflow.nodes.last_mut().unwrap().kind else {
        unreachable!()
    };
    export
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

fn run(app: &AppService, request: &BatchRequest) -> PathBuf {
    let report = app
        .run(request, &CancellationToken::default(), |_| {})
        .unwrap();
    assert_eq!(report.summary.succeeded, 1, "{report:#?}");
    assert_eq!(report.jobs[0].state, JobState::Succeeded);
    report.jobs[0].output.clone()
}

fn preview(source: &Path, workflow: &Workflow) -> PreviewRequest {
    PreviewRequest {
        source: source.into(),
        workflow: workflow.clone(),
        branch: "output".into(),
        maximum_edge: 512,
        scheduler: SchedulerConfig::default(),
    }
}

fn compare_alpha(actual: &[u8], expected: &RgbaImage, label: &str) {
    assert_eq!(actual.len(), expected.as_raw().len(), "{label}");
    let mut maximum = 0u8;
    let mut total = 0u64;
    let mut transparent = 0;
    let mut opaque = 0;
    for (pixel, reference) in actual.as_chunks::<4>().0.iter().zip(expected.pixels()) {
        let error = pixel[3].abs_diff(reference[3]);
        maximum = maximum.max(error);
        total += u64::from(error);
        if reference[3] == 0 {
            transparent += 1;
        }
        if reference[3] == 255 {
            opaque += 1;
        }
    }
    let mae = total as f64 / (u64::from(expected.width()) * u64::from(expected.height())) as f64;
    assert!(
        transparent > 0 && opaque > 0,
        "fixture lost endpoint coverage"
    );
    assert!(
        maximum <= 4 && mae <= 0.5,
        "{label}: alpha max={maximum}, MAE={mae}"
    );
}

fn geometry(depth: u8, source: &RgbaImage) -> (Vec<Operation>, RgbaImage) {
    if depth == 8 {
        return (vec![], source.clone());
    }
    let operations = vec![
        Operation::Crop {
            x: 32,
            y: 16,
            width: 448,
            height: 288,
        },
        Operation::Rotate { degrees: 90 },
        Operation::Flip {
            axis: Axis::Horizontal,
        },
    ];
    let crop = image::imageops::crop_imm(source, 32, 16, 448, 288).to_image();
    let expected = image::imageops::flip_horizontal(&image::imageops::rotate90(&crop));
    (operations, expected)
}

fn roundtrip(backend: BackendPreference) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("彩色透明.png");
    let pixels = fixture();
    pixels.save(&source).unwrap();
    let original = fs::read(&source).unwrap();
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
    for depth in [8, 10] {
        let (operations, reference) = geometry(depth, &pixels);
        let graph = workflow(backend, encoder(true, depth), operations);
        let req = request(
            &source,
            &dir.path().join(format!("heic-{depth}")),
            graph.clone(),
        );
        let encoded = run(&app, &req);
        let encoded_bytes = fs::read(&encoded).unwrap();
        // Source preview and exact export preview share the processed geometry.
        let view = preview(&source, &graph);
        for result in [
            previews.render_interactive(&view, &cancel).unwrap(),
            previews.render(&view, &cancel).unwrap(),
        ] {
            assert!(result.source_info.has_alpha);
            assert_eq!((result.width, result.height), reference.dimensions());
            compare_alpha(&result.rgba, &reference, "processed PNG preview");
        }
        assert!(previews.render(&view, &cancel).unwrap().cache_hit);
        let decode_graph = workflow(backend, png(), vec![]);
        let decode_request = request(
            &encoded,
            &dir.path().join(format!("png-{depth}")),
            decode_graph.clone(),
        );
        let restored = run(&app, &decode_request);
        let report = app
            .run(
                &request(
                    &encoded,
                    &dir.path().join(format!("route-{depth}")),
                    decode_graph.clone(),
                ),
                &cancel,
                |_| {},
            )
            .unwrap();
        assert_eq!(report.summary.succeeded, 1, "{report:#?}");
        let method = &report.jobs[0].verification.as_ref().unwrap().method;
        assert!(
            method.contains("dual-item primary + full-range alpha Y"),
            "{method}"
        );
        assert!(
            method.contains(if backend == BackendPreference::Nvidia {
                "NVDEC SDK"
            } else {
                "oneVPL HW decode"
            }),
            "{method}"
        );
        let image = image::open(&restored).unwrap();
        assert!(
            image.color().has_alpha(),
            "decoded PNG dropped the alpha band"
        );
        let rgba = image.into_rgba8();
        assert_eq!(rgba.dimensions(), reference.dimensions());
        compare_alpha(rgba.as_raw(), &reference, "HEIC to PNG");
        let other = if backend == BackendPreference::Nvidia {
            BackendPreference::Intel
        } else {
            BackendPreference::Nvidia
        };
        let cross = run(
            &app,
            &request(
                &encoded,
                &dir.path().join(format!("cross-{depth}")),
                workflow(other, png(), vec![]),
            ),
        );
        assert_eq!(
            image::open(cross).unwrap().into_rgba8(),
            rgba,
            "cross-vendor RGBA decode"
        );
        let view = preview(&encoded, &decode_graph);
        for result in [
            previews.render_interactive(&view, &cancel).unwrap(),
            previews.render(&view, &cancel).unwrap(),
        ] {
            assert!(
                result.source_info.has_alpha,
                "HEIC probe missed auxiliary alpha"
            );
            assert_eq!(result.source_info.bits_per_channel, depth);
            assert_eq!((result.width, result.height), reference.dimensions());
            compare_alpha(&result.rgba, &reference, "HEIC source preview");
        }
        // Reimport the decoded PNG through the same service, without a second lossy encode.
        let reimport_graph = workflow(BackendPreference::Vips, png(), vec![]);
        let view = previews
            .render_interactive(&preview(&restored, &reimport_graph), &cancel)
            .unwrap();
        assert!(view.source_info.has_alpha);
        compare_alpha(&view.rgba, &reference, "PNG reimport");
        assert_eq!(fs::read(&encoded).unwrap(), encoded_bytes);
    }
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[test]
#[ignore = "requires native NVENC HEVC 8/10 alpha, libvips and pinned libheif"]
fn nvidia_heic_alpha_export_geometry_and_previews() {
    roundtrip(BackendPreference::Nvidia);
}

#[test]
#[ignore = "requires native Intel HEVC 8/10 alpha, libvips and pinned libheif"]
fn intel_heic_alpha_export_geometry_and_previews() {
    roundtrip(BackendPreference::Intel);
}

fn flatten() -> Operation {
    Operation::Vips {
        name: "flatten".into(),
        args: [("background".into(), "255,255,255".into())].into(),
    }
}

#[test]
#[ignore = "requires native NVIDIA/Intel AV1 and HEVC plus libvips/libheif"]
fn alpha_policy_flatten_budget_cancel_and_no_clobber() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("alpha.png");
    fixture().save(&source).unwrap();
    let original = fs::read(&source).unwrap();
    let app = AppService::new(AdapterConfig::default());
    for (backend, vendor) in [
        (BackendPreference::Nvidia, "nv"),
        (BackendPreference::Intel, "intel"),
    ] {
        let root = dir.path().join(vendor);
        let rejected = request(
            &source,
            &root.join("avif-alpha"),
            workflow(backend, encoder(false, 8), vec![]),
        );
        let plan = app.plan(&rejected).unwrap();
        assert_eq!(
            plan.jobs[0].preflight_error.as_ref().unwrap().code,
            ErrorKind::UnsupportedFormat
        );
        assert!(!rejected.output_dir.exists());
        for heic in [false, true] {
            let graph = workflow(backend, encoder(heic, 8), vec![flatten()]);
            let req = request(
                &source,
                &root.join(if heic { "flat-heic" } else { "flat-avif" }),
                graph,
            );
            let output = run(&app, &req);
            let decode = request(
                &output,
                &root.join(if heic { "heic-png" } else { "avif-png" }),
                workflow(backend, png(), vec![]),
            );
            let image = image::open(run(&app, &decode)).unwrap();
            assert!(
                !image.color().has_alpha(),
                "flattened export gained an alpha band"
            );
            let saved = fs::read(&output).unwrap();
            let collision = app
                .run(&req, &CancellationToken::default(), |_| {})
                .unwrap_err();
            assert_eq!(collision.kind(), ErrorKind::OutputConflict);
            assert_eq!(fs::read(&output).unwrap(), saved);
        }
        let base = request(
            &source,
            &root.join("cancelled"),
            workflow(backend, encoder(true, 8), vec![]),
        );
        let mut small = base.clone();
        small.output_dir = root.join("small-budget");
        small.scheduler.memory_budget_mb = 1;
        let plan = app.plan(&small).unwrap();
        assert_eq!(
            plan.jobs[0].preflight_error.as_ref().unwrap().code,
            ErrorKind::BudgetExceeded
        );
        assert!(!small.output_dir.exists());
        let plan = app.plan(&base).unwrap();
        assert!(plan.jobs[0].preflight_error.is_none(), "{:?}", plan.jobs[0]);
        let destination = plan.jobs[0].output.clone();
        let cancel = CancellationToken::default();
        // Deterministic cancellation at Running, before the backend starts its first frame.
        let report = app.execute_plan(plan, &cancel, |event| {
            if matches!(
                event,
                BatchEvent::JobStateChanged {
                    state: JobState::Running,
                    ..
                }
            ) {
                cancel.cancel();
            }
        });
        assert_eq!(report.summary.cancelled, 1, "{report:#?}");
        assert!(!destination.exists());
    }
    assert_eq!(fs::read(&source).unwrap(), original);
}

fn exif() -> Vec<u8> {
    // Flat ImageDescription plus normalized Orientation, no GPS or hidden payloads.
    let mut bytes = vec![0; 51];
    bytes[..2].copy_from_slice(b"II");
    bytes[2..4].copy_from_slice(&42u16.to_le_bytes());
    bytes[4..8].copy_from_slice(&8u32.to_le_bytes());
    bytes[8..10].copy_from_slice(&2u16.to_le_bytes());
    bytes[10..12].copy_from_slice(&0x010eu16.to_le_bytes());
    bytes[12..14].copy_from_slice(&2u16.to_le_bytes());
    bytes[14..18].copy_from_slice(&13u32.to_le_bytes());
    bytes[18..22].copy_from_slice(&38u32.to_le_bytes());
    bytes[22..24].copy_from_slice(&0x0112u16.to_le_bytes());
    bytes[24..26].copy_from_slice(&3u16.to_le_bytes());
    bytes[26..30].copy_from_slice(&1u32.to_le_bytes());
    bytes[30..32].copy_from_slice(&1u16.to_le_bytes());
    bytes[38..51].copy_from_slice(b"alpha marker\0");
    bytes
}

fn chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    let mut crc = u32::MAX;
    for &byte in &out[4..] {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb8_8320 } else { 0 };
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
    out
}

fn tagged_png(path: &Path, with_xmp: bool) {
    let pixels = fixture();
    let mut encoder = image::codecs::png::PngEncoder::new(fs::File::create(path).unwrap());
    encoder.set_icc_profile(ICC.to_vec()).unwrap();
    encoder
        .write_image(pixels.as_raw(), 512, 320, image::ExtendedColorType::Rgba8)
        .unwrap();
    let mut encoded = fs::read(path).unwrap();
    let iend = encoded.split_off(encoded.len() - 12);
    assert_eq!(&iend[4..8], b"IEND");
    encoded.extend(chunk(b"eXIf", &exif()));
    if with_xmp {
        let mut text = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        text.extend_from_slice(XMP);
        encoded.extend(chunk(b"iTXt", &text));
    }
    encoded.extend(iend);
    fs::write(path, encoded).unwrap();
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
#[ignore = "requires native NVIDIA/Intel HEVC alpha, libvips/LCMS and pinned libheif"]
fn alpha_auxiliary_survives_metadata_and_icc_policies() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("tagged.png");
    tagged_png(&source, true);
    let gps_source = dir.path().join("no-gps.png");
    tagged_png(&gps_source, false);
    let originals = [fs::read(&source).unwrap(), fs::read(&gps_source).unwrap()];
    let app = AppService::new(AdapterConfig::default());
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    for (backend, vendor) in [
        (BackendPreference::Nvidia, "nv"),
        (BackendPreference::Intel, "intel"),
    ] {
        for (metadata, color) in [
            (MetadataPolicy::Preserve, ColorPolicy::PreserveIcc),
            (MetadataPolicy::Strip, ColorPolicy::Unmanaged),
            (MetadataPolicy::RemoveGps, ColorPolicy::PreserveIcc),
        ] {
            let input = if metadata == MetadataPolicy::RemoveGps {
                &gps_source
            } else {
                &source
            };
            let mut graph = workflow(backend, encoder(true, 8), vec![]);
            spec(&mut graph).metadata = metadata;
            spec(&mut graph).color = color;
            let output = run(
                &app,
                &request(
                    input,
                    &dir.path().join(format!("{vendor}-{metadata:?}")),
                    graph,
                ),
            );
            let bytes = fs::read(&output).unwrap();
            assert_eq!(contains(&bytes, ICC), color == ColorPolicy::PreserveIcc);
            assert_eq!(
                contains(&bytes, b"alpha marker\0"),
                metadata != MetadataPolicy::Strip
            );
            assert_eq!(contains(&bytes, XMP), metadata == MetadataPolicy::Preserve);
            let view = previews
                .render_interactive(
                    &preview(&output, &workflow(backend, png(), vec![])),
                    &CancellationToken::default(),
                )
                .unwrap();
            assert!(view.source_info.has_alpha);
            compare_alpha(&view.rgba, &fixture(), "metadata HEIC alpha");
        }
    }
    assert_eq!(fs::read(source).unwrap(), originals[0]);
    assert_eq!(fs::read(gps_source).unwrap(), originals[1]);
}
