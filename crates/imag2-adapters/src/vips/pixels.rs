//! In-memory handoff for decoded, orientation-normalized U8 samples.
//! No image container is encoded or decoded between libjxl and libvips.
use super::*;
use image::{DynamicImage, ImageBuffer};

impl VipsBackend {
    pub(crate) fn finish_display(
        &self,
        job: &ImageJob,
        (mut image, profile): (DynamicImage, Option<Vec<u8>>),
        maximum_edge: u32,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<imag2_core::PreviewPixels> {
        let mut pending = profile.filter(|_| job.export.color == ColorPolicy::PreserveIcc);
        if let Some(bytes) = pending.take() {
            // Re-import the processed frame before display scaling. PreserveIcc
            // edits source-space samples, whereas ConvertSrgb edits already
            // converted samples; exact preview scaling follows the export.
            let info = memory_info(&image)?;
            let input = self.import_pixels(image, &info, cancel)?;
            input.set_profile(&bytes);
            let srgb = self.convert_srgb(&input, Some(&bytes))?;
            image = self.materialize_pixels(&srgb, None, limits, cancel)?;
        }
        crate::preview::finish(image, pending, maximum_edge, limits, cancel)
    }

    /// Only for the already checked AVIF output of the hardware adapter.
    /// Keep the ordinary file loader allowlist unchanged.
    pub(crate) fn read_back_avif(
        &self,
        path: &Path,
        expected: (u32, u32),
        depth: u8,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<DynamicImage> {
        self.check_limits(limits, cancel)?;
        let filename = path_cstring(path)?;
        if self.api.loader(&filename)? != "VipsForeignLoadHeifFile" {
            return Err(Error::Unavailable(
                "AVIF verification requires libvips heifload".into(),
            ));
        }
        self.api.clear_error();
        // SAFETY: the filename lives through this call, and the variadic
        // fail_on argument is a C int followed by a null option name.
        let raw = unsafe {
            (self.api.image_new)(filename.as_ptr(), c"fail_on".as_ptr(), 2 as c_int, END)
        };
        let graph = Image::new(&self.api, raw, "verify AVIF via libheif")?;
        let info = graph.info("avif")?;
        if graph.dimensions()? != expected
            || info.frames != 1
            || info.channels != 3
            || info.has_alpha
            || graph.integer(c"bits-per-sample")? != Some(i32::from(depth))
        {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "libheif decoded an unexpected AVIF layout",
            ));
        }
        if depth == 10 {
            // heifload expands 10-bit samples to unsigned RGB16. Check the
            // original graph before normalizing for the RGB8 probe oracle.
            const USHORT: c_int = 2;
            const RGB16: c_int = 25;
            if unsafe { (self.api.get_format)(graph.raw()) } != USHORT
                || unsafe { (self.api.get_interpretation)(graph.raw()) } != RGB16
                || unsafe { (self.api.get_coding)(graph.raw()) } != 0
            {
                return Err(Error::coded(
                    ErrorKind::VerificationFailed,
                    "expected uncoded RGB16 from 10-bit AVIF",
                ));
            }
            let normalized = self.rgba(&graph)?;
            return self.materialize_pixels(&normalized, None, limits, cancel);
        }
        self.materialize_pixels(&graph, None, limits, cancel)
    }
    /// Check an already decoded, orientation-normalized image without opening
    /// job.source or allocating a full image. The caller selects this backend;
    /// the job's encoder is one of the four ordinary encoders (PNG for JXL).
    pub(crate) fn supports_pixels(
        &self,
        job: &ImageJob,
        info: &ImageInfo,
        profile: Option<&[u8]>,
    ) -> Result<()> {
        require_strip(job)?;
        check_memory_info(info)?;
        if job.native_vips() {
            self.check_native(job)?;
            if job.operations.iter().any(|op| matches!(op, Operation::Vips{name,..} if imag2_core::vips::find(name).is_some_and(|s|s.kind=="load"))) {return Err(Error::Invalid("cannot bind another loader to already decoded pixels".into()));}
            return self.check_profile_policy(job, info, profile, None);
        }
        self.check_encoder_operations(job, false)?;
        for name in ["relational", "min", "avg"] {
            self.api.require_operation(name)?;
        }
        self.check_profile_policy(job, info, profile, None)?;
        // Validate geometry without applying the default scheduler's budgets:
        // the caller admits the actual decode using its own configured limits.
        let dimensions =
            crate::raster::output_dimensions(info.width, info.height, &job.operations, u64::MAX)?;
        check_pixels(dimensions.0, dimensions.1, None)?;
        self.estimate_memory(job, info)?;
        Ok(())
    }

