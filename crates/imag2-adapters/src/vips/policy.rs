//! Verified attachments travel beside the graph. Native operations may replace
//! the source image and its fields, so never copy arbitrary metadata from them.
use super::*;
use crate::metadata::Metadata;

#[derive(Default)]
pub(super) struct Attachments {
    pub metadata: Metadata,
    pub profile: Option<Vec<u8>>,
    pub had_profile: bool,
    pub staging: Option<tempfile::TempDir>,
}

fn unsupported(detail: impl Into<String>) -> Error {
    Error::coded(ErrorKind::UnsupportedPolicy, detail)
}

pub(super) fn active(job: &ImageJob) -> bool {
    job.export.metadata != MetadataPolicy::Strip || job.export.color != ColorPolicy::Unmanaged
}

pub(super) fn reserve(job: &ImageJob) -> u64 {
    u64::from(job.export.color != ColorPolicy::Unmanaged) * crate::icc::MAX_PROFILE_BYTES * 4
        + u64::from(job.export.metadata != MetadataPolicy::Strip)
            * crate::metadata::MAX_METADATA_BYTES
            * 8
}

pub(super) fn check_options(job: &ImageJob) -> Result<()> {
    if native::auto_dng(job)
        && (job.export.metadata != MetadataPolicy::Strip
            || job.export.color == ColorPolicy::PreserveIcc)
    {
        return Err(unsupported(
            "DNG development requires metadata=strip and color=unmanaged, tag_srgb or convert_srgb",
        ));
    }
    if native::develops_dng(job)
        && job.export.color == ColorPolicy::TagSrgb
        && job.export.metadata != MetadataPolicy::Strip
    {
        return Err(unsupported(
            "tag_srgb DNG development requires metadata=strip",
        ));
    }
    if !active(job) {
        return Ok(());
    }
    let dng_tag = native::develops_dng(job)
        && !native::auto_dng(job)
        && job.export.color == ColorPolicy::TagSrgb
        && job.export.metadata == MetadataPolicy::Strip;
    if let EncoderConfig::Vips { name, args } = &job.export.encoder {
        if !imag2_core::vips::policy_saver(name) {
            return Err(unsupported(format!(
                "{name} requires metadata=strip and color=unmanaged; use JPEG, PNG, WebP or classic TIFF for verified policies"
            )));
        }
        if name == "tiffsave"
            && ["pyramid", "subifd", "bigtiff", "properties"]
                .iter()
                .any(|key| {
                    args.get(*key)
                        .is_some_and(|v| matches!(v.as_str(), "true" | "1"))
                })
        {
            return Err(unsupported(
                "metadata and ICC require single-image classic TIFF without properties XML",
            ));
        }
    }
    for op in &job.operations {
        let Operation::Vips { name, args } = op else {
            continue;
        };
        if imag2_core::vips::find(name).is_some_and(|s| s.kind == "load") {
            let dng_loader = dng_tag && name == "dcrawload";
            let main_loader = matches!(
                name.as_str(),
                "jpegload" | "pngload" | "webpload" | "tiffload"
            ) && !args.get("page").is_some_and(|s| s != "0")
                && !args.get("subifd").is_some_and(|s| s != "-1");
            if !dng_loader && !main_loader {
                return Err(unsupported(
                    "verified file policies require the main JPEG, PNG, WebP or TIFF image",
                ));
            }
        } else if job.export.color != ColorPolicy::Unmanaged
            && !(dng_tag && matches!(name.as_str(), "CICP2scRGB" | "scRGB2sRGB"))
            && !matches!(
                name.as_str(),
                "autorot"
                    | "rot"
                    | "rot45"
                    | "rotate"
                    | "flip"
                    | "smartcrop"
                    | "extract_area"
                    | "embed"
                    | "flatten"
                    | "extract_band"
                    | "gravity"
                    | "replicate"
                    | "wrap"
                    | "zoom"
                    | "resize"
                    | "shrink"
                    | "shrinkh"
                    | "shrinkv"
                    | "reduce"
                    | "reduceh"
                    | "reducev"
                    | "affine"
                    | "similarity"
                    | "invert"
                    | "gamma"
                    | "linear"
                    | "gaussblur"
                    | "rank"
                    | "conv"
                    | "convsep"
                    | "convf"
                    | "convi"
                    | "conva"
                    | "convasep"
                    | "hist_equal"
                    | "hist_local"
            )
        {
            return Err(unsupported(format!(
                "{name} is not verified to retain the working color space; choose color=unmanaged"
            )));
        }
    }
    Ok(())
}

