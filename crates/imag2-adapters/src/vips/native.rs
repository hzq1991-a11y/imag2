//! Extended file and action graphs share admission, execution and display.
use super::*;
use imag2_core::vips::{Args, Spec, find, readback, saver_operation};

use imag2_core::vips::automatic;
pub(crate) fn extended(job: &ImageJob) -> bool {
    job.native_vips()
        || automatic(&job.source).is_some()
        || (job.export.backend == imag2_core::BackendPreference::Vips
            && job
                .source
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("avif")))
}
fn spec(name: &str) -> Result<&'static Spec> {
    find(name).ok_or_else(|| Error::Invalid(format!("unknown libvips operation {name}")))
}
fn loader(job: &ImageJob) -> Option<(&str, &Args)> {
    if let Some(Operation::Vips { name, args }) = job.operations.first()
        && find(name).is_some_and(|s| s.kind == "load")
    {
        Some((name, args))
    } else {
        None
    }
}
fn reduced_raster_loader(job: &ImageJob) -> bool {
    loader(job).is_some_and(|(name, _)| matches!(name, "jpegload" | "webpload"))
}
fn buffered_raw(name: &str, path: &Path) -> bool {
    cfg!(windows) && name == "dcrawload" && !path.as_os_str().is_ascii()
}
pub(super) fn develops_dng(job: &ImageJob) -> bool {
    job.source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
        && loader(job).is_none_or(|(name, _)| name == "dcrawload")
}
pub(super) fn auto_dng(job: &ImageJob) -> bool {
    develops_dng(job) && loader(job).is_none()
}

// LibRaw may crop the active image. Charge at least the full sensor, even
// when the eventual display or output graph is substantially smaller.
struct DngMemory {
    sensor: u64,
    buffer: u64,
    unpack: Option<u64>,
}

impl DngMemory {
    fn new(doc: &crate::dng::DngInspection, max_pixels: u64) -> Result<Self> {
        let raw = crate::dng::raw_info(doc, max_pixels)?;
        let sensor = u64::from(raw.width) * u64::from(raw.height);
        let (buffer, unpack) = if crate::dng::is_cfa_archive(doc) {
            let buffer = doc.file_size.saturating_add(sensor.saturating_mul(2));
            let peak = (64 * MIB)
                .saturating_add(doc.file_size.saturating_mul(2))
                .saturating_add(sensor.saturating_mul(24));
            (buffer, Some(peak))
        } else {
            (doc.file_size, None)
        };
        Ok(Self {
            sensor,
            buffer,
            unpack,
        })
    }

    fn peak(&self, graph: u64, threads: usize) -> u64 {
        with_buffer(graph, self.buffer, threads).max(self.unpack.unwrap_or(0))
    }
}

// Unpacking finishes before creating the Vips blob. Only that blob remains
// live during graph evaluation. The Rust buffer coexists during the copy.
fn with_buffer(graph: u64, len: u64, threads: usize) -> u64 {
    graph
        .saturating_add(len)
        .max(bytes(0, 0, threads).saturating_add(len.saturating_mul(2)))
}
fn budget() -> Error {
    Error::coded(
        ErrorKind::BudgetExceeded,
        "libvips graph exceeds pixel or memory budget",
    )
}
fn bytes(pixels: u64, step: u64, threads: usize) -> u64 {
    pixels
        .saturating_mul(step.max(32))
        .saturating_add((32 + threads as u64 * 4) * MIB)
}
fn num(args: &Args, key: &str, otherwise: f64) -> f64 {
    args.get(key)
        .and_then(|v| v.parse().ok())
        .unwrap_or(otherwise)
}