    pub(crate) fn process_pixels(
        &self,
        image: impl std::borrow::Borrow<DynamicImage>,
        profile: Option<Vec<u8>>,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, Option<Vec<u8>>)> {
        self.check_limits(limits, cancel)?;
        let info = memory_info(image.borrow())?;
        self.supports_pixels(job, &info, profile.as_deref())?;
        check_profile_budget(profile.as_deref(), job, limits)?;
        if job.native_vips() {
            let mut attachments = Attachments::from_profile(managed_profile(profile, job));
            let graph = self.native_graph(
                self.import_pixels(image, &info, cancel)?,
                job,
                &mut attachments,
                limits,
                cancel,
            )?;
            return self.native_pixels(&graph, attachments.profile, limits, cancel);
        }
        let reserve = pixel_reserve(job, &info, limits, true, true)?;
        self.graph_admission(job, &info, limits, reserve)?;
        let source = self.import_pixels(image, &info, cancel)?;
        let profile = managed_profile(profile, job);
        let (graph, target_profile) =
            self.build_graph(source, &info, profile, job, limits, cancel, reserve)?;
        let pixels = self.materialize_pixels(&graph, target_profile.as_deref(), limits, cancel)?;
        Ok((pixels, target_profile))
    }

    pub(crate) fn execute_pixels(
        &self,
        image: DynamicImage,
        profile: Option<Vec<u8>>,
        job: &ImageJob,
        temporary_output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        self.execute_with_metadata(
            image,
            profile,
            job,
            (&crate::metadata::Metadata::default(), MetadataPolicy::Strip),
            temporary_output,
            limits,
            cancel,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_with_metadata(
        &self,
        image: DynamicImage,
        profile: Option<Vec<u8>>,
        job: &ImageJob,
        (metadata, policy): (&crate::metadata::Metadata, MetadataPolicy),
        temporary_output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        self.check_limits(limits, cancel)?;
        let info = memory_info(&image)?;
        self.supports_pixels(job, &info, profile.as_deref())?;
        check_profile_budget(profile.as_deref(), job, limits)?;
        if job.native_vips() {
            let mut attachments = Attachments::from_profile(managed_profile(profile, job));
            attachments.metadata = metadata.clone();
            let graph = self.native_graph(
                self.import_pixels(image, &info, cancel)?,
                job,
                &mut attachments,
                limits,
                cancel,
            )?;
            let mut output_job = job.clone();
            output_job.export.metadata = policy;
            policy::check_options(&output_job)?;
            return export::save(
                self,
                &graph,
                &output_job,
                temporary_output,
                &attachments,
                limits,
                cancel,
            );
        }
        let reserve = pixel_reserve(job, &info, limits, true, false)?;
        self.graph_admission(job, &info, limits, reserve)?;
        let source = self.import_pixels(image, &info, cancel)?;
        let profile = managed_profile(profile, job);
        let source_has_profile = profile.is_some();
        let (graph, target_profile) =
            self.build_graph(source, &info, profile, job, limits, cancel, reserve)?;
        let mut output_job = job.clone();
        output_job.export.metadata = policy;
        self.save_verified(
            &graph,
            target_profile.as_deref(),
            source_has_profile,
            metadata,
            &output_job,
            temporary_output,
            limits,
            cancel,
        )
    }

    pub(crate) fn process_file_pixels(
        &self,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, Option<Vec<u8>>)> {
        self.file_pixels(job, false, limits, cancel)
    }

    pub(super) fn file_pixels(
        &self,
        job: &ImageJob,
        thumbnail: bool,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, Option<Vec<u8>>)> {
        self.check_limits(limits, cancel)?;
        require_strip(job)?;
        if native::extended(job) {
            let (graph, attachments) = self.native_file(job, limits, cancel)?;
            return self.native_pixels(&graph, attachments.profile, limits, cancel);
        }
        self.check_encoder_operations(job, true)?;
        let profile = if job.export.color != ColorPolicy::Unmanaged {
            crate::icc::read_profile(&job.source, limits)?
        } else {
            None
        };
        let (source, mut info) = self.open_source(&job.source, Some(limits), thumbnail)?;
        self.check_source(&source, &info)?;
        let mut oriented = self.orient(&source)?;
        (info.width, info.height) = oriented.dimensions()?;
        let reserve = pixel_reserve(job, &info, limits, false, true)?;
        let mut display;
        let job = if thumbnail {
            // Admit the original source and color policy before substituting
            // a reduced graph or dropping an identity color conversion.
            cancel.check()?;
            let size = self.graph_admission(job, &info, limits, reserve)?;
            display = job.clone();
            oriented =
                self.thumbnail_source(oriented, &info, &mut display, size, profile.is_some())?;
            &display
        } else {
            job
        };
        let (graph, target_profile) =
            self.build_graph(oriented, &info, profile, job, limits, cancel, reserve)?;
        let pixels = self.materialize_pixels(&graph, target_profile.as_deref(), limits, cancel)?;
        Ok((pixels, target_profile))
    }

    fn native_pixels(
        &self,
        graph: &Image<'_>,
        profile: Option<Vec<u8>>,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, Option<Vec<u8>>)> {
        let image = self.display_samples(graph)?;
        Ok((
            self.materialize_pixels(&image, profile.as_deref(), limits, cancel)?,
            profile,
        ))
    }

    fn import_pixels<'a>(
        &'a self,
        image: impl std::borrow::Borrow<DynamicImage>,
        info: &ImageInfo,
        cancel: &CancellationToken,
    ) -> Result<Image<'a>> {
        cancel.check()?;
        let length = pixel_length(info.width, info.height, info.channels)?;
        if image.borrow().as_bytes().len() != length {
            return Err(Error::Invalid(
                "memory pixel buffer length differs from its dimensions".into(),
            ));
        }
        self.api.clear_error();
        // The C API copies the borrowed samples synchronously. The returned
        // VipsImage owns its storage, so no Rust backing buffer can dangle.
        let raw = unsafe {
            (self.api.memory_copy)(
                image.borrow().as_bytes().as_ptr().cast(),
                length,
                info.width as c_int,
                info.height as c_int,
                info.channels as c_int,
                UCHAR,
            )
        };
        let copied = Image::new(&self.api, raw, "copy decoded memory pixels")?;
        drop(image);
        cancel.check()?;
        let interpretation = if info.channels - u8::from(info.has_alpha) == 1 {
            BW
        } else {
            SRGB
        };
        let mut out = ptr::null_mut();
        let result = unsafe {
            (self.api.copy)(
                copied.raw(),
                &mut out,
                c"interpretation".as_ptr(),
                interpretation,
                END,
            )
        };
        let interpreted = self
            .api
            .output(result, out, "interpret decoded memory pixels")?;
        let imported = interpreted.info("memory")?;
        self.check_source(&interpreted, &imported)?;
        if imported.channels != info.channels || imported.has_alpha != info.has_alpha {
            return Err(Error::Processing(
                "native memory import changed color/alpha channels".into(),
            ));
        }
        Ok(interpreted)
    }

