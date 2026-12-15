use super::{Order, SINGLE, with_jpegs};
use imag2_adapters::dng::{EmbeddedPreview, embedded_preview};
use imag2_core::*;
use std::fs;

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let pixels = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8 * 5, y as u8 * 8, 67]));
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode_image(&pixels)
        .unwrap();
    bytes
}

fn display(bytes: &[u8], edge: u32) -> Result<EmbeddedPreview> {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("embedded.dng");
    fs::write(&source, bytes).unwrap();
    let job = ImageJob {
        source: source.clone(),
        operations: vec![],
        export: ExportSpec {
            encoder: EncoderConfig::DngJxl { effort: 7 },
            metadata: MetadataPolicy::Preserve,
            color: ColorPolicy::PreserveIcc,
            backend: BackendPreference::Auto,
            naming: "{stem}.{ext}".into(),
        },
    };
    let result = embedded_preview(
        &job,
        edge,
        &SchedulerConfig::default(),
        &CancellationToken::default(),
    );
    assert_eq!(fs::read(source).unwrap(), bytes);
    result
}

#[test]
fn orientation_pixels_and_no_upscale_in_both_orders() {
    let bytes = jpeg(18, 10);
    let expected = image::load_from_memory(&bytes)
        .unwrap()
        .rotate90()
        .into_rgba8();
    for order in [Order::Little, Order::Big] {
        let result = display(&with_jpegs(order, 6, 2, &[(18, 10, &bytes)]), 96).unwrap();
        assert_eq!(result.jpeg_size, (18, 10));
        assert_eq!(
            (
                result.source_info.width,
                result.source_info.height,
                result.source_info.bits_per_channel
            ),
            (67, 53, 16)
        );
        assert_eq!((result.pixels.width, result.pixels.height), (10, 18));
        assert_eq!(&result.pixels.rgba, expected.as_raw());
    }
}

#[test]
fn chooses_by_edge_without_decoding_unselected_streams() {
    let small = jpeg(8, 6);
    let medium = jpeg(24, 16);
    let data = with_jpegs(
        Order::Little,
        1,
        2,
        &[(40, 20, b"broken"), (8, 6, &small), (24, 16, &medium)],
    );
    assert_eq!(display(&data, 8).unwrap().jpeg_size, (8, 6));
    let picture = display(&data, 12).unwrap();
    assert_eq!(picture.jpeg_size, (24, 16));
    assert_eq!((picture.pixels.width, picture.pixels.height), (12, 8));
    assert_eq!(
        display(&data, 32).err().unwrap().kind(),
        ErrorKind::SourceUnreadable
    );
}

#[test]
fn rejects_missing_preview_invalid_orientation_wrong_color_and_mismatched_size() {
    let bytes = jpeg(12, 8);
    for (data, expected) in [
        (SINGLE.build(), ErrorKind::UnsupportedFormat),
        (
            with_jpegs(Order::Big, 9, 2, &[(12, 8, &bytes)]),
            ErrorKind::SourceUnreadable,
        ),
        (
            with_jpegs(Order::Big, 1, 3, &[(12, 8, &bytes)]),
            ErrorKind::UnsupportedFormat,
        ),
        (
            with_jpegs(Order::Little, 1, 2, &[(11, 8, &bytes)]),
            ErrorKind::SourceUnreadable,
        ),
        (
            with_jpegs(Order::Little, 1, 2, &[(12, 8, &bytes[..bytes.len() - 1])]),
            ErrorKind::SourceUnreadable,
        ),
        (
            with_jpegs(Order::Little, 1, 2, &[(30000, 30000, &bytes)]),
            ErrorKind::BudgetExceeded,
        ),
    ] {
        assert_eq!(display(&data, 16).err().unwrap().kind(), expected);
    }
}
