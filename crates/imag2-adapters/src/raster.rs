//! Portable reference backend. Native adapters may keep lazy graphs instead.
use imag2_core::*;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};
use std::{
    fs::File,
    io::{BufReader, BufWriter},
    path::Path,
};

mod pixels;

pub struct RasterBackend;
fn processing(e: impl std::fmt::Display) -> Error {
    Error::coded(ErrorKind::ProcessingFailed, e.to_string())
}

fn source_error(e: impl std::fmt::Display) -> Error {
    Error::coded(ErrorKind::SourceUnreadable, e.to_string())
}

fn decode_error(e: image::ImageError) -> Error {
    let kind = match e {
        image::ImageError::Limits(_) => ErrorKind::BudgetExceeded,
        image::ImageError::Unsupported(_) => ErrorKind::UnsupportedFormat,
        _ => ErrorKind::SourceUnreadable,
    };
    Error::coded(kind, e.to_string())
}

fn reader(path: &Path, limits: &SchedulerConfig) -> Result<ImageReader<BufReader<File>>> {
    if std::fs::metadata(path).map_err(source_error)?.len() > limits.max_input_bytes {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "input exceeds max_input_bytes",
        ));
    }
    let mut reader = ImageReader::open(path)
        .map_err(source_error)?
        .with_guessed_format()
        .map_err(source_error)?;
    let mut cap = image::Limits::default();
    cap.max_image_width = Some(limits.max_pixels.min(u32::MAX as u64) as u32);
    cap.max_image_height = cap.max_image_width;
    cap.max_alloc = Some(limits.memory_budget_mb * 1024 * 1024);
    reader.limits(cap);
    Ok(reader)
}

fn load(path: &Path, limits: &SchedulerConfig) -> Result<DynamicImage> {
    let mut decoder = reader(path, limits)?.into_decoder().map_err(decode_error)?;
    let orientation = decoder.orientation().map_err(decode_error)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Predict every intermediate size before allocation; resize/crop semantics are shared.
pub fn output_dimensions(
    mut w: u32,
    mut h: u32,
    operations: &[Operation],
    max_pixels: u64,
) -> Result<(u32, u32, u64)> {
    let mut peak = u64::from(w) * u64::from(h);
    for op in operations {
        op.validate()?;
        match *op {
            Operation::Resize {
                width,
                height,
                fit,
                upscale,
            } => {
                let scale = match fit {
                    Fit::Inside => {
                        (f64::from(width) / f64::from(w)).min(f64::from(height) / f64::from(h))
                    }
                    Fit::Cover => {
                        (f64::from(width) / f64::from(w)).max(f64::from(height) / f64::from(h))
                    }
                    Fit::Exact => 1.0,
                };
                match fit {
                    Fit::Exact => {
                        if !upscale && (width > w || height > h) {
                            return Err(Error::Invalid(
                                "exact resize would upscale with upscale=false".into(),
                            ));
                        }
                        // Lanczos samples vertically first, retaining source
                        // width even when the final target is very narrow.
                        peak = peak.max(u64::from(w) * u64::from(height));
                        w = width;
                        h = height;
                    }
                    Fit::Inside => {
                        let s = if upscale { scale } else { scale.min(1.0) };
                        w = (f64::from(w) * s).round().max(1.0) as u32;
                        h = (f64::from(h) * s).round().max(1.0) as u32;
                    }
                    Fit::Cover => {
                        if !upscale && scale > 1.0 {
                            return Err(Error::Invalid(
                                "cover resize would upscale with upscale=false".into(),
                            ));
                        }
                        let iw = (f64::from(w) * scale).ceil() as u64;
                        let ih = (f64::from(h) * scale).ceil() as u64;
                        peak = peak.max(iw.saturating_mul(ih));
                        w = width;
                        h = height;
                    }
                }
            }
            Operation::Crop {
                x,
                y,
                width,
                height,
            } => {
                if x.checked_add(width).is_none_or(|v| v > w)
                    || y.checked_add(height).is_none_or(|v| v > h)
                {
                    return Err(Error::Invalid("crop extends outside source image".into()));
                }
                w = width;
                h = height;
            }
            Operation::Rotate { degrees: 90 | 270 } => {
                std::mem::swap(&mut w, &mut h);
            }
            _ => {}
        }
        peak = peak.max(u64::from(w) * u64::from(h));
        if peak > max_pixels {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "intermediate image exceeds max_pixels",
            ));
        }
    }
    if peak > max_pixels {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "image exceeds max_pixels",
        ));
    }
    Ok((w, h, peak))
}