// Bound the common expanding operations before building native objects. Other
// transforms can be content-dependent, so check every actual header as well.
fn geometry(op: &Operation, w: u32, h: u32) -> Result<(u32, u32)> {
    let Operation::Vips { name, args } = op else {
        let (w, h, _) = crate::raster::output_dimensions(w, h, std::slice::from_ref(op), u64::MAX)?;
        return Ok((w, h));
    };
    let x = |key, default| num(args, key, default);
    let (a, b) = (w as f64, h as f64);
    let size = match name.as_str() {
        "resize" => (a * x("scale", 1.), b * x("vscale", x("scale", 1.))),
        "replicate" => (a * x("across", 1.), b * x("down", 1.)),
        "zoom" => (a * x("xfac", 1.), b * x("yfac", 1.)),
        "subsample" => {
            let size = (a / x("xfac", 1.), b / x("yfac", 1.));
            if size.0 < 1. || size.1 < 1. {
                return Err(Error::Invalid(
                    "subsample would produce an empty image".into(),
                ));
            }
            (size.0.floor(), size.1.floor())
        }
        "bandfold" => {
            let factor = x("factor", 0.);
            let factor = if factor == 0. { a } else { factor };
            if a % factor != 0. {
                return Err(Error::Invalid("bandfold factor must divide width".into()));
            }
            (a / factor, b)
        }
        "bandunfold" if x("factor", 0.) > 0. => (a * x("factor", 0.), b),
        "shrink" | "reduce" | "reduceh" | "reducev" | "shrinkh" | "shrinkv" => {
            (a / x("hshrink", 1.), b / x("vshrink", 1.))
        }
        "rot"
            if args
                .get("angle")
                .is_some_and(|s| matches!(s.as_str(), "d90" | "d270")) =>
        {
            (b, a)
        }
        "xyz" => (
            x("width", a),
            x("height", b) * x("csize", 1.) * x("dsize", 1.) * x("esize", 1.),
        ),
        "grid" => (a * x("across", 1.), x("tile-height", b) * x("down", 1.)),
        "smartcrop" | "extract_area" | "embed" | "gravity" | "text" | "black" | "eye" | "grey"
        | "zone" | "perlin" | "sines" | "fractsurf" | "gaussnoise" | "worley" | "sdf" => {
            (x("width", a), x("height", b))
        }
        s if s.starts_with("mask_") => (x("width", a), x("height", b)),
        "avg" | "max" | "min" | "deviate" | "percent" | "hist_entropy" => (1., 1.),
        _ => (a, b),
    };
    if !size.0.is_finite() || !size.1.is_finite() || size.0.max(size.1) > c_int::MAX as f64 {
        return Err(budget());
    }
    Ok((size.0.round().max(1.) as u32, size.1.round().max(1.) as u32))
}
fn peak_pixels(job: &ImageJob, info: &ImageInfo) -> Result<u64> {
    Ok(VipsBackend::native_dimensions(job, info, u64::MAX)?.2)
}

