//! Opt-in native ICC acceptance, with an independent Rust container reader and
//! an analytic Display P3 -> sRGB reference (no LCMS used by the oracle).
use imag2_adapters::VipsBackend;
use imag2_core::*;
use image::{ImageDecoder, ImageEncoder, Rgba, RgbaImage};
use std::{fs::File, io::BufReader, path::Path};

const P3: &[u8] = include_bytes!("fixtures/icc/DisplayP3.icc");
const SRGB_PROFILE: &[u8] = include_bytes!("fixtures/icc/sRGB.icc");

fn profile(path: &Path) -> Option<Vec<u8>> {
    if matches!(path.extension().and_then(|p| p.to_str()), Some("tiff")) {
        // ImageReader sets TIFF tag limits to the pixel allocation for small
        // images; direct TiffDecoder retains its metadata limit instead.
        return image::codecs::tiff::TiffDecoder::new(BufReader::new(File::open(path).unwrap()))
            .unwrap()
            .icc_profile()
            .unwrap();
    }
    let mut decoder = image::ImageReader::open(path)
        .unwrap()
        .with_guessed_format()
        .unwrap()
        .into_decoder()
        .unwrap();
    // This reader has default codec metadata limits, independent of the adapter.
    decoder.icc_profile().unwrap()
}
fn assert_srgb_profile(profile: &[u8]) {
    let count = u32::from_be_bytes(profile[128..132].try_into().unwrap()) as usize;
    for (name, expected) in [
        (b"rXYZ", [0.43607, 0.22250, 0.01393]),
        (b"gXYZ", [0.38506, 0.71688, 0.09710]),
        (b"bXYZ", [0.14308, 0.06062, 0.71417]),
    ] {
        let entry = profile[132..132 + count * 12]
            .as_chunks::<12>()
            .0
            .iter()
            .find(|entry| &entry[..4] == name)
            .unwrap();
        let offset = u32::from_be_bytes(entry[4..8].try_into().unwrap()) as usize;
        assert_eq!(&profile[offset..offset + 4], b"XYZ ");
        for (i, expected) in expected.into_iter().enumerate() {
            let start = offset + 8 + i * 4;
            let actual = f64::from(i32::from_be_bytes(
                profile[start..start + 4].try_into().unwrap(),
            )) / 65536.0;
            assert!(
                (actual - expected).abs() < 0.002,
                "sRGB {:?} primary {i}: {actual}",
                name
            );
        }
    }
}