pub fn apply_operations(
    mut image: DynamicImage,
    operations: &[Operation],
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<DynamicImage> {
    output_dimensions(image.width(), image.height(), operations, limits.max_pixels)?;
    for op in operations {
        cancel.check()?;
        image = match *op {
            Operation::Vips { .. } => {
                return Err(Error::coded(
                    ErrorKind::UnsupportedOperation,
                    "libvips operation requires the native backend",
                ));
            }
            Operation::Resize {
                width,
                height,
                fit,
                upscale,
            } => {
                let (w, h, _) = output_dimensions(
                    image.width(),
                    image.height(),
                    std::slice::from_ref(op),
                    limits.max_pixels,
                )?;
                match fit {
                    Fit::Inside => resize(&image, w, h),
                    Fit::Exact => resize(&image, width, height),
                    Fit::Cover => {
                        let scale = (f64::from(width) / f64::from(image.width()))
                            .max(f64::from(height) / f64::from(image.height()));
                        let nw = (f64::from(image.width()) * scale).ceil() as u32;
                        let nh = (f64::from(image.height()) * scale).ceil() as u32;
                        let resized = resize(&image, nw, nh);
                        let _ = upscale;
                        resized.crop_imm((nw - width) / 2, (nh - height) / 2, width, height)
                    }
                }
            }
            Operation::Crop {
                x,
                y,
                width,
                height,
            } => image.crop_imm(x, y, width, height),
            Operation::Rotate { degrees: 90 } => image.rotate90(),
            Operation::Rotate { degrees: 180 } => image.rotate180(),
            Operation::Rotate { degrees: 270 } => image.rotate270(),
            Operation::Rotate { .. } => unreachable!("validated rotation"),
            Operation::Flip {
                axis: Axis::Horizontal,
            } => image.fliph(),
            Operation::Flip {
                axis: Axis::Vertical,
            } => image.flipv(),
            Operation::Brightness { value } => image.brighten(value),
            Operation::Contrast { value } => {
                let factor = ((100.0 + value) / 100.0).powi(2);
                let mut rgba = image.to_rgba8();
                for pixel in rgba.pixels_mut() {
                    for channel in &mut pixel.0[..3] {
                        *channel = (((f32::from(*channel) / 255.0 - 0.5) * factor + 0.5) * 255.0)
                            .clamp(0.0, 255.0) as u8;
                    }
                }
                DynamicImage::ImageRgba8(rgba)
            }
            Operation::Gamma { value } => {
                let mut rgba = image.to_rgba8();
                for pixel in rgba.pixels_mut() {
                    for channel in &mut pixel.0[..3] {
                        *channel = ((f32::from(*channel) / 255.0).powf(1.0 / value) * 255.0)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    }
                }
                DynamicImage::ImageRgba8(rgba)
            }
            Operation::Grayscale => image.grayscale(),
            Operation::Blur { sigma } => {
                if sigma <= 0.2 {
                    image
                } else {
                    color_only(image, |color| gaussian(color, sigma))
                }
            }
            Operation::Sharpen { sigma, threshold } => {
                if sigma <= 0.2 {
                    image
                } else {
                    color_only(image, |color| color.unsharpen(sigma, threshold))
                }
            }
        };
    }
    cancel.check()?;
    Ok(image)
}

fn gaussian(image: DynamicImage, sigma: f32) -> DynamicImage {
    match image {
        DynamicImage::ImageRgb8(color) => {
            DynamicImage::ImageRgb8(image::imageops::blur(&color, sigma))
        }
        DynamicImage::ImageLuma8(color) => {
            DynamicImage::ImageLuma8(image::imageops::blur(&color, sigma))
        }
        color => color.blur(sigma),
    }
}

fn resize(image: &DynamicImage, width: u32, height: u32) -> DynamicImage {
    let filter = image::imageops::FilterType::Lanczos3;
    if image.dimensions() == (width, height) {
        return image.clone();
    }
    if !image.color().has_alpha() {
        return image.resize_exact(width, height, filter);
    }
    let mut premultiplied = image.to_rgba32f();
    for pixel in premultiplied.pixels_mut() {
        for c in 0..3 {
            pixel[c] *= pixel[3];
        }
    }
    let mut resized = image::imageops::resize(&premultiplied, width, height, filter);
    for pixel in resized.pixels_mut() {
        for c in 0..3 {
            pixel[c] = if pixel[3] > 0.0 {
                pixel[c] / pixel[3]
            } else {
                0.0
            };
        }
    }
    let resized = DynamicImage::ImageRgba32F(resized);
    if matches!(image, DynamicImage::ImageLumaA8(_)) {
        DynamicImage::ImageLumaA8(resized.to_luma_alpha8())
    } else {
        DynamicImage::ImageRgba8(resized.to_rgba8())
    }
}

// Spatial color filters leave coverage unchanged. image::unsharpen maps every
// channel (including alpha), and image::blur assumes premultiplied input; run
// these on straight color samples and reattach the source alpha explicitly.
fn color_only(
    image: DynamicImage,
    transform: impl FnOnce(DynamicImage) -> DynamicImage,
) -> DynamicImage {
    match image {
        DynamicImage::ImageRgba8(source) => {
            let color = image::RgbImage::from_fn(source.width(), source.height(), |x, y| {
                let pixel = source.get_pixel(x, y);
                image::Rgb([pixel[0], pixel[1], pixel[2]])
            });
            let transformed = transform(DynamicImage::ImageRgb8(color)).to_rgb8();
            DynamicImage::ImageRgba8(image::RgbaImage::from_fn(
                source.width(),
                source.height(),
                |x, y| {
                    let color = transformed.get_pixel(x, y).0;
                    image::Rgba([color[0], color[1], color[2], source.get_pixel(x, y)[3]])
                },
            ))
        }
        DynamicImage::ImageLumaA8(source) => {
            let color = image::GrayImage::from_fn(source.width(), source.height(), |x, y| {
                image::Luma([source.get_pixel(x, y)[0]])
            });
            let transformed = transform(DynamicImage::ImageLuma8(color)).to_luma8();
            DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_fn(
                source.width(),
                source.height(),
                |x, y| image::LumaA([transformed.get_pixel(x, y)[0], source.get_pixel(x, y)[1]]),
            ))
        }
        color => transform(color),
    }
}