    pub(super) fn materialize_pixels(
        &self,
        graph: &Image<'_>,
        profile: Option<&[u8]>,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<DynamicImage> {
        cancel.check()?;
        let info = graph.info("memory")?;
        self.check_source(graph, &info)?;
        let normalized;
        let image = if info.channels == 3
            && unsafe { (self.api.get_interpretation)(graph.raw()) } == SRGB
        {
            // Already the tight RGB8 required by the hardware packer. Adding
            // alpha just to strip it again costs two full-size allocations.
            graph
        } else if info.channels - u8::from(info.has_alpha) == 1 {
            // Preserve L/LA layout for gray ICC profiles. Expanding it to RGBA
            // would make the returned profile incompatible with the samples.
            graph
        } else {
            normalized = self.rgba(graph)?;
            &normalized
        };
        let info = image.info("memory")?;
        self.check_source(image, &info)?;
        check_pixels(info.width, info.height, Some(limits))?;
        if let Some(profile) = profile {
            crate::icc::validate_color_channels(profile, info.channels - u8::from(info.has_alpha))?;
        }
        let expected = pixel_length(info.width, info.height, info.channels)?;
        if (expected as u64).saturating_mul(2) > limits.memory_budget_mb.saturating_mul(MIB) {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "memory pixel handoff exceeds memory budget",
            ));
        }
        self.api.clear_error();
        let progress = ProgressGuard::new(image, cancel)?;
        let mut length = 0;
        let raw = unsafe { (self.api.write_memory)(image.raw(), &mut length) };
        // Own the allocation before any fallible/cancellation check. g_free
        // must run even when the native sink fails, returns a bad length, or
        // Rust cannot reserve the destination buffer.
        let memory = PixelMemory {
            raw,
            api: &self.api,
        };
        drop(progress);
        cancel.check()?;
        if memory.raw.is_null() {
            return Err(self.api.error("materialize memory pixels"));
        }
        if length != expected {
            return Err(Error::Processing(format!(
                "native memory pixel length {length} differs from expected {expected}",
            )));
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(expected).map_err(|_| {
            Error::coded(
                ErrorKind::BudgetExceeded,
                "cannot reserve output memory pixels",
            )
        })?;
        // Raw samples only: no color arithmetic, alpha multiplication, or
        // container codec is involved in this ownership transfer.
        let samples = unsafe { std::slice::from_raw_parts(memory.raw.cast::<u8>(), length) };
        for chunk in samples.chunks(4 * MIB as usize) {
            cancel.check()?;
            bytes.extend_from_slice(chunk);
        }
        drop(memory);
        cancel.check()?;
        let bad_layout = || Error::Processing("invalid materialized U8 pixel layout".into());
        match info.channels {
            1 => Ok(DynamicImage::ImageLuma8(
                ImageBuffer::from_raw(info.width, info.height, bytes).ok_or_else(bad_layout)?,
            )),
            2 => Ok(DynamicImage::ImageLumaA8(
                ImageBuffer::from_raw(info.width, info.height, bytes).ok_or_else(bad_layout)?,
            )),
            3 => Ok(DynamicImage::ImageRgb8(
                ImageBuffer::from_raw(info.width, info.height, bytes).ok_or_else(bad_layout)?,
            )),
            4 => Ok(DynamicImage::ImageRgba8(
                ImageBuffer::from_raw(info.width, info.height, bytes).ok_or_else(bad_layout)?,
            )),
            _ => Err(bad_layout()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_graph<'a>(
        &'a self,
        graph: Image<'a>,
        source_info: &ImageInfo,
        source_profile: Option<Vec<u8>>,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
        extra_bytes: u64,
    ) -> Result<(Image<'a>, Option<Vec<u8>>)> {
        cancel.check()?;
        let mut info = source_info.clone();
        (info.width, info.height) = graph.dimensions()?;
        let planned_dimensions = self.graph_admission(job, &info, limits, extra_bytes)?;
        self.check_profile_policy(job, &info, source_profile.as_deref(), Some(&graph))?;
        let (mut graph, target_profile) =
            self.start_color(graph, source_profile, job.export.color)?;
        for operation in &job.operations {
            cancel.check()?;
            graph = self.apply(&graph, operation)?;
            let (width, height) = graph.dimensions()?;
            check_pixels(width, height, Some(limits))?;
        }
        if job.export.color == ColorPolicy::TagSrgb {
            policy::tag_srgb_layout(&graph)?;
        }
        if job.export.color == ColorPolicy::ConvertSrgb {
            // Grayscale uses the converted sRGB working space. Restore neutral
            // RGB samples so the sRGB output profile still matches the data.
            let mut out = ptr::null_mut();
            let result = unsafe { (self.api.colourspace)(graph.raw(), &mut out, SRGB, END) };
            graph = self.api.output(result, out, "sRGB output channels")?;
        }
        if let Some(profile) = &target_profile {
            let bands =
                unsafe { (self.api.get_bands)(graph.raw()) } as u8 - u8::from(graph.alpha());
            crate::icc::validate_color_channels(profile, bands)?;
            graph.set_profile(profile);
        }
        if graph.dimensions()? != planned_dimensions {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "native graph dimensions differ from preflight",
            ));
        }
        Ok((graph, target_profile))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn save_verified(
        &self,
        graph: &Image<'_>,
        target_profile: Option<&[u8]>,
        source_has_profile: bool,
        metadata: &crate::metadata::Metadata,
        job: &ImageJob,
        temporary_output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        let expected = graph.dimensions()?;
        let lossless = !matches!(
            &job.export.encoder,
            EncoderConfig::Jpeg { .. } | EncoderConfig::Jpegli { .. }
        );
        cancel.check()?;
        let progress = ProgressGuard::new(graph, cancel)?;
        let saved = self.save(
            graph,
            temporary_output,
            &job.export.encoder,
            target_profile,
            limits,
            cancel,
        );
        drop(progress);
        cancel.check()?;
        saved?;
        crate::metadata::write(temporary_output, metadata, expected, limits, cancel)?;
        crate::metadata::verify(temporary_output, metadata, limits, job.export.metadata)?;
        let verify = || -> Result<Verification> {
            // Open a distinct graph from encoded bytes and evaluate all pixels.
            let (verified, output_info) = self.open(temporary_output, None)?;
            if (output_info.width, output_info.height) != expected || output_info.frames != 1 {
                return Err(Error::coded(
                    ErrorKind::VerificationFailed,
                    "encoded image dimensions or frames differ from the planned graph",
                ));
            }
            check_pixels(output_info.width, output_info.height, Some(limits))?;
            crate::icc::verify_profile(temporary_output, target_profile, limits)?;
            if let Some(profile) = target_profile {
                crate::icc::validate_color_channels(
                    profile,
                    output_info.channels - u8::from(output_info.has_alpha),
                )?;
            }
            if job.export.metadata == MetadataPolicy::Strip {
                for field in [c"exif-data", c"xmp-data", c"iptc-data", c"photoshop-data"] {
                    if unsafe { (self.api.get_typeof)(verified.raw(), field.as_ptr()) } != 0 {
                        return Err(Error::coded(
                            ErrorKind::VerificationFailed,
                            format!("Strip verification found {}", field.to_string_lossy()),
                        ));
                    }
                }
            }
            let method = if lossless {
                let expected_rgba = self.rgba(graph)?;
                let actual_rgba = self.rgba(&verified)?;
                let mut out = ptr::null_mut();
                let result = unsafe {
                    (self.api.equal)(expected_rgba.raw(), actual_rgba.raw(), &mut out, END)
                };
                let equality = self.api.output(result, out, "compare encoded pixels")?;
                let progress = ProgressGuard::new(&equality, cancel)?;
                let mut minimum = 0.0;
                let result = unsafe { (self.api.minimum)(equality.raw(), &mut minimum, END) };
                drop(progress);
                cancel.check()?;
                if result != 0 {
                    return Err(Error::coded(
                        ErrorKind::VerificationFailed,
                        self.api
                            .error("decode and compare lossless output")
                            .to_string(),
                    ));
                }
                if minimum != 255.0 {
                    return Err(Error::coded(
                        ErrorKind::VerificationFailed,
                        "lossless output RGBA pixel/alpha verification failed",
                    ));
                }
                "libvips independent reopen and full RGBA pixel/alpha equality; single frame and metadata checked"
            } else {
                let progress = ProgressGuard::new(&verified, cancel)?;
                let mut average = 0.0;
                let result = unsafe { (self.api.avg)(verified.raw(), &mut average, END) };
                drop(progress);
                cancel.check()?;
                if result != 0 || !average.is_finite() {
                    return Err(Error::coded(
                        ErrorKind::VerificationFailed,
                        self.api.error("fully decode encoded JPEG").to_string(),
                    ));
                }
                "libvips independent JPEG reopen/full decode; dimensions, single frame and metadata checked (lossy encoding)"
            };
            let color_detail = policy::detail(job.export.color, source_has_profile);
            Ok(Verification {
                width: Some(expected.0),
                height: Some(expected.1),
                method: format!(
                    "{method}; {color_detail}; {}",
                    metadata.detail(job.export.metadata)
                ),
            })
        };
        verify().map_err(verification_error)
    }
}

fn require_strip(job: &ImageJob) -> Result<()> {
    if job.export.metadata != MetadataPolicy::Strip {
        return Err(Error::coded(
            ErrorKind::UnsupportedPolicy,
            "in-memory pixel handoff requires metadata strip",
        ));
    }
    Ok(())
}

fn check_memory_info(info: &ImageInfo) -> Result<()> {
    check_pixels(info.width, info.height, None)?;
    if info.frames != 1
        || info.bits_per_channel != 8
        || !matches!(
            (info.channels, info.has_alpha),
            (1, false) | (2, true) | (3, false) | (4, true)
        )
    {
        return Err(Error::coded(
            ErrorKind::UnsupportedFormat,
            "memory pixels must be single-frame U8 Gray/GrayAlpha/RGB/RGBA",
        ));
    }
    pixel_length(info.width, info.height, info.channels)?;
    Ok(())
}

fn memory_info(image: &DynamicImage) -> Result<ImageInfo> {
    let (channels, has_alpha) = match image {
        DynamicImage::ImageLuma8(_) => (1, false),
        DynamicImage::ImageLumaA8(_) => (2, true),
        DynamicImage::ImageRgb8(_) => (3, false),
        DynamicImage::ImageRgba8(_) => (4, true),
        _ => {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "memory pixels must use unsigned 8-bit samples",
            ));
        }
    };
    let info = ImageInfo {
        width: image.width(),
        height: image.height(),
        channels,
        bits_per_channel: 8,
        frames: 1,
        format: "memory".into(),
        has_alpha,
    };
    check_memory_info(&info)?;
    if image.as_bytes().len() != pixel_length(info.width, info.height, channels)? {
        return Err(Error::Invalid(
            "memory pixel buffer length differs from its dimensions".into(),
        ));
    }
    Ok(info)
}

