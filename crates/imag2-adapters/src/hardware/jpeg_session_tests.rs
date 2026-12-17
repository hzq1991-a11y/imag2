//! Opt-in, small-frame coverage of exclusive oneVPL session reuse.
//! Run with --ignored --nocapture; no timing here is a throughput claim.
#![cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]

use super::{ImageCodec, codec::EncodeOptions, jpeg_native, native::Vendor, yuv};
use imag2_core::{CancellationToken, Chroma, ErrorKind, Quantization, SchedulerConfig, Speed};
use image::{Rgb, RgbImage};
use std::{sync::Barrier, time::Instant};

fn fixture(width: u32, height: u32, seed: usize) -> RgbImage {
    let colors = [[220, 40, 35], [30, 60, 220], [40, 190, 65], [190, 155, 35]];
    RgbImage::from_fn(width, height, |x, y| {
        let quadrant = usize::from(x >= width / 2) + 2 * usize::from(y >= height / 2);
        Rgb(colors[(quadrant + seed) % colors.len()])
    })
}

fn assert_centers(actual: &RgbImage, expected: &RgbImage, tolerance: u8) {
    assert_eq!(actual.dimensions(), expected.dimensions());
    let (w, h) = expected.dimensions();
    for (x, y) in [
        (w / 4, h / 4),
        (3 * w / 4, h / 4),
        (w / 4, 3 * h / 4),
        (3 * w / 4, 3 * h / 4),
    ] {
        for (&actual, &expected) in actual
            .get_pixel(x, y)
            .0
            .iter()
            .zip(&expected.get_pixel(x, y).0)
        {
            assert!(
                actual.abs_diff(expected) <= tolerance,
                "center ({x}, {y}) differs: {actual} vs {expected}, tolerance {tolerance}"
            );
        }
    }
}

fn jpeg_roundtrip(reference: &RgbImage, quality: u8) -> Vec<u8> {
    let cancel = CancellationToken::default();
    let bytes = jpeg_native::encode_rgb8(reference, quality, 2, &cancel).unwrap();
    let software = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
        .unwrap()
        .into_rgb8();
    assert_centers(&software, reference, 6);
    let decoded = jpeg_native::decode_rgb8(&bytes, reference.dimensions(), 2, &cancel).unwrap();
    assert_centers(&decoded, &software, 3);
    let total: u64 = decoded
        .as_raw()
        .iter()
        .zip(software.as_raw())
        .map(|(&a, &b)| u64::from(a.abs_diff(b)))
        .sum();
    let mae = total as f64 / decoded.as_raw().len() as f64;
    assert!(mae <= 3.0, "hardware/software JPEG RGB MAE {mae}");
    bytes
}

#[test]
#[ignore = "requires Intel JPEG hardware; exercises decode and encode on one NV12 surface"]
fn intel_jpeg_transcodes_without_rgb_roundtrip() {
    let cancel = CancellationToken::default();
    let reference = fixture(512, 320, 3);
    let source = jpeg_roundtrip(&reference, 95);
    let (direct, decoded_nv12) =
        jpeg_native::transcode_rgb8(&source, reference.dimensions(), 88, &cancel).unwrap();
    assert_eq!(decoded_nv12.len(), 512 * 320 * 3 / 2);
    assert!(direct.starts_with(&[0xff, 0xd8]) && direct.ends_with(&[0xff, 0xd9]));
    let original = image::load_from_memory_with_format(&source, image::ImageFormat::Jpeg)
        .unwrap()
        .into_rgb8();
    let decoded = image::load_from_memory_with_format(&direct, image::ImageFormat::Jpeg)
        .unwrap()
        .into_rgb8();
    assert_eq!(decoded.dimensions(), original.dimensions());
    let total: u64 = decoded
        .as_raw()
        .iter()
        .zip(original.as_raw())
        .map(|(&a, &b)| u64::from(a.abs_diff(b)))
        .sum();
    let mae = total as f64 / decoded.as_raw().len() as f64;
    println!(
        "Intel direct JPEG transcode: {} -> {} bytes at Q88, RGB MAE vs Q95 source {mae:.3}",
        source.len(),
        direct.len()
    );
    assert!(mae <= 8.0, "direct JPEG transcode RGB MAE {mae}");
    assert_centers(&decoded, &reference, 8);

    // A failed native transcode must discard its exclusive session, never
    // return a half-initialized decoder/encoder pair to the shared idle pool.
    let sof = source
        .windows(2)
        .position(|bytes| bytes == [0xff, 0xc0])
        .unwrap();
    let mut progressive_header = source.clone();
    progressive_header[sof + 1] = 0xc2;
    assert!(
        jpeg_native::transcode_rgb8(&progressive_header, reference.dimensions(), 88, &cancel)
            .is_err()
    );
    let (again, again_nv12) =
        jpeg_native::transcode_rgb8(&source, reference.dimensions(), 88, &cancel).unwrap();
    assert_eq!(
        again, direct,
        "failed transcode changed the next JPEG output"
    );
    assert_eq!(again_nv12, decoded_nv12);
}