impl VipsBackend {
    /// Only operations with verified geometry may use the hardware predictor.
    pub(crate) fn check_hardware_geometry(job: &ImageJob) -> Result<()> {
        for op in &job.operations {
            let Operation::Vips { name, args } = op else {
                continue;
            };
            let spec = spec(name)?;
            let known = spec.kind == "load"
                || matches!(
                    name.as_str(),
                    "resize"
                        | "replicate"
                        | "zoom"
                        | "subsample"
                        | "bandfold"
                        | "shrink"
                        | "reduce"
                        | "reduceh"
                        | "reducev"
                        | "shrinkh"
                        | "shrinkv"
                        | "rot"
                        | "flip"
                        | "extract_area"
                        | "smartcrop"
                        | "embed"
                        | "gravity"
                        | "flatten"
                        | "extract_band"
                        | "addalpha"
                        | "premultiply"
                        | "unpremultiply"
                        | "invert"
                        | "linear"
                        | "gamma"
                        | "cast"
                        | "colourspace"
                        | "sRGB2HSV"
                        | "HSV2sRGB"
                        | "sRGB2scRGB"
                        | "scRGB2sRGB"
                        | "CICP2scRGB"
                        | "scRGB2CICP"
                        | "sRGB2BW"
                        | "gaussblur"
                        | "sharpen"
                        | "median"
                        | "rank"
                )
                || (name == "bandunfold" && num(args, "factor", 0.) > 0.);
            if !known {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    format!(
                        "hardware output geometry is not verified for libvips {name}; use verified geometry actions or a software export"
                    ),
                ));
            }
        }
        Ok(())
    }
    /// Shared admission geometry for native actions and ordinary pixel steps.
    /// Keep intermediate peaks even when a later operation shrinks the image.
    pub(crate) fn native_dimensions(
        job: &ImageJob,
        info: &ImageInfo,
        max_pixels: u64,
    ) -> Result<(u32, u32, u64)> {
        let (mut w, mut h) = (info.width, info.height);
        let mut peak = u64::from(w) * u64::from(h);
        if peak > max_pixels {
            return Err(budget());
        }
        for op in &job.operations {
            op.validate()?;
            if matches!(op, Operation::Vips { .. }) {
                (w, h) = geometry(op, w, h)?;
            } else {
                let (next_w, next_h, step_peak) =
                    crate::raster::output_dimensions(w, h, std::slice::from_ref(op), max_pixels)?;
                (w, h) = (next_w, next_h);
                peak = peak.max(step_peak);
            }
            peak = peak.max(u64::from(w) * u64::from(h));
            if peak > max_pixels {
                return Err(budget());
            }
        }
        Ok((w, h, peak))
    }
}
pub(super) fn estimate(job: &ImageJob, info: &ImageInfo, threads: usize) -> Result<u64> {
    let mut peak = peak_pixels(job, info)?;
    let dng = if develops_dng(job) {
        let memory = DngMemory::new(&crate::dng::inspect_dng(&job.source)?, u64::MAX)?;
        peak = peak.max(memory.sensor);
        Some(memory)
    } else {
        None
    };
    let mut step = u64::from(info.channels) * u64::from(info.bits_per_channel) / 4;
    if job.operations.iter().any(|op| matches!(op, Operation::Vips { name, .. }
        if matches!(name.as_str(), "fwfft" | "invfft" | "freqmult" | "spectrum" | "phasecor" | "fractsurf"))) {
        step = step.max(64 * u64::from(info.channels));
    }
    let mut graph = bytes(peak, step, threads).saturating_add(policy::reserve(job));
    if reduced_raster_loader(job) {
        // Header dimensions only: the portable backend rejects animation even
        // when the native job explicitly selected one page.
        let (width, height) = image::ImageReader::open(&job.source)
            .map_err(source_error)?
            .with_guessed_format()
            .map_err(source_error)?
            .into_dimensions()
            .map_err(source_error)?;
        let original_pixels = u64::from(width) * u64::from(height);
        let loaded_pixels = u64::from(info.width) * u64::from(info.height);
        graph = graph.saturating_add(
            original_pixels
                .saturating_sub(loaded_pixels)
                .saturating_mul(step.max(32)),
        );
    }
    if let Some(memory) = dng {
        graph = memory.peak(graph, threads);
    } else if loader(job)
        .map(|(name, _)| name)
        .or_else(|| automatic(&job.source))
        .is_some_and(|name| buffered_raw(name, &job.source))
    {
        let len = job.source.metadata().map_err(source_error)?.len();
        graph = with_buffer(graph, len, threads);
    }
    if matches!(&job.export.encoder, EncoderConfig::Vips { name, .. } if name == "jxlsave") {
        return Ok(graph
            .saturating_add(peak.saturating_mul(104))
            .saturating_add(192 * MIB));
    }
    Ok(graph)
}
impl VipsBackend {
    pub(crate) fn native_peak(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        peak_pixels(job, info)
    }
    pub(crate) fn native_estimate(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        estimate(job, info, self.api.threads)
    }
    pub(super) fn check_native(&self, job: &ImageJob) -> Result<()> {
        job.export.encoder.validate()?;
        policy::check_options(job)?;
        if auto_dng(job) {
            for name in ["dcrawload", "CICP2scRGB", "scRGB2sRGB"] {
                self.api.require_operation(name)?;
            }
        }
        if job.export.color == ColorPolicy::ConvertSrgb {
            self.require_icc()?;
        }
        let saver = match &job.export.encoder {
            EncoderConfig::Vips { name, .. } => {
                if let Some(decoder) = readback(name) {
                    self.api.require_operation(decoder)?;
                }
                saver_operation(name)
            }
            EncoderConfig::Jpeg { .. } => "jpegsave",
            EncoderConfig::Jpegli { .. } => {
                // A libvips graph ending in jpegli uses jpegload only for the
                // independent read-back; the bridge still performs encoding.
                self.jpegli.loaded()?;
                "jpegsave"
            }
            EncoderConfig::Png { .. } => "pngsave",
            EncoderConfig::WebpLossless => "webpsave",
            EncoderConfig::Tiff => "tiffsave",
            _ => {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "use a libvips file encoder or a standard raster format",
                ));
            }
        };
        self.api.require_operation(saver)?;
        for (i, op) in job.operations.iter().enumerate() {
            op.validate()?;
            if let Operation::Vips { name, .. } = op {
                if spec(name)?.kind == "load" && i != 0 {
                    return Err(Error::Invalid("decoder must be the first step".into()));
                }
                self.api.require_operation(name)?;
                if matches!(
                    name.as_str(),
                    "fractsurf" | "freqmult" | "phasecor" | "spectrum"
                ) {
                    self.api.require_operation("fwfft")?;
                }
            }
        }
        Ok(())
    }
    pub(super) fn native_open<'a>(
        &'a self,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(Image<'a>, ImageInfo, Attachments)> {
        cancel.check()?;
        self.check_native(job)?;
        let path = &job.source;
        let meta = fs::metadata(path).map_err(source_error)?;
        if !meta.is_file() {
            return Err(source_error("expected a regular file"));
        }
        if meta.len() > limits.max_input_bytes {
            return Err(budget());
        }
        if reduced_raster_loader(job) {
            self.probe(path, limits)?;
        }
        let filename = path_cstring(path)?;
        let (name, mut args) = if let Some((name, args)) = loader(job) {
            (name, args.clone())
        } else if let Some(name) = automatic(path) {
            if name == "rawload" {
                return Err(Error::Invalid(
                    "RAW needs rawload with width, height and bands".into(),
                ));
            }
            (name, Args::new())
        } else {
            let name = match self.api.loader(&filename)?.as_str() {
                "VipsForeignLoadPngFile" => "pngload",
                "VipsForeignLoadJpegFile" => "jpegload",
                "VipsForeignLoadTiffFile" => "tiffload",
                "VipsForeignLoadWebpFile" => "webpload",
                "VipsForeignLoadHeifFile" => "heifload",
                "VipsForeignLoadUhdrFile" => "uhdrload",
                "VipsForeignLoadNsgifFile" => "gifload",
                "VipsForeignLoadSvgFile" => "svgload",
                other => {
                    return Err(Error::coded(
                        ErrorKind::UnsupportedFormat,
                        format!("choose a file decoder for {other}"),
                    ));
                }
            };
            (name, Args::new())
        };
        let develop = auto_dng(job);
        let (dng_orientation, archive_buffer) = if develops_dng(job) {
            let (doc, orientation) = crate::dng::development_header(path)?;
            let memory = DngMemory::new(&doc, limits.max_pixels)?;
            let graph =
                bytes(memory.sensor, 32, self.api.threads).saturating_add(policy::reserve(job));
            if memory.peak(graph, self.api.threads) > limits.memory_budget_mb.saturating_mul(MIB) {
                return Err(budget());
            }
            if develop {
                args = Args::from([
                    ("bitdepth".into(), "16".into()),
                    ("auto-brightness".into(), "true".into()),
                    ("half-size".into(), "false".into()),
                ]);
            }
            (orientation, memory.unpack.map(|_| memory.buffer))
        } else {
            (None, None)
        };
        let mut attachments = Attachments::read(job, name, limits)?;
        if name == "niftiload" {
            // Paired .hdr/.img layouts require a second source fingerprint.
            let mut header = [0u8; 348];
            if !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("nii"))
            {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "select a single .nii file",
                ));
            }
            File::open(path)?
                .read_exact(&mut header)
                .map_err(source_error)?;
            if &header[344..] != b"n+1\0" {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "expected single-file NIfTI-1",
                ));
            }
        }
        if name == "rawload" {
            check_pixels(
                num(&args, "width", 0.) as u32,
                num(&args, "height", 0.) as u32,
                Some(limits),
            )?;
        }
        args.entry("fail-on".into())
            .or_insert_with(|| "error".into());
        // niftiio reopens by narrow filename during lazy pixel evaluation.
        // Keep a private ASCII copy alive through the final graph evaluation.
        let staging = (name == "niftiload" && !path.as_os_str().is_ascii())
            .then(tempfile::tempdir)
            .transpose()?;
        let staged = staging.as_ref().map(|dir| dir.path().join("input.nii"));
        if let Some(copy) = &staged {
            if !copy.as_os_str().is_ascii() {
                return Err(source_error("NIfTI requires an ASCII temporary directory"));
            }
            fs::copy(path, copy)?;
        }
        let input = staged.as_deref().unwrap_or(path);
        let mut image = if let Some(bound) = archive_buffer {
            let data = crate::dng::decode_archive(path, limits, cancel, Some(&self.archive_jxl))?
                .ok_or_else(|| {
                Error::coded(ErrorKind::SourceChanged, "DNG archive changed during open")
            })?;
            cancel.check()?;
            if data.len() as u64 > bound {
                return Err(budget());
            }
            dispatch::dcraw_buffer(&self.api, spec(name)?, &args, &data)
        } else if buffered_raw(name, input) {
            if meta
                .len()
                .saturating_mul(2)
                .saturating_add(bytes(0, 0, self.api.threads))
                > limits.memory_budget_mb.saturating_mul(MIB)
            {
                return Err(budget());
            }
            let mut data = vec![0; usize::try_from(meta.len()).map_err(|_| budget())?];
            File::open(input)
                .and_then(|mut f| f.read_exact(&mut data))
                .map_err(source_error)?;
            dispatch::dcraw_buffer(&self.api, spec(name)?, &args, &data)
        } else {
            dispatch::invoke(&self.api, spec(name)?, &args, None, None, Some(input))
        }
        .map_err(source_error)?
        .ok_or_else(|| source_error("decoder returned no pixels"))?;
        if develop {
            // dcrawload returns linear Rec.2020. Normalize before either the
            // ordinary U8 edits or ICC handling, never use the embedded JPEG.
            self.native_limit(&image, limits)?;
            for action in ["CICP2scRGB", "scRGB2sRGB"] {
                image = dispatch::invoke(
                    &self.api,
                    spec(action)?,
                    &Args::new(),
                    Some(&image),
                    None,
                    None,
                )?
                .ok_or_else(|| source_error("DNG color conversion returned no pixels"))?;
            }
        }
        let mut info = image.info(&format!("vips:{name}"))?;
        self.check_native_input(job, &image, &info, &attachments)?;
        if info.frames > 1 && loader(job).is_none() && name != "jp2kload" {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "multi-page input: select a decoder and page explicitly",
            ));
        }
        if info.frames > 1
            && loader(job).is_some()
            && name != "jp2kload"
            && num(&args, "n", 1.) == 1.
        {
            let (_, height) = image.dimensions()?;
            let page = num(&args, "page", 0.);
            let page_height = image.integer(c"page-height")?.unwrap_or(height as c_int);
            if page >= f64::from(info.frames) || page_height <= 0 || page_height as u32 != height {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "selected page header is inconsistent",
                ));
            }
            image = self
                .api
                .unary(&image, self.api.copy, "copy selected page header")?;
            // SAFETY: mutate only the private header after confirming it contains
            // exactly the single requested page, not an unverified page strip.
            unsafe { (self.api.set_int)(image.raw(), c"n-pages".as_ptr(), 1) };
            info.frames = 1;
        }
        // dcrawload 8.19 disables LibRaw rotation and only translates flip
        // codes for 1/3/6/8. Restore the TIFF value on a private header so
        // autorot also handles mirrors, exactly once and before user edits.
        if let Some(orientation) = dng_orientation
            && image.integer(c"orientation")? != Some(orientation)
        {
            image = self
                .api
                .unary(&image, self.api.copy, "copy DNG display header")?;
            // SAFETY: the live VipsImage owns its header, the key is static
            // and the validated TIFF value is an integer in 1..=8.
            unsafe { (self.api.set_int)(image.raw(), c"orientation".as_ptr(), orientation) };
        }
        let oriented = self.orient(&image)?;
        (info.width, info.height) = oriented.dimensions()?;
        info.frames = 1; // a selected page or explicitly stacked page strip
        self.native_limit(&oriented, limits)?;
        let mut dims = (info.width, info.height);
        for op in &job.operations {
            dims = geometry(op, dims.0, dims.1)?;
            check_pixels(dims.0, dims.1, Some(limits))?;
        }
        attachments.staging = staging;
        Ok((oriented, info, attachments))
    }
    fn native_limit(&self, image: &Image<'_>, limits: &SchedulerConfig) -> Result<()> {
        let (w, h) = image.dimensions()?;
        check_pixels(w, h, Some(limits))?;
        let info = image.info("native")?;
        let step = u64::from(info.channels) * u64::from(info.bits_per_channel) / 4;
        if bytes(u64::from(w) * u64::from(h), step, self.api.threads)
            > limits.memory_budget_mb.saturating_mul(MIB)
        {
            return Err(budget());
        }
        Ok(())
    }
    pub(super) fn native_file<'a>(
        &'a self,
        job: &ImageJob,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<(Image<'a>, Attachments)> {
        self.check_limits(limits, cancel)?;
        let (source, _, mut attachments) = self.native_open(job, limits, cancel)?;
        Ok((
            self.native_graph(source, job, &mut attachments, limits, cancel)?,
            attachments,
        ))
    }
    pub(super) fn native_graph<'a>(
        &'a self,
        source: Image<'a>,
        job: &ImageJob,
        attachments: &mut Attachments,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Image<'a>> {
        self.native_limit(&source, limits)?;
        let info = source.info("native")?;
        if estimate(job, &info, self.api.threads)? > limits.memory_budget_mb.saturating_mul(MIB) {
            return Err(budget());
        }
        let (source, target) =
            self.start_color(source, attachments.profile.take(), job.export.color)?;
        attachments.profile = target;
        let mut current = self
            .api
            .unary(&source, self.api.copy, "start native graph")?;
        for op in job
            .operations
            .iter()
            .skip(usize::from(loader(job).is_some()))
        {
            cancel.check()?;
            let (w, h) = current.dimensions()?;
            let (x, y) = geometry(op, w, h)?;
            check_pixels(x, y, Some(limits))?;
            current = if let Operation::Vips { name, args } = op {
                dispatch::invoke(
                    &self.api,
                    spec(name)?,
                    args,
                    Some(&current),
                    Some(&source),
                    None,
                )?
                .ok_or_else(|| Error::Processing(format!("{name} returned no image")))?
            } else {
                let normalized = self.display_samples(&current)?;
                self.apply(&normalized, op)?
            };
            self.native_limit(&current, limits)?;
        }
        cancel.check()?;
        self.finish_native_color(current, job, attachments.profile.as_deref())
    }
    pub(super) fn display_samples<'a>(&'a self, image: &Image<'a>) -> Result<Image<'a>> {
        let interpretation = unsafe { (self.api.get_interpretation)(image.raw()) };
        if matches!(interpretation, BW | SRGB | RGB) {
            return self.api.cast_u8(image);
        }
        if matches!(interpretation, 0 | 10 | 24 | 27) {
            let bands = unsafe { (self.api.get_bands)(image.raw()) };
            let input = self.api.bands(image, 0, bands.clamp(1, 4))?;
            let mut raw = ptr::null_mut();
            let status = unsafe {
                (self.api.copy)(
                    input.raw(),
                    &mut raw,
                    c"interpretation".as_ptr(),
                    if bands < 3 { BW } else { SRGB },
                    END,
                )
            };
            return self.api.cast_u8(&self.api.output(
                status,
                raw,
                "interpret numeric image for display",
            )?);
        }
        let mut raw = ptr::null_mut();
        let status = unsafe { (self.api.colourspace)(image.raw(), &mut raw, SRGB, END) };
        self.api.cast_u8(
            &self
                .api
                .output(status, raw, "convert native image for display")?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_native_geometry_uses_integer_subsampling_and_band_factors() {
        let action = |name: &str, values: &[(&str, &str)]| Operation::Vips {
            name: name.into(),
            args: values
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
        };
        assert_eq!(
            geometry(
                &action("subsample", &[("xfac", "2"), ("yfac", "3")]),
                513,
                770
            )
            .unwrap(),
            (256, 256)
        );
        assert_eq!(
            geometry(&action("bandfold", &[("factor", "2")]), 512, 256).unwrap(),
            (256, 256)
        );
        assert_eq!(
            geometry(&action("bandunfold", &[("factor", "2")]), 256, 256).unwrap(),
            (512, 256)
        );
        assert!(geometry(&action("subsample", &[("xfac", "1000")]), 512, 256).is_err());
        assert!(geometry(&action("bandfold", &[("factor", "3")]), 512, 256).is_err());
    }

    #[test]
    fn dng_peak_covers_unpack_blob_copy_and_live_graph() {
        let mut memory = DngMemory {
            sensor: 1024 * 1024,
            buffer: 10 * MIB,
            unpack: Some(104 * MIB),
        };
        // Two threads reserve 40 MiB before the image and buffer allocations.
        assert_eq!(memory.peak(bytes(memory.sensor, 32, 2), 2), 104 * MIB);
        assert_eq!(memory.peak(120 * MIB, 2), 130 * MIB);
        memory.unpack = None;
        assert_eq!(memory.peak(40 * MIB, 2), 60 * MIB);
        assert_eq!(memory.peak(u64::MAX, 2), u64::MAX);
    }
}
