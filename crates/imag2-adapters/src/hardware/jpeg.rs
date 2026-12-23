//! Explicit Intel hardware baseline JPEG and NVIDIA Hybrid decode-only paths.
//! Missing hardware never falls back to another decoder. Software encoders are
//! used only through the explicit NVIDIA or non-JPEG targets below.
use super::{jpeg_native, jpeg_nvidia_native, yuv};
use crate::{VipsBackend, preview};
use imag2_core::*;
use image::{DynamicImage, ImageDecoder, RgbImage, codecs::jpeg::JpegDecoder};
use std::{
    fs::{self, File},
    io::{Cursor, Read, Write},
    path::Path,
    sync::OnceLock,
};

const MIB: u64 = 1024 * 1024;
const MAX_BYTES: u64 = 512 * MIB;
const MAX_HEADER: usize = 16 * 1024 * 1024;
type Probe = OnceLock<std::result::Result<(), String>>;

#[cfg(test)]
#[path = "jpeg_performance_tests.rs"]
mod performance_tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum JpegVendor {
    Intel,
    Nvidia,
}
impl JpegVendor {
    fn id(self) -> &'static str {
        match self {
            Self::Intel => "intel-jpeg",
            Self::Nvidia => "nvidia-jpeg",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Intel => "Intel",
            Self::Nvidia => "NVIDIA",
        }
    }
    fn decode_route(self) -> &'static str {
        match self {
            Self::Intel => "oneVPL HW JPEG decode; ",
            Self::Nvidia => "NVIDIA JPEG Hybrid (CUDA+CPU) decode; ",
        }
    }
}

fn unsupported(message: impl Into<String>) -> Error {
    Error::coded(ErrorKind::UnsupportedFormat, message)
}

/// EXIF orientation first, then explicit user operations, in the same order as
/// image::DynamicImage::apply_orientation followed by the libvips pixel graph.
fn orientation_operations(orientation: image::metadata::Orientation) -> Vec<Operation> {
    use image::metadata::Orientation;
    match orientation {
        Orientation::NoTransforms => vec![],
        Orientation::Rotate90 => vec![Operation::Rotate { degrees: 90 }],
        Orientation::Rotate180 => vec![Operation::Rotate { degrees: 180 }],
        Orientation::Rotate270 => vec![Operation::Rotate { degrees: 270 }],
        Orientation::FlipHorizontal => vec![Operation::Flip {
            axis: Axis::Horizontal,
        }],
        Orientation::FlipVertical => vec![Operation::Flip {
            axis: Axis::Vertical,
        }],
        Orientation::Rotate90FlipH => vec![
            Operation::Rotate { degrees: 90 },
            Operation::Flip {
                axis: Axis::Horizontal,
            },
        ],
        Orientation::Rotate270FlipH => vec![
            Operation::Rotate { degrees: 270 },
            Operation::Flip {
                axis: Axis::Horizontal,
            },
        ],
    }
}

fn budget() -> Error {
    Error::coded(
        ErrorKind::BudgetExceeded,
        "JPEG exceeds byte, pixel or memory budget",
    )
}
fn jpeg(path: &Path) -> Result<bool> {
    let mut file = File::open(path).map_err(crate::source_error)?;
    let mut header = [0; 12];
    let mut used = 0;
    while used < header.len() {
        let read = file
            .read(&mut header[used..])
            .map_err(crate::source_error)?;
        if read == 0 {
            break;
        }
        used += read;
    }
    let header = &header[..used];
    if header.get(4..8) == Some(b"ftyp")
        || header.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
        || header.starts_with(&[0xff, 0x0a])
    {
        return Err(unsupported(
            "JPEG hardware path does not accept HEIF or JXL sources",
        ));
    }
    // A renamed JPEG must still pass our profile parser and hardware decoder.
    // A JPEG extension with another signature also stays on the strict parser.
    Ok(header.starts_with(&[0xff, 0xd8]) || imag2_core::is_jpeg_filename(path))
}
fn dimensions((width, height): (u32, u32)) -> Result<()> {
    if !(16..=8192).contains(&width) || !(16..=8192).contains(&height) || (width | height) & 1 != 0
    {
        return Err(unsupported(
            "JPEG hardware path requires even dimensions from 16 through 8192",
        ));
    }
    Ok(())
}