impl Attachments {
    pub fn from_profile(profile: Option<Vec<u8>>) -> Self {
        Self {
            had_profile: profile.is_some(),
            profile,
            ..Self::default()
        }
    }
    pub fn read(job: &ImageJob, loader: &str, limits: &SchedulerConfig) -> Result<Self> {
        if !active(job) || native::auto_dng(job) {
            return Ok(Self::default());
        }
        if job.export.color == ColorPolicy::TagSrgb && native::develops_dng(job) {
            return Ok(Self::default());
        }
        if !matches!(loader, "jpegload" | "pngload" | "webpload" | "tiffload") {
            return Err(unsupported(format!(
                "{loader} requires metadata=strip and color=unmanaged"
            )));
        }
        let metadata = crate::metadata::prepare(job, limits)?;
        let profile = if job.export.color != ColorPolicy::Unmanaged {
            crate::icc::read_profile(&job.source, limits)?
        } else {
            None
        };
        if job.export.color == ColorPolicy::TagSrgb && profile.is_some() {
            return Err(unsupported(
                "tag_srgb requires untagged input; use preserve_icc or convert_srgb for an embedded profile",
            ));
        }
        Ok(Self {
            metadata,
            ..Self::from_profile(profile)
        })
    }
}

impl VipsBackend {
    pub(super) fn check_native_input(
        &self,
        job: &ImageJob,
        image: &Image<'_>,
        info: &ImageInfo,
        attachments: &Attachments,
    ) -> Result<()> {
        if !active(job) {
            return Ok(());
        }
        if info.frames != 1 || image.integer(c"n-subifds")?.unwrap_or(0) != 0 {
            return Err(unsupported(
                "metadata and ICC require a single image without sub-IFDs",
            ));
        }
        if let Some(orientation) = attachments.metadata.orientation {
            let rotated = matches!(job.operations.first(), Some(Operation::Vips { args, .. }) if args.get("autorotate").is_some_and(|s| matches!(s.as_str(), "true" | "1")));
            if image.integer(c"orientation")?.unwrap_or(1)
                != if rotated { 1 } else { orientation.into() }
            {
                return Err(unsupported("decoder and source EXIF orientation disagree"));
            }
        }
        if job.export.color != ColorPolicy::Unmanaged {
            check_layout(image)?;
            self.check_profile_policy(job, info, attachments.profile.as_deref(), Some(image))?;
        }
        Ok(())
    }