fn flatten(image: &DynamicImage, background: [u8; 3]) -> image::RgbImage {
    let rgba = image.to_rgba8();
    image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let pixel = rgba.get_pixel(x, y).0;
        let a = u32::from(pixel[3]);
        image::Rgb(std::array::from_fn(|c| {
            ((u32::from(pixel[c]) * a + u32::from(background[c]) * (255 - a) + 127) / 255) as u8
        }))
    })
}

fn preserved_profile(job: &ImageJob, limits: &SchedulerConfig) -> Result<Option<Vec<u8>>> {
    match job.export.color {
        ColorPolicy::Unmanaged => return Ok(None),
        ColorPolicy::TagSrgb => {
            if crate::icc::read_profile(&job.source, limits)?.is_some() {
                return Err(Error::coded(
                    ErrorKind::UnsupportedPolicy,
                    "tag_srgb requires untagged input; use preserve_icc or convert_srgb for an embedded profile",
                ));
            }
            return Ok(Some(crate::icc::SRGB_PROFILE.to_vec()));
        }
        ColorPolicy::ConvertSrgb => {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "raster backend cannot convert_srgb; a color-managed adapter is required",
            ));
        }
        ColorPolicy::PreserveIcc => {}
    }
    let profile = crate::icc::read_profile(&job.source, limits)?;
    if let Some(profile) = &profile {
        let decoder = reader(&job.source, limits)?
            .into_decoder()
            .map_err(decode_error)?;
        let color = decoder.color_type();
        if matches!(
            decoder.original_color_type(),
            image::ExtendedColorType::Cmyk8 | image::ExtendedColorType::Cmyk16
        ) {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "preserve_icc cannot retain a CMYK profile after raster RGB decoding",
            ));
        }
        crate::icc::validate_color_channels(
            profile,
            color.channel_count() - u8::from(color.has_alpha()),
        )?;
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
        // All current raster encoders write RGB(A). A GRAY profile cannot be
        // attached after expanding those samples to three color channels.
        crate::icc::validate_color_channels(profile, 3)?;
    }
    Ok(profile)
}