/// One baseline, interleaved, 8-bit YCbCr 4:2:0 scan, with no trailing image.
/// Parse entropy framing too: a second scan or concatenated JPEG is rejected.
fn inspect(bytes: &[u8]) -> Result<(u32, u32)> {
    let bad = || {
        unsupported("JPEG hardware path requires one baseline 8-bit YCbCr 4:2:0 interleaved JPEG")
    };
    if !bytes.starts_with(&[0xff, 0xd8]) || bytes.len() as u64 > MAX_BYTES {
        return Err(bad());
    }
    let mut at = 2;
    let mut size = None;
    let mut quant = false;
    let mut huffman = false;
    loop {
        if at > MAX_HEADER || bytes.get(at) != Some(&0xff) {
            return Err(bad());
        }
        while bytes.get(at) == Some(&0xff) {
            at += 1;
        }
        let marker = *bytes.get(at).ok_or_else(bad)?;
        at += 1;
        if marker == 0 || marker == 0xd8 || marker == 0xd9 || (0xd0..=0xd7).contains(&marker) {
            return Err(bad());
        }
        let length_bytes = bytes.get(at..at + 2).ok_or_else(bad)?;
        let length = usize::from(u16::from_be_bytes([length_bytes[0], length_bytes[1]]));
        if length < 2 {
            return Err(bad());
        }
        let end = at.checked_add(length).ok_or_else(bad)?;
        let body = bytes.get(at + 2..end).ok_or_else(bad)?;
        if end > MAX_HEADER {
            return Err(bad());
        }
        match marker {
            0xc0 => {
                if size.is_some()
                    || body.len() != 15
                    || body[0] != 8
                    || body[5] != 3
                    || body[6] != 1
                    || body[7] != 0x22
                    || body[9] != 2
                    || body[10] != 0x11
                    || body[12] != 3
                    || body[13] != 0x11
                    || [body[8], body[11], body[14]].iter().any(|&id| id > 3)
                {
                    return Err(bad());
                }
                let height = u32::from(u16::from_be_bytes([body[1], body[2]]));
                let width = u32::from(u16::from_be_bytes([body[3], body[4]]));
                dimensions((width, height))?;
                size = Some((width, height));
            }
            0xc4 => huffman = !body.is_empty(),
            0xdb => quant = !body.is_empty(),
            0xdd if body.len() == 2 => {}
            0xda => {
                if size.is_none()
                    || !quant
                    || !huffman
                    || body.len() != 10
                    || body[0] != 3
                    || body[1] != 1
                    || body[3] != 2
                    || body[5] != 3
                    || body[7..] != [0, 63, 0]
                    || [body[2], body[4], body[6]].iter().any(|&v| v & 0xcc != 0)
                {
                    return Err(bad());
                }
                at = end;
                while at < bytes.len() {
                    if bytes[at] != 0xff {
                        at += 1;
                        continue;
                    }
                    at += 1;
                    while bytes.get(at) == Some(&0xff) {
                        at += 1;
                    }
                    match bytes.get(at).copied() {
                        Some(0) | Some(0xd0..=0xd7) => at += 1,
                        Some(0xd9) if at + 1 == bytes.len() => return size.ok_or_else(bad),
                        _ => return Err(bad()),
                    }
                }
                return Err(bad());
            }
            0xe0..=0xef => {
                if marker == 0xee
                    && body.starts_with(b"Adobe")
                    && (body.len() != 12 || body[11] != 1)
                {
                    return Err(unsupported(
                        "JPEG hardware path does not accept Adobe RGB or YCCK JPEG",
                    ));
                }
                // MPO advertises multiple pictures even if one scan is visible.
                if marker == 0xe2 && body.starts_with(b"MPF\0") {
                    return Err(unsupported("JPEG hardware path does not accept MPO images"));
                }
            }
            0xfe => {}
            _ => return Err(bad()),
        }
        at = end;
    }
}

fn retained(path: &Path, limits: &SchedulerConfig, cancel: &CancellationToken) -> Result<Vec<u8>> {
    limits.validate()?;
    cancel.check()?;
    let mut file = File::open(path).map_err(crate::source_error)?;
    let length = file.metadata()?.len();
    let memory = limits.memory_budget_mb.saturating_mul(MIB);
    let max = limits
        .max_input_bytes
        .min(MAX_BYTES)
        .min(memory.saturating_sub(160 * MIB) / 4);
    if length == 0 || length > max {
        return Err(budget());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length as usize)
        .map_err(|_| budget())?;
    bytes.resize(length as usize, 0);
    for block in bytes.chunks_mut(MIB as usize) {
        cancel.check()?;
        file.read_exact(block).map_err(crate::source_error)?;
    }
    if file.read(&mut [0])? != 0 {
        return Err(Error::coded(
            ErrorKind::SourceChanged,
            "JPEG length changed during read",
        ));
    }
    cancel.check()?;
    Ok(bytes)
}

