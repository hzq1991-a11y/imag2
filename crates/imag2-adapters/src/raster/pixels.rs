//! Direct owned pixels shared with the dedicated JXL adapter. No intermediate codec.
use super::*;

impl RasterBackend {
    pub(crate) fn supports_pixels(
        &self,
        job: &ImageJob,
        info: &ImageInfo,
        profile: Option<&[u8]>,
    ) -> Result<()> {
        self.validate_export(job)?;
        if job.export.metadata != MetadataPolicy::Strip {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "decoded pixel handoff currently requires metadata=strip",
            ));
        }
        if info.bits_per_channel != 8 || info.frames != 1 || !(1..=4).contains(&info.channels) {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "raster pixel handoff requires one 8-bit RGB/gray frame",
            ));
        }
        if job.export.color == ColorPolicy::PreserveIcc
            && let Some(profile) = profile
        {
            crate::icc::validate_color_channels(profile, info.channels - u8::from(info.has_alpha))?;
            if job
                .operations
                .iter()
                .any(|op| matches!(op, Operation::Grayscale))
            {
                return Err(Error::coded(
                    ErrorKind::UnsupportedPolicy,
                    "preserve_icc cannot retain the source profile through a grayscale operation",
                ));
            }
            // Raster encoders expand gray to RGB(A), matching the file path.
            crate::icc::validate_color_channels(profile, 3)?;
        }
        if job.export.color == ColorPolicy::TagSrgb && profile.is_some() {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "tag_srgb requires untagged input; use preserve_icc or convert_srgb for an embedded profile",
            ));
        }
        Ok(())
    }

    pub(crate) fn process_pixels(
        &self,
        image: DynamicImage,
        profile: Option<Vec<u8>>,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, Option<Vec<u8>>)> {
        limits.validate()?;
        cancel.check()?;
        let color = image.color();
        let info = ImageInfo {
            width: image.width(),
            height: image.height(),
            channels: color.channel_count(),
            bits_per_channel: (color.bits_per_pixel() / u16::from(color.channel_count())) as u8,
            frames: 1,
            format: "decoded pixels".into(),
            has_alpha: color.has_alpha(),
        };
        self.supports_pixels(job, &info, profile.as_deref())?;
        if self.estimate_memory(job, &info)? > limits.memory_budget_mb.saturating_mul(1024 * 1024) {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "raster pixel handoff exceeds the memory admission budget",
            ));
        }
        let profile = match job.export.color {
            ColorPolicy::PreserveIcc => profile,
            ColorPolicy::TagSrgb => {
                if profile.is_some() {
                    return Err(Error::coded(
                        ErrorKind::UnsupportedPolicy,
                        "tag_srgb requires untagged input; use preserve_icc or convert_srgb for an embedded profile",
                    ));
                }
                Some(crate::icc::SRGB_PROFILE.to_vec())
            }
            _ => None,
        };
        Ok((
            apply_operations(image, &job.operations, limits, cancel)?,
            profile,
        ))
    }

    pub(crate) fn process_file_pixels(
        &self,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, Option<Vec<u8>>)> {
        self.validate_job(job)?;
        let info = self.probe(&job.source, limits)?;
        let profile = preserved_profile(job, limits)?;
        self.supports_pixels(job, &info, profile.as_deref())?;
        if self.estimate_memory(job, &info)? > limits.memory_budget_mb.saturating_mul(1024 * 1024) {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "raster pixel handoff exceeds the memory admission budget",
            ));
        }
        self.process_pixels(load(&job.source, limits)?, profile, job, limits, cancel)
    }
}