fn attach_profile(encoder: &mut impl ImageEncoder, profile: Option<&[u8]>) -> Result<()> {
    if let Some(profile) = profile {
        encoder
            .set_icc_profile(profile.to_vec())
            .map_err(processing)?;
    }
    Ok(())
}

impl RasterBackend {
    fn validate_export(&self, job: &ImageJob) -> Result<()> {
        if !matches!(
            job.export.backend,
            BackendPreference::Auto | BackendPreference::Raster
        ) {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                "a different backend was explicitly requested",
            ));
        }
        job.export.encoder.validate()?;
        for operation in &job.operations {
            operation.validate()?;
        }
        if job.export.color == ColorPolicy::ConvertSrgb {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "raster backend cannot convert_srgb; a color-managed adapter is required",
            ));
        }
        if !matches!(
            job.export.encoder,
            EncoderConfig::Jpeg { .. }
                | EncoderConfig::Png { .. }
                | EncoderConfig::WebpLossless
                | EncoderConfig::Tiff
        ) {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "encoder requires a dedicated native adapter",
            ));
        }
        Ok(())
    }

    fn validate_job(&self, job: &ImageJob) -> Result<()> {
        self.validate_export(job)?;
        let ext = job
            .source
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !imag2_core::is_jpeg_filename(&job.source)
            && !matches!(ext.as_str(), "png" | "webp" | "tif" | "tiff")
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "raster input must be JPEG, PNG, WebP or TIFF",
            ));
        }
        Ok(())
    }
}