#[test]
#[ignore = "requires Intel JPEG, AV1 and HEVC 8/10-bit hardware; exercises cross-codec session reuse"]
fn intel_jpeg_sessions_alternate_with_video_codecs() {
    let start = Instant::now();
    let temporary = tempfile::tempdir().unwrap();
    let cancel = CancellationToken::default();
    let limits = SchedulerConfig::default();
    let mut checked = 0;
    for format in [ImageCodec::Av1, ImageCodec::Hevc] {
        for depth in [8, 10] {
            let reference = fixture(512, 320, checked);
            let jpeg = jpeg_roundtrip(&reference, 95);
            let options = EncodeOptions {
                format,
                depth,
                quality: 95,
                speed: Speed::Balanced,
                chroma: Chroma::Cs420,
                quantization: Quantization::Standard,
            };
            let path = temporary.path().join(format!("{format:?}-{depth}.image"));
            let packed = yuv::pack(&reference, depth, 1, &cancel).unwrap();
            Vendor::Intel
                .encode_yuv(&packed, reference.dimensions(), &path, options, &cancel)
                .unwrap();
            // The next JPEG decode follows video ENCODE_Close on the same pool.
            let after_video =
                jpeg_native::decode_rgb8(&jpeg, reference.dimensions(), 2, &cancel).unwrap();
            assert_centers(&after_video, &reference, 6);
            let layout = format.inspect(&path, &limits).unwrap();
            assert_eq!(layout.info.bits_per_channel, depth);
            let decoded = Vendor::Intel
                .decode_yuv(format, &path, &layout, &cancel)
                .unwrap();
            assert_eq!(decoded.len(), packed.len());
            let actual = yuv::unpack(
                &decoded,
                reference.dimensions(),
                depth,
                layout.matrix,
                layout.full_range,
                1,
                &cancel,
            )
            .unwrap();
            assert_centers(&actual, &reference, 8);
            // JPEG reinitialization must also work after video DECODE_Close.
            jpeg_roundtrip(&fixture(272, 256, checked + 1), 90);
            let replay = Vendor::Intel
                .decode_yuv(format, &path, &layout, &cancel)
                .unwrap();
            assert_eq!(
                replay, decoded,
                "JPEG work changed {format:?}/{depth} decode"
            );
            checked += 1;
        }
    }
    println!(
        "Intel session reuse: {checked} AV1/HEVC depth combinations with JPEG alternation, {:.2} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
}

#[test]
#[ignore = "requires Intel JPEG hardware; rejects a malformed native header then recovers"]
fn intel_jpeg_session_recovers_after_native_decode_failure() {
    let cancel = CancellationToken::default();
    let reference = fixture(272, 256, 0);
    let bytes = jpeg_roundtrip(&reference, 95);
    for _ in 0..2 {
        // SOI/EOI passes the seam's framing check, so this must reach the native
        // DecodeHeader call after acquiring a session, not fail in Rust first.
        let error = jpeg_native::decode_rgb8(
            &[0xff, 0xd8, 0xff, 0xd9],
            reference.dimensions(),
            2,
            &cancel,
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ProcessingFailed);
        assert!(error.to_string().contains("JPEG DecodeHeader"), "{error}");
        let recovered =
            jpeg_native::decode_rgb8(&bytes, reference.dimensions(), 2, &cancel).unwrap();
        assert_centers(&recovered, &reference, 6);
        jpeg_roundtrip(&fixture(288, 272, 1), 90);
    }
}

#[test]
#[ignore = "requires Intel JPEG hardware; exercises two concurrent exclusive session borrowers"]
fn intel_jpeg_session_pool_supports_two_workers() {
    let start = Instant::now();
    let barrier = Barrier::new(2);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..2)
            .map(|worker| {
                let barrier = &barrier;
                scope.spawn(move || {
                    // No barrier follows a fallible operation: a failed worker
                    // cannot leave the other worker blocked at a later barrier.
                    barrier.wait();
                    for round in 0..3 {
                        let width = if worker == 0 { 272 } else { 320 };
                        let height = if round % 2 == 0 { 256 } else { 288 };
                        let reference = fixture(width, height, worker + round);
                        jpeg_roundtrip(&reference, if round % 2 == 0 { 95 } else { 90 });
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
    });
    // Both workers have exited before the final reuse check or process cleanup.
    jpeg_roundtrip(&fixture(512, 320, 3), 95);
    println!(
        "Intel JPEG session pool: two workers x three encode/decode pairs, {:.2} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
}

#[test]
#[ignore = "requires Intel JPEG hardware; observes bounded idle-session ownership after concurrent workers exit"]
fn intel_jpeg_pool_retains_two_warm_sessions_then_releases_all() {
    unsafe extern "C" {
        fn imag2_vpl_idle_count() -> usize;
        fn imag2_vpl_release_idle();
    }
    // A dedicated single-test process starts empty. Release the previous idle
    // session explicitly so the count assertions do not depend on test order.
    unsafe {
        imag2_vpl_release_idle();
        assert_eq!(imag2_vpl_idle_count(), 0);
    }
    let cancel = CancellationToken::default();
    let reference = fixture(2048, 1152, 0);
    let encoded = jpeg_roundtrip(&reference, 90);
    assert_eq!(unsafe { imag2_vpl_idle_count() }, 1);

    let barrier = Barrier::new(2);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let barrier = &barrier;
                let bytes = &encoded;
                let cancel = &cancel;
                scope.spawn(move || {
                    barrier.wait();
                    let decoded = jpeg_native::decode_rgb8(bytes, (2048, 1152), 2, cancel).unwrap();
                    assert_eq!(decoded.dimensions(), (2048, 1152));
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
    });
    // The two large decodes overlap and each finishing worker returns its own
    // session. The bound keeps both reusable instead of replacing one slot.
    assert_eq!(unsafe { imag2_vpl_idle_count() }, 2);
    unsafe { imag2_vpl_release_idle() };
    assert_eq!(unsafe { imag2_vpl_idle_count() }, 0);

    // A subsequent request recreates one session, and another drain is idempotent.
    jpeg_roundtrip(&fixture(512, 320, 1), 90);
    assert_eq!(unsafe { imag2_vpl_idle_count() }, 1);
    unsafe { imag2_vpl_release_idle() };
    unsafe { imag2_vpl_release_idle() };
    assert_eq!(unsafe { imag2_vpl_idle_count() }, 0);
}
