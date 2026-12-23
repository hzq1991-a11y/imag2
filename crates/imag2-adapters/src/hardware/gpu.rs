//! Each vendor, format, direction and depth has an independent still-image probe.
use super::{
    ImageCodec, Layout, alpha, bmff,
    codec::{Codec, EncodeOptions},
    heif,
    native::Vendor,
    readback,
    yuv::Region,
};
use crate::{LazyJxlBackend, VipsBackend, metadata, preview};
use imag2_core::*;
use image::DynamicImage;
use std::{
    fs,
    path::Path,
    sync::{Arc, OnceLock},
};

const MIB: u64 = 1024 * 1024;
type Probe<T> = OnceLock<std::result::Result<T, String>>;
#[derive(Default)]
struct Sessions {
    codec: Probe<Codec>,
    avif: [Probe<()>; 4],
    heic: [Probe<()>; 4],
    surfaces: [[Probe<()>; 2]; 2],
    // Probe IQ modes independently so a driver limitation cannot disable CQP.
    iq: [[[Probe<()>; 2]; 2]; 2],
    alpha: [Probe<()>; 2],
    alpha_decode: [Probe<()>; 2],
}
impl Sessions {
    fn probes(&self, format: ImageCodec) -> &[Probe<()>; 4] {
        match format {
            ImageCodec::Av1 => &self.avif,
            ImageCodec::Hevc => &self.heic,
        }
    }
}
pub(crate) struct Gpu {
    vendor: Vendor,
    pixels: Option<VipsBackend>,
    jxl: Arc<LazyJxlBackend>,
    threads: usize,
    format: ImageCodec,
    sessions: Arc<Sessions>,
}
fn jxl(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("jxl"))
}
fn explicit_loader(job: &ImageJob) -> Option<&str> {
    job.operations.iter().find_map(|op| match op {
        Operation::Vips { name, .. }
            if imag2_core::vips::find(name).is_some_and(|spec| spec.kind == "load") =>
        {
            Some(name.as_str())
        }
        _ => None,
    })
}

fn check_loader_route(job: &ImageJob) -> Result<()> {
    if explicit_loader(job).is_some()
        && (ImageCodec::from_path(&job.source).is_some() || jxl(&job.source))
    {
        return Err(Error::Invalid(
            "hardware HEIF/JXL sources use their dedicated decoder; cannot bind another loader"
                .into(),
        ));
    }
    Ok(())
}
fn encoding(job: &ImageJob) -> Option<EncodeOptions> {
    let (format, depth, quality, speed, chroma, quantization) = match job.export.encoder {
        EncoderConfig::Avif {
            bit_depth,
            quality,
            speed,
            chroma,
            quantization,
        } => (
            ImageCodec::Av1,
            bit_depth,
            quality,
            speed,
            chroma,
            quantization,
        ),
        EncoderConfig::Heic {
            bit_depth,
            quality,
            speed,
            chroma,
            quantization,
        } => (
            ImageCodec::Hevc,
            bit_depth,
            quality,
            speed,
            chroma,
            quantization,
        ),
        _ => return None,
    };
    Some(EncodeOptions {
        format,
        depth,
        quality,
        speed,
        chroma,
        quantization,
    })
}
/// The RGB fallback graph. A container-level rotation or mirror belongs to the
/// decode, so it precedes every user operation and the display resize.
fn processing(job: &ImageJob, transforms: Option<&heif::Transforms>) -> ImageJob {
    let mut graph = job.clone();
    // Container payloads are checked and written outside the pixel graph.
    graph.export.metadata = MetadataPolicy::Strip;
    graph.export.backend = BackendPreference::Vips;
    if encoding(job).is_some() || matches!(job.export.encoder, EncoderConfig::Jxl { .. }) {
        graph.export.encoder = EncoderConfig::Png {
            compression: PngCompression::Fast,
        };
    }
    if let Some(transforms) = transforms {
        let mut operations: Vec<Operation> = transforms.operations().collect();
        operations.append(&mut graph.operations);
        graph.operations = operations;
    }
    graph
}
fn prepare_metadata(
    job: &ImageJob,
    layout: Option<&Layout>,
    limits: &SchedulerConfig,
) -> Result<metadata::Metadata> {
    if job.export.metadata == MetadataPolicy::Strip {
        return Ok(Default::default());
    }
    let Some(layout) = layout else {
        return metadata::prepare(job, limits);
    };
    if layout.third_party {
        return Err(Error::coded(
            ErrorKind::UnsupportedPolicy,
            "third-party HEIF metadata layout is not supported for preservation. Choose strip",
        ));
    }
    let p = &layout.payloads;
    metadata::prepare_payloads(
        job,
        limits,
        metadata::Metadata::from_heif(p.exif.clone(), p.xmp.clone()),
    )
}

fn geometry(job: &ImageJob, info: &ImageInfo, limit: u64) -> Result<(u32, u32, u64)> {
    // Native geometry is an admission estimate, not a complete libvips header
    // evaluator. Do not claim predictable hardware output for these actions.
    if encoding(job).is_some() {
        VipsBackend::check_hardware_geometry(job)?;
    }
    let dims = VipsBackend::native_dimensions(job, info, limit)?;
    if encoding(job).is_some() {
        if encoding(job).is_some_and(|o| o.format == ImageCodec::Av1)
            && info.has_alpha
            && !removes_alpha(job)
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "hardware AVIF does not support alpha channels; use a libvips flatten action to composite alpha onto a background first",
            ));
        }
        if [dims.0, dims.1]
            .iter()
            .any(|n| !(256..=8192).contains(n) || n % 2 != 0)
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                format!(
                    "hardware AVIF/HEIC processed output is {}×{} (source {}×{}); requires even output dimensions in 256..8192, subject to device limits. Add an explicit resize or crop; raising --max-pixels or --memory-mb does not change encoder dimensions. An inside resize can still round one edge to an odd number; check both output edges",
                    dims.0, dims.1, info.width, info.height
                ),
            ));
        }
    }
    Ok(dims)
}

