//! Each vendor, format, direction and depth has an independent still-image probe.
use super::{
    ImageCodec, Layout, bmff,
    codec::{Codec, EncodeOptions},
    heif,
    native::Vendor,
    yuv::Region,
};
use crate::{LazyJxlBackend, VipsBackend, metadata, preview, raster::output_dimensions};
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
    if encoding(job).is_some() {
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
    let dims = output_dimensions(info.width, info.height, &job.operations, limit)?;
    if encoding(job).is_some() {
        if info.has_alpha {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "hardware AVIF/HEIC does not support alpha channels",
            ));
        }
        if [dims.0, dims.1]
            .iter()
            .any(|n| !(256..=8192).contains(n) || n % 2 != 0)
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "hardware AVIF/HEIC requires even output dimensions in 256..8192; adjust crop or resize",
            ));
        }
    }
    Ok(dims)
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
            | EncoderConfig::Tiff
            | EncoderConfig::WebpLossless => {}
            _ => {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "hardware encoding requires AVIF/HEIC 8/10-bit cs420 or cs420_hq; decode targets JPEG/PNG/WebP/TIFF or AVIF/HEIC",
                ));
            }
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
    fn surfaces(&self) -> &[Probe<()>; 2] {
        &self.sessions.surfaces[usize::from(self.format == ImageCodec::Hevc)]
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
            self.require(format, false, layout.info.bits_per_channel)?;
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
                |c| format!("{} / {} v11", c.version, self.format.name()),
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
        if job
            .source
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("dng"))
        {
            return self.vips()?.probe_job(&processing(job, None), limits);
        }
        self.probe(&job.source, limits)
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
        if jxl(&job.source) {
            let mut jxl_job = graph;
            jxl_job.export.backend = BackendPreference::Auto;
            estimate = estimate.max(self.jxl.estimate_memory(&jxl_job, info)?);
        }
        if info.bits_per_channel == 10 || encoding(job).is_some_and(|o| o.depth == 10) {
            estimate = estimate.saturating_add(peak.saturating_mul(8));
        }
        if ImageCodec::from_path(&job.source).is_some() {
            // oneVPL requires a writable copy of the compressed bitstream.
            let copies = if self.vendor == Vendor::Intel { 2 } else { 1 };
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
            let mut verified = vips.execute_with_metadata(
                image,
                input.1.payloads.icc.clone(),
                &graph,
                (&metadata, job.export.metadata),
                output,
                limits,
                cancel,
            )?;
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
        let route = if let Some(route) = route {
            if job.export.color == ColorPolicy::PreserveIcc {
                profile = input.as_ref().and_then(|(_, l)| l.payloads.icc.clone());
            }
            route
        } else {
            let (image, target, decoder) = self.pixels(job, input.as_ref(), limits, cancel)?;
            if job.export.color == ColorPolicy::PreserveIcc {
                profile = target;
            }
            let image = image.into_rgb8();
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
        let bounds = SchedulerConfig {
            max_input_bytes: limits.memory_budget_mb * MIB / 2,
            ..limits.clone()
        };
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
                "{route}{tuning}; single {} {}-bit 4:2:0 nclx 1/13/1 limited; {policy}; {color}; independent {} full decode",
                options.format.name(),
                options.depth,
                options.format.verifier()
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
