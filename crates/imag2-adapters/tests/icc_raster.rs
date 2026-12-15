use imag2_adapters::RasterBackend;
use imag2_core::*;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Rgb, RgbImage};
use std::{fs::File, io::BufWriter, path::Path};

const SRGB: &[u8] = include_bytes!("fixtures/icc/sRGB.icc");
const P3: &[u8] = include_bytes!("fixtures/icc/DisplayP3.icc");

fn encoders() -> [EncoderConfig; 4] {
    [
        EncoderConfig::Jpeg {
            quality: 95,
            background: [255; 3],
        },
        EncoderConfig::Png {
            compression: PngCompression::Fast,
        },
        EncoderConfig::WebpLossless,
        EncoderConfig::Tiff,
    ]
}
fn job(source: &Path, encoder: EncoderConfig, color: ColorPolicy) -> ImageJob {
    ImageJob {
        source: source.into(),
        operations: vec![],
        export: ExportSpec {
            encoder,
            metadata: MetadataPolicy::Strip,
            color,
            backend: BackendPreference::Raster,
            naming: "{stem}.{ext}".into(),
        },
    }
}
fn fixture(path: &Path, encoder: &EncoderConfig, profile: Option<&[u8]>) {
    let rgb = RgbImage::from_fn(12, 8, |x, y| Rgb([(x * 17) as u8, (y * 29) as u8, 93]));
    fn profile_on(encoder: &mut impl ImageEncoder, profile: Option<&[u8]>) {
        if let Some(profile) = profile {
            encoder.set_icc_profile(profile.to_vec()).unwrap();
        }
    }
    match encoder {
        EncoderConfig::Jpeg { quality, .. } => {
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                BufWriter::new(File::create(path).unwrap()),
                *quality,
            );
            profile_on(&mut encoder, profile);
            encoder.encode_image(&DynamicImage::ImageRgb8(rgb)).unwrap();
        }
        EncoderConfig::Png { .. } => {
            let mut encoder =
                image::codecs::png::PngEncoder::new(BufWriter::new(File::create(path).unwrap()));
            profile_on(&mut encoder, profile);
            encoder
                .write_image(rgb.as_raw(), 12, 8, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        EncoderConfig::WebpLossless => {
            let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(BufWriter::new(
                File::create(path).unwrap(),
            ));
            profile_on(&mut encoder, profile);
            encoder
                .write_image(rgb.as_raw(), 12, 8, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        EncoderConfig::Tiff => {
            let mut encoder = image::codecs::tiff::TiffEncoder::new(File::create(path).unwrap());
            profile_on(&mut encoder, profile);
            encoder
                .write_image(rgb.as_raw(), 12, 8, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        _ => unreachable!(),
    }
}
// The output check deliberately uses a new image decoder rather than the shared
// extraction helper used by RasterBackend's own byte-for-byte verification.
fn decoded_profile(path: &Path) -> Option<Vec<u8>> {
    if path.extension().is_some_and(|ext| ext == "tiff") {
        // ImageReader::into_decoder applies image limits to TIFF's pixel buffer,
        // which can be smaller than an ICC tag for tiny images. The direct
        // decoder keeps TIFF's finite default metadata limits (fixtures are 480B).
        return image::codecs::tiff::TiffDecoder::new(std::io::BufReader::new(
            File::open(path).unwrap(),
        ))
        .unwrap()
        .icc_profile()
        .unwrap();
    }
    ImageReader::open(path)
        .unwrap()
        .with_guessed_format()
        .unwrap()
        .into_decoder()
        .unwrap()
        .icc_profile()
        .unwrap()
}
fn run(request: &ImageJob, output: &Path, limits: &SchedulerConfig) -> Result<Verification> {
    RasterBackend.execute(request, output, limits, &CancellationToken::default())
}

#[test]
fn profiles_survive_every_source_output_pair_and_geometric_operations() {
    let dir = tempfile::tempdir().unwrap();
    for (name, profile) in [("srgb", SRGB), ("p3", P3)] {
        for source_encoder in encoders() {
            let source = dir
                .path()
                .join(format!("{name}-source.{}", source_encoder.extension()));
            fixture(&source, &source_encoder, Some(profile));
            assert_eq!(decoded_profile(&source).as_deref(), Some(profile));
            for output_encoder in encoders() {
                let output = dir
                    .path()
                    .join(format!("{name}-output.{}", output_encoder.extension()));
                let mut request = job(&source, output_encoder, ColorPolicy::PreserveIcc);
                request.operations = vec![
                    Operation::Crop {
                        x: 1,
                        y: 1,
                        width: 10,
                        height: 6,
                    },
                    Operation::Rotate { degrees: 90 },
                    Operation::Flip {
                        axis: Axis::Horizontal,
                    },
                ];
                RasterBackend.supports(&request).unwrap();
                let verification = run(&request, &output, &SchedulerConfig::default()).unwrap();
                assert_eq!(
                    (verification.width, verification.height),
                    (Some(6), Some(10))
                );
                assert!(verification.method.contains("ICC bytes match"));
                assert_eq!(
                    decoded_profile(&output).as_deref(),
                    Some(profile),
                    "{source_encoder:?} -> {:?}",
                    request.export.encoder
                );
            }
        }
    }
}

#[test]
fn strip_unmanaged_removes_profiles_for_all_source_output_pairs() {
    let dir = tempfile::tempdir().unwrap();
    for source_encoder in encoders() {
        let source = dir
            .path()
            .join(format!("source.{}", source_encoder.extension()));
        fixture(&source, &source_encoder, Some(P3));
        for output_encoder in encoders() {
            let output = dir
                .path()
                .join(format!("strip.{}", output_encoder.extension()));
            let verification = run(
                &job(&source, output_encoder, ColorPolicy::Unmanaged),
                &output,
                &SchedulerConfig::default(),
            )
            .unwrap();
            assert!(verification.method.contains("strip:"));
            assert_eq!(decoded_profile(&output), None);
        }
    }
}

#[test]
fn no_profile_remains_absent_and_is_reported_in_every_format() {
    let dir = tempfile::tempdir().unwrap();
    for source_encoder in encoders() {
        let source = dir
            .path()
            .join(format!("no-profile.{}", source_encoder.extension()));
        fixture(&source, &source_encoder, None);
        for output_encoder in encoders() {
            let output = dir
                .path()
                .join(format!("output.{}", output_encoder.extension()));
            let mut request = job(&source, output_encoder, ColorPolicy::PreserveIcc);
            request.operations = vec![Operation::Grayscale];
            RasterBackend.supports(&request).unwrap();
            let verification = run(&request, &output, &SchedulerConfig::default()).unwrap();
            assert!(verification.method.contains("no-profile"));
            assert_eq!(decoded_profile(&output), None);
        }
    }
}

#[test]
fn conversion_metadata_and_profile_grayscale_mismatch_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("profile.png");
    fixture(&source, &encoders()[1], Some(P3));
    let output = dir.path().join("output.png");
    let mut request = job(&source, encoders()[1].clone(), ColorPolicy::ConvertSrgb);
    let error = run(&request, &output, &SchedulerConfig::default()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnsupportedPolicy);
    assert!(error.to_string().contains("convert_srgb"));
    request.export.color = ColorPolicy::PreserveIcc;
    request.export.metadata = MetadataPolicy::RemoveGps;
    RasterBackend.supports(&request).unwrap();
    run(&request, &output, &SchedulerConfig::default()).unwrap();
    assert_eq!(decoded_profile(&output).as_deref(), Some(P3));
    let output = dir.path().join("rejected.png");
    request.export.metadata = MetadataPolicy::Strip;
    request.operations = vec![Operation::Grayscale];
    let error = RasterBackend.supports(&request).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnsupportedPolicy);
    assert!(error.to_string().contains("grayscale"));
    let error = run(&request, &output, &SchedulerConfig::default()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnsupportedPolicy);
    assert!(error.to_string().contains("grayscale"));
    assert!(!output.exists());
}

#[test]
fn profile_and_sample_channel_mismatches_fail_before_output_creation() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("output.png");
    for signature in [*b"GRAY", *b"CMYK", *b"Lab "] {
        let source = dir.path().join("mismatch.png");
        let mut profile = P3.to_vec();
        profile[16..20].copy_from_slice(&signature);
        fixture(&source, &encoders()[1], Some(&profile));
        let request = job(&source, encoders()[1].clone(), ColorPolicy::PreserveIcc);
        let error = RasterBackend.supports(&request).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedPolicy);
        assert!(error.to_string().contains("color channels"));
        let error = run(&request, &output, &SchedulerConfig::default()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedPolicy);
        assert!(error.to_string().contains("color channels"));
        assert!(!output.exists());
    }
    let source = dir.path().join("gray-with-rgb-profile.png");
    for signature in [*b"RGB ", *b"GRAY"] {
        let mut profile = P3.to_vec();
        profile[16..20].copy_from_slice(&signature);
        let mut encoder = image::codecs::png::PngEncoder::new(File::create(&source).unwrap());
        encoder.set_icc_profile(profile).unwrap();
        encoder
            .write_image(&[120; 12 * 8], 12, 8, image::ExtendedColorType::L8)
            .unwrap();
        let request = job(&source, encoders()[1].clone(), ColorPolicy::PreserveIcc);
        assert_eq!(
            RasterBackend.supports(&request).unwrap_err().kind(),
            ErrorKind::UnsupportedPolicy
        );
        assert_eq!(
            run(&request, &output, &SchedulerConfig::default())
                .unwrap_err()
                .kind(),
            ErrorKind::UnsupportedPolicy
        );
        assert!(!output.exists());
    }
}

#[test]
fn malformed_profile_headers_and_tag_extents_are_rejected_for_all_formats() {
    let dir = tempfile::tempdir().unwrap();
    for encoder in encoders() {
        let source = dir
            .path()
            .join(format!("bad-profile.{}", encoder.extension()));
        let output = dir.path().join("output.png");
        for case in 0..4 {
            let mut profile = P3.to_vec();
            match case {
                0 => profile[36..40].copy_from_slice(b"oops"),
                1 => profile[..4].copy_from_slice(&u32::MAX.to_be_bytes()),
                2 => profile[136..140].copy_from_slice(&u32::MAX.to_be_bytes()),
                _ => profile.truncate(100),
            }
            fixture(&source, &encoder, Some(&profile));
            let error = run(
                &job(&source, encoders()[1].clone(), ColorPolicy::PreserveIcc),
                &output,
                &SchedulerConfig::default(),
            )
            .unwrap_err();
            assert_eq!(
                error.kind(),
                ErrorKind::SourceUnreadable,
                "{encoder:?} case {case}: {error}"
            );
            assert!(!output.exists());
        }
    }
}

fn png_chunk(bytes: &[u8], target: &[u8; 4]) -> (usize, usize) {
    let mut offset = 8;
    loop {
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        if &bytes[offset + 4..offset + 8] == target {
            return (offset, length);
        }
        offset += 12 + length;
    }
}
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320_u32.wrapping_mul(crc & 1));
        }
    }
    !crc
}
#[test]
fn corrupt_or_duplicate_png_iccp_cannot_be_treated_as_no_profile() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("corrupt.png");
    fixture(&source, &encoders()[1], Some(P3));
    let original = std::fs::read(&source).unwrap();
    let (offset, length) = png_chunk(&original, b"iCCP");
    for duplicate in [false, true] {
        let mut bytes = original.clone();
        if duplicate {
            let chunk = bytes[offset..offset + length + 12].to_vec();
            bytes.splice(offset..offset, chunk);
        } else {
            let data = offset + 8;
            let name = bytes[data..data + length]
                .iter()
                .position(|&value| value == 0)
                .unwrap();
            bytes[data + name + 2] = 0; // Corrupt the zlib header, retain a valid PNG CRC.
            let crc = crc32(&bytes[offset + 4..offset + 8 + length]);
            bytes[offset + 8 + length..offset + 12 + length].copy_from_slice(&crc.to_be_bytes());
        }
        std::fs::write(&source, bytes).unwrap();
        let output = dir.path().join("output.png");
        assert_eq!(
            run(
                &job(&source, encoders()[1].clone(), ColorPolicy::PreserveIcc),
                &output,
                &SchedulerConfig::default()
            )
            .unwrap_err()
            .kind(),
            ErrorKind::SourceUnreadable
        );
        assert!(!output.exists());
    }
}