    pub(super) fn start_color<'a>(
        &'a self,
        mut image: Image<'a>,
        profile: Option<Vec<u8>>,
        color: ColorPolicy,
    ) -> Result<(Image<'a>, Option<Vec<u8>>)> {
        if color == ColorPolicy::TagSrgb {
            if profile.is_some() {
                return Err(unsupported(
                    "tag_srgb requires untagged input; use preserve_icc or convert_srgb for an embedded profile",
                ));
            }
            return Ok((image, Some(crate::icc::SRGB_PROFILE.to_vec())));
        }
        if let Some(bytes) = &profile {
            image.set_profile(bytes);
        }
        if color != ColorPolicy::ConvertSrgb {
            return Ok((image, profile));
        }
        image = self.convert_srgb(&image, profile.as_deref())?;
        let target = image.profile()?.ok_or_else(|| {
            Error::Processing("ICC transform did not attach an sRGB output profile".into())
        })?;
        Ok((image, Some(target)))
    }

    pub(super) fn finish_native_color<'a>(
        &'a self,
        mut image: Image<'a>,
        job: &ImageJob,
        profile: Option<&[u8]>,
    ) -> Result<Image<'a>> {
        if job.export.color == ColorPolicy::Unmanaged {
            return Ok(image);
        }
        if job.export.color == ColorPolicy::TagSrgb {
            tag_srgb_layout(&image)?;
            if let Some(profile) = profile {
                image.set_profile(profile);
            }
            return Ok(image);
        }
        if job.export.color == ColorPolicy::ConvertSrgb {
            let mut out = ptr::null_mut();
            let status = unsafe { (self.api.colourspace)(image.raw(), &mut out, SRGB, END) };
            image = self.api.output(status, out, "sRGB output channels")?;
        }
        let channels = check_layout(&image)?;
        if let Some(bytes) = profile {
            crate::icc::validate_color_channels(bytes, channels)?;
        }
        Ok(image)
    }
}

fn check_layout(image: &Image<'_>) -> Result<u8> {
    let api = image.api;
    let channels = unsafe { (api.get_bands)(image.raw()) } - i32::from(image.alpha());
    let interpretation = unsafe { (api.get_interpretation)(image.raw()) };
    const RGB16: c_int = 25;
    const GREY16: c_int = 26;
    if unsafe { (api.get_coding)(image.raw()) } != 0
        || !matches!(
            (interpretation, channels),
            (RGB | SRGB | RGB16, 3) | (BW | GREY16, 1)
        )
    {
        return Err(unsupported(
            "ICC requires uncoded gray or RGB samples with optional alpha",
        ));
    }
    Ok(channels as u8)
}

pub(super) fn tag_srgb_layout(image: &Image<'_>) -> Result<()> {
    let api = image.api;
    let channels = unsafe { (api.get_bands)(image.raw()) } - i32::from(image.alpha());
    let interpretation = unsafe { (api.get_interpretation)(image.raw()) };
    const RGB16: c_int = 25;
    if unsafe { (api.get_coding)(image.raw()) } != 0
        || channels != 3
        || !matches!(interpretation, RGB | SRGB | RGB16)
    {
        return Err(unsupported(
            "tag_srgb requires uncoded 3-channel RGB or RGB16 pixels; convert the working space first",
        ));
    }
    Ok(())
}

pub(super) fn detail(color: ColorPolicy, had_profile: bool) -> &'static str {
    match color {
        ColorPolicy::Unmanaged => "unmanaged; ICC stripped",
        ColorPolicy::PreserveIcc if !had_profile => "preserve_icc: no-profile; no profile embedded",
        ColorPolicy::PreserveIcc => "preserve_icc: profile bytes identical",
        ColorPolicy::TagSrgb => {
            "tag_srgb: standard sRGB profile embedded without conversion or depth change"
        }
        ColorPolicy::ConvertSrgb if !had_profile => {
            "convert_srgb: no-profile; assumed sRGB; sRGB profile embedded"
        }
        ColorPolicy::ConvertSrgb => {
            "convert_srgb: embedded profile converted before operations; sRGB profile embedded"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::{BackendPreference, ExportSpec};

    #[test]
    fn flatten_is_allowed_with_the_srgb_color_policy() {
        let job = ImageJob {
            source: PathBuf::from("alpha.png"),
            operations: vec![Operation::Vips {
                name: "flatten".into(),
                args: Default::default(),
            }],
            export: ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::ConvertSrgb,
                backend: BackendPreference::Vips,
                naming: "{stem}.{ext}".into(),
            },
        };
        check_options(&job).expect("flatten neither converts nor replaces the working color space");
    }
}
