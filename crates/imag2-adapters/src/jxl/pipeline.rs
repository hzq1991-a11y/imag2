//! Dedicated JXL routing with raw owned pixel handoff to the existing processors.
use super::*;
use imag2_core::{Operation, PngCompression};
use image::{DynamicImage, GenericImageView};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// One selected image, before any profile conversion or editing. Thumbnails
/// may reuse it but must not evict it while the visible rows are filling in.
pub(super) struct PreviewFrame {
    key: [u8; 32],
    decoded: Arc<pixels::DecodedPixels>,
}

fn unsupported(message: &str) -> Error {
    Error::coded(ErrorKind::UnsupportedFormat, message)
}
fn policy(message: &str) -> Error {
    Error::coded(ErrorKind::UnsupportedPolicy, message)
}

// Only the desktop's input-list workflow may use the approximate DC image.
// Keep ordered edits, native operations and selected previews on full pixels.
fn list_thumbnail(job: &ImageJob, maximum_edge: u32) -> bool {
    maximum_edge == 96
        && matches!(
            job.export.encoder,
            EncoderConfig::Png {
                compression: PngCompression::Fast
            }
        )
        && matches!(
            job.export.color,
            ColorPolicy::Unmanaged | ColorPolicy::ConvertSrgb
        )
        && matches!(
            job.operations.as_slice(),
            [Operation::Resize {
                width: 96,
                height: 96,
                fit: imag2_core::Fit::Inside,
                upscale: false,
            }]
        )
}

pub(super) fn is_jxl(bytes: &[u8]) -> bool {
    bytes.starts_with(JXL_CONTAINER_SIGNATURE) || bytes.starts_with(&[0xff, 0x0a])
}
pub(super) fn jxl_source(source: &Path) -> bool {
    source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jxl"))
        || read_signature(source).is_ok_and(|signature| is_jxl(&signature))
}

pub(super) fn check_pixel_job(job: &ImageJob) -> Result<()> {
    let from_jxl = jxl_source(&job.source);
    if !matches!(job.export.encoder, EncoderConfig::Jxl { .. }) && !from_jxl {
        return Err(unsupported(
            "JXL pixel adapter requires JXL input or a JXL pixel encoder",
        ));
    }
    if job.export.backend != BackendPreference::Auto {
        return Err(Error::coded(
            ErrorKind::BackendUnavailable,
            "JXL pixel workflows require backend=auto",
        ));
    }
    job.export.encoder.validate()?;
    if job.export.color == ColorPolicy::TagSrgb {
        return Err(policy(
            "tag_srgb is not supported for JPEG XL pixel workflows; choose convert_srgb or unmanaged",
        ));
    }
    if !matches!(
        job.export.encoder,
        EncoderConfig::Jxl { .. }
            | EncoderConfig::Jpeg { .. }
            | EncoderConfig::Jpegli { .. }
            | EncoderConfig::Png { .. }
            | EncoderConfig::WebpLossless
            | EncoderConfig::Tiff
            | EncoderConfig::Vips { .. }
    ) {
        return Err(unsupported(
            "JXL pixels require a JXL, JPEG, jpegli, PNG, WebP, TIFF or native libvips encoder",
        ));
    }
    if job.export.metadata != MetadataPolicy::Strip {
        return Err(policy(
            "ordinary JXL pixel workflows currently require metadata=strip; JXL box metadata transport is not accepted",
        ));
    }
    for operation in &job.operations {
        operation.validate()?;
        if from_jxl
            && let Operation::Vips { name, .. } = operation
            && imag2_core::vips::find(name).is_some_and(|spec| spec.kind == "load")
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedOperation,
                "a libvips loader cannot replace the JPEG XL decoder",
            ));
        }
    }
    if from_jxl {
        require_signature(&read_signature(&job.source)?, InputKind::Jxl)?;
    }
    Ok(())
}

impl JxlBackend {
    fn processor_job(&self, job: &ImageJob) -> Result<(&crate::VipsBackend, ImageJob)> {
        let backend = self.pixel_backend.as_ref().ok_or_else(|| {
            Error::coded(
                ErrorKind::BackendUnavailable,
                "JXL pixel workflows require libvips; install it and restart imag2",
            )
        })?;
        let mut processing = job.clone();
        // This descriptor selects existing pixel/color semantics only. No PNG
        // encoder runs when materializing native pixels for the JXL encoder.
        if matches!(processing.export.encoder, EncoderConfig::Jxl { .. }) {
            processing.export.encoder = EncoderConfig::Png {
                compression: PngCompression::Fast,
            };
        }
        processing.export.backend = BackendPreference::Vips;
        Ok((backend, processing))
    }