impl ProcessingBackend for RasterBackend {
    fn id(&self) -> &str {
        "raster"
    }
    fn version(&self) -> String {
        "image-0.25".into()
    }
    fn supports(&self, job: &ImageJob) -> Result<()> {
        if job.native_vips() {
            return Err(Error::coded(
                ErrorKind::UnsupportedOperation,
                "libvips graph requires the native backend",
            ));
        }
        self.validate_job(job)?;
        crate::metadata::prepare(job, &SchedulerConfig::default())?;
        preserved_profile(job, &SchedulerConfig::default())?;
        Ok(())
    }
    fn probe(&self, source: &Path, limits: &SchedulerConfig) -> Result<ImageInfo> {
        let r = reader(source, limits)?;
        let format = r
            .format()
            .ok_or_else(|| Error::coded(ErrorKind::UnsupportedFormat, "unknown image signature"))?;
        let mut decoder = r.into_decoder().map_err(decode_error)?;
        let (mut width, mut height) = decoder.dimensions();
        if u64::from(width) * u64::from(height) > limits.max_pixels {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "source exceeds max_pixels",
            ));
        }
        let color = decoder.color_type();
        if color.bits_per_pixel() / u16::from(color.channel_count()) != 8 {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "portable backend currently accepts 8-bit samples only; use a verified high-bit-depth adapter",
            ));
        }
        let orientation = decoder.orientation().map_err(decode_error)?;
        if matches!(
            orientation,
            image::metadata::Orientation::Rotate90
                | image::metadata::Orientation::Rotate270
                | image::metadata::Orientation::Rotate90FlipH
                | image::metadata::Orientation::Rotate270FlipH
        ) {
            std::mem::swap(&mut width, &mut height);
        }
        // Do not flatten animation or multi-page TIFF silently.
        if format == ImageFormat::WebP {
            let webp = image::codecs::webp::WebPDecoder::new(BufReader::new(
                File::open(source).map_err(source_error)?,
            ))
            .map_err(decode_error)?;
            if webp.has_animation() {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "animated WebP requires a frame-aware adapter",
                ));
            }
        }
        if format == ImageFormat::Png {
            let mut cap = image::Limits::default();
            cap.max_image_width = Some(limits.max_pixels.min(u64::from(u32::MAX)) as u32);
            cap.max_image_height = cap.max_image_width;
            cap.max_alloc = Some(limits.memory_budget_mb.saturating_mul(1024 * 1024));
            let png = image::codecs::png::PngDecoder::with_limits(
                BufReader::new(File::open(source).map_err(source_error)?),
                cap,
            )
            .map_err(decode_error)?;
            if png.is_apng().map_err(decode_error)? {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "APNG requires a frame-aware adapter",
                ));
            }
        }
        if format == ImageFormat::Tiff {
            super::reject_multipage_tiff(source)?;
        }
        Ok(ImageInfo {
            width,
            height,
            channels: color.channel_count(),
            bits_per_channel: 8,
            frames: 1,
            format: format!("{format:?}"),
            has_alpha: color.has_alpha(),
        })
    }
    fn estimate_memory(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        let (_, _, peak) = output_dimensions(info.width, info.height, &job.operations, u64::MAX)?;
        // Alpha-correct resizing can hold the U8 source and three RGBA32F
        // planes (input, vertical temporary, output) at once.
        // Four bounded profile copies cover extraction, encoder metadata and
        // independent readback; the fixed allowance also covers small metadata.
        let icc_bytes = if matches!(
            job.export.color,
            ColorPolicy::PreserveIcc | ColorPolicy::TagSrgb
        ) {
            crate::icc::MAX_PROFILE_BYTES.saturating_mul(4)
        } else {
            0
        };
        let metadata_bytes = if job.export.metadata != MetadataPolicy::Strip {
            crate::metadata::MAX_METADATA_BYTES.saturating_mul(8)
        } else {
            0
        };
        Ok(peak
            .saturating_mul(64)
            .saturating_add(std::fs::metadata(&job.source).map_err(source_error)?.len())
            .saturating_add(16 * 1024 * 1024)
            .saturating_add(icc_bytes)
            .saturating_add(metadata_bytes))
    }
    fn execute(
        &self,
        job: &ImageJob,
        output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        // supports() inspects ICC using default preflight limits. Execution
        // instead validates once with the caller's actual scheduler budget.
        self.validate_job(job)?;
        cancel.check()?;
        limits.validate()?;
        let metadata = crate::metadata::prepare(job, limits)?;
        let profile = preserved_profile(job, limits)?;
        let info = self.probe(&job.source, limits)?;
        if self.estimate_memory(job, &info)? > limits.memory_budget_mb.saturating_mul(1024 * 1024) {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "raster admission estimate exceeds the memory budget",
            ));
        }
        let image = apply_operations(load(&job.source, limits)?, &job.operations, limits, cancel)?;
        encode_image(job, output, limits, cancel, image, metadata, profile)
    }
    fn preview_pixels(
        &self,
        job: &ImageJob,
        maximum_edge: u32,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<PreviewPixels> {
        let display = crate::preview::display_job(job, maximum_edge);
        let (image, profile) = self.process_file_pixels(&display, limits, cancel)?;
        // convert_srgb output already is sRGB; only preserve_icc can leave a
        // source profile that a display path must not ignore.
        let profile = (job.export.color == ColorPolicy::PreserveIcc)
            .then_some(profile)
            .flatten();
        crate::preview::finish(image, profile, maximum_edge, limits, cancel)
    }
}

