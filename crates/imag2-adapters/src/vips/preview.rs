//! Reduced decoding is confined to small, unedited display requests.
use super::*;

pub(super) fn thumbnail(job: &ImageJob, edge: u32) -> bool {
    // The desktop thumbnail branch requests the same fit as the display sink.
    // Never move a resize across edits or a PreserveIcc display conversion.
    (1..=256).contains(&edge)
        && job.export.color != ColorPolicy::PreserveIcc
        && matches!(
            job.operations.as_slice(),
            [Operation::Resize { width, height, fit: Fit::Inside, upscale: false }]
                if *width == edge && *height == edge
        )
}

fn decode_shrink(source: u32, target: u32) -> u32 {
    // Keep at least 2x oversampling for the final native Lanczos resize.
    match source / target {
        16.. => 8,
        8.. => 4,
        4.. => 2,
        _ => 1,
    }
}

impl VipsBackend {
    pub(super) fn thumbnail_source<'a>(
        &'a self,
        oriented: Image<'a>,
        info: &ImageInfo,
        job: &mut ImageJob,
        (width, height): (u32, u32),
        tagged: bool,
    ) -> Result<Image<'a>> {
        // Untagged sRGB U8 is already in display space. The ordinary checks
        // have still required ICC support and parsed the source profile.
        if !tagged
            && job.export.color == ColorPolicy::ConvertSrgb
            && unsafe { (self.api.get_interpretation)(oriented.raw()) } == SRGB
        {
            job.export.color = ColorPolicy::Unmanaged;
        }
        let shrink = decode_shrink(info.width.max(info.height), width.max(height));
        // Let the normal premultiplied graph handle transparent boundaries.
        if !matches!(info.format.as_str(), "jpeg" | "webp")
            || info.has_alpha
            || shrink == 1
            || info.width.min(info.height) < shrink
        {
            return Ok(oriented);
        }

        let filename = path_cstring(&job.source)?;
        let mut raw = ptr::null_mut();
        self.api.clear_error();
        // SAFETY: both loaders take a filename and image out pointer. WebP
        // scale is a C double, JPEG shrink and both fail_on values are C int.
        let status = unsafe {
            if info.format == "webp" {
                (self.api.webpload)(
                    filename.as_ptr(),
                    &mut raw,
                    c"scale".as_ptr(),
                    1.0 / f64::from(shrink),
                    c"fail_on".as_ptr(),
                    2 as c_int,
                    END,
                )
            } else {
                (self.api.jpegload)(
                    filename.as_ptr(),
                    &mut raw,
                    c"shrink".as_ptr(),
                    shrink as c_int,
                    c"fail_on".as_ptr(),
                    2 as c_int,
                    END,
                )
            }
        };
        let reduced = self
            .api
            .output(status, raw, "read reduced thumbnail")
            .map_err(source_error)?;
        let header = reduced.info(&info.format)?;
        self.check_source(&reduced, &header)?;
        let reduced = self.orient(&reduced)?;
        let (w, h) = reduced.dimensions()?;
        if header.channels != info.channels
            || header.has_alpha != info.has_alpha
            || !(info.width / shrink..=info.width.div_ceil(shrink)).contains(&w)
            || !(info.height / shrink..=info.height.div_ceil(shrink)).contains(&h)
        {
            return Err(Error::coded(
                ErrorKind::SourceChanged,
                "image layout changed during thumbnail decode",
            ));
        }
        // Loaders round each axis independently. Fitting that rounded aspect
        // ratio can be a pixel off, so use the original oriented plan exactly.
        job.operations = vec![Operation::Resize {
            width,
            height,
            fit: Fit::Exact,
            upscale: false,
        }];
        Ok(reduced)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::{BackendPreference, ExportSpec};
    use image::{ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage, codecs::jpeg::JpegEncoder};

    fn request(path: &Path) -> ImageJob {
        ImageJob {
            source: path.into(),
            operations: vec![Operation::Resize {
                width: 96,
                height: 96,
                fit: Fit::Inside,
                upscale: false,
            }],
            export: ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                color: ColorPolicy::ConvertSrgb,
                metadata: MetadataPolicy::Strip,
                backend: BackendPreference::Auto,
                naming: "{stem}.{ext}".into(),
            },
        }
    }

    #[test]
    fn only_matching_thumbnail_fits_allow_reduced_decode() {
        let mut job = request(Path::new("source.jpg"));
        assert!(thumbnail(&job, 96));
        assert!(!thumbnail(&job, 80));
        job.export.color = ColorPolicy::PreserveIcc;
        assert!(!thumbnail(&job, 96));
        job.export.color = ColorPolicy::Unmanaged;
        assert!(thumbnail(&job, 96));
        job.operations.push(Operation::Rotate { degrees: 90 });
        assert!(!thumbnail(&job, 96));
        assert_eq!(
            [383, 384, 768, 1536, 4096].map(|n| decode_shrink(n, 96)),
            [1, 2, 4, 8, 8]
        );
    }

    #[test]
    #[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
    fn reduced_jpeg_keeps_original_admission_orientation_and_display_color() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("p3.jpg");
        let encoder = JpegEncoder::new_with_quality(File::create(&path).unwrap(), 95);
        check_rotated_profile(&path, encoder);
    }

    #[test]
    #[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
    fn reduced_webp_keeps_original_admission_orientation_and_display_color() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("奇数尺寸.webp");
        let encoder = image::codecs::webp::WebPEncoder::new_lossless(File::create(&path).unwrap());
        check_rotated_profile(&path, encoder);
    }

    #[test]
    #[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
    fn rotated_png_uses_random_access_and_keeps_display_color() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("旋转.png");
        let encoder = image::codecs::png::PngEncoder::new(File::create(&path).unwrap());
        check_rotated_profile(&path, encoder);
    }

    fn check_rotated_profile(path: &Path, mut encoder: impl ImageEncoder) {
        let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
        encoder
            .set_icc_profile(include_bytes!("../../tests/fixtures/icc/DisplayP3.icc").to_vec())
            .unwrap();
        encoder
            .set_exif_metadata(
                b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
            )
            .unwrap();
        // 1601x811 -> 96x49. Fitting libvips 8.19's 200x101 would give 96x48.
        let pixels = RgbImage::from_fn(1601, 811, |x, y| Rgb([(x / 8) as u8, (y / 4) as u8, 152]));
        encoder
            .write_image(&pixels, 1601, 811, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut job = request(path);
        let cancel = CancellationToken::default();
        let limits = SchedulerConfig::default();
        let actual = backend.preview_pixels(&job, 96, &limits, &cancel).unwrap();
        assert_eq!((actual.width, actual.height), (49, 96));
        let (reference, _) = backend.process_file_pixels(&job, &limits, &cancel).unwrap();
        let reference = reference.into_rgba8();
        assert_eq!(reference.dimensions(), (49, 96));
        let sum = actual
            .rgba
            .iter()
            .zip(reference.as_raw())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum::<u64>();
        if path.extension().unwrap() == "png" {
            assert_eq!(sum, 0);
        }
        assert!(
            sum < 2 * actual.rgba.len() as u64,
            "thumbnail error sum {sum}"
        );
        for budget in [
            SchedulerConfig {
                max_pixels: 1601 * 811 - 1,
                ..limits.clone()
            },
            SchedulerConfig {
                memory_budget_mb: 120,
                ..limits.clone()
            },
            SchedulerConfig {
                max_input_bytes: 64,
                ..limits.clone()
            },
        ] {
            assert_eq!(
                backend
                    .preview_pixels(&job, 96, &budget, &cancel)
                    .unwrap_err()
                    .kind(),
                ErrorKind::BudgetExceeded
            );
        }
        job.export.color = ColorPolicy::Unmanaged;
        let unmanaged = backend.preview_pixels(&job, 96, &limits, &cancel).unwrap();
        assert_ne!(actual.rgba, unmanaged.rgba);
        cancel.cancel();
        assert_eq!(
            backend
                .preview_pixels(&job, 96, &limits, &cancel)
                .unwrap_err()
                .kind(),
            ErrorKind::Cancelled
        );
    }

    #[test]
    #[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
    fn untagged_srgb_thumbnail_matches_original_alpha_resampling() {
        let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let pixels = RgbaImage::from_fn(512, 153, |x, y| {
            Rgba([
                x as u8,
                y as u8,
                247,
                [0, 1, 127, 255][((x + y) % 4) as usize],
            ])
        });
        let cancel = CancellationToken::default();
        let limits = SchedulerConfig::default();
        for name in ["alpha.png", "alpha.webp"] {
            let path = directory.path().join(name);
            pixels.save(&path).unwrap();
            let job = request(&path);
            let actual = backend.preview_pixels(&job, 96, &limits, &cancel).unwrap();
            let (expected, _) = backend.process_file_pixels(&job, &limits, &cancel).unwrap();
            assert_eq!((actual.width, actual.height), (96, 29));
            assert_eq!(actual.rgba, expected.into_rgba8().into_raw());
        }
    }
}
