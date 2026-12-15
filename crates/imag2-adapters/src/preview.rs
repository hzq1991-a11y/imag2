//! Shared direct-display finishing: one final inside-fit resize, no encoding.
use imag2_core::*;
use image::{DynamicImage, GenericImageView};

/// Append the display fit to the workflow so native graphs resize before any
/// full-resolution materialization. The final `finish` call then sees an
/// already-small image and only converts it to RGBA8.
pub(crate) fn display_job(job: &ImageJob, maximum_edge: u32) -> ImageJob {
    let mut display = job.clone();
    display.operations.push(Operation::Resize {
        width: maximum_edge,
        height: maximum_edge,
        fit: Fit::Inside,
        upscale: false,
    });
    display
}

/// Finish a processed image for on-screen display. Callers must already have
/// applied the workflow's own operations in order; this only appends the
/// display-size fit and converts straight-alpha pixels to RGBA8.
pub(crate) fn finish(
    image: DynamicImage,
    profile: Option<Vec<u8>>,
    maximum_edge: u32,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<PreviewPixels> {
    cancel.check()?;
    if maximum_edge == 0 {
        return Err(Error::Invalid("preview edge must be nonzero".into()));
    }
    // A leftover profile means preserve_icc reached a display-only path. The
    // screen is sRGB, so silently ignoring a non-identity profile would show
    // wrong colors. The application rewrites preserve_icc to convert_srgb
    // before selecting a backend; direct callers must do the same.
    if profile.is_some() {
        return Err(Error::coded(
            ErrorKind::UnsupportedPolicy,
            "direct display previews require convert_srgb or unmanaged; preserve_icc needs an explicit display conversion",
        ));
    }
    // All producers append display_job before materialization. Validate the
    // returned frame without cloning it or running a second processing graph.
    let (width, height) = image.dimensions();
    if u64::from(width) * u64::from(height) > limits.max_pixels {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "preview exceeds max_pixels",
        ));
    }
    cancel.check()?;
    if width == 0 || height == 0 || width.max(height) > maximum_edge {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "display preview has invalid dimensions",
        ));
    }
    let rgba = image.into_rgba8();
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4));
    if expected != Some(rgba.as_raw().len()) {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "display preview RGBA length differs from its dimensions",
        ));
    }
    Ok(PreviewPixels {
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RasterBackend, raster::apply_operations};
    use image::{ImageBuffer, Rgba};
    use std::path::Path;

    fn job(source: &Path, operations: Vec<Operation>, color: ColorPolicy) -> ImageJob {
        ImageJob {
            source: source.into(),
            operations,
            export: ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                metadata: MetadataPolicy::Strip,
                color,
                backend: BackendPreference::Raster,
                naming: "unused.{ext}".into(),
            },
        }
    }

    #[test]
    fn display_fit_runs_after_the_workflow_and_never_upscales() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.png");
        let original =
            ImageBuffer::from_fn(8, 6, |x, y| Rgba([x as u8 * 20, y as u8 * 30, 90, 255]));
        original.save(&source).unwrap();
        let crop = Operation::Crop {
            x: 2,
            y: 1,
            width: 6,
            height: 5,
        };
        let cropped = job(&source, vec![crop.clone()], ColorPolicy::Unmanaged);
        let preview = RasterBackend
            .preview_pixels(
                &cropped,
                4,
                &SchedulerConfig::default(),
                &CancellationToken::default(),
            )
            .unwrap();
        assert_eq!((preview.width, preview.height), (4, 3));
        let oracle = apply_operations(
            image::open(&source).unwrap(),
            &[
                crop,
                Operation::Resize {
                    width: 4,
                    height: 4,
                    fit: Fit::Inside,
                    upscale: false,
                },
            ],
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap()
        .into_rgba8();
        assert_eq!(preview.rgba, oracle.into_raw());
        assert_eq!(
            std::fs::read_dir(directory.path()).unwrap().count(),
            1,
            "direct preview must not create an encoded output"
        );

        let already_small = RasterBackend
            .preview_pixels(
                &job(&source, vec![], ColorPolicy::Unmanaged),
                64,
                &SchedulerConfig::default(),
                &CancellationToken::default(),
            )
            .unwrap();
        assert_eq!((already_small.width, already_small.height), (8, 6));
    }

    #[test]
    fn an_unconverted_source_profile_is_refused_instead_of_shown_as_srgb() {
        let image =
            image::DynamicImage::ImageRgba8(ImageBuffer::from_pixel(2, 2, Rgba([1, 2, 3, 255])));
        let error = finish(
            image,
            Some(vec![0; 128]),
            2,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedPolicy);
        let cancelled = CancellationToken::default();
        cancelled.cancel();
        let error = finish(
            image::DynamicImage::ImageRgba8(ImageBuffer::from_pixel(2, 2, Rgba([1, 2, 3, 255]))),
            None,
            2,
            &SchedulerConfig::default(),
            &cancelled,
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
    }
}