fn source_info(
    bytes: &[u8],
    limits: &SchedulerConfig,
) -> Result<(ImageInfo, image::metadata::Orientation)> {
    let (width, height) = inspect(bytes)?;
    if u64::from(width) * u64::from(height) > limits.max_pixels {
        return Err(budget());
    }
    let mut decoder = JpegDecoder::new(Cursor::new(bytes)).map_err(crate::source_error)?;
    if decoder.dimensions() != (width, height) || decoder.color_type() != image::ColorType::Rgb8 {
        return Err(unsupported(
            "JPEG software header disagrees with hardware input profile",
        ));
    }
    let orientation = decoder.orientation().map_err(crate::source_error)?;
    let mut image = ImageInfo {
        width,
        height,
        channels: 3,
        bits_per_channel: 8,
        frames: 1,
        format: "jpeg".into(),
        has_alpha: false,
    };
    if matches!(
        orientation,
        image::metadata::Orientation::Rotate90
            | image::metadata::Orientation::Rotate270
            | image::metadata::Orientation::Rotate90FlipH
            | image::metadata::Orientation::Rotate270FlipH
    ) {
        std::mem::swap(&mut image.width, &mut image.height);
    }
    Ok((image, orientation))
}

fn graph(job: &ImageJob) -> ImageJob {
    let mut graph = job.clone();
    graph.export.backend = BackendPreference::Auto;
    graph.export.encoder = EncoderConfig::Png {
        compression: PngCompression::Fast,
    };
    graph
}