fn encode_image(
    job: &ImageJob,
    output: &Path,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
    image: DynamicImage,
    metadata: crate::metadata::Metadata,
    profile: Option<Vec<u8>>,
) -> Result<Verification> {
    if let Some(profile) = &profile {
        let color = image.color();
        let channels = if job.export.color == ColorPolicy::TagSrgb {
            3
        } else {
            color.channel_count() - u8::from(color.has_alpha())
        };
        crate::icc::validate_color_channels(profile, channels)?;
    }
    let dims = image.dimensions();
    let file = BufWriter::new(File::create(output)?);
    let lossless = !matches!(job.export.encoder, EncoderConfig::Jpeg { .. });
    let expected = if lossless {
        Some(image.to_rgba8())
    } else {
        None
    };
    match job.export.encoder {
        EncoderConfig::Jpeg {
            quality,
            background,
        } => {
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(file, quality);
            attach_profile(&mut encoder, profile.as_deref())?;
            encoder
                .encode_image(&DynamicImage::ImageRgb8(flatten(&image, background)))
                .map_err(processing)?;
        }
        EncoderConfig::Png { compression } => {
            use image::codecs::png::{CompressionType, FilterType, PngEncoder};
            let compression = match compression {
                PngCompression::Fast => CompressionType::Fast,
                PngCompression::Default => CompressionType::Default,
                PngCompression::Best => CompressionType::Best,
            };
            let rgba = image.to_rgba8();
            let mut encoder = PngEncoder::new_with_quality(file, compression, FilterType::Adaptive);
            attach_profile(&mut encoder, profile.as_deref())?;
            encoder
                .write_image(
                    rgba.as_raw(),
                    dims.0,
                    dims.1,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(processing)?;
        }
        EncoderConfig::WebpLossless => {
            let rgba = image.to_rgba8();
            let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(file);
            attach_profile(&mut encoder, profile.as_deref())?;
            encoder
                .write_image(
                    rgba.as_raw(),
                    dims.0,
                    dims.1,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(processing)?;
        }
        EncoderConfig::Tiff => {
            let rgba = image.to_rgba8();
            // TIFF's encoder requires Seek; use a direct file instead of BufWriter.
            drop(file);
            let mut encoder = image::codecs::tiff::TiffEncoder::new(File::create(output)?);
            attach_profile(&mut encoder, profile.as_deref())?;
            encoder
                .write_image(
                    rgba.as_raw(),
                    dims.0,
                    dims.1,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(processing)?;
        }
        _ => {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "unsupported raster encoder",
            ));
        }
    }
    cancel.check()?;
    crate::metadata::write(output, &metadata, dims, limits, cancel)?;
    crate::metadata::verify(output, &metadata, limits, job.export.metadata)?;
    crate::icc::verify_profile(output, profile.as_deref(), limits)?;
    let mut output_limits = limits.clone();
    output_limits.max_input_bytes = limits.memory_budget_mb.saturating_mul(1024 * 1024);
    let decoded = load(output, &output_limits).map_err(|error| match error.kind() {
        ErrorKind::BudgetExceeded => error,
        _ => Error::coded(ErrorKind::VerificationFailed, error.to_string()),
    })?;
    if decoded.dimensions() != dims {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "output dimensions failed verification",
        ));
    }
    if expected.is_some_and(|pixels| pixels != decoded.to_rgba8()) {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "lossless output pixel/alpha verification failed",
        ));
    }
    let pixel_method = if lossless {
        "decoded RGBA8 pixels and alpha match"
    } else {
        "decoded JPEG dimensions match (lossy encoding)"
    };
    let icc_method = match (job.export.color, profile.as_deref()) {
        (ColorPolicy::PreserveIcc, Some(_)) => "ICC bytes match by independent readback",
        (ColorPolicy::PreserveIcc, None) => "no-profile: source and output have no ICC profile",
        (ColorPolicy::TagSrgb, Some(_)) => {
            "tag_srgb: standard sRGB profile verified by independent readback"
        }
        _ => "strip: independent readback confirms no ICC profile",
    };
    Ok(Verification {
        width: Some(dims.0),
        height: Some(dims.1),
        method: format!(
            "{pixel_method}; {icc_method}; {}",
            metadata.detail(job.export.metadata)
        ),
    })
}