fn pixel_length(width: u32, height: u32, channels: u8) -> Result<usize> {
    u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|v| v.checked_mul(u64::from(channels)))
        .and_then(|v| usize::try_from(v).ok())
        .filter(|v| *v <= isize::MAX as usize)
        .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "memory pixel length overflow"))
}

fn pixel_reserve(
    job: &ImageJob,
    info: &ImageInfo,
    limits: &SchedulerConfig,
    imported: bool,
    materialize: bool,
) -> Result<u64> {
    check_pixels(info.width, info.height, Some(limits))?;
    let dimensions = crate::raster::output_dimensions(
        info.width,
        info.height,
        &job.operations,
        limits.max_pixels,
    )?;
    let input = if imported {
        // Account for the Rust source and the native owned copy coexisting
        // during import, in addition to the native graph admission estimate.
        pixel_length(info.width, info.height, info.channels)? as u64
    } else {
        0
    };
    let output = if materialize {
        // The native memory sink and returned Rust samples coexist briefly.
        // Four bands also bound L/LA output and RGB-to-RGBA normalization.
        pixel_length(dimensions.0, dimensions.1, 4)? as u64
    } else {
        0
    };
    input
        .checked_add(output)
        .and_then(|v| v.checked_mul(2))
        .ok_or_else(|| {
            Error::coded(
                ErrorKind::BudgetExceeded,
                "memory pixel handoff estimate overflow",
            )
        })
}