fn output_limits(limits: &SchedulerConfig) -> SchedulerConfig {
    SchedulerConfig {
        max_input_bytes: limits.memory_budget_mb * MIB / 2,
        ..limits.clone()
    }
}

fn removes_alpha(job: &ImageJob) -> bool {
    job.operations.iter().any(|op| {
        matches!(
            op,
            Operation::Vips { name, .. } if name == "flatten" || name == "extract_band"
        )
    })
}

fn require_opaque(image: &DynamicImage) -> Result<()> {
    if image.color().has_alpha() {
        return Err(Error::coded(
            ErrorKind::UnsupportedFormat,
            "hardware AVIF/HEIC requires an opaque processed image; use a libvips flatten action to composite alpha onto a background",
        ));
    }
    Ok(())
}

fn alpha_plane(image: &image::RgbaImage, cancel: &CancellationToken) -> Result<image::GrayImage> {
    let mut plane = image::GrayImage::new(image.width(), image.height());
    for (i, (value, pixel)) in plane.as_mut().iter_mut().zip(image.pixels()).enumerate() {
        if i % 65536 == 0 {
            cancel.check()?;
        }
        *value = pixel[3];
    }
    Ok(plane)
}
impl Gpu {
    pub(crate) fn adapters(
        pixels: Option<VipsBackend>,
        jxl: Arc<LazyJxlBackend>,
        threads: usize,
    ) -> impl Iterator<Item = Self> {
        [Vendor::Nvidia, Vendor::Intel]
            .into_iter()
            .flat_map(move |vendor| {
                let sessions = Arc::new(Sessions::default());
                [ImageCodec::Av1, ImageCodec::Hevc].map(|format| Self {
                    vendor,
                    pixels: pixels.clone(),
                    jxl: jxl.clone(),
                    threads,
                    format,
                    sessions: sessions.clone(),
                })
            })
    }
    fn validate(&self, job: &ImageJob) -> Result<()> {
        check_loader_route(job)?;
        if job.hardware_backend() != Some(self.id()) {
            return Err(Error::Unavailable(format!(
                "requires matching {} source or export and backend selection",
                self.id()
            )));
        }
        job.export.encoder.validate()?;
        if job.export.color == ColorPolicy::TagSrgb {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "tag_srgb is not supported for hardware AVIF/HEIC workflows; choose convert_srgb or unmanaged",
            ));
        }
        if let Some(options) = encoding(job)
            && options.quantization != Quantization::Standard
            && (!Vendor::SUPPORTED
                || (self.vendor == Vendor::Nvidia && std::env::var_os("IMAG2_FFMPEG").is_some()))
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "IQ / IQ+ requires native NVIDIA or Intel hardware. Unset IMAG2_FFMPEG for NVIDIA or choose standard quantization.",
            ));
        }
        match job.export.encoder {
            EncoderConfig::Avif {
                chroma: Chroma::Cs420 | Chroma::Cs420Hq,
                ..
            }
            | EncoderConfig::Heic {
                chroma: Chroma::Cs420 | Chroma::Cs420Hq,
                ..
            }
            | EncoderConfig::Png { .. }
            | EncoderConfig::Jpeg { .. }
            | EncoderConfig::Jpegli { .. }
            | EncoderConfig::Tiff
            | EncoderConfig::WebpLossless
            | EncoderConfig::Jxl { .. }
            | EncoderConfig::Vips { .. } => {}
            _ => {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "hardware AVIF/HEIC encoding requires 8/10-bit cs420 or cs420_hq; software export targets JPEG/jpegli/PNG/WebP/TIFF/JXL or libvips savers",
                ));
            }
        }
        if matches!(job.export.encoder, EncoderConfig::Jxl { .. }) {
            if job.export.metadata != MetadataPolicy::Strip {
                return Err(Error::coded(
                    ErrorKind::UnsupportedPolicy,
                    "JXL pixel encoding requires metadata=strip",
                ));
            }
            self.jxl.loaded()?.check_pixel_encode(job)?;
        }
        if job.export.metadata != MetadataPolicy::Strip
            && job
                .source
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("dng"))
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "DNG development requires metadata=strip",
            ));
        }
        if job.export.metadata != MetadataPolicy::Strip && jxl(&job.source) {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "JXL box metadata cannot be preserved in AVIF/HEIC. Select strip.",
            ));
        }
        for op in &job.operations {
            op.validate()?;
        }
        Ok(())
    }
    fn vips(&self) -> Result<&VipsBackend> {
        self.pixels.as_ref().ok_or_else(|| {
            Error::Unavailable("AVIF/HEIC requires libvips for pixel processing".into())
        })
    }
    fn require(&self, format: ImageCodec, encode: bool, depth: u8) -> Result<&Codec> {
        let index = match depth {
            8 => 0,
            10 => 2,
            _ => {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "unsupported AVIF/HEIC bit depth",
                ));
            }
        } + usize::from(!encode);
        let codec = self
            .sessions
            .codec
            .get_or_init(|| Codec::discover(self.vendor).map_err(|e| e.to_string()))
            .as_ref()
            .map_err(|e| Error::Unavailable(e.clone()))?;
        self.sessions.probes(format)[index]
            .get_or_init(|| {
                self.vips()
                    .and_then(|vips| {
                        codec.test(
                            vips,
                            format,
                            encode,
                            depth,
                            self.threads,
                            Quantization::Standard,
                        )
                    })
                    .map_err(|e| {
                        format!(
                            "{} {depth}-bit {}: {e}",
                            format.name(),
                            codec.label(format, encode)
                        )
                    })
            })
            .as_ref()
            .map_err(|e| Error::Unavailable(e.clone()))?;
        Ok(codec)
    }
    fn require_alpha(&self, codec: &Codec, depth: u8) -> Result<()> {
        let vendor = codec.direct().ok_or_else(|| Error::coded(
            ErrorKind::UnsupportedFormat,
            "HEIC alpha requires native NVIDIA or Intel; the FFmpeg bridge only supports opaque processed images",
        ))?;
        self.sessions.alpha[usize::from(depth == 10)]
            .get_or_init(|| {
                let run = || -> Result<()> {
                    let cancel = CancellationToken::default();
                    let limits = SchedulerConfig {
                        backend_threads: self.threads,
                        ..Default::default()
                    };
                    let dir = tempfile::tempdir()?;
                    let primary = dir.path().join("primary.heic");
                    let output = dir.path().join("alpha.heic");
                    let image = image::RgbaImage::from_fn(256, 256, |x, y| {
                        image::Rgba([
                            if x < 128 { 220 } else { 30 },
                            80,
                            160,
                            if y < 32 {
                                0
                            } else if y < 64 {
                                255
                            } else {
                                x as u8
                            },
                        ])
                    });
                    let rgb = DynamicImage::ImageRgba8(image.clone()).into_rgb8();
                    let options = EncodeOptions {
                        format: ImageCodec::Hevc,
                        depth,
                        quality: 90,
                        speed: Speed::Balanced,
                        chroma: Chroma::Cs420,
                        quantization: Quantization::Standard,
                    };
                    codec.encode(&rgb, &primary, options, self.threads, &cancel)?;
                    let plane = alpha_plane(&image, &cancel)?;
                    let raw = vendor.encode_alpha(&plane, depth, Speed::Balanced, &cancel)?;
                    alpha::write(
                        &primary,
                        &raw,
                        image.dimensions(),
                        depth,
                        &output,
                        &Default::default(),
                        &cancel,
                    )?;
                    let layout = ImageCodec::Hevc.inspect(&output, &limits)?;
                    if !layout.info.has_alpha {
                        return Err(Error::coded(
                            ErrorKind::VerificationFailed,
                            "HEIC alpha probe lost auxiliary image",
                        ));
                    }
                    readback::verify_alpha(&output, &image, depth, &limits, &cancel)?;
                    Ok(())
                };
                run().map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(|e| Error::Unavailable(format!("HEIC {depth}-bit alpha probe: {e}")))?;
        Ok(())
    }
    fn surfaces(&self) -> &[Probe<()>; 2] {
        &self.sessions.surfaces[usize::from(self.format == ImageCodec::Hevc)]
    }
    fn require_alpha_decode(&self, depth: u8) -> Result<&Codec> {
        let codec = self
            .sessions
            .codec
            .get_or_init(|| Codec::discover(self.vendor).map_err(|e| e.to_string()))
            .as_ref()
            .map_err(|e| Error::Unavailable(e.clone()))?;
        // Preserve the explicitly selected compatibility bridge's CPU RGBA route.
        let Some(vendor) = codec.direct() else {
            readback::probe_heif().map_err(Error::Unavailable)?;
            return Ok(codec);
        };
        if !matches!(depth, 8 | 10) {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "unsupported HEIC alpha bit depth",
            ));
        }
        self.sessions.alpha_decode[usize::from(depth == 10)]
            .get_or_init(|| {
                super::native::test_alpha_decode(vendor, depth, self.threads)
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(|e| Error::Unavailable(format!("HEIC {depth}-bit alpha decode probe: {e}")))?;
        Ok(codec)
    }
    pub(crate) fn probe_component(&self) -> ComponentStatus {
        for (slot, depth) in self.surfaces().iter().zip([8, 10]) {
            let enc = self.require(self.format, true, depth);
            let dec = self.require(self.format, false, depth);
            if let (Ok(codec), Ok(_)) = (enc, dec)
                && codec.direct().is_some()
            {
                slot.get_or_init(|| {
                    self.vips()
                        .and_then(|vips| codec.test_surface(vips, self.format, depth, self.threads))
                        .map_err(|e| e.to_string())
                });
            }
        }
        self.status()
    }
    fn admit(
        &self,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(ImageInfo, Option<(ImageCodec, Layout)>)> {
        cancel.check()?;
        limits.validate()?;
        let input = self.check_job(job, limits)?;
        self.vips()?.check_limits(limits, cancel)?;
        let info = match &input {
            Some((_, layout)) => layout.display_info(),
            None => self.probe_job(job, limits)?,
        };
        geometry(job, &info, limits.max_pixels)?;
        let mut estimate = self.estimate_memory(job, &info)?;
        // A clean aperture shrinks the display geometry but not the decoded
        // frame, so the reservation keeps the coded pixels the estimate above
        // does not see.
        if let Some((_, layout)) = &input {
            let coded = u64::from(layout.info.width).saturating_mul(u64::from(layout.info.height));
            let visible = u64::from(info.width).saturating_mul(u64::from(info.height));
            estimate = estimate.saturating_add(coded.saturating_sub(visible).saturating_mul(8));
        }
        if estimate > limits.memory_budget_mb * MIB {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "AVIF/HEIC job exceeds memory budget",
            ));
        }
        cancel.check()?;
        Ok((info, input))
    }
    fn decode(
        &self,
        job: &ImageJob,
        (format, layout): &(ImageCodec, Layout),
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, String)> {
        if layout.info.has_alpha {
            let codec = self.require_alpha_decode(layout.info.bits_per_channel)?;
            if let Some(vendor) = codec.direct() {
                let image = vendor.decode_alpha(&job.source, layout, limits, cancel)?;
                return Ok((
                    image,
                    format!(
                        "{} dual-item primary + full-range alpha Y to RGBA8",
                        codec.label(*format, false)
                    ),
                ));
            }
            let image = readback::decode_alpha(&job.source, layout, limits, cancel)?;
            return Ok((
                image,
                "libheif CPU HEVC with alpha to RGBA8 (explicit FFmpeg bridge)".into(),
            ));
        }
        self.require(*format, false, layout.info.bits_per_channel)?
            .decode(*format, &job.source, layout, limits.backend_threads, cancel)
    }
    fn pixels(
        &self,
        job: &ImageJob,
        input: Option<&(ImageCodec, Layout)>,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, Option<Vec<u8>>, String)> {
        let vips = self.vips()?;
        let graph = processing(job, input.map(|(_, layout)| &layout.transforms));
        let (image, profile, decoder) = if let Some(input) = input {
            // The SDK can decline a picture the container reader accepted, in
            // which case libheif produced these pixels instead.
            let (image, decoder) = self.decode(job, input, limits, cancel)?;
            (image, input.1.payloads.icc.clone(), decoder)
        } else if jxl(&job.source) {
            let (image, profile) = self
                .jxl
                .loaded()?
                .decode_for_processing(job, limits, cancel)?;
            (image, profile, String::new())
        } else {
            let (image, profile) = vips.process_file_pixels(&graph, limits, cancel)?;
            return Ok((image, profile, String::new()));
        };
        let (image, profile) = vips.process_pixels(image, profile, &graph, limits, cancel)?;
        Ok((image, profile, decoder))
    }
    fn check_job(
        &self,
        job: &ImageJob,
        limits: &SchedulerConfig,
    ) -> Result<Option<(ImageCodec, Layout)>> {
        self.validate(job)?;
        let vips = self.vips()?;
        let mut input = None;
        let mut graph = processing(job, None);
        if let Some(format) = ImageCodec::from_path(&job.source) {
            let layout = format.inspect(&job.source, limits)?;
            // Even a direct transcode needs the U8 graph for interactive preview.
            // The item transforms address the coded frame, so the graph is
            // validated from there; their own output is the display geometry.
            let mut info = layout.info.clone();
            info.bits_per_channel = 8;
            graph = processing(job, Some(&layout.transforms));
            prepare_metadata(job, Some(&layout), limits)?;
            vips.supports_pixels(&graph, &info, layout.payloads.icc.as_deref())?;
            if layout.info.has_alpha {
                self.require_alpha_decode(layout.info.bits_per_channel)?;
            } else {
                self.require(format, false, layout.info.bits_per_channel)?;
            }
            input = Some((format, layout));
        } else if jxl(&job.source) {
            let mut jxl_job = graph;
            jxl_job.export.backend = BackendPreference::Auto;
            self.jxl.supports(&jxl_job)?;
        } else {
            prepare_metadata(job, None, limits)?;
            vips.supports(&graph)?;
            if job.export.color == ColorPolicy::PreserveIcc
                && let Some(profile) = crate::icc::read_profile(&job.source, limits)?
            {
                crate::icc::validate_color_channels(&profile, 3)?;
            }
        }
        if let Some(options) = encoding(job) {
            let codec = self.require(options.format, true, options.depth)?;
            if options.quantization != Quantization::Standard {
                let mode = usize::from(options.quantization == Quantization::IqPlus);
                let depth = usize::from(options.depth == 10);
                self.sessions.iq[usize::from(options.format == ImageCodec::Hevc)][mode][depth]
                    .get_or_init(|| {
                        codec
                            .test(
                                vips,
                                options.format,
                                true,
                                options.depth,
                                self.threads,
                                options.quantization,
                            )
                            .map_err(|e| {
                                format!(
                                    "{} {:?} {}-bit probe failed: {e}",
                                    codec.label(options.format, true),
                                    options.quantization,
                                    options.depth
                                )
                            })
                    })
                    .as_ref()
                    .map_err(|e| Error::Unavailable(e.clone()))?;
            }
        }
        Ok(input)
    }
}
impl ProcessingBackend for Gpu {
    fn id(&self) -> &str {
        match (self.vendor, self.format) {
            (Vendor::Nvidia, ImageCodec::Av1) => "nvidia-avif",
            (Vendor::Nvidia, ImageCodec::Hevc) => "nvidia-heic",
            (Vendor::Intel, ImageCodec::Av1) => "intel-avif",
            (Vendor::Intel, ImageCodec::Hevc) => "intel-heic",
        }
    }
    fn version(&self) -> String {
        self.sessions
            .codec
            .get()
            .and_then(|r| r.as_ref().ok())
            .map_or_else(
                || "not probed".into(),
                |c| format!("{} / {} v14", c.version, self.format.name()),
            )
    }
    fn status(&self) -> ComponentStatus {
        let probes = self.sessions.probes(self.format);
        let describe = |i: usize| match probes[i].get() {
            Some(Ok(())) => "verified",
            Some(Err(e)) => e.as_str(),
            None => "not probed",
        };
        let available = probes.iter().any(|p| matches!(p.get(), Some(Ok(()))));
        let detail = match self.sessions.codec.get() {
            Some(Err(e)) => e.clone(),
            None => "not probed".into(),
            Some(Ok(codec)) => {
                let mut text = format!(
                    "single {} 4:2:0, RGB8 processing (cs420 / cs420_hq)",
                    self.format.name()
                );
                if let Some(vendor) = codec.direct() {
                    text.push_str(match vendor {
                        Vendor::Nvidia => {
                            ", conditional direct NV12/P010 transcode (CUDA crop/rotate/flip)"
                        }
                        Vendor::Intel => {
                            ", conditional direct NV12/P010 transcode (D3D11 crop, VPP rotate/flip)"
                        }
                    });
                }
                for (i, d) in [(0, 8), (2, 10)] {
                    text.push_str(&format!(
                        "; {d}-bit {} + {}: {}; {d}-bit {}: {}",
                        codec.label(self.format, true),
                        self.format.verifier(),
                        describe(i),
                        codec.label(self.format, false),
                        describe(i + 1)
                    ));
                    if codec.direct().is_some() {
                        let result = match self.surfaces()[i / 2].get() {
                            Some(Ok(())) => "passed",
                            Some(Err(e)) => e.as_str(),
                            None => "not probed",
                        };
                        text.push_str(&format!(
                            "; {d}-bit same-codec device frame + geometry: {result}"
                        ));
                    }
                    if self.format == ImageCodec::Hevc {
                        let alpha = match self.sessions.alpha[i / 2].get() {
                            Some(Ok(())) => "verified",
                            Some(Err(e)) => e.as_str(),
                            None => "not probed",
                        };
                        text.push_str(&format!("; {d}-bit full-range alpha auxiliary: {alpha}"));
                        let decode = match self.sessions.alpha_decode[i / 2].get() {
                            Some(Ok(())) => "verified",
                            Some(Err(e)) => e.as_str(),
                            None => "not probed",
                        };
                        text.push_str(&format!(
                            "; {d}-bit dual-item hardware alpha decode: {decode}"
                        ));
                    }
                }
                text
            }
        };
        ComponentStatus {
            id: self.id().into(),
            available,
            version: available.then(|| self.version()),
            detail,
        }
    }
    fn supports(&self, job: &ImageJob) -> Result<()> {
        self.check_job(job, &SchedulerConfig::default()).map(|_| ())
    }
    fn probe_job(&self, job: &ImageJob, limits: &SchedulerConfig) -> Result<ImageInfo> {
        check_loader_route(job)?;
        if ImageCodec::from_path(&job.source).is_some() || jxl(&job.source) {
            return self.probe(&job.source, limits);
        }
        // native_open charges original JPEG/WebP dimensions before applying
        // decoder-side shrink/scale, then returns the actual selected geometry.
        self.vips()?.probe_job(&processing(job, None), limits)
    }
    fn probe(&self, path: &Path, limits: &SchedulerConfig) -> Result<ImageInfo> {
        if let Some(format) = ImageCodec::from_path(path) {
            Ok(format.inspect(path, limits)?.display_info())
        } else if jxl(path) {
            self.jxl.probe(path, limits)
        } else {
            self.vips()?.probe(path, limits)
        }
    }
    fn estimate_memory(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        self.validate(job)?;
        let (width, height, peak) = geometry(job, info, u64::MAX)?;
        // A rotation or mirror only swaps the axes of the same pixel count, so
        // omitting it here cannot change the reservation for one graph.
        // Both sampling modes write a single NV12/P010 frame in one pass.
        let graph = processing(job, None);
        let mut estimate = self
            .vips()?
            .estimate_memory(&graph, info)?
            .saturating_add(peak.saturating_mul(8));
        if matches!(job.export.encoder, EncoderConfig::Jxl { .. }) {
            estimate = estimate.saturating_add(crate::JxlBackend::encode_memory(peak));
        }
        if jxl(&job.source) {
            let mut jxl_job = graph;
            jxl_job.export.backend = BackendPreference::Auto;
            estimate = estimate.max(self.jxl.estimate_memory(&jxl_job, info)?);
        }
        if info.bits_per_channel == 10 || encoding(job).is_some_and(|o| o.depth == 10) {
            estimate = estimate.saturating_add(peak.saturating_mul(8));
        }
        // HEIC actions may add alpha even to an opaque source. Reserve the
        // second stream, retained RGBA reference, Y input and two decoder planes.
        if info.has_alpha || encoding(job).is_some_and(|o| o.format == ImageCodec::Hevc) {
            estimate = estimate
                .saturating_add(peak.saturating_mul(40))
                .saturating_add(4 * MIB);
        }
        if ImageCodec::from_path(&job.source).is_some() {
            // oneVPL requires a writable copy of the compressed bitstream.
            let copies = if info.has_alpha {
                4
            } else if self.vendor == Vendor::Intel {
                2
            } else {
                1
            };
            let bytes = fs::metadata(&job.source)
                .map_err(crate::source_error)?
                .len();
            estimate = estimate.saturating_add(bytes.saturating_mul(copies));
        }
        if job.export.metadata != MetadataPolicy::Strip {
            estimate = estimate.saturating_add(metadata::MAX_METADATA_BYTES * 8);
        }
        if job.export.color == ColorPolicy::PreserveIcc
            || ImageCodec::from_path(&job.source).is_some()
        {
            estimate = estimate.saturating_add(crate::icc::MAX_PROFILE_BYTES * 4);
        }
        if let Some(options) = encoding(job)
            && (options.quantization == Quantization::IqPlus
                || (options.quantization == Quantization::Iq && self.vendor == Vendor::Intel))
        {
            let block = if options.format == ImageCodec::Hevc {
                32
            } else {
                64
            };
            estimate += u64::from(width.div_ceil(8) * height.div_ceil(8)) * 8
                + u64::from(width.div_ceil(block) * height.div_ceil(block)) * 5;
        }
        Ok(estimate.saturating_add(160 * MIB))
    }
    fn execute(
        &self,
        job: &ImageJob,
        output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        let (info, input) = self.admit(job, limits, cancel)?;
        let vips = self.vips()?;
        let metadata = prepare_metadata(job, input.as_ref().map(|(_, layout)| layout), limits)?;
        let Some(options) = encoding(job) else {
            let input = input
                .as_ref()
                .ok_or_else(|| Error::Invalid("expected AVIF or HEIC input".into()))?;
            let (image, decoder) = self.decode(job, input, limits, cancel)?;
            let graph = processing(job, Some(&input.1.transforms));
            let mut verified = if matches!(job.export.encoder, EncoderConfig::Jxl { .. }) {
                let (image, profile) = vips.process_pixels(
                    image,
                    input.1.payloads.icc.clone(),
                    &graph,
                    limits,
                    cancel,
                )?;
                self.jxl
                    .loaded()?
                    .encode_pixels(job, output, limits, cancel, image, profile)?
            } else {
                vips.execute_with_metadata(
                    image,
                    input.1.payloads.icc.clone(),
                    &graph,
                    (&metadata, job.export.metadata),
                    output,
                    limits,
                    cancel,
                )?
            };
            verified.method = format!(
                "{decoder} {}-bit to RGB8; {}",
                info.bits_per_channel, verified.method
            );
            return Ok(verified);
        };
        let (width, height, _) = geometry(job, &info, limits.max_pixels)?;
        let dir = tempfile::tempdir()?;
        let encoded = dir
            .path()
            .join("frame")
            .with_extension(job.export.encoder.extension());
        let codec = self.require(options.format, true, options.depth)?;
        // Both directions use the same probed transport for this vendor. Select
        // the route before decoding. A driver failure never retries via RGB.
        // Every orthogonal map is expressible on both vendors: NVIDIA in a CUDA
        // kernel, Intel in the video processing pipe.
        let direct = input.as_ref().and_then(|(format, layout)| {
            if layout.info.has_alpha {
                return None;
            }
            if job.export.color == ColorPolicy::ConvertSrgb && layout.payloads.icc.is_some() {
                return None;
            }
            let vendor = codec.direct()?;
            let region = Region::plan(layout, options.depth, &job.operations)?;
            Some((vendor, *format, layout, region))
        });
        let mut route = None;
        if let Some((vendor, format, layout, region)) = direct {
            if region.size != (width, height) {
                return Err(Error::coded(
                    ErrorKind::VerificationFailed,
                    "YUV dimensions differ from preflight",
                ));
            }
            let plane = if options.depth == 8 { "NV12" } else { "P010" };
            match vendor.transcode(
                (format, &job.source, layout),
                &region,
                &encoded,
                options,
                cancel,
            ) {
                Ok(()) => {
                    let operation = if !region.translated() {
                        if layout.transforms.is_identity() {
                            " orthogonal transform"
                        } else {
                            " container orientation and orthogonal transform"
                        }
                    } else if region.size != (info.width, info.height) {
                        " aligned crop"
                    } else {
                        ""
                    };
                    let device = match vendor {
                        Vendor::Nvidia => "CUDA device memory",
                        Vendor::Intel if region.translated() => "D3D11 device memory",
                        Vendor::Intel => "D3D11 device memory, VPP geometry",
                    };
                    let stats = if vendor == Vendor::Intel
                        && options.quantization != Quantization::Standard
                    {
                        ", luma readback"
                    } else {
                        ""
                    };
                    route = Some(format!(
                        "{} to direct {plane}{operation} ({device}{stats}); {} from {plane}; no chroma resampling",
                        codec.label(format, false),
                        codec.label(options.format, true)
                    ));
                }
                // A third-party picture can sit below the SDK's own minimum
                // frame size. Our own outputs never can: there a driver failure
                // must surface instead of silently taking the RGB route.
                Err(error)
                    if layout.third_party
                        && options.quantization == Quantization::Standard
                        && error.kind() == ErrorKind::ProcessingFailed => {}
                Err(error) => return Err(error),
            }
            if route.is_none() {
                // A partial write is possible before the driver gives up.
                match fs::remove_file(&encoded) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        let mut profile = None;
        let mut alpha_reference = None;
        let route = if let Some(route) = route {
            if job.export.color == ColorPolicy::PreserveIcc {
                profile = input.as_ref().and_then(|(_, l)| l.payloads.icc.clone());
            }
            route
        } else {
            let (image, target, decoder) = self.pixels(job, input.as_ref(), limits, cancel)?;
            // Alpha eligibility belongs to the processed pixels: a libvips
            // flatten/extract action may have removed the source alpha band.
            // Never let into_rgb8 silently discard alpha that remains.
            if options.format == ImageCodec::Av1 {
                require_opaque(&image)?;
            }
            if job.export.color == ColorPolicy::PreserveIcc {
                profile = target;
            }
            let image = if image.color().has_alpha() {
                self.require_alpha(codec, options.depth)?;
                let rgba = image.into_rgba8();
                let rgb = DynamicImage::ImageRgba8(rgba.clone()).into_rgb8();
                alpha_reference = Some(rgba);
                rgb
            } else {
                image.into_rgb8()
            };
            if image.dimensions() != (width, height) {
                return Err(Error::coded(
                    ErrorKind::VerificationFailed,
                    "processed dimensions differ from preflight",
                ));
            }
            codec.encode(&image, &encoded, options, limits.backend_threads, cancel)?;
            let decode = if decoder.is_empty() {
                String::new()
            } else {
                format!("{decoder} {}-bit to RGB8; ", info.bits_per_channel)
            };
            let sampling = if options.chroma == Chroma::Cs420Hq {
                "high-quality chroma sampling (cs420_hq)"
            } else {
                "standard chroma sampling (cs420)"
            };
            format!(
                "{decode}{} from RGB8; {sampling}",
                codec.label(options.format, true)
            )
        };
        cancel.check()?;
        if let Some(bytes) = &profile {
            crate::icc::validate_color_channels(bytes, 3)?;
        }
        let alpha_verification = if let Some(reference) = &alpha_reference {
            let vendor = codec.direct().ok_or_else(|| {
                Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "HEIC alpha requires a native NVIDIA or Intel encoder",
                )
            })?;
            let plane = alpha_plane(reference, cancel)?;
            let stream = vendor.encode_alpha(&plane, options.depth, options.speed, cancel)?;
            drop(plane);
            let combined = dir.path().join("alpha.heic");
            alpha::write(
                &encoded,
                &stream,
                (width, height),
                options.depth,
                &combined,
                &bmff::Payloads {
                    exif: metadata.exif.clone(),
                    xmp: metadata.xmp.clone(),
                    icc: profile.clone(),
                },
                cancel,
            )?;
            drop(stream);
            let verified = readback::verify_alpha(
                &combined,
                reference,
                options.depth,
                &output_limits(limits),
                cancel,
            )?;
            cancel.check()?;
            fs::copy(&combined, output)?;
            Some(verified)
        } else {
            if metadata.exif.is_some() || metadata.xmp.is_some() || profile.is_some() {
                bmff::write(
                    options.format,
                    &encoded,
                    metadata.exif.as_deref(),
                    metadata.xmp.as_deref(),
                    profile.as_deref(),
                )?;
            }
            fs::copy(&encoded, output)?;
            codec_verify(vips, output, (width, height), options, limits, cancel)?;
            None
        };
        let bounds = output_limits(limits);
        let actual = bmff::read(options.format, output, &bounds)
            .map_err(|e| Error::coded(ErrorKind::VerificationFailed, e.to_string()))?;
        if actual.exif != metadata.exif || actual.xmp != metadata.xmp || actual.icc != profile {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "AVIF/HEIC EXIF, XMP or ICC bytes differ from the requested payloads",
            ));
        }
        if job.export.metadata == MetadataPolicy::RemoveGps
            && let Some(exif) = &actual.exif
        {
            crate::exif::verify_gps_absent(exif)
                .map_err(|e| Error::coded(ErrorKind::VerificationFailed, e.to_string()))?;
        }
        cancel.check()?;
        let tuning = match (self.vendor, options.quantization, options.format) {
            (_, Quantization::Standard, _) => "",
            (Vendor::Nvidia, Quantization::Iq, _) => "; IQ spatial AQ strength 4",
            (Vendor::Nvidia, Quantization::IqPlus, ImageCodec::Av1) => "; IQ+ 64x64 delta QP map",
            (Vendor::Nvidia, Quantization::IqPlus, ImageCodec::Hevc) => "; IQ+ 32x32 delta QP map",
            (Vendor::Intel, Quantization::Iq, ImageCodec::Av1) => "; IQ AV1 segmentation",
            (Vendor::Intel, Quantization::IqPlus, ImageCodec::Av1) => "; IQ+ AV1 segmentation",
            (Vendor::Intel, Quantization::Iq, ImageCodec::Hevc) => "; IQ HEVC ROI",
            (Vendor::Intel, Quantization::IqPlus, ImageCodec::Hevc) => "; IQ+ HEVC ROI",
        };
        let policy = if job.export.metadata == MetadataPolicy::Strip {
            "metadata stripped"
        } else {
            metadata.detail(job.export.metadata)
        };
        let color = match job.export.color {
            ColorPolicy::Unmanaged => "unmanaged",
            ColorPolicy::PreserveIcc if profile.is_some() => "RGB ICC preserved and verified",
            ColorPolicy::PreserveIcc => "preserve_icc: no-profile",
            ColorPolicy::TagSrgb => "tag_srgb",
            ColorPolicy::ConvertSrgb => "sRGB output",
        };
        Ok(Verification {
            width: Some(width),
            height: Some(height),
            method: format!(
                "{route}{tuning}; {} {} {}-bit 4:2:0 primary nclx 1/13/1 limited; {policy}; {color}; independent {} full decode{}",
                if alpha_verification.is_some() {
                    "dual-item"
                } else {
                    "single"
                },
                options.format.name(),
                options.depth,
                options.format.verifier(),
                alpha_verification.map_or(String::new(), |s| format!(
                    "; hardware alpha Q100 standard; {s}"
                ))
            ),
        })
    }
    fn preview_pixels(
        &self,
        job: &ImageJob,
        edge: u32,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<PreviewPixels> {
        let (_, input) = self.admit(job, limits, cancel)?;
        let mut display = preview::display_job(job, edge);
        // The hardware decoder already produces sRGB RGB8 for an untagged
        // still. An identity LCMS transform over the entire frame produces
        // no useful display profile for the list's tiny RGBA buffer.
        if edge == 96
            && matches!(
                job.operations.as_slice(),
                [Operation::Resize {
                    width: 96,
                    height: 96,
                    fit: Fit::Inside,
                    upscale: false
                }]
            )
            && display.export.color == ColorPolicy::ConvertSrgb
            && input
                .as_ref()
                .is_some_and(|(_, layout)| layout.payloads.icc.is_none())
        {
            display.export.color = ColorPolicy::Unmanaged;
        }
        let (image, profile, _) = self.pixels(&display, input.as_ref(), limits, cancel)?;
        preview::finish(
            image,
            profile.filter(|_| job.export.color == ColorPolicy::PreserveIcc),
            edge,
            limits,
            cancel,
        )
    }
}
use super::codec::verify as codec_verify;

