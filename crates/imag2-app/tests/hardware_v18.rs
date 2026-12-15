use imag2_app::{AdapterConfig, AppService};
use imag2_core::*;
use imag2_engine::JobState;
use image::{ExtendedColorType, ImageEncoder};
use std::{fs, path::Path};

const P3: &[u8] = include_bytes!("../../imag2-adapters/tests/fixtures/icc/DisplayP3.icc");
const XMP: &[u8] = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""/>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

fn exif() -> Vec<u8> {
    let mut b = vec![0u8; 51];
    b[..2].copy_from_slice(b"II");
    b[2..4].copy_from_slice(&42u16.to_le_bytes());
    b[4..8].copy_from_slice(&8u32.to_le_bytes());
    b[8..10].copy_from_slice(&2u16.to_le_bytes());
    b[10..12].copy_from_slice(&0x010eu16.to_le_bytes());
    b[12..14].copy_from_slice(&2u16.to_le_bytes());
    b[14..18].copy_from_slice(&13u32.to_le_bytes());
    b[18..22].copy_from_slice(&38u32.to_le_bytes());
    b[22..24].copy_from_slice(&0x0112u16.to_le_bytes());
    b[24..26].copy_from_slice(&3u16.to_le_bytes());
    b[26..30].copy_from_slice(&1u32.to_le_bytes());
    b[30..32].copy_from_slice(&1u16.to_le_bytes());
    b[38..51].copy_from_slice(b"v18 hardware\0");
    b
}

fn fixture(path: &Path) {
    let pixels = image::RgbImage::from_fn(512, 320, |x, y| {
        image::Rgb([
            (x * 3 % 251) as u8,
            (y * 2 + x / 7) as u8,
            ((x + y) * 5 % 239) as u8,
        ])
    });
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(fs::File::create(path).unwrap(), 92);
    encoder.set_icc_profile(P3.to_vec()).unwrap();
    encoder
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            ExtendedColorType::Rgb8,
        )
        .unwrap();
    let encoded = fs::read(path).unwrap();
    let mut output = Vec::with_capacity(encoded.len() + 1024);
    output.extend_from_slice(&encoded[..2]);
    for (prefix, payload) in [
        (b"Exif\0\0".as_slice(), exif()),
        (b"http://ns.adobe.com/xap/1.0/\0".as_slice(), XMP.to_vec()),
    ] {
        let length = u16::try_from(prefix.len() + payload.len() + 2).unwrap();
        output.extend_from_slice(b"\xff\xe1");
        output.extend_from_slice(&length.to_be_bytes());
        output.extend_from_slice(prefix);
        output.extend_from_slice(&payload);
    }
    output.extend_from_slice(&encoded[2..]);
    fs::write(path, output).unwrap();
    let source = fs::read(path).unwrap();
    assert!(source.windows(P3.len()).any(|window| window == P3));
    assert!(source.windows(XMP.len()).any(|window| window == XMP));
    assert!(source.windows(13).any(|window| window == b"v18 hardware\0"));
}

fn workflow(
    backend: BackendPreference,
    encoder: EncoderConfig,
    metadata: MetadataPolicy,
    color: ColorPolicy,
) -> Workflow {
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "v18 hardware matrix".into(),
        nodes: vec![
            Node {
                id: "source".into(),
                inputs: vec![],
                kind: NodeKind::Source,
            },
            Node {
                id: "output".into(),
                inputs: vec!["source".into()],
                kind: NodeKind::Export {
                    export: ExportSpec {
                        encoder,
                        metadata,
                        color,
                        backend,
                        naming: "{stem}_{branch}.{ext}".into(),
                    },
                },
            },
        ],
    }
}

fn encoder(format: &str, quantization: Quantization, depth: u8, chroma: Chroma) -> EncoderConfig {
    match format {
        "avif" => EncoderConfig::Avif {
            quality: 88,
            bit_depth: depth,
            chroma,
            speed: Speed::Balanced,
            quantization,
        },
        "heic" => EncoderConfig::Heic {
            quality: 88,
            bit_depth: depth,
            chroma,
            speed: Speed::Balanced,
            quantization,
        },
        _ => unreachable!(),
    }
}