    pub(super) fn probe_pixel_job(
        &self,
        job: &ImageJob,
        limits: &SchedulerConfig,
    ) -> Result<ImageInfo> {
        check_pixel_job(job)?;
        let (backend, processing) = self.processor_job(job)?;
        if !jxl_source(&job.source) {
            return backend.probe_job(&processing, limits);
        }
        let info = self.probe(&job.source, limits)?;
        self.pixel_peak(&processing, &info, limits.max_pixels)?;
        Ok(info)
    }

    fn pixel_peak(&self, processing: &ImageJob, info: &ImageInfo, max_pixels: u64) -> Result<u64> {
        if let Some(backend) = &self.pixel_backend
            && crate::vips::extended(processing)
        {
            let peak = backend.native_peak(processing, info)?;
            if peak > max_pixels {
                return Err(Error::coded(
                    ErrorKind::BudgetExceeded,
                    "JXL pixel graph exceeds max_pixels",
                ));
            }
            return Ok(peak);
        }
        crate::raster::output_dimensions(
            info.width,
            info.height,
            &processing.operations,
            max_pixels,
        )
        .map(|(_, _, peak)| peak)
    }

    fn pixel_header(
        &self,
        job: &ImageJob,
        input: &[u8],
        limits: &SchedulerConfig,
    ) -> Result<(ImageInfo, Option<Vec<u8>>)> {
        let api = self.pixels()?;
        let (info, data) = api.inspect(input, limits)?;
        crate::icc::validate_color_channels(&data, info.channels - u8::from(info.has_alpha))?;
        if job.export.color == ColorPolicy::PreserveIcc && api.original_icc(input, limits)? != data
        {
            return Err(policy(
                "preserve_icc cannot retain the original JXL profile in the decoder's actual output color space; select convert_srgb or unmanaged",
            ));
        }
        Ok((
            info,
            if job.export.color == ColorPolicy::Unmanaged {
                None
            } else {
                Some(data)
            },
        ))
    }

    pub(super) fn pixel_supports(&self, job: &ImageJob, limits: &SchedulerConfig) -> Result<()> {
        check_pixel_job(job)?;
        let (backend, processing) = self.processor_job(job)?;
        if jxl_source(&job.source) {
            let input = read_bounded(
                &job.source,
                limits.max_input_bytes,
                &CancellationToken::default(),
            )?;
            let (info, profile) = self.pixel_header(job, &input, limits)?;
            self.pixel_peak(&processing, &info, limits.max_pixels)?;
            backend.supports_pixels(&processing, &info, profile.as_deref())
        } else {
            backend.supports(&processing)
        }
    }

    pub(super) fn pixel_estimate(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        check_pixel_job(job)?;
        let (backend, processing) = self.processor_job(job)?;
        let peak = self.pixel_peak(&processing, info, u64::MAX)?;
        let native = if crate::vips::extended(&processing) {
            backend.native_estimate(&processing, info)?
        } else {
            0
        };
        let input = std::fs::metadata(&job.source).map_err(source_error)?.len();
        // Phases run sequentially; decoder contexts and input bytes are released
        // before pixel processing. Encoding reserves more coefficient workspace.
        // Calibrated against 2048×1152 and 5120×2880 lossless round trips, whose
        // peak RSS was 448 MB and 1.63 GB: about 104 bytes per output pixel plus
        // 192 MiB of fixed runtime state.
        let (per_pixel, fixed_extra) = match job.export.encoder {
            EncoderConfig::Jxl { .. } => (104, 0),
            EncoderConfig::Jpegli { .. } => (56, 32 * MIB),
            _ => (48, 0),
        };
        peak.checked_mul(per_pixel)
            .and_then(|size| {
                input
                    .checked_mul(4)
                    .and_then(|input| size.checked_add(input))
            })
            .and_then(|size| size.checked_add(192 * MIB + fixed_extra))
            .and_then(|size| {
                size.checked_add(if job.export.color == ColorPolicy::Unmanaged {
                    0
                } else {
                    64 * MIB
                })
            })
            .map(|bytes| bytes.max(native))
            .ok_or_else(|| {
                Error::coded(
                    ErrorKind::BudgetExceeded,
                    "JXL pixel memory estimate overflow",
                )
            })
    }

    pub(crate) fn decode_for_processing(
        &self,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, Option<Vec<u8>>)> {
        let input = read_bounded(&job.source, limits.max_input_bytes, cancel)?;
        // Hardware encoding needs tight RGB8. Keep the previous resampling
        // layout for workflows with pixel operations.
        let decoded =
            self.pixels()?
                .decode_layout(&input, limits, cancel, job.operations.is_empty())?;
        let profile = (job.export.color != ColorPolicy::Unmanaged).then_some(decoded.icc);
        Ok((decoded.image, profile))
    }

