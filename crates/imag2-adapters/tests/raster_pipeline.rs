use imag2_adapters::{RasterBackend, raster::output_dimensions};
use imag2_core::*;
use image::{ImageBuffer, Rgba};
use std::path::Path;

fn fixture(path: &Path) {
    ImageBuffer::from_fn(48, 32, |x, y| {
        Rgba([
            (x * 5) as u8,
            (y * 7) as u8,
            90,
            if x < 24 { 64 } else { 255 },
        ])
    })
    .save(path)
    .unwrap();
}
fn job(source: &Path, encoder: EncoderConfig, operations: Vec<Operation>) -> ImageJob {
    ImageJob {
        source: source.into(),
        operations,
        export: ExportSpec {
            encoder,
            metadata: MetadataPolicy::Strip,
            color: ColorPolicy::Unmanaged,
            backend: BackendPreference::Raster,
            naming: "{stem}.{ext}".into(),
        },
    }
}
#[test]
fn lossless_outputs_preserve_processed_pixels_and_alpha() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("测试 α input.png");
    fixture(&source);
    let operations = vec![
        Operation::Crop {
            x: 4,
            y: 2,
            width: 24,
            height: 20,
        },
        Operation::Rotate { degrees: 90 },
        Operation::Flip {
            axis: Axis::Horizontal,
        },
    ];
    for encoder in [
        EncoderConfig::Png {
            compression: PngCompression::Best,
        },
        EncoderConfig::WebpLossless,
        EncoderConfig::Tiff,
    ] {
        let out = dir.path().join(format!("out.{}", encoder.extension()));
        let verified = RasterBackend
            .execute(
                &job(&source, encoder, operations.clone()),
                &out,
                &SchedulerConfig::default(),
                &CancellationToken::default(),
            )
            .unwrap();
        assert_eq!((verified.width, verified.height), (Some(20), Some(24)));
        let image = image::open(out).unwrap().to_rgba8();
        // Crop origin (4,2) maps to (0,0) after clockwise rotation + horizontal flip.
        assert_eq!(image.get_pixel(0, 0).0, [20, 14, 90, 64]);
        assert!(image.pixels().any(|p| p[3] == 64));
    }
}
#[test]
fn jpeg_transparency_uses_explicit_background() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("empty.png");
    ImageBuffer::from_pixel(16, 16, Rgba([255u8, 0, 0, 0]))
        .save(&source)
        .unwrap();
    let out = dir.path().join("flatten.jpg");
    RasterBackend
        .execute(
            &job(
                &source,
                EncoderConfig::Jpeg {
                    quality: 100,
                    background: [0, 255, 0],
                },
                vec![],
            ),
            &out,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap();
    let rgb = image::open(out).unwrap().to_rgb8();
    assert!(rgb.get_pixel(8, 8)[1] > 250);
    assert!(rgb.get_pixel(8, 8)[0] < 5);
}
#[test]
fn invalid_crop_upscale_and_allocation_are_rejected() {
    assert!(
        output_dimensions(
            10,
            10,
            &[Operation::Crop {
                x: 9,
                y: 0,
                width: 2,
                height: 2
            }],
            1000
        )
        .is_err()
    );
    assert!(
        output_dimensions(
            10,
            10,
            &[Operation::Resize {
                width: 20,
                height: 10,
                fit: Fit::Exact,
                upscale: false
            }],
            1000
        )
        .is_err()
    );
    assert!(
        output_dimensions(
            20,
            10,
            &[Operation::Resize {
                width: 1,
                height: 1000,
                fit: Fit::Cover,
                upscale: true
            }],
            10_000
        )
        .is_err()
    );
}
#[test]
fn high_bit_depth_is_not_silently_reduced() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("16bit.png");
    ImageBuffer::from_pixel(4, 4, image::Luma([4095u16]))
        .save(&source)
        .unwrap();
    assert_eq!(
        RasterBackend
            .probe(&source, &SchedulerConfig::default())
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedFormat
    );
}
#[test]
fn capability_rejections_keep_categories_and_diagnostics() {
    let mut request = job(Path::new("source.png"), EncoderConfig::WebpLossless, vec![]);
    request.export.backend = BackendPreference::Nvidia;
    request.export.metadata = MetadataPolicy::Preserve;
    assert_eq!(
        RasterBackend.supports(&request).unwrap_err().kind(),
        ErrorKind::BackendUnavailable
    );
    request.export.backend = BackendPreference::Raster;
    request.export.metadata = MetadataPolicy::Strip;
    request.export.color = ColorPolicy::ConvertSrgb;
    let error = RasterBackend.supports(&request).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnsupportedPolicy);
    assert!(error.to_string().contains("convert_srgb"));
    request.export.color = ColorPolicy::Unmanaged;
    request.export.encoder = EncoderConfig::JxlToJpeg;
    assert_eq!(
        RasterBackend.supports(&request).unwrap_err().kind(),
        ErrorKind::UnsupportedFormat
    );
    request.export.encoder = EncoderConfig::WebpLossless;
    request.source = "source.gif".into();
    assert_eq!(
        RasterBackend.supports(&request).unwrap_err().kind(),
        ErrorKind::UnsupportedFormat
    );
}

#[test]
fn probe_distinguishes_source_format_and_budget_failures() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.png");
    assert_eq!(
        RasterBackend
            .probe(&source, &SchedulerConfig::default())
            .unwrap_err()
            .kind(),
        ErrorKind::SourceUnreadable
    );
    std::fs::write(&source, b"not an image").unwrap();
    assert_eq!(
        RasterBackend
            .probe(&source, &SchedulerConfig::default())
            .unwrap_err()
            .kind(),
        ErrorKind::SourceUnreadable
    );
    let unknown = dir.path().join("source.dat");
    std::fs::write(&unknown, b"not an image").unwrap();
    assert_eq!(
        RasterBackend
            .probe(&unknown, &SchedulerConfig::default())
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedFormat
    );
    std::fs::write(&source, b"\x89PNG\r\n\x1a\n").unwrap();
    assert_eq!(
        RasterBackend
            .probe(&source, &SchedulerConfig::default())
            .unwrap_err()
            .kind(),
        ErrorKind::SourceUnreadable
    );
    fixture(&source);
    let limits = SchedulerConfig {
        max_input_bytes: 1,
        ..Default::default()
    };
    assert_eq!(
        RasterBackend.probe(&source, &limits).unwrap_err().kind(),
        ErrorKind::BudgetExceeded
    );
    assert_eq!(
        output_dimensions(20, 10, &[], 100).unwrap_err().kind(),
        ErrorKind::BudgetExceeded
    );
}

#[test]
fn cancellation_prevents_output_creation() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.png");
    fixture(&source);
    let out = dir.path().join("out.png");
    let token = CancellationToken::default();
    token.cancel();
    assert!(matches!(
        RasterBackend.execute(
            &job(
                &source,
                EncoderConfig::Png {
                    compression: PngCompression::Fast
                },
                vec![]
            ),
            &out,
            &SchedulerConfig::default(),
            &token
        ),
        Err(Error::Cancelled)
    ));
    assert!(!out.exists());
}