#[test]
#[ignore = "requires native NVIDIA NVENC and Intel oneVPL hardware for AV1 and HEVC"]
fn hardware_v18_quantization_metadata_matrix() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("frame.jpg");
    fixture(&source);
    let app = AppService::new(AdapterConfig::default());
    let mut cases = 0;
    for (backend, vendor) in [
        (BackendPreference::Nvidia, "nvidia"),
        (BackendPreference::Intel, "intel"),
    ] {
        for format in ["avif", "heic"] {
            for (quantization, tuning) in [
                (Quantization::Standard, None),
                (
                    Quantization::Iq,
                    Some(match (vendor, format) {
                        ("nvidia", _) => "IQ spatial AQ strength 4",
                        ("intel", "avif") => "IQ AV1 segmentation",
                        ("intel", "heic") => "IQ HEVC ROI",
                        _ => unreachable!(),
                    }),
                ),
                (
                    Quantization::IqPlus,
                    Some(match (vendor, format) {
                        ("nvidia", "avif") => "IQ+ 64x64 delta QP map",
                        ("nvidia", "heic") => "IQ+ 32x32 delta QP map",
                        ("intel", "avif") => "IQ+ AV1 segmentation",
                        ("intel", "heic") => "IQ+ HEVC ROI",
                        _ => unreachable!(),
                    }),
                ),
            ] {
                for (metadata, color) in [
                    (MetadataPolicy::Preserve, ColorPolicy::PreserveIcc),
                    (MetadataPolicy::Strip, ColorPolicy::ConvertSrgb),
                ] {
                    for (depth, chroma, sampling) in [
                        (8u8, Chroma::Cs420, "cs420"),
                        (8, Chroma::Cs420Hq, "cs420-hq"),
                        (10, Chroma::Cs420, "cs420-10"),
                        (10, Chroma::Cs420Hq, "cs420-hq-10"),
                    ] {
                        let output = dir.path().join(format!(
                            "{vendor}-{format}-{quantization:?}-{metadata:?}-{sampling}"
                        ));
                        let request = BatchRequest {
                            workflow: workflow(
                                backend,
                                encoder(format, quantization, depth, chroma),
                                metadata,
                                color,
                            ),
                            inputs: vec![source.clone()],
                            output_dir: output,
                            collision: CollisionPolicy::Error,
                            scheduler: SchedulerConfig::default(),
                        };
                        let plan = app.plan(&request).unwrap();
                        assert!(
                            plan.jobs[0].preflight_error.is_none(),
                            "{vendor} {format} {quantization:?} {metadata:?} {sampling}: {:?}",
                            plan.jobs[0].preflight_error
                        );
                        let report = app
                            .run(&request, &CancellationToken::default(), |_| {})
                            .unwrap();
                        assert_eq!(report.summary.failed, 0, "{report:#?}");
                        let job = &report.jobs[0];
                        assert_eq!(job.state, JobState::Succeeded, "{job:#?}");
                        let expected_backend = format!("{vendor}-{format}");
                        assert_eq!(job.backend.as_deref(), Some(expected_backend.as_str()));
                        let method = &job.verification.as_ref().unwrap().method;
                        assert!(method.contains(&format!("{depth}-bit")), "{method}");
                        match tuning {
                            Some(tuning) => assert!(method.contains(tuning), "{method}"),
                            None => assert!(!method.contains("IQ"), "{method}"),
                        }
                        match metadata {
                            MetadataPolicy::Preserve => {
                                assert!(
                                    method.contains(
                                        "metadata preserve: EXIF/IPTC/XMP payload bytes verified"
                                    ),
                                    "{method}"
                                );
                                assert!(
                                    method.contains("RGB ICC preserved and verified"),
                                    "{method}"
                                );
                            }
                            MetadataPolicy::Strip => {
                                assert!(method.contains("metadata stripped"), "{method}");
                                assert!(method.contains("sRGB output"), "{method}");
                            }
                            _ => unreachable!(),
                        }
                        assert!(job.output.exists());
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 96);
}