fn pixels() -> RgbaImage {
    let values = [0, 8, 28, 64, 100, 150, 208, 255];
    RgbaImage::from_fn(64, 8, |x, y| {
        Rgba([
            values[x as usize % 8],
            values[x as usize / 8],
            values[y as usize],
            [0, 1, 127, 255][(x as usize + y as usize) % 4],
        ])
    })
}
fn source(path: &Path, embedded: Option<&[u8]>) {
    let pixels = pixels();
    let mut encoder = image::codecs::png::PngEncoder::new(File::create(path).unwrap());
    if let Some(embedded) = embedded {
        encoder.set_icc_profile(embedded.to_vec()).unwrap();
    }
    encoder
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
}
fn request(path: &Path, color: ColorPolicy, encoder: EncoderConfig) -> ImageJob {
    ImageJob {
        source: path.into(),
        operations: vec![],
        export: ExportSpec {
            encoder,
            metadata: MetadataPolicy::Strip,
            color,
            backend: BackendPreference::Vips,
            naming: "{stem}.{ext}".into(),
        },
    }
}
fn encoders() -> Vec<EncoderConfig> {
    vec![
        EncoderConfig::Png {
            compression: PngCompression::Fast,
        },
        EncoderConfig::WebpLossless,
        EncoderConfig::Tiff,
        EncoderConfig::Jpeg {
            quality: 97,
            background: [255; 3],
        },
    ]
}
fn run(backend: &VipsBackend, job: &ImageJob, path: &Path) -> Verification {
    backend
        .execute(
            job,
            path,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap()
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
fn native_icc_profiles_survive_every_container_pair() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    for (p, embedded) in [SRGB_PROFILE, P3].into_iter().enumerate() {
        let seed = directory.path().join(format!("seed-{p}.png"));
        source(&seed, Some(embedded));
        for (i, input_encoder) in encoders().into_iter().enumerate() {
            let input = directory
                .path()
                .join(format!("in-{p}-{i}.{}", input_encoder.extension()));
            run(
                &backend,
                &request(&seed, ColorPolicy::PreserveIcc, input_encoder),
                &input,
            );
            assert_eq!(profile(&input).as_deref(), Some(embedded));
            for (j, encoder) in encoders().into_iter().enumerate() {
                let output = directory
                    .path()
                    .join(format!("out-{p}-{i}-{j}.{}", encoder.extension()));
                let verification = run(
                    &backend,
                    &request(&input, ColorPolicy::PreserveIcc, encoder),
                    &output,
                );
                assert_eq!(profile(&output).as_deref(), Some(embedded), "{output:?}");
                assert!(verification.method.contains("profile bytes identical"));
            }
        }
    }
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
fn native_p3_to_srgb_matches_analytic_colorimetry_and_preserves_alpha() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    assert!(backend.icc_status().available);
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("p3.png");
    let output = directory.path().join("srgb.png");
    source(&input, Some(P3));
    let verification = run(
        &backend,
        &request(&input, ColorPolicy::ConvertSrgb, encoders().remove(0)),
        &output,
    );
    assert!(verification.method.contains("converted before operations"));
    let embedded = profile(&output).unwrap();
    assert_eq!(&embedded[16..20], b"RGB ");
    assert_ne!(embedded, P3);
    assert_srgb_profile(&embedded);
    let actual = image::open(&output).unwrap().to_rgba8();
    let mut errors = Vec::new();
    for (expected_source, actual) in pixels().pixels().zip(actual.pixels()) {
        assert_eq!(actual[3], expected_source[3]);
        let expected = p3_to_srgb(expected_source.0[..3].try_into().unwrap());
        errors.push(delta_e_2000(
            lab(expected),
            lab(actual.0[..3].try_into().unwrap()),
        ));
    }
    errors.sort_by(f64::total_cmp);
    let median = errors[errors.len() / 2];
    let maximum = errors[errors.len() - 1];
    println!(
        "Display P3 -> sRGB: {} patches; median DeltaE2000={median:.6}, max={maximum:.6}",
        errors.len()
    );
    assert!(
        median < 2.0 && maximum < 3.0,
        "median={median} max={maximum}"
    );
    assert_ne!(
        actual,
        pixels(),
        "conversion must change wide-gamut samples"
    );
    // A second sRGB conversion must be stable to the final 8-bit quantization.
    let second = directory.path().join("second.png");
    run(
        &backend,
        &request(&output, ColorPolicy::ConvertSrgb, encoders().remove(0)),
        &second,
    );
    let second = image::open(second).unwrap().to_rgba8();
    for (a, b) in actual.pixels().zip(second.pixels()) {
        for c in 0..3 {
            assert!(a[c].abs_diff(b[c]) <= 1);
        }
        assert_eq!(a[3], b[3]);
    }
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
fn native_untagged_preservation_conversion_and_strip_are_explicit() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("untagged.png");
    source(&input, None);
    let preserved = directory.path().join("preserve.png");
    let verification = run(
        &backend,
        &request(&input, ColorPolicy::PreserveIcc, encoders().remove(0)),
        &preserved,
    );
    assert!(verification.method.contains("no-profile"));
    assert_eq!(profile(&preserved), None);
    let converted = directory.path().join("converted.png");
    let verification = run(
        &backend,
        &request(&input, ColorPolicy::ConvertSrgb, encoders().remove(0)),
        &converted,
    );
    assert!(verification.method.contains("assumed sRGB"));
    assert!(profile(&converted).is_some());
    assert_eq!(image::open(&converted).unwrap().to_rgba8(), pixels());
    let stripped = directory.path().join("stripped.png");
    run(
        &backend,
        &request(&converted, ColorPolicy::Unmanaged, encoders().remove(0)),
        &stripped,
    );
    assert_eq!(profile(&stripped), None);
    let gray = directory.path().join("gray.png");
    image::GrayAlphaImage::from_fn(8, 8, |x, y| image::LumaA([(x * 32) as u8, (y * 32) as u8]))
        .save(&gray)
        .unwrap();
    let gray_output = directory.path().join("gray-out.png");
    run(
        &backend,
        &request(&gray, ColorPolicy::ConvertSrgb, encoders().remove(0)),
        &gray_output,
    );
    let decoded = image::open(gray_output).unwrap();
    assert_eq!(decoded.color(), image::ColorType::Rgba8);
    for p in decoded.to_rgba8().pixels() {
        assert_eq!(p[0], p[1]);
        assert_eq!(p[1], p[2]);
    }
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
fn native_color_conversion_precedes_operations_and_grayscale_keeps_valid_rgb_profile() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("p3.png");
    source(&input, Some(P3));
    let converted = directory.path().join("converted.png");
    run(
        &backend,
        &request(&input, ColorPolicy::ConvertSrgb, encoders().remove(0)),
        &converted,
    );
    let operations = vec![
        Operation::Brightness { value: 20 },
        Operation::Gamma { value: 1.3 },
    ];
    let mut job = request(&input, ColorPolicy::ConvertSrgb, encoders().remove(0));
    job.operations = operations.clone();
    let output = directory.path().join("operated.png");
    run(&backend, &job, &output);
    let expected = imag2_adapters::raster::apply_operations(
        image::open(converted).unwrap(),
        &operations,
        &SchedulerConfig::default(),
        &CancellationToken::default(),
    )
    .unwrap()
    .to_rgba8();
    assert_eq!(image::open(output).unwrap().to_rgba8(), expected);
    job.operations = vec![Operation::Grayscale];
    let output = directory.path().join("gray-srgb.png");
    run(&backend, &job, &output);
    assert_eq!(&profile(&output).unwrap()[16..20], b"RGB ");
    assert_eq!(
        image::open(output).unwrap().color(),
        image::ColorType::Rgba8
    );
    job.export.color = ColorPolicy::PreserveIcc;
    assert_eq!(
        backend.supports(&job).unwrap_err().kind(),
        ErrorKind::UnsupportedPolicy
    );
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
fn native_invalid_embedded_profile_is_rejected_before_output() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("broken.png");
    let mut broken = P3.to_vec();
    broken[36..40].copy_from_slice(b"oops");
    source(&input, Some(&broken));
    let output = directory.path().join("must-not-exist.png");
    let job = request(&input, ColorPolicy::ConvertSrgb, encoders().remove(0));
    assert_eq!(
        backend
            .execute(
                &job,
                &output,
                &SchedulerConfig::default(),
                &CancellationToken::default()
            )
            .unwrap_err()
            .kind(),
        ErrorKind::SourceUnreadable
    );
    assert!(!output.exists());
    // Structurally valid ICC header with incompatible color channels.
    let mut broken = P3.to_vec();
    broken[16..20].copy_from_slice(b"GRAY");
    source(&input, Some(&broken));
    assert_eq!(
        backend.supports(&job).unwrap_err().kind(),
        ErrorKind::UnsupportedPolicy
    );
    // Valid ICC structure and RGB channels, but the shared TRC tag type is bad.
    // LCMS must reject it; libvips must not silently substitute built-in sRGB.
    let input = directory.path().join("bad-trc.png");
    let mut broken = P3.to_vec();
    let count = u32::from_be_bytes(broken[128..132].try_into().unwrap()) as usize;
    let tag = broken[132..132 + count * 12]
        .as_chunks::<12>()
        .0
        .iter()
        .find(|tag| &tag[..4] == b"rTRC")
        .unwrap();
    let offset = u32::from_be_bytes(tag[4..8].try_into().unwrap()) as usize;
    broken[offset..offset + 4].copy_from_slice(b"oops");
    source(&input, Some(&broken));
    let job = request(&input, ColorPolicy::ConvertSrgb, encoders().remove(0));
    assert!(backend.supports(&job).is_err());
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
fn native_gray_profile_channels_and_rgb_conversion_are_validated() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("gray.png");
    let gray_profile = include_bytes!("fixtures/icc/sGrey.icc");
    let gray =
        image::GrayAlphaImage::from_fn(8, 8, |x, y| image::LumaA([(x * 32) as u8, (y * 32) as u8]));
    let mut encoder = image::codecs::png::PngEncoder::new(File::create(&input).unwrap());
    encoder.set_icc_profile(gray_profile.to_vec()).unwrap();
    encoder
        .write_image(gray.as_raw(), 8, 8, image::ExtendedColorType::La8)
        .unwrap();
    for encoder in encoders() {
        let output = directory
            .path()
            .join(format!("converted.{}", encoder.extension()));
        run(
            &backend,
            &request(&input, ColorPolicy::ConvertSrgb, encoder.clone()),
            &output,
        );
        assert_srgb_profile(&profile(&output).unwrap());
        let job = request(&input, ColorPolicy::PreserveIcc, encoder);
        if matches!(
            job.export.encoder,
            EncoderConfig::Jpeg { .. } | EncoderConfig::WebpLossless
        ) {
            assert_eq!(
                backend.supports(&job).unwrap_err().kind(),
                ErrorKind::UnsupportedPolicy
            );
        } else {
            let output = directory
                .path()
                .join(format!("preserved.{}", job.export.encoder.extension()));
            run(&backend, &job, &output);
            if matches!(job.export.encoder, EncoderConfig::Tiff) {
                // image's TIFF wrapper cannot construct a Gray+Alpha decoder.
                // Native execution already checked its IFD profile and every
                // sample; inspect the fixture payload independently here.
                let encoded = std::fs::read(&output).unwrap();
                assert!(
                    encoded
                        .windows(gray_profile.len())
                        .any(|bytes| bytes == gray_profile)
                );
                assert_eq!(
                    backend
                        .probe(&output, &SchedulerConfig::default())
                        .unwrap()
                        .channels,
                    2
                );
            } else {
                assert_eq!(profile(&output).as_deref(), Some(gray_profile.as_slice()));
            }
        }
    }
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
fn native_tag_srgb_marks_only_untagged_rgb_and_keeps_pixels() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("untagged.png");
    source(&input, None);
    for encoder in [
        encoders().remove(0),
        encoders().remove(1),
        encoders().remove(2),
    ] {
        let output = directory
            .path()
            .join(format!("tagged.{}", encoder.extension()));
        let verification = run(
            &backend,
            &request(&input, ColorPolicy::TagSrgb, encoder),
            &output,
        );
        assert!(verification.method.contains("tag_srgb"));
        assert_eq!(profile(&output).as_deref(), Some(SRGB_PROFILE));
        assert_eq!(image::open(&output).unwrap().to_rgba8(), pixels());
    }
    let jpeg = directory.path().join("tagged.jpg");
    let verification = run(
        &backend,
        &request(
            &input,
            ColorPolicy::TagSrgb,
            EncoderConfig::Jpeg {
                quality: 97,
                background: [255; 3],
            },
        ),
        &jpeg,
    );
    assert!(verification.method.contains("tag_srgb"));
    assert_eq!(profile(&jpeg).as_deref(), Some(SRGB_PROFILE));

    let tagged = directory.path().join("tagged-input.png");
    source(&tagged, Some(P3));
    let job = request(&tagged, ColorPolicy::TagSrgb, encoders().remove(0));
    assert_eq!(
        backend.supports(&job).unwrap_err().kind(),
        ErrorKind::UnsupportedPolicy
    );
    let absent = directory.path().join("absent.png");
    assert_eq!(
        backend
            .execute(
                &job,
                &absent,
                &SchedulerConfig::default(),
                &CancellationToken::default()
            )
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedPolicy
    );
    assert!(!absent.exists());

    let gray = directory.path().join("gray.png");
    image::GrayImage::from_fn(4, 4, |x, y| image::Luma([(x * 40 + y * 10) as u8]))
        .save(&gray)
        .unwrap();
    let gray_job = request(&gray, ColorPolicy::TagSrgb, encoders().remove(0));
    let gray_output = directory.path().join("gray-out.png");
    assert_eq!(
        backend
            .execute(
                &gray_job,
                &gray_output,
                &SchedulerConfig::default(),
                &CancellationToken::default()
            )
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedPolicy
    );
    assert!(!gray_output.exists());
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
fn native_tag_srgb_keeps_sixteen_bit_tiff_samples_and_embeds_profile() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("untagged16.tiff");
    let (width, height) = (13, 9);
    let samples = (0..width * height * 3)
        .map(|i| ((i * 593 + 12345) & 0xffff) as u16)
        .collect::<Vec<_>>();
    image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(width, height, samples.clone())
        .unwrap()
        .save(&input)
        .unwrap();
    let output = directory.path().join("tagged16.tiff");
    let verification = run(
        &backend,
        &request(
            &input,
            ColorPolicy::TagSrgb,
            EncoderConfig::Vips {
                name: "tiffsave".into(),
                args: Default::default(),
            },
        ),
        &output,
    );
    assert!(verification.method.contains("tag_srgb"));
    assert_eq!(profile(&output).as_deref(), Some(SRGB_PROFILE));
    let decoded = image::open(&output).unwrap();
    assert_eq!(decoded.color(), image::ColorType::Rgb16);
    assert_eq!(decoded.to_rgb16().into_raw(), samples);
}

fn decode(v: u8) -> f64 {
    let v = f64::from(v) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
fn encode(v: f64) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let v = if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}
fn p3_to_srgb(rgb: [u8; 3]) -> [u8; 3] {
    let [r, g, b] = rgb.map(decode);
    [
        1.224940176 * r - 0.224940176 * g,
        -0.042056955 * r + 1.042056955 * g,
        -0.019637555 * r - 0.078636046 * g + 1.098273601 * b,
    ]
    .map(encode)
}
fn lab(rgb: [u8; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(decode);
    let f = |v: f64| {
        if v > 216.0 / 24389.0 {
            v.cbrt()
        } else {
            v * 841.0 / 108.0 + 4.0 / 29.0
        }
    };
    let x = f((0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047);
    let y = f(0.2126729 * r + 0.7151522 * g + 0.0721750 * b);
    let z = f((0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}
fn delta_e_2000(a: [f64; 3], b: [f64; 3]) -> f64 {
    let [l1, a1, b1] = a;
    let [l2, a2, b2] = b;
    let c = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let g = 0.5 * (1.0 - (c.powi(7) / (c.powi(7) + 25f64.powi(7))).sqrt());
    let ap1 = (1.0 + g) * a1;
    let ap2 = (1.0 + g) * a2;
    let c1 = ap1.hypot(b1);
    let c2 = ap2.hypot(b2);
    let hue = |bb: f64, aa: f64| bb.atan2(aa).to_degrees().rem_euclid(360.0);
    let h1 = hue(b1, ap1);
    let h2 = hue(b2, ap2);
    let dl = l2 - l1;
    let dc = c2 - c1;
    let mut dh = h2 - h1;
    if c1 * c2 == 0.0 {
        dh = 0.0;
    } else if dh > 180.0 {
        dh -= 360.0;
    } else if dh < -180.0 {
        dh += 360.0;
    }
    let dh = 2.0 * (c1 * c2).sqrt() * (dh / 2.0).to_radians().sin();
    let lm = (l1 + l2) / 2.0;
    let cm = (c1 + c2) / 2.0;
    let hm = if c1 * c2 == 0.0 {
        h1 + h2
    } else if (h1 - h2).abs() <= 180.0 {
        (h1 + h2) / 2.0
    } else if h1 + h2 < 360.0 {
        (h1 + h2 + 360.0) / 2.0
    } else {
        (h1 + h2 - 360.0) / 2.0
    };
    let cos = |d: f64| d.to_radians().cos();
    let t = 1.0 - 0.17 * cos(hm - 30.0) + 0.24 * cos(2.0 * hm) + 0.32 * cos(3.0 * hm + 6.0)
        - 0.20 * cos(4.0 * hm - 63.0);
    let sl = 1.0 + 0.015 * (lm - 50.0).powi(2) / (20.0 + (lm - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cm;
    let sh = 1.0 + 0.015 * cm * t;
    let rt = -2.0
        * (cm.powi(7) / (cm.powi(7) + 25f64.powi(7))).sqrt()
        * (60.0 * (-((hm - 275.0) / 25.0).powi(2)).exp())
            .to_radians()
            .sin();
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dh / sh).powi(2) + rt * (dc / sc) * (dh / sh)).sqrt()
}

#[test]
fn ciede2000_oracle_matches_published_reference_pairs() {
    // Sharma, Wu, Dalal (2005), supplementary table first and seventh pairs.
    assert!(
        (delta_e_2000([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485]) - 2.0425).abs() < 0.0001
    );
    assert!((delta_e_2000([50.0, 0.0, 0.0], [50.0, -1.0, 2.0]) - 2.3669).abs() < 0.0001);
}