#[cfg(test)]
mod alpha_policy_tests {
    use super::*;
    use image::RgbImage;
    use std::path::PathBuf;

    fn info(has_alpha: bool) -> ImageInfo {
        ImageInfo {
            width: 514,
            height: 320,
            channels: if has_alpha { 4 } else { 3 },
            bits_per_channel: 8,
            frames: 1,
            format: "png".into(),
            has_alpha,
        }
    }

    fn job(operation: Option<Operation>) -> ImageJob {
        ImageJob {
            source: PathBuf::from("alpha.png"),
            operations: operation.into_iter().collect(),
            export: ExportSpec {
                encoder: EncoderConfig::Avif {
                    quality: 75,
                    bit_depth: 8,
                    chroma: Chroma::Cs420,
                    speed: Speed::Balanced,
                    quantization: Quantization::Standard,
                },
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::ConvertSrgb,
                backend: BackendPreference::Auto,
                naming: "{stem}_out.{ext}".into(),
            },
        }
    }

    #[test]
    fn flatten_defers_alpha_rejection_to_the_processed_pixels() {
        let flatten = Operation::Vips {
            name: "flatten".into(),
            args: Default::default(),
        };
        assert!(geometry(&job(Some(flatten)), &info(true), 100_000_000).is_ok());
        let plain = job(Some(Operation::Rotate { degrees: 90 }));
        let error = geometry(&plain, &info(true), 100_000_000).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedFormat);
    }

    #[test]
    fn large_source_requires_explicit_even_resize_separate_from_pixel_budget() {
        let mut source = info(false);
        source.width = 8742;
        source.height = 11656;
        let plain = job(None);
        let error = geometry(&plain, &source, 120_000_000).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedFormat);
        for detail in ["8742×11656", "256..8192", "explicit resize", "--max-pixels"] {
            assert!(error.to_string().contains(detail), "{error}");
        }
        let resize = job(Some(Operation::Resize {
            width: 8192,
            height: 8192,
            fit: Fit::Inside,
            upscale: false,
        }));
        let (width, height, _) = geometry(&resize, &source, 120_000_000).unwrap();
        assert_eq!((width, height), (6144, 8192));
        assert_eq!(
            geometry(&resize, &source, 100_000_000).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
        source.width = 8743; // Aspect-fit rounding yields an odd width, which stays rejected.
        assert_eq!(
            geometry(&resize, &source, 120_000_000).unwrap_err().kind(),
            ErrorKind::UnsupportedFormat
        );
    }

    #[test]
    fn final_alpha_is_still_rejected_before_encoding() {
        assert!(require_opaque(&DynamicImage::ImageRgb8(RgbImage::new(1, 1))).is_ok());
        let error =
            require_opaque(&DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1))).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedFormat);
        assert!(error.to_string().contains("flatten"));
    }

    #[test]
    fn heic_accepts_alpha_after_actions_but_avif_stays_opaque() {
        let mut heic = job(None);
        heic.export.encoder = EncoderConfig::Heic {
            quality: 75,
            bit_depth: 8,
            chroma: Chroma::Cs420,
            speed: Speed::Balanced,
            quantization: Quantization::Standard,
        };
        assert!(geometry(&heic, &info(true), 100_000_000).is_ok());
        assert!(geometry(&job(None), &info(true), 100_000_000).is_err());
    }

    fn native(name: &str, args: &[(&str, &str)]) -> Operation {
        Operation::Vips {
            name: name.into(),
            args: args
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
        }
    }

    #[test]
    fn native_geometry_matches_action_order_and_retains_intermediate_budget() {
        let mut graph = job(None);
        graph.operations = vec![
            native("resize", &[("scale", "2")]),
            native("rot", &[("angle", "d90")]),
            Operation::Crop {
                x: 0,
                y: 0,
                width: 512,
                height: 768,
            },
            native(
                "extract_area",
                &[
                    ("left", "0"),
                    ("top", "0"),
                    ("width", "256"),
                    ("height", "512"),
                ],
            ),
        ];
        assert_eq!(
            geometry(&graph, &info(false), 1_000_000).unwrap(),
            (256, 512, 1028 * 640)
        );
        assert_eq!(
            geometry(&graph, &info(false), 600_000).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
        let display = preview::display_job(&graph, 96);
        assert_eq!(
            VipsBackend::native_dimensions(&display, &info(false), 1_000_000).unwrap(),
            (48, 96, 1028 * 640)
        );
    }

    #[test]
    fn native_geometry_keeps_builtin_cover_intermediate_peak() {
        let mut graph = job(None);
        graph.operations = vec![Operation::Resize {
            width: 256,
            height: 512,
            fit: Fit::Cover,
            upscale: true,
        }];
        assert_eq!(
            geometry(&graph, &info(false), 400_000).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
    }

    #[test]
    fn output_readback_uses_memory_bound_without_relaxing_pixels() {
        let limits = SchedulerConfig {
            max_input_bytes: 1024,
            max_pixels: 500_000,
            memory_budget_mb: 256,
            ..Default::default()
        };
        let output = output_limits(&limits);
        assert_eq!(output.max_input_bytes, 128 * MIB);
        assert_eq!(output.max_pixels, limits.max_pixels);
        assert_eq!(output.memory_budget_mb, limits.memory_budget_mb);
        assert_eq!(output.backend_threads, limits.backend_threads);
    }

    #[test]
    fn native_loaders_cannot_bypass_dedicated_heif_or_jxl_decoders() {
        let mut graph = job(Some(native("jpegload", &[("shrink", "2")])));
        for name in ["source.heic", "source.HEIF", "source.avif", "source.jxl"] {
            graph.source = PathBuf::from(name);
            assert!(check_loader_route(&graph).is_err(), "{name}");
        }
        graph.source = PathBuf::from("source.jpg");
        assert!(check_loader_route(&graph).is_ok());
    }

    #[test]
    fn hardware_rejects_geometry_without_a_verified_prediction() {
        for name in ["affine", "similarity", "rotate", "rot45", "text"] {
            let graph = job(Some(native(name, &[])));
            assert_eq!(
                geometry(&graph, &info(false), 1_000_000)
                    .unwrap_err()
                    .kind(),
                ErrorKind::UnsupportedFormat
            );
        }
    }
}