#[test]
fn jpeg_missing_segments_and_tiff_out_of_range_profile_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let jpeg = dir.path().join("missing.jpg");
    fixture(&jpeg, &encoders()[0], Some(P3));
    let mut bytes = std::fs::read(&jpeg).unwrap();
    let position = bytes
        .windows(12)
        .position(|bytes| bytes == b"ICC_PROFILE\0")
        .unwrap();
    bytes[position + 13] = 2;
    std::fs::write(&jpeg, bytes).unwrap();
    let output = dir.path().join("output.png");
    assert_eq!(
        run(
            &job(&jpeg, encoders()[1].clone(), ColorPolicy::PreserveIcc),
            &output,
            &SchedulerConfig::default()
        )
        .unwrap_err()
        .kind(),
        ErrorKind::SourceUnreadable
    );
    let tiff = dir.path().join("bad-tag.tiff");
    fixture(&tiff, &encoders()[3], Some(P3));
    let mut bytes = std::fs::read(&tiff).unwrap();
    assert_eq!(&bytes[..2], b"II");
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
    let entry = (0..count)
        .map(|index| ifd + 2 + 12 * index)
        .find(|&entry| u16::from_le_bytes(bytes[entry..entry + 2].try_into().unwrap()) == 34675)
        .unwrap();
    bytes[entry + 8..entry + 12].copy_from_slice(&u32::MAX.to_le_bytes());
    std::fs::write(&tiff, bytes).unwrap();
    assert_eq!(
        run(
            &job(&tiff, encoders()[1].clone(), ColorPolicy::PreserveIcc),
            &output,
            &SchedulerConfig::default()
        )
        .unwrap_err()
        .kind(),
        ErrorKind::SourceUnreadable
    );
    assert!(!output.exists());
}