pub(crate) struct JpegBackend {
    vendor: JpegVendor,
    pixels: Option<VipsBackend>,
    jxl: std::sync::Arc<crate::LazyJxlBackend>,
    threads: usize,
    encode: Probe,
    decode: Probe,
}
impl JpegBackend {
    fn new(
        vendor: JpegVendor,
        pixels: Option<VipsBackend>,
        jxl: std::sync::Arc<crate::LazyJxlBackend>,
        threads: usize,
    ) -> Self {
        Self {
            vendor,
            pixels,
            jxl,
            threads,
            encode: OnceLock::new(),
            decode: OnceLock::new(),
        }
    }
    pub(crate) fn intel(
        pixels: Option<VipsBackend>,
        jxl: std::sync::Arc<crate::LazyJxlBackend>,
        threads: usize,
    ) -> Self {
        Self::new(JpegVendor::Intel, pixels, jxl, threads)
    }
    pub(crate) fn nvidia(
        pixels: Option<VipsBackend>,
        jxl: std::sync::Arc<crate::LazyJxlBackend>,
        threads: usize,
    ) -> Self {
        Self::new(JpegVendor::Nvidia, pixels, jxl, threads)
    }
    fn decode_hardware(
        &self,
        bytes: &[u8],
        size: (u32, u32),
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<RgbImage> {
        match self.vendor {
            JpegVendor::Intel => jpeg_native::decode_rgb8(bytes, size, threads, cancel),
            JpegVendor::Nvidia => jpeg_nvidia_native::decode_rgb8(bytes, size, threads, cancel),
        }
    }
    fn vips(&self) -> Result<&VipsBackend> {
        self.pixels.as_ref().ok_or_else(|| {
            Error::Unavailable("JPEG hardware path requires libvips pixel processing".into())
        })
    }
    fn validate(&self, job: &ImageJob) -> Result<()> {
        if job.hardware_backend() != Some(self.vendor.id()) {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                format!("{} JPEG was not explicitly selected", self.vendor.name()),
            ));
        }
        job.export.encoder.validate()?;
        if job.export.metadata != MetadataPolicy::Strip
            || job.export.color != ColorPolicy::Unmanaged
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                format!(
                    "{} JPEG currently requires metadata=strip and color=unmanaged",
                    self.vendor.name()
                ),
            ));
        }
        if !matches!(
            job.export.encoder,
            EncoderConfig::Jpeg { .. }
                | EncoderConfig::Jpegli { .. }
                | EncoderConfig::Png { .. }
                | EncoderConfig::WebpLossless
                | EncoderConfig::Tiff
                | EncoderConfig::Jxl { .. }
                | EncoderConfig::Vips { .. }
        ) {
            return Err(unsupported(format!(
                "{} JPEG exports JPEG, PNG, WebP lossless, TIFF, JXL, jpegli or libvips savers",
                self.vendor.name()
            )));
        }
        if job.source.extension().is_some_and(|ext| {
            ["avif", "heic", "heif", "jxl"]
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        }) {
            return Err(unsupported(format!(
                "{} JPEG does not accept HEIF or JXL sources",
                self.vendor.name()
            )));
        }
        let jpeg_source = jpeg(&job.source)?;
        if self.vendor == JpegVendor::Nvidia && !jpeg_source {
            return Err(unsupported(
                "NVIDIA JPEG Hybrid is decode-only and requires a JPEG source",
            ));
        }
        if !jpeg_source
            && self.vendor == JpegVendor::Intel
            && !matches!(job.export.encoder, EncoderConfig::Jpeg { .. })
        {
            return Err(unsupported(
                "Intel JPEG decode exports require a JPEG source",
            ));
        }
        for op in &job.operations {
            op.validate()?;
            if matches!(op, Operation::Vips { name, .. } if imag2_core::vips::find(name).is_some_and(|spec| spec.kind == "load"))
            {
                return Err(unsupported(format!(
                    "{} JPEG cannot bind an explicit libvips loader",
                    self.vendor.name()
                )));
            }
        }
        if matches!(job.export.encoder, EncoderConfig::Jxl { .. }) {
            self.jxl.loaded()?.check_pixel_encode(job)?;
        }
        Ok(())
    }
    fn require(&self, encode: bool) -> Result<()> {
        if encode && self.vendor == JpegVendor::Nvidia {
            return Err(Error::Unavailable(
                "NVIDIA JPEG Hybrid is decode-only; hardware encode is unavailable".into(),
            ));
        }
        let slot = if encode { &self.encode } else { &self.decode };
        slot.get_or_init(|| {
            let run = || -> Result<()> {
                let cancel = CancellationToken::default();
                let reference = RgbImage::from_fn(512, 288, |x, y| {
                    if x < 256 {
                        image::Rgb([220, 35 + (y / 8) as u8, 30])
                    } else {
                        image::Rgb([30, 40 + (y / 8) as u8, 220])
                    }
                });
                if encode {
                    let bytes = jpeg_native::encode_rgb8(&reference, 95, self.threads, &cancel)?;
                    inspect(&bytes)?;
                    let actual =
                        image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
                            .map_err(crate::source_error)?
                            .into_rgb8();
                    if actual.dimensions() != reference.dimensions() {
                        return Err(Error::Processing(
                            "Intel JPEG encode probe geometry mismatch".into(),
                        ));
                    }
                    for (x, expected) in [(64, [220u8, 53, 30]), (448, [30u8, 58, 220])] {
                        if actual
                            .get_pixel(x, 144)
                            .0
                            .iter()
                            .zip(expected)
                            .any(|(&a, b)| a.abs_diff(b) > 20)
                        {
                            return Err(Error::Processing(
                                "Intel JPEG encode probe color mismatch".into(),
                            ));
                        }
                    }
                } else {
                    let bytes = include_bytes!("jpeg-baseline-420.jpg");
                    let size = inspect(bytes)?;
                    let actual = self.decode_hardware(bytes, size, self.threads, &cancel)?;
                    let reference =
                        image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
                            .map_err(crate::source_error)?
                            .into_rgb8();
                    if actual.dimensions() != reference.dimensions() {
                        return Err(Error::Processing(
                            format!("{} JPEG decode probe geometry mismatch", self.vendor.name()),
                        ));
                    }
                    // Software JPEG decoders may interpolate chroma at the
                    // quadrant boundaries; our NV12 conversion replicates each
                    // 2x2 chroma cell. Check the four uniform centers strictly,
                    // and retain a full-image MAE gate to catch wider damage.
                    let mut sum = 0u64;
                    let mut maximum = 0u8;
                    for (&a, &b) in actual.as_raw().iter().zip(reference.as_raw()) {
                        let error = a.abs_diff(b);
                        sum += u64::from(error);
                        maximum = maximum.max(error);
                    }
                    let mae = sum as f64 / actual.as_raw().len() as f64;
                    let mut center_max = 0u8;
                    for (x, y) in [(128, 72), (384, 72), (128, 216), (384, 216)] {
                        for (&a, &b) in actual.get_pixel(x, y).0.iter()
                            .zip(reference.get_pixel(x, y).0.iter())
                        {
                            center_max = center_max.max(a.abs_diff(b));
                        }
                    }
                    eprintln!(
                        "{} JPEG decode probe: RGB MAE={mae:.6}, max={maximum}, color-center max={center_max}",
                        self.vendor.name()
                    );
                    if center_max > 3 || mae > 3.0 {
                        return Err(Error::Processing(format!(
                            "{} JPEG decode probe differs from independent software decode: center max={center_max}, MAE={mae:.6}, max={maximum}",
                            self.vendor.name()
                        )));
                    }
                }
                Ok(())
            };
            run().map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| {
            Error::Unavailable(format!(
                "{} JPEG {} probe: {error}",
                self.vendor.name(),
                if encode { "encode" } else { "decode" }
            ))
        })?;
        Ok(())
    }
    pub(crate) fn probe_component(&self) -> ComponentStatus {
        if self.vendor == JpegVendor::Intel {
            let _ = self.require(true);
        }
        let _ = self.require(false);
        self.status()
    }
    fn check(&self, job: &ImageJob, limits: &SchedulerConfig) -> Result<ImageInfo> {
        self.validate(job)?;
        let vips = self.vips()?;
        let info = self.probe(&job.source, limits)?;
        let graph = graph(job);
        VipsBackend::check_hardware_geometry(job)?;
        let (width, height, _) = VipsBackend::native_dimensions(job, &info, limits.max_pixels)?;
        let jpeg_source = jpeg(&job.source)?;
        if self.vendor == JpegVendor::Intel
            && matches!(job.export.encoder, EncoderConfig::Jpeg { .. })
        {
            dimensions((width, height))?;
        }
        if jpeg_source {
            vips.supports_pixels(&graph, &info, None)?;
            if matches!(job.export.encoder, EncoderConfig::Vips { .. }) {
                let mut output = job.clone();
                output.export.backend = BackendPreference::Vips;
                vips.supports_pixels(&output, &info, None)?;
            }
            if self.vendor == JpegVendor::Nvidia
                && matches!(job.export.encoder, EncoderConfig::Jpeg { .. })
            {
                let mut output = job.clone();
                output.export.backend = BackendPreference::Auto;
                output.operations.clear();
                vips.supports_pixels(&output, &info, None)?;
            }
            self.require(false)?;
        } else {
            vips.supports(&graph)?;
        }
        if self.vendor == JpegVendor::Intel
            && matches!(job.export.encoder, EncoderConfig::Jpeg { .. })
        {
            self.require(true)?;
        }
        Ok(info)
    }
    fn admit(
        &self,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<ImageInfo> {
        limits.validate()?;
        cancel.check()?;
        let info = self.check(job, limits)?;
        if self.estimate_memory(job, &info)? > limits.memory_budget_mb.saturating_mul(MIB) {
            return Err(budget());
        }
        self.vips()?.check_limits(limits, cancel)?;
        Ok(info)
    }
    fn pixels(
        &self,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<DynamicImage> {
        let graph = graph(job);
        if !jpeg(&job.source)? {
            return self
                .vips()?
                .process_file_pixels(&graph, limits, cancel)
                .map(|(image, _)| image);
        }
        let bytes = retained(&job.source, limits, cancel)?;
        let (_, orientation) = source_info(&bytes, limits)?;
        let size = inspect(&bytes)?;
        let required =
            u64::from(size.0) * u64::from(size.1) * 48 + bytes.len() as u64 * 4 + 160 * MIB;
        if required > limits.memory_budget_mb.saturating_mul(MIB) {
            return Err(budget());
        }
        let rgb = self.decode_hardware(&bytes, size, limits.backend_threads, cancel)?;
        drop(bytes);
        let mut image = DynamicImage::ImageRgb8(rgb);
        image.apply_orientation(orientation);
        cancel.check()?;
        self.vips()?
            .process_pixels(image, None, &graph, limits, cancel)
            .map(|(image, _)| image)
    }
}

impl ProcessingBackend for JpegBackend {
    fn id(&self) -> &str {
        self.vendor.id()
    }
    fn version(&self) -> String {
        match self.vendor {
            JpegVendor::Intel => "oneVPL JPEG HW baseline420 full-range BT.601 v4".into(),
            JpegVendor::Nvidia => {
                "NVIDIA JPEG Hybrid (CUDA+CPU) baseline420 full-range BT.601 v1".into()
            }
        }
    }
    fn status(&self) -> ComponentStatus {
        let describe = |probe: &Probe| match probe.get() {
            Some(Ok(())) => "verified".to_owned(),
            Some(Err(error)) => error.clone(),
            None => "not probed".into(),
        };
        let (available, detail) = match self.vendor {
            JpegVendor::Intel => (
                [&self.encode, &self.decode]
                    .iter()
                    .any(|slot| matches!(slot.get(), Some(Ok(())))),
                format!(
                    "JPEG baseline 8-bit YCbCr 4:2:0, full-range BT.601; JPEG to JPEG with aligned crop and orthogonal EXIF/rotate/flip operations uses oneVPL VPP on D3D11 NV12 surfaces, other routes use RGB; encode: {}; decode: {}; strip + unmanaged only; backend threads {}",
                    describe(&self.encode),
                    describe(&self.decode),
                    self.threads
                ),
            ),
            JpegVendor::Nvidia => (
                matches!(self.decode.get(), Some(Ok(()))),
                format!(
                    "NVIDIA JPEG Hybrid (CUDA+CPU) decode-only, baseline 8-bit YCbCr 4:2:0, full-range BT.601; encode: unsupported; decode: {}; outputs use libvips software encoders; strip + unmanaged only; backend threads {}",
                    describe(&self.decode),
                    self.threads
                ),
            ),
        };
        ComponentStatus {
            id: self.id().into(),
            available,
            version: available.then(|| self.version()),
            detail,
        }
    }
    fn supports(&self, job: &ImageJob) -> Result<()> {
        self.check(job, &SchedulerConfig::default()).map(drop)
    }
    fn probe_job(&self, job: &ImageJob, limits: &SchedulerConfig) -> Result<ImageInfo> {
        self.check(job, limits)
    }
    fn probe(&self, path: &Path, limits: &SchedulerConfig) -> Result<ImageInfo> {
        if jpeg(path)? {
            let bytes = retained(path, limits, &CancellationToken::default())?;
            source_info(&bytes, limits).map(|(info, _)| info)
        } else {
            self.vips()?.probe(path, limits)
        }
    }
    fn estimate_memory(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        self.validate(job)?;
        let estimate = self.vips()?.estimate_memory(&graph(job), info)?;
        let (_, _, peak) = VipsBackend::native_dimensions(job, info, u64::MAX)?;
        let bytes = fs::metadata(&job.source)
            .map_err(crate::source_error)?
            .len();
        let estimate = if matches!(job.export.encoder, EncoderConfig::Jxl { .. }) {
            estimate.saturating_add(crate::JxlBackend::encode_memory(peak))
        } else if matches!(job.export.encoder, EncoderConfig::Vips { .. }) {
            let mut output = job.clone();
            output.export.backend = BackendPreference::Vips;
            estimate.saturating_add(self.vips()?.estimate_memory(&output, info)?)
        } else {
            estimate
        };
        Ok(estimate
            .saturating_add(peak.saturating_mul(48))
            .saturating_add(bytes.saturating_mul(4))
            .saturating_add(160 * MIB))
    }
    fn execute(
        &self,
        job: &ImageJob,
        output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        let info = self.admit(job, limits, cancel)?;
        if self.vendor == JpegVendor::Intel
            && matches!(job.export.encoder, EncoderConfig::Jpeg { .. })
            && jpeg(&job.source)?
        {
            let bytes = retained(&job.source, limits, cancel)?;
            let (_, orientation) = source_info(&bytes, limits)?;
            let coded_size = inspect(&bytes)?;
            // EXIF transforms precede explicit operations. Only an orthogonal
            // map aligned to even 4:2:0 samples can stay on oneVPL surfaces;
            // scaling, color changes and every other operation keep the RGB path.
            let mut transforms = orientation_operations(orientation);
            transforms.extend(job.operations.iter().cloned());
            let direct = yuv::Region::plan_pixels(coded_size, &transforms).filter(|region| {
                let expected = VipsBackend::native_dimensions(job, &info, limits.max_pixels);
                expected.is_ok_and(|dimensions| (dimensions.0, dimensions.1) == region.size)
            });
            if let Some(region) = direct {
                let EncoderConfig::Jpeg { quality, .. } = job.export.encoder else {
                    unreachable!("JPEG encoder checked above")
                };
                let size = region.size;
                let (encoded, decoded_nv12) = if transforms.is_empty() {
                    jpeg_native::transcode_rgb8(&bytes, coded_size, quality, cancel)?
                } else {
                    jpeg_native::transcode_rgb8_region(
                        &bytes, coded_size, quality, &region, cancel,
                    )?
                };
                drop(bytes);
                if inspect(&encoded)? != size {
                    return Err(Error::coded(
                        ErrorKind::VerificationFailed,
                        "Intel direct JPEG transcoded dimensions mismatch",
                    ));
                }
                // The encoder consumed the visible D3D11 samples. Unpack the
                // returned original or VPP-processed frame into the RGB
                // reference, then fully reopen the encoded JPEG independently.
                let reference = jpeg_native::color::unpack(
                    &decoded_nv12,
                    size,
                    limits.backend_threads,
                    cancel,
                )?;
                let decoded =
                    image::load_from_memory_with_format(&encoded, image::ImageFormat::Jpeg)
                        .map_err(|error| {
                            Error::coded(
                                ErrorKind::VerificationFailed,
                                format!("independent JPEG decode failed: {error}"),
                            )
                        })?
                        .into_rgb8();
                if decoded.dimensions() != reference.dimensions() {
                    return Err(Error::coded(
                        ErrorKind::VerificationFailed,
                        "independent JPEG readback dimensions mismatch",
                    ));
                }
                let mut sum = 0u64;
                let mut maximum = 0u8;
                for (actual, expected) in decoded
                    .as_raw()
                    .chunks(65536)
                    .zip(reference.as_raw().chunks(65536))
                {
                    cancel.check()?;
                    for (&actual, &expected) in actual.iter().zip(expected) {
                        let delta = actual.abs_diff(expected);
                        maximum = maximum.max(delta);
                        sum += u64::from(delta);
                    }
                }
                cancel.check()?;
                let mut file = File::create(output)?;
                file.write_all(&encoded)?;
                file.flush()?;
                crate::metadata::verify(
                    output,
                    &Default::default(),
                    limits,
                    MetadataPolicy::Strip,
                )?;
                crate::icc::verify_profile(output, None, limits)?;
                cancel.check()?;
                let direct_route = if transforms.is_empty() {
                    "direct D3D11 NV12 surface"
                } else {
                    "direct D3D11 NV12 surface cropped/rotated/mirrored by oneVPL VPP"
                };
                return Ok(Verification {
                    width: Some(size.0),
                    height: Some(size.1),
                    method: format!(
                        "oneVPL HW JPEG decode; {direct_route} to oneVPL HW JPEG encode; no host RGB conversion or NV12 re-upload; baseline 8-bit 4:2:0 full-range BT.601; independent image JPEG full decode; RGB MAE vs hardware-decoded NV12 unpacked in Rust={:.6}, max={maximum}; metadata stripped; ICC unmanaged",
                        sum as f64 / reference.as_raw().len() as f64
                    ),
                });
            }
        }
        let image = self.pixels(job, limits, cancel)?;
        let route = if jpeg(&job.source)? {
            self.vendor.decode_route()
        } else {
            ""
        };
        if matches!(job.export.encoder, EncoderConfig::Jxl { .. }) {
            let mut verified = self
                .jxl
                .loaded()?
                .encode_pixels(job, output, limits, cancel, image, None)?;
            verified.method = format!("{route}{}", verified.method);
            return Ok(verified);
        }
        if self.vendor == JpegVendor::Nvidia
            || !matches!(job.export.encoder, EncoderConfig::Jpeg { .. })
        {
            let mut export = job.clone();
            export.export.backend = BackendPreference::Auto;
            export.operations.clear();
            let mut verified = self
                .vips()?
                .execute_pixels(image, None, &export, output, limits, cancel)?;
            let encode_route = if self.vendor == JpegVendor::Nvidia
                && matches!(export.export.encoder, EncoderConfig::Jpeg { .. })
            {
                "libvips software JPEG encode; "
            } else {
                ""
            };
            verified.method = format!("{route}{encode_route}{}", verified.method);
            return Ok(verified);
        }
        let EncoderConfig::Jpeg {
            quality,
            background,
        } = job.export.encoder
        else {
            unreachable!("Intel JPEG encoder dispatch checked above")
        };
        let rgb = background_rgb(image, background, cancel)?;
        dimensions(rgb.dimensions())?;
        let bytes = jpeg_native::encode_rgb8(&rgb, quality, limits.backend_threads, cancel)?;
        if inspect(&bytes)? != rgb.dimensions() {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "Intel JPEG encoded dimensions mismatch",
            ));
        }
        let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .map_err(|error| {
                Error::coded(
                    ErrorKind::VerificationFailed,
                    format!("independent JPEG decode failed: {error}"),
                )
            })?
            .into_rgb8();
        if decoded.dimensions() != rgb.dimensions() {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "independent JPEG readback dimensions mismatch",
            ));
        }
        let mut sum = 0u64;
        let mut maximum = 0u8;
        for (actual, expected) in decoded
            .as_raw()
            .chunks(65536)
            .zip(rgb.as_raw().chunks(65536))
        {
            cancel.check()?;
            for (&actual, &expected) in actual.iter().zip(expected) {
                let delta = actual.abs_diff(expected);
                maximum = maximum.max(delta);
                sum += u64::from(delta);
            }
        }
        cancel.check()?;
        let mut file = File::create(output)?;
        file.write_all(&bytes)?;
        file.flush()?;
        crate::metadata::verify(output, &Default::default(), limits, MetadataPolicy::Strip)?;
        crate::icc::verify_profile(output, None, limits)?;
        cancel.check()?;
        Ok(Verification {
            width: Some(rgb.width()),
            height: Some(rgb.height()),
            method: format!(
                "{route}oneVPL HW JPEG encode; baseline 8-bit 4:2:0 full-range BT.601; independent image JPEG full decode; RGB MAE={:.6}, max={maximum}; metadata stripped; ICC unmanaged",
                sum as f64 / rgb.as_raw().len() as f64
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
        self.admit(job, limits, cancel)?;
        let display = preview::display_job(job, edge);
        let image = self.pixels(&display, limits, cancel)?;
        preview::finish(image, None, edge, limits, cancel)
    }
}

fn background_rgb(
    image: DynamicImage,
    background: [u8; 3],
    cancel: &CancellationToken,
) -> Result<RgbImage> {
    if !image.color().has_alpha() {
        return Ok(image.into_rgb8());
    }
    let rgba = image.into_rgba8();
    let mut rgb = RgbImage::new(rgba.width(), rgba.height());
    for (source, target) in rgba
        .as_raw()
        .chunks(rgba.width() as usize * 4)
        .zip(rgb.as_mut().chunks_mut(rgba.width() as usize * 3))
    {
        cancel.check()?;
        for (source, target) in source
            .as_chunks::<4>()
            .0
            .iter()
            .zip(target.as_chunks_mut::<3>().0.iter_mut())
        {
            let a = u32::from(source[3]);
            for c in 0..3 {
                target[c] =
                    ((u32::from(source[c]) * a + u32::from(background[c]) * (255 - a) + 127) / 255)
                        as u8;
            }
        }
    }
    Ok(rgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = include_bytes!("jpeg-baseline-420.jpg");

    #[test]
    fn exif_orientation_operations_preserve_the_image_operation_order() {
        use image::metadata::Orientation;
        let rotate = |degrees| Operation::Rotate { degrees };
        let flip = |axis| Operation::Flip { axis };
        for (orientation, expected) in [
            (Orientation::NoTransforms, vec![]),
            (Orientation::Rotate90, vec![rotate(90)]),
            (Orientation::Rotate180, vec![rotate(180)]),
            (Orientation::Rotate270, vec![rotate(270)]),
            (Orientation::FlipHorizontal, vec![flip(Axis::Horizontal)]),
            (Orientation::FlipVertical, vec![flip(Axis::Vertical)]),
            (
                Orientation::Rotate90FlipH,
                vec![rotate(90), flip(Axis::Horizontal)],
            ),
            (
                Orientation::Rotate270FlipH,
                vec![rotate(270), flip(Axis::Horizontal)],
            ),
        ] {
            assert_eq!(orientation_operations(orientation), expected);
        }
    }

    #[test]
    fn bounded_profile_accepts_independent_wic_baseline_and_rejects_other_layouts() {
        assert_eq!(inspect(SAMPLE).unwrap(), (512, 288));
        let sof = SAMPLE
            .windows(2)
            .position(|bytes| bytes == [0xff, 0xc0])
            .unwrap();
        for (offset, value) in [
            (sof + 1, 0xc2),
            (sof + 4, 12),
            (sof + 11, 0x11),
            (sof + 10, 0),
        ] {
            let mut changed = SAMPLE.to_vec();
            changed[offset] = value;
            assert!(inspect(&changed).is_err(), "accepted mutation at {offset}");
        }
        let mut trailing = SAMPLE.to_vec();
        trailing.push(0);
        assert!(inspect(&trailing).is_err());
        assert!(inspect(&SAMPLE[..SAMPLE.len() - 1]).is_err());
        let mut concatenated = SAMPLE.to_vec();
        concatenated.extend_from_slice(SAMPLE);
        assert!(inspect(&concatenated).is_err());
        for size in [(0, 288), (512, 15), (511, 288), (8194, 288)] {
            assert!(dimensions(size).is_err());
        }
    }

    #[test]
    fn jpeg_alpha_background_composites_instead_of_discarding_hidden_rgb() {
        let image = image::RgbaImage::from_fn(16, 16, |x, _| {
            image::Rgba([
                240,
                20,
                60,
                if x == 0 {
                    0
                } else if x == 1 {
                    255
                } else {
                    128
                },
            ])
        });
        let rgb = background_rgb(
            DynamicImage::ImageRgba8(image),
            [10, 30, 50],
            &CancellationToken::default(),
        )
        .unwrap();
        assert_eq!(rgb.get_pixel(0, 0).0, [10, 30, 50]);
        assert_eq!(rgb.get_pixel(1, 0).0, [240, 20, 60]);
        assert_eq!(rgb.get_pixel(2, 0).0, [125, 25, 55]);
    }
}