fn managed_profile(profile: Option<Vec<u8>>, job: &ImageJob) -> Option<Vec<u8>> {
    if job.export.color == ColorPolicy::Unmanaged {
        None
    } else {
        profile
    }
}

fn check_profile_budget(
    profile: Option<&[u8]>,
    job: &ImageJob,
    limits: &SchedulerConfig,
) -> Result<()> {
    if job.export.color != ColorPolicy::Unmanaged
        && profile.is_some_and(|p| {
            p.len() as u64
                > crate::icc::MAX_PROFILE_BYTES
                    .min(limits.max_input_bytes)
                    .min(limits.memory_budget_mb.saturating_mul(MIB) / 8)
        })
    {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "ICC profile exceeds the profile byte budget",
        ));
    }
    Ok(())
}

struct PixelMemory<'a> {
    raw: *mut c_void,
    api: &'a Api,
}
impl Drop for PixelMemory<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.free)(self.raw) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::{BackendPreference, ExportSpec};
    use image::{GrayAlphaImage, GrayImage, Luma, LumaA, Rgb, RgbImage, Rgba, RgbaImage};

    fn request(source: &Path) -> ImageJob {
        ImageJob {
            source: source.into(),
            operations: vec![],
            export: ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                backend: BackendPreference::Vips,
                naming: "{stem}.{ext}".into(),
            },
        }
    }

    fn rgba() -> RgbaImage {
        RgbaImage::from_fn(9, 7, |x, y| {
            Rgba([
                (x * 27 + y * 2) as u8,
                (x * 5 + y * 31) as u8,
                (x * 11 + y * 17) as u8,
                [0, 1, 127, 255][((x + y) % 4) as usize],
            ])
        })
    }

    #[test]
    #[ignore = "requires pinned libvips >=8.19"]
    fn native_memory_handoff_is_independent_of_source_and_preserves_transparent_rgb() {
        let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut job = request(&directory.path().join("must-not-exist.jxl"));
        let limits = SchedulerConfig::default();
        let cancel = CancellationToken::default();
        for image in [
            DynamicImage::ImageLuma8(GrayImage::from_fn(9, 7, |x, y| {
                Luma([(x * 23 + y * 4) as u8])
            })),
            DynamicImage::ImageLumaA8(GrayAlphaImage::from_fn(9, 7, |x, y| {
                LumaA([
                    (x * 23 + y * 4) as u8,
                    [0, 1, 127, 255][((x + y) % 4) as usize],
                ])
            })),
            DynamicImage::ImageRgb8(RgbImage::from_fn(9, 7, |x, y| {
                Rgb([(x * 23) as u8, (y * 37) as u8, (x * 7 + y) as u8])
            })),
            DynamicImage::ImageRgba8(rgba()),
        ] {
            let info = memory_info(&image).unwrap();
            backend.supports_pixels(&job, &info, None).unwrap();
            let (processed, profile) = backend
                .process_pixels(image.clone(), None, &job, &limits, &cancel)
                .unwrap();
            assert!(profile.is_none());
            assert_eq!(
                processed.to_rgba8(),
                image.to_rgba8(),
                "all samples including zero-alpha color survive native import/export"
            );
            if info.channels <= 2 {
                assert_eq!(processed.color(), image.color());
            }
            for encoder in [
                EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                EncoderConfig::WebpLossless,
                EncoderConfig::Tiff,
                EncoderConfig::Jpeg {
                    quality: 95,
                    background: [240, 230, 220],
                },
            ] {
                let output = directory.path().join(format!(
                    "memory-{}.{}",
                    info.channels,
                    encoder.extension()
                ));
                job.export.encoder = encoder;
                let verified = backend
                    .execute_pixels(image.clone(), None, &job, &output, &limits, &cancel)
                    .unwrap();
                assert_eq!((verified.width, verified.height), (Some(9), Some(7)));
                if !matches!(job.export.encoder, EncoderConfig::Jpeg { .. }) {
                    if info.channels != 2 || !matches!(job.export.encoder, EncoderConfig::Tiff) {
                        assert_eq!(image::open(output).unwrap().to_rgba8(), image.to_rgba8());
                    }
                    assert!(verified.method.contains("full RGBA pixel/alpha equality"));
                }
            }
            job.export.encoder = EncoderConfig::Png {
                compression: PngCompression::Fast,
            };
        }
        assert!(!job.source.exists());
    }

    #[test]
    #[ignore = "requires pinned libvips >=8.19 with LCMS >=2.20"]
    fn native_memory_and_file_color_graphs_agree_and_gray_profiles_keep_gray_samples() {
        use image::ImageEncoder;
        let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("p3.png");
        let profile = include_bytes!("../../tests/fixtures/icc/DisplayP3.icc").to_vec();
        let pixels = rgba();
        let mut encoder = image::codecs::png::PngEncoder::new(File::create(&source).unwrap());
        encoder.set_icc_profile(profile.clone()).unwrap();
        encoder
            .write_image(pixels.as_raw(), 9, 7, image::ExtendedColorType::Rgba8)
            .unwrap();
        let mut job = request(&source);
        job.export.color = ColorPolicy::ConvertSrgb;
        job.operations = vec![
            Operation::Brightness { value: 13 },
            Operation::Gamma { value: 1.2 },
            Operation::Rotate { degrees: 90 },
            Operation::Grayscale,
        ];
        let limits = SchedulerConfig::default();
        let cancel = CancellationToken::default();
        let (from_file, file_profile) =
            backend.process_file_pixels(&job, &limits, &cancel).unwrap();
        let (from_memory, memory_profile) = backend
            .process_pixels(
                DynamicImage::ImageRgba8(pixels),
                Some(profile),
                &job,
                &limits,
                &cancel,
            )
            .unwrap();
        assert_eq!(from_memory.to_rgba8(), from_file.to_rgba8());
        assert_eq!(from_memory.color(), image::ColorType::Rgba8);
        assert_eq!(&memory_profile.unwrap()[16..20], b"RGB ");
        assert_eq!(&file_profile.unwrap()[16..20], b"RGB ");
        let output = directory.path().join("existing-execute.png");
        backend.execute(&job, &output, &limits, &cancel).unwrap();
        assert_eq!(
            image::open(output).unwrap().to_rgba8(),
            from_file.to_rgba8()
        );

        let profile = include_bytes!("../../tests/fixtures/icc/sGrey.icc").to_vec();
        let gray = DynamicImage::ImageLumaA8(GrayAlphaImage::from_fn(9, 7, |x, y| {
            LumaA([
                (x * 23 + y * 4) as u8,
                [0, 1, 127, 255][((x + y) % 4) as usize],
            ])
        }));
        let mut job = request(&directory.path().join("absent.jxl"));
        job.export.color = ColorPolicy::PreserveIcc;
        let (processed, returned_profile) = backend
            .process_pixels(gray.clone(), Some(profile.clone()), &job, &limits, &cancel)
            .unwrap();
        assert_eq!(processed.color(), image::ColorType::La8);
        assert_eq!(processed.as_bytes(), gray.as_bytes());
        assert_eq!(returned_profile, Some(profile.clone()));
        job.export.color = ColorPolicy::ConvertSrgb;
        let (converted, converted_profile) = backend
            .process_pixels(gray, Some(profile), &job, &limits, &cancel)
            .unwrap();
        assert_eq!(converted.color(), image::ColorType::Rgba8);
        assert_eq!(&converted_profile.unwrap()[16..20], b"RGB ");
    }

    #[test]
    #[ignore = "requires pinned libvips >=8.19"]
    fn native_memory_preflight_and_limits_reject_without_creating_output() {
        let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut job = request(&directory.path().join("absent.jxl"));
        let pixels = DynamicImage::ImageRgba8(rgba());
        let info = memory_info(&pixels).unwrap();
        for policy in [MetadataPolicy::Preserve, MetadataPolicy::RemoveGps] {
            job.export.metadata = policy;
            assert_eq!(
                backend
                    .supports_pixels(&job, &info, None)
                    .unwrap_err()
                    .kind(),
                ErrorKind::UnsupportedPolicy
            );
        }
        job.export.metadata = MetadataPolicy::Strip;
        let output = directory.path().join("must-not-exist.png");
        let cancelled = CancellationToken::default();
        cancelled.cancel();
        assert_eq!(
            backend
                .execute_pixels(
                    pixels.clone(),
                    None,
                    &job,
                    &output,
                    &SchedulerConfig::default(),
                    &cancelled
                )
                .unwrap_err()
                .kind(),
            ErrorKind::Cancelled
        );
        for (limits, kind) in [
            (
                SchedulerConfig {
                    max_pixels: 1,
                    ..SchedulerConfig::default()
                },
                ErrorKind::BudgetExceeded,
            ),
            (
                SchedulerConfig {
                    memory_budget_mb: 1,
                    ..SchedulerConfig::default()
                },
                ErrorKind::BudgetExceeded,
            ),
            (
                SchedulerConfig {
                    backend_threads: 1,
                    ..SchedulerConfig::default()
                },
                ErrorKind::InvalidRequest,
            ),
        ] {
            assert_eq!(
                backend
                    .execute_pixels(
                        pixels.clone(),
                        None,
                        &job,
                        &output,
                        &limits,
                        &CancellationToken::default()
                    )
                    .unwrap_err()
                    .kind(),
                kind
            );
        }
        let mut invalid_info = info.clone();
        invalid_info.has_alpha = false;
        assert_eq!(
            backend
                .supports_pixels(&job, &invalid_info, None)
                .unwrap_err()
                .kind(),
            ErrorKind::UnsupportedFormat
        );
        let rgb_profile = include_bytes!("../../tests/fixtures/icc/DisplayP3.icc");
        job.export.color = ColorPolicy::PreserveIcc;
        job.operations = vec![Operation::Grayscale];
        assert_eq!(
            backend
                .supports_pixels(&job, &info, Some(rgb_profile))
                .unwrap_err()
                .kind(),
            ErrorKind::UnsupportedPolicy
        );
        assert!(!output.exists());
    }
}