#[test]
fn oversized_profiles_and_memory_admission_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("large.webp");
    let mut large = P3.to_vec();
    large.resize(140 * 1024, 0);
    let length = large.len() as u32;
    large[..4].copy_from_slice(&length.to_be_bytes());
    fixture(&source, &encoders()[2], Some(&large));
    let output = dir.path().join("output.png");
    let limits = SchedulerConfig {
        memory_budget_mb: 1,
        ..Default::default()
    };
    let error = run(
        &job(&source, encoders()[1].clone(), ColorPolicy::PreserveIcc),
        &output,
        &limits,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::BudgetExceeded);
    assert!(error.to_string().contains("profile byte budget"));
    let source = dir.path().join("small.png");
    fixture(&source, &encoders()[1], Some(P3));
    let request = job(&source, encoders()[1].clone(), ColorPolicy::PreserveIcc);
    assert_eq!(
        run(&request, &output, &limits).unwrap_err().kind(),
        ErrorKind::BudgetExceeded
    );
    let limits = SchedulerConfig {
        max_input_bytes: 16,
        ..Default::default()
    };
    assert_eq!(
        run(&request, &output, &limits).unwrap_err().kind(),
        ErrorKind::BudgetExceeded
    );
    assert!(!output.exists());
}

#[test]
fn output_growth_does_not_reuse_the_input_byte_limit() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.jpg");
    let rgb = RgbImage::from_pixel(64, 64, Rgb([38, 112, 190]));
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(File::create(&source).unwrap());
    encoder.set_icc_profile(P3.to_vec()).unwrap();
    encoder.encode_image(&DynamicImage::ImageRgb8(rgb)).unwrap();
    drop(encoder);
    let source_bytes = source.metadata().unwrap().len();
    let limits = SchedulerConfig {
        max_input_bytes: source_bytes,
        ..Default::default()
    };
    let output = dir.path().join("expanded.tiff");
    run(
        &job(&source, EncoderConfig::Tiff, ColorPolicy::PreserveIcc),
        &output,
        &limits,
    )
    .unwrap();
    assert!(output.metadata().unwrap().len() > source_bytes);
    assert_eq!(decoded_profile(&output).as_deref(), Some(P3));
}

#[test]
fn compressed_png_profile_expansion_is_bounded_and_never_no_profile() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("expansion.png");
    let mut profile = P3.to_vec();
    profile.resize(2 * 1024 * 1024, 0);
    let size = profile.len() as u32;
    profile[..4].copy_from_slice(&size.to_be_bytes());
    fixture(&source, &encoders()[1], Some(&profile));
    let output = dir.path().join("output.png");
    let limits = SchedulerConfig {
        memory_budget_mb: 1,
        ..Default::default()
    };
    let error = run(
        &job(&source, encoders()[1].clone(), ColorPolicy::PreserveIcc),
        &output,
        &limits,
    )
    .unwrap_err();
    assert!(
        matches!(
            error.kind(),
            ErrorKind::SourceUnreadable | ErrorKind::BudgetExceeded
        ),
        "{error}"
    );
    assert!(!output.exists());
}