    pub(super) fn execute_pixels(
        &self,
        job: &ImageJob,
        output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        limits.validate()?;
        cancel.check()?;
        self.pixel_supports(job, limits)?;
        let info = self.probe_job(job, limits)?;
        let estimate = self.pixel_estimate(job, &info)?;
        if estimate > limits.memory_budget_mb.saturating_mul(MIB) {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                format!("JXL pixel memory estimate {estimate} exceeds the admission budget"),
            ));
        }
        let (backend, processing) = self.processor_job(job)?;
        let result = if jxl_source(&job.source) {
            let input = read_bounded(&job.source, limits.max_input_bytes, cancel)?;
            let decoded = self.pixels()?.decode(&input, limits, cancel)?;
            let profile = if job.export.color == ColorPolicy::Unmanaged {
                None
            } else {
                Some(decoded.icc)
            };
            drop(input);
            if !matches!(job.export.encoder, EncoderConfig::Jxl { .. }) {
                return backend
                    .execute_pixels(decoded.image, profile, &processing, output, limits, cancel)
                    .map(|mut verified| {
                        verified.method = format!(
                            "libjxl decoded pixels; direct memory handoff; {}",
                            verified.method
                        );
                        verified
                    });
            }
            backend.process_pixels(decoded.image, profile, &processing, limits, cancel)?
        } else {
            backend.process_file_pixels(&processing, limits, cancel)?
        };
        self.encode_pixels(job, output, limits, cancel, result.0, result.1)
    }

    fn preview_decode(
        &self,
        input: &[u8],
        limits: &SchedulerConfig,
        maximum_edge: u32,
        compact: bool,
        thumbnail: bool,
        cancel: &CancellationToken,
    ) -> Result<Arc<pixels::DecodedPixels>> {
        // With no selected frame to reuse there is no reason to hash the
        // entire compressed file. A list row never populates this slot.
        if thumbnail
            && self
                .preview_frame
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_none()
        {
            return self
                .pixels()?
                .decode_thumbnail(input, limits, cancel)
                .map(Arc::new);
        }
        // Match compressed content, layout and all decode limits. A refresh
        // after an external edit with unchanged size/mtime must see new bytes.
        let mut hash = Sha256::new();
        hash.update([u8::from(compact)]);
        hash.update(serde_json::to_vec(limits)?);
        hash.update(input);
        let key: [u8; 32] = hash.finalize().into();
        cancel.check()?;
        let selected = maximum_edge > 96;
        {
            let mut slot = self.preview_frame.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(frame) = slot.as_ref().filter(|f| f.key == key) {
                return Ok(Arc::clone(&frame.decoded));
            }
            if selected {
                *slot = None;
            }
        }
        // A list row can reuse the full selected frame above, but a DC
        // thumbnail must never enter the full-resolution frame cache.
        if thumbnail {
            return self
                .pixels()?
                .decode_thumbnail(input, limits, cancel)
                .map(Arc::new);
        }
        let decoded = Arc::new(
            self.pixels()?
                .decode_layout(input, limits, cancel, compact)?,
        );
        cancel.check()?;
        let bytes = decoded
            .image
            .as_bytes()
            .len()
            .saturating_add(decoded.icc.len());
        if selected && bytes as u64 <= (limits.memory_budget_mb * MIB / 8).min(96 * MIB) {
            *self.preview_frame.lock().unwrap_or_else(|p| p.into_inner()) = Some(PreviewFrame {
                key,
                decoded: Arc::clone(&decoded),
            });
        }
        Ok(decoded)
    }

    /// Decode/process straight to display pixels. No JXL/PNG container is
    /// encoded and no output verification is attempted.
    pub(super) fn preview_display(
        &self,
        job: &ImageJob,
        maximum_edge: u32,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<imag2_core::PreviewPixels> {
        limits.validate()?;
        cancel.check()?;
        check_pixel_job(job)?;
        let mut display_job = crate::preview::display_job(job, maximum_edge);
        // Display never writes the target container. Do not resolve the lazy
        // jpegli bridge (or require it to be installed) for a JPEG preview.
        if matches!(display_job.export.encoder, EncoderConfig::Jpegli { .. }) {
            display_job.export.encoder = EncoderConfig::Png {
                compression: PngCompression::Fast,
            };
        }
        let (backend, display) = self.processor_job(&display_job)?;
        if !jxl_source(&job.source) {
            return backend.preview_pixels(&display, maximum_edge, limits, cancel);
        }
        let input = read_bounded(&job.source, limits.max_input_bytes, cancel)?;
        // Native actions may address bands by index. Preserve their layout.
        let decoded = self.preview_decode(
            &input,
            limits,
            maximum_edge,
            !display.native_vips(),
            list_thumbnail(job, maximum_edge),
            cancel,
        )?;
        drop(input);
        let profile = (job.export.color != ColorPolicy::Unmanaged).then(|| decoded.icc.clone());
        let (image, profile) =
            backend.process_pixels(&decoded.image, profile, &display, limits, cancel)?;
        backend.finish_display(job, (image, profile), maximum_edge, limits, cancel)
    }

    /// Validate the software encoder independently of the source decoder.
    pub(crate) fn check_pixel_encode(&self, job: &ImageJob) -> Result<()> {
        job.export.encoder.validate()?;
        if !matches!(job.export.encoder, EncoderConfig::Jxl { .. }) {
            return Err(unsupported("expected the ordinary JXL pixel encoder"));
        }
        if job.export.metadata != MetadataPolicy::Strip || job.export.color == ColorPolicy::TagSrgb
        {
            return Err(policy(
                "JXL pixel encoding requires metadata=strip and does not support tag_srgb",
            ));
        }
        self.probe_pixel_api()
    }

    pub(crate) fn encode_memory(peak: u64) -> u64 {
        peak.saturating_mul(104).saturating_add(192 * MIB)
    }

    pub(crate) fn encode_pixels(
        &self,
        job: &ImageJob,
        output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
        image: DynamicImage,
        profile: Option<Vec<u8>>,
    ) -> Result<Verification> {
        self.check_pixel_encode(job)?;
        cancel.check()?;
        let EncoderConfig::Jxl {
            quality,
            lossless,
            effort,
        } = job.export.encoder
        else {
            return Err(unsupported("expected the ordinary JXL pixel encoder"));
        };
        let dimensions = image.dimensions();
        let rgba = image.into_rgba8();
        let cap = output_limit(limits)?;
        let encoded = self.pixels()?.encode(
            &rgba,
            profile.as_deref(),
            quality,
            lossless,
            effort,
            cap,
            limits.backend_threads,
            cancel,
        )?;
        write_output(output, &encoded, cancel)?;
        drop(encoded);
        let mut output_limits = limits.clone();
        output_limits.max_input_bytes = cap as u64;
        let written = read_bounded(output, cap as u64, cancel).map_err(verification_error)?;
        let actual = self
            .pixels()?
            .decode(&written, &output_limits, cancel)
            .map_err(verification_error)?;
        if actual.image.dimensions() != dimensions {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "JXL decoded dimensions differ from processed pixels",
            ));
        }
        if let Some(profile) = &profile
            && actual.icc != *profile
        {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "JXL data ICC differs from the processed pixel profile",
            ));
        }
        let actual_rgba = actual.image.into_rgba8();
        if lossless && actual_rgba != rgba {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "lossless JXL decoded RGBA pixels (including invisible RGB) differ",
            ));
        }
        if !lossless
            && actual_rgba
                .pixels()
                .zip(rgba.pixels())
                .any(|(actual, expected)| actual[3] != expected[3])
        {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "lossy JXL did not preserve the alpha samples losslessly",
            ));
        }
        cancel.check()?;
        Ok(Verification {
            width: Some(dimensions.0),
            height: Some(dimensions.1),
            method: format!(
                "libjxl ordinary pixel encoding; direct memory handoff; independent temporary JXL full decode; {}; alpha samples identical; {}; metadata strip: no source boxes copied",
                if lossless {
                    "all RGBA samples identical including invisible RGB"
                } else {
                    "lossy dimensions checked"
                },
                if profile.is_some() {
                    "actual data ICC bytes match"
                } else {
                    "sRGB color encoding; source ICC not preserved"
                }
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_input_thumbnail_resize_can_use_dc() {
        let mut job = ImageJob {
            source: "test.jxl".into(),
            operations: vec![Operation::Resize {
                width: 96,
                height: 96,
                fit: imag2_core::Fit::Inside,
                upscale: false,
            }],
            export: imag2_core::ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                backend: BackendPreference::Auto,
                naming: "{stem}_{branch}.{ext}".into(),
            },
        };
        assert!(list_thumbnail(&job, 96));
        assert!(!list_thumbnail(&job, 1024));
        job.export.color = ColorPolicy::PreserveIcc;
        assert!(!list_thumbnail(&job, 96));
        job.export.color = ColorPolicy::ConvertSrgb;
        assert!(list_thumbnail(&job, 96));
        job.operations.push(Operation::Rotate { degrees: 90 });
        assert!(!list_thumbnail(&job, 96));
        job.operations.clear();
        assert!(!list_thumbnail(&job, 96));
    }
}
