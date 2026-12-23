//! Runtime-loaded libvips adapter. Images remain native, demand-driven graphs.
//!
//! The ABI below declares C variadic *foreign function pointers*, which stable
//! Rust supports. No variadic Rust function is defined. Named arguments use
//! C-promoted `c_int` / `c_double` values and a typed null pointer terminator.
//! Function signatures and enums follow libvips 8.x public headers:
//! https://github.com/libvips/libvips/tree/v8.17.0/libvips/include/vips
//!
//! A process owns exactly one runtime and one concurrency setting. Its Library
//! intentionally lives until process exit; libvips must not unload while a
//! GObject, worker, or cached type can still refer to it.

mod dispatch;
mod export;
mod native;
pub(crate) use native::extended;
mod pixels;
mod policy;
mod preview;
use policy::Attachments;

use imag2_core::{
    Axis, CancellationToken, ColorPolicy, ComponentStatus, EncoderConfig, Error, ErrorKind, Fit,
    ImageInfo, ImageJob, MetadataPolicy, Operation, PngCompression, ProcessingBackend, Result,
    SchedulerConfig, Verification,
};
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    sync::{Arc, Mutex, OnceLock},
};

type ImagePtr = *mut c_void;
type ImageOut = *mut ImagePtr;
type Unary = unsafe extern "C" fn(ImagePtr, ImageOut, ...) -> c_int;
type Binary = unsafe extern "C" fn(ImagePtr, ImagePtr, ImageOut, ...) -> c_int;
type IntUnary = unsafe extern "C" fn(ImagePtr, ImageOut, c_int, ...) -> c_int;
type DoubleUnary = unsafe extern "C" fn(ImagePtr, ImageOut, c_double, ...) -> c_int;
type Save = unsafe extern "C" fn(ImagePtr, *const c_char, ...) -> c_int;
type ImageInt = unsafe extern "C" fn(ImagePtr) -> c_int;
type Callback = unsafe extern "C" fn();

const END: *const c_char = ptr::null();
const UCHAR: c_int = 0;
const BW: c_int = 1;
const RGB: c_int = 17;
const SRGB: c_int = 22;
const MIB: u64 = 1024 * 1024;

struct Api {
    // Own the library, rather than detached Symbols with fabricated lifetimes.
    _library: Library,
    _gobject_library: Option<Library>,
    _glib_library: Option<Library>,
    origin: PathBuf,
    version: String,
    threads: usize,
    error_buffer: unsafe extern "C" fn() -> *const c_char,
    error_clear: unsafe extern "C" fn(),
    type_find: unsafe extern "C" fn(*const c_char, *const c_char) -> usize,
    find_load: unsafe extern "C" fn(*const c_char) -> *const c_char,
    find_save: unsafe extern "C" fn(*const c_char) -> *const c_char,
    image_new: unsafe extern "C" fn(*const c_char, ...) -> ImagePtr,
    jpegload: unsafe extern "C" fn(*const c_char, ImageOut, ...) -> c_int,
    webpload: unsafe extern "C" fn(*const c_char, ImageOut, ...) -> c_int,
    get_width: ImageInt,
    get_height: ImageInt,
    get_bands: ImageInt,
    get_format: ImageInt,
    get_interpretation: ImageInt,
    get_coding: ImageInt,
    has_alpha: ImageInt,
    get_typeof: unsafe extern "C" fn(ImagePtr, *const c_char) -> usize,
    get_int: unsafe extern "C" fn(ImagePtr, *const c_char, *mut c_int) -> c_int,
    set_int: unsafe extern "C" fn(ImagePtr, *const c_char, c_int),
    get_blob:
        unsafe extern "C" fn(ImagePtr, *const c_char, *mut *const c_void, *mut usize) -> c_int,
    set_blob_copy: unsafe extern "C" fn(ImagePtr, *const c_char, *const c_void, usize),
    icc_present: unsafe extern "C" fn() -> c_int,
    icc_compatible: unsafe extern "C" fn(ImagePtr, *const c_void, usize) -> c_int,
    icc_transform: unsafe extern "C" fn(ImagePtr, ImageOut, *const c_char, ...) -> c_int,
    icc_validator: OnceLock<std::result::Result<IccValidator, String>>,
    object_unref: unsafe extern "C" fn(*mut c_void),
    copy: Unary,
    autorot: Unary,
    resize: DoubleUnary,
    crop: unsafe extern "C" fn(ImagePtr, ImageOut, c_int, c_int, c_int, c_int, ...) -> c_int,
    rot: IntUnary,
    flip: IntUnary,
    linear: unsafe extern "C" fn(
        ImagePtr,
        ImageOut,
        *const c_double,
        *const c_double,
        c_int,
        ...
    ) -> c_int,
    memory_copy: unsafe extern "C" fn(*const c_void, usize, c_int, c_int, c_int, c_int) -> ImagePtr,
    write_memory: unsafe extern "C" fn(ImagePtr, *mut usize) -> *mut c_void,
    free: unsafe extern "C" fn(*mut c_void),
    maplut: unsafe extern "C" fn(ImagePtr, ImageOut, ImagePtr, ...) -> c_int,
    equal: unsafe extern "C" fn(ImagePtr, ImagePtr, ImageOut, ...) -> c_int,
    minimum: unsafe extern "C" fn(ImagePtr, *mut c_double, ...) -> c_int,
    addalpha: Unary,
    blur: DoubleUnary,
    subtract: Binary,
    add: Binary,
    abs: Unary,
    more_const: DoubleUnary,
    ifthenelse: unsafe extern "C" fn(ImagePtr, ImagePtr, ImagePtr, ImageOut, ...) -> c_int,
    extract_band: IntUnary,
    bandjoin2: unsafe extern "C" fn(ImagePtr, ImagePtr, ImageOut, ...) -> c_int,
    matrix: unsafe extern "C" fn(c_int, c_int, *const c_double, c_int) -> ImagePtr,
    recomb: unsafe extern "C" fn(ImagePtr, ImageOut, ImagePtr, ...) -> c_int,
    cast: IntUnary,
    rint: Unary,
    colourspace: IntUnary,
    flatten: Unary,
    premultiply: Unary,
    unpremultiply: Unary,
    array_double: unsafe extern "C" fn(*const c_double, c_int) -> *mut c_void,
    area_unref: unsafe extern "C" fn(*mut c_void),
    jpegsave: Save,
    pngsave: Save,
    webpsave: Save,
    tiffsave: Save,
    avg: unsafe extern "C" fn(ImagePtr, *mut c_double, ...) -> c_int,
    set_progress: unsafe extern "C" fn(ImagePtr, c_int),
    set_kill: unsafe extern "C" fn(ImagePtr, c_int),
    connect: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        Option<Callback>,
        *mut c_void,
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
        u32,
    ) -> c_ulong,
    disconnect: unsafe extern "C" fn(*mut c_void, c_ulong),
}

static RUNTIME: OnceLock<Arc<Api>> = OnceLock::new();
static INIT_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone)]
pub struct VipsBackend {
    api: Arc<Api>,
    // A codec-only handle avoids a cycle with the JXL pixel backend. Keep it
    // per configuration: the process-wide Vips runtime can serve many clients.
    archive_jxl: Arc<crate::LazyJxlBackend>,
    // Same deferred contract for the optional jpegli encoder library.
    jpegli: Arc<crate::LazyJpegli>,
}

impl VipsBackend {
    /// Explicit path and IMAG2_VIPS_DLL are authoritative. Otherwise inspect
    /// the managed runtime roots, VIPSHOME and the system installation.
    pub fn load(path: Option<&Path>, threads: usize) -> Result<Self> {
        Self::load_with_archive_jxl(path, threads, None, None)
    }

    pub(crate) fn load_with_archive_jxl(
        path: Option<&Path>,
        threads: usize,
        jxl: Option<&Path>,
        jpegli: Option<&Path>,
    ) -> Result<Self> {
        if !(1..=64).contains(&threads) {
            return Err(Error::Invalid("libvips threads must be 1..64".into()));
        }
        let backend = |api| Self {
            api,
            archive_jxl: Arc::new(crate::LazyJxlBackend::new(jxl)),
            jpegli: Arc::new(crate::LazyJpegli::new(jpegli)),
        };
        let explicit = path
            .map(imag2_core::native_path)
            .or_else(|| std::env::var_os("IMAG2_VIPS_DLL").map(imag2_core::native_path));
        let _guard = INIT_LOCK.lock().map_err(|_| {
            Error::coded(
                ErrorKind::BackendUnavailable,
                "libvips initialization lock poisoned",
            )
        })?;
        if let Some(api) = RUNTIME.get() {
            if api.threads != threads {
                return Err(Error::coded(
                    ErrorKind::BackendUnavailable,
                    format!(
                        "libvips concurrency was fixed at {} threads; requested {threads}; restart to change it",
                        api.threads,
                    ),
                ));
            }
            if let Some(requested) = &explicit
                && normalized_path(requested) != normalized_path(&api.origin)
            {
                return Err(Error::coded(
                    ErrorKind::BackendUnavailable,
                    format!(
                        "libvips is already loaded from {}; cannot load {} in the same process",
                        api.origin.display(),
                        requested.display(),
                    ),
                ));
            }
            return Ok(backend(api.clone()));
        }
        let candidates = if let Some(path) = explicit {
            vec![path]
        } else {
            library_candidates()
        };
        let mut failures = Vec::new();
        for candidate in candidates {
            // SAFETY: only trusted, explicitly selected native installations may
            // be loaded. All Symbols are copied while Api retains the Library.
            match unsafe { Api::load(&candidate, threads) } {
                Ok(api) => {
                    let api = Arc::new(api);
                    let _ = RUNTIME.set(api.clone());
                    return Ok(backend(api));
                }
                Err(error) => failures.push(format!("{}: {error}", candidate.display())),
            }
        }
        Err(Error::coded(
            ErrorKind::BackendUnavailable,
            format!("libvips could not be loaded: {}", failures.join("; ")),
        ))
    }

    pub fn diagnostics(&self) -> String {
        let mut encoders = Vec::new();
        for (name, suffix) in [
            ("JPEG", ".jpg"),
            ("PNG", ".png"),
            ("WebP", ".webp"),
            ("TIFF", ".tiff"),
        ] {
            if let Ok(saver) = self.api.saver(suffix) {
                encoders.push(format!("{name}={saver}"));
            }
        }
        format!(
            "{}; concurrency={} process-wide; {}; {}; native graph; Strip/Preserve/RemoveGps metadata with bounded layout checks; Unmanaged/PreserveIcc/ConvertSrgb; extended file I/O and actions: imag2 vips, checked per job, software AVIF via AV1",
            self.api.origin.display(),
            self.api.threads,
            encoders.join(", "),
            self.extension_status(),
        )
    }

    pub fn extension_status(&self) -> String {
        ["pdfload", "jxlload", "magickload", "openslideload", "fwfft"]
            .map(|name| {
                let state = if self.api.require_operation(name).is_ok() {
                    "registered"
                } else {
                    "missing"
                };
                format!("{name}={state}")
            })
            .join(", ")
    }

    pub fn library_path(&self) -> &Path {
        &self.api.origin
    }

    /// Inspect cached jpegli state without loading the optional library.
    pub fn jpegli_status(&self) -> ComponentStatus {
        self.jpegli.status()
    }

    /// Explicit diagnostic discovery of the lazy jpegli bridge.
    pub fn probe_jpegli_component(&self) -> ComponentStatus {
        self.jpegli.probe_component()
    }

    pub fn icc_status(&self) -> ComponentStatus {
        let capability = self.require_icc();
        ComponentStatus {
            id: "metadata-color".into(),
            available: capability.is_ok(),
            version: Some(self.version()),
            detail: match capability {
                Ok(()) => {
                    let encoded = self.api.icc_validator().map(|api| api.version).unwrap_or(0);
                    format!(
                        "ICC preserve for JPEG/PNG/WebP/TIFF; native libvips/LCMS {}.{:02} transform to sRGB before operations; bounded EXIF/IPTC/XMP Preserve available with target/layout checks; RemoveGps available for verified EXIF/TIFF subset; opaque location carriers rejected",
                        encoded / 1000,
                        (encoded % 1000) / 10
                    )
                }
                Err(error) => format!(
                    "ICC preservation available; conversion unavailable: {error}; bounded EXIF/IPTC/XMP Preserve available with target/layout checks; RemoveGps available for verified EXIF/TIFF subset; opaque location carriers rejected"
                ),
            },
        }
    }

    fn require_icc(&self) -> Result<()> {
        if unsafe { (self.api.icc_present)() } == 0
            || self.api.require_operation("icc_transform").is_err()
        {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                "libvips ICC conversion requires a build with LCMS and icc_transform",
            ));
        }
        self.api.icc_validator()?;
        Ok(())
    }

    fn convert_srgb<'a>(&'a self, image: &Image<'a>, profile: Option<&[u8]>) -> Result<Image<'a>> {
        self.require_icc()?;
        if let Some(profile) = profile {
            // libvips normally falls back to a built-in profile if an embedded
            // one is corrupt or incompatible. Ask LCMS to validate the actual
            // profile and relative-colorimetric input path before that fallback.
            self.api.icc_validator()?.validate(profile)?;
            if unsafe {
                (self.api.icc_compatible)(image.raw(), profile.as_ptr().cast(), profile.len())
            } == 0
            {
                return Err(Error::coded(
                    ErrorKind::UnsupportedPolicy,
                    "embedded ICC profile is invalid or incompatible with the image",
                ));
            }
        }
        let expanded;
        let input = if profile.is_none() {
            // Untagged gray means sRGB gray, so make the assumed RGB profile
            // compatible with the samples before calling the native transform.
            let mut out = ptr::null_mut();
            let result = unsafe { (self.api.colourspace)(image.raw(), &mut out, SRGB, END) };
            expanded = self.api.output(result, out, "assume untagged sRGB")?;
            &expanded
        } else {
            image
        };
        let mut out = ptr::null_mut();
        self.api.clear_error();
        let result = unsafe {
            (self.api.icc_transform)(
                input.raw(),
                &mut out,
                c"srgb".as_ptr(),
                c"embedded".as_ptr(),
                c_int::from(profile.is_some()),
                c"input_profile".as_ptr(),
                c"srgb".as_ptr(),
                c"intent".as_ptr(),
                1 as c_int,
                c"black_point_compensation".as_ptr(),
                0 as c_int,
                c"depth".as_ptr(),
                8 as c_int,
                END,
            )
        };
        self.api.output(result, out, "transform ICC to sRGB")
    }

    fn check_encoder_operations(&self, job: &ImageJob, autorot: bool) -> Result<()> {
        job.export.encoder.validate()?;
        if job.export.color == ColorPolicy::ConvertSrgb {
            self.require_icc()?;
        }
        let (suffix, saver) = match &job.export.encoder {
            EncoderConfig::Jpeg { .. } => (".jpg", "jpegsave"),
            EncoderConfig::Jpegli { .. } => {
                // Verify the bridge and its ABI before admitting the job; the
                // DLL is not touched by any other encoder or at startup.
                self.jpegli.loaded()?;
                (".jpg", "jpegsave")
            }
            EncoderConfig::Png { .. } => (".png", "pngsave"),
            EncoderConfig::WebpLossless => (".webp", "webpsave"),
            EncoderConfig::Tiff => (".tiff", "tiffsave"),
            EncoderConfig::Avif { .. } | EncoderConfig::Heic { .. } => {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "libvips AVIF/HEIC encoder settings have not been runtime-accepted",
                ));
            }
            _ => {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "encoder requires a dedicated codec adapter",
                ));
            }
        };
        self.api.require_operation(saver)?;
        self.api.saver(suffix)?;
        if autorot {
            self.api.require_operation("autorot")?;
        }
        for name in [
            "copy",
            "colourspace",
            "cast",
            "extract_band",
            "bandjoin",
            "addalpha",
        ] {
            self.api.require_operation(name)?;
        }
        for operation in &job.operations {
            operation.validate()?;
            let name = match operation {
                Operation::Vips { name, .. } => name.as_str(),
                Operation::Resize { .. } => {
                    for name in ["premultiply", "unpremultiply", "round"] {
                        self.api.require_operation(name)?;
                    }
                    "resize"
                }
                Operation::Crop { .. } => "extract_area",
                Operation::Rotate { .. } => "rot",
                Operation::Flip { .. } => "flip",
                Operation::Brightness { .. } => "linear",
                Operation::Contrast { .. } | Operation::Gamma { .. } => "maplut",
                Operation::Grayscale => "recomb",
                Operation::Blur { .. } => "gaussblur",
                Operation::Sharpen { .. } => {
                    for name in ["subtract", "abs", "relational_const", "add", "ifthenelse"] {
                        self.api.require_operation(name)?;
                    }
                    "gaussblur"
                }
            };
            self.api.require_operation(name)?;
        }
        Ok(())
    }

    fn check_profile_policy(
        &self,
        job: &ImageJob,
        info: &ImageInfo,
        profile: Option<&[u8]>,
        native: Option<&Image<'_>>,
    ) -> Result<()> {
        if job.export.color == ColorPolicy::Unmanaged {
            return Ok(());
        }
        if job.export.color == ColorPolicy::TagSrgb {
            if profile.is_some() {
                return Err(Error::coded(
                    ErrorKind::UnsupportedPolicy,
                    "tag_srgb requires untagged input; use preserve_icc or convert_srgb for an embedded profile",
                ));
            }
            return Ok(());
        }
        let Some(profile) = profile else {
            return Ok(());
        };
        if profile.len() as u64 > crate::icc::MAX_PROFILE_BYTES {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "ICC profile exceeds 16 MiB",
            ));
        }
        let color_channels = info
            .channels
            .checked_sub(u8::from(info.has_alpha))
            .ok_or_else(|| {
                Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "invalid image color/alpha channel count",
                )
            })?;
        crate::icc::validate_color_channels(profile, color_channels)?;
        if job.export.color == ColorPolicy::ConvertSrgb {
            self.api.icc_validator()?.validate(profile)?;
            if let Some(image) = native
                && unsafe {
                    (self.api.icc_compatible)(image.raw(), profile.as_ptr().cast(), profile.len())
                } == 0
            {
                return Err(Error::coded(
                    ErrorKind::UnsupportedPolicy,
                    "embedded ICC profile is incompatible with the native image",
                ));
            }
        } else if profile.get(16..20) == Some(b"RGB ")
            && job
                .operations
                .iter()
                .any(|op| matches!(op, Operation::Grayscale))
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "preserve_icc cannot attach an RGB profile after grayscale; use convert_srgb",
            ));
        }
        if job.export.color == ColorPolicy::PreserveIcc
            && profile.get(16..20) == Some(b"GRAY")
            && (matches!(job.export.encoder, EncoderConfig::WebpLossless)
                || matches!(job.export.encoder, EncoderConfig::Jpegli { .. })
                || matches!(&job.export.encoder, EncoderConfig::Vips {name,..} if name == "webpsave" || (name == "jpegsave" && info.has_alpha))
                || (matches!(job.export.encoder, EncoderConfig::Jpeg { .. }) && info.has_alpha))
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "target encoder writes RGB samples and cannot preserve this gray ICC profile; use convert_srgb",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_limits(
        &self,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<()> {
        cancel.check()?;
        limits.validate()?;
        if limits.backend_threads != self.api.threads {
            return Err(Error::Invalid(format!(
                "scheduler backend_threads={} differs from initialized libvips concurrency={}",
                limits.backend_threads, self.api.threads
            )));
        }
        Ok(())
    }

    fn graph_admission(
        &self,
        job: &ImageJob,
        info: &ImageInfo,
        limits: &SchedulerConfig,
        extra_bytes: u64,
    ) -> Result<(u32, u32)> {
        check_pixels(info.width, info.height, Some(limits))?;
        let dimensions = crate::raster::output_dimensions(
            info.width,
            info.height,
            &job.operations,
            limits.max_pixels,
        )?;
        check_pixels(dimensions.0, dimensions.1, Some(limits))?;
        let estimate = self
            .estimate_memory(job, info)?
            .checked_add(extra_bytes)
            .ok_or_else(|| {
                Error::coded(
                    ErrorKind::BudgetExceeded,
                    "libvips memory estimate overflow",
                )
            })?;
        if estimate > limits.memory_budget_mb.saturating_mul(MIB) {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                format!("libvips admission estimate {estimate} bytes exceeds memory budget"),
            ));
        }
        Ok((dimensions.0, dimensions.1))
    }

    fn open<'a>(
        &'a self,
        source: &Path,
        limits: Option<&SchedulerConfig>,
    ) -> Result<(Image<'a>, ImageInfo)> {
        self.open_source(source, limits, false)
    }

    fn open_source<'a>(
        &'a self,
        source: &Path,
        limits: Option<&SchedulerConfig>,
        thumbnail: bool,
    ) -> Result<(Image<'a>, ImageInfo)> {
        let metadata = fs::metadata(source).map_err(source_error)?;
        if !metadata.is_file() {
            return Err(Error::coded(
                ErrorKind::SourceUnreadable,
                format!("not an image file: {}", source.display()),
            ));
        }
        if let Some(limits) = limits {
            limits.validate()?;
            if metadata.len() > limits.max_input_bytes {
                return Err(Error::coded(
                    ErrorKind::BudgetExceeded,
                    "input exceeds max_input_bytes",
                ));
            }
        }
        let filename = path_cstring(source)?;
        let loader = self.api.loader(&filename)?;
        let format = format_for_loader(&loader).ok_or_else(|| {
            Error::coded(
                ErrorKind::UnsupportedFormat,
                format!(
                    "libvips loader {loader} is outside the validated JPEG/PNG/WebP/TIFF input set",
                ),
            )
        })?;
        self.api.clear_error();
        // A plain PNG fit can stream rows into the resize graph. All other
        // consumers may revisit earlier rows and need VIPS_ACCESS_RANDOM.
        let sequential = thumbnail && format == "png";
        let raw = unsafe {
            (self.api.image_new)(
                filename.as_ptr(),
                c"access".as_ptr(),
                c_int::from(sequential),
                c"fail_on".as_ptr(),
                2 as c_int,
                END,
            )
        };
        let image = Image::new(&self.api, raw, "read image header").map_err(source_error)?;
        if sequential && image.integer(c"orientation")?.unwrap_or(1) != 1 {
            // Autorotation may read bottom-up. Reopen before evaluating any
            // pixels, with the same byte, frame and geometry checks.
            return self.open(source, limits);
        }
        if format == "tiff" {
            crate::reject_multipage_tiff(source)?;
            if image
                .integer(c"n-subifds")
                .map_err(source_error)?
                .unwrap_or(0)
                > 0
            {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "TIFF SubIFDs require an image-aware container adapter",
                ));
            }
        }
        let mut info = image.info(format).map_err(|error| {
            if error.kind() == ErrorKind::ProcessingFailed {
                source_error(error)
            } else {
                error
            }
        })?;
        if format == "png" {
            info.frames = info.frames.max(png_frames(source)?);
        }
        check_pixels(info.width, info.height, limits)?;
        Ok((image, info))
    }

    fn check_source(&self, image: &Image<'_>, info: &ImageInfo) -> Result<()> {
        if info.frames != 1 {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                format!(
                    "libvips adapter refuses {} frames/pages; frame selection is not implemented",
                    info.frames,
                ),
            ));
        }
        if info.bits_per_channel != 8 || unsafe { (self.api.get_format)(image.raw()) } != UCHAR {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "libvips adapter currently accepts unsigned 8-bit samples only",
            ));
        }
        let interpretation = unsafe { (self.api.get_interpretation)(image.raw()) };
        let color_bands = info.channels as usize - usize::from(info.has_alpha);
        if !((interpretation == BW && color_bands == 1)
            || (matches!(interpretation, RGB | SRGB) && color_bands == 3))
            || unsafe { (self.api.get_coding)(image.raw()) } != 0
        {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "libvips adapter requires uncoded RGB or grayscale; CMYK/HDR/RAW conversion is not implemented",
            ));
        }
        Ok(())
    }

    fn orient<'a>(&'a self, image: &Image<'a>) -> Result<Image<'a>> {
        self.api.unary(image, self.api.autorot, "autorot")
    }

    fn apply<'a>(&'a self, image: &Image<'a>, operation: &Operation) -> Result<Image<'a>> {
        operation.validate()?;
        let (width, height) = image.dimensions()?;
        match operation {
            Operation::Vips { .. } => Err(Error::Invalid(
                "native operation requires a catalog graph".into(),
            )),
            Operation::Resize {
                width: target_width,
                height: target_height,
                fit,
                upscale,
            } => {
                let geometry =
                    resize_geometry(width, height, *target_width, *target_height, *fit, *upscale)?;
                if (geometry.width, geometry.height) == (width, height) {
                    return if *fit == Fit::Cover {
                        self.crop(
                            image,
                            (width - target_width) / 2,
                            (height - target_height) / 2,
                            *target_width,
                            *target_height,
                        )
                    } else {
                        self.api.unary(image, self.api.copy, "identity resize")
                    };
                }
                let transformed = self.resample(image, |input| {
                    let mut out = ptr::null_mut();
                    let result = unsafe {
                        (self.api.resize)(
                            input.raw(),
                            &mut out,
                            geometry.width as f64 / width as f64,
                            c"vscale".as_ptr(),
                            geometry.height as f64 / height as f64,
                            END,
                        )
                    };
                    self.api.output(result, out, "resize")
                })?;
                if *fit == Fit::Cover {
                    self.crop(
                        &transformed,
                        (geometry.width - target_width) / 2,
                        (geometry.height - target_height) / 2,
                        *target_width,
                        *target_height,
                    )
                } else {
                    Ok(transformed)
                }
            }
            Operation::Crop {
                x,
                y,
                width,
                height,
            } => self.crop(image, *x, *y, *width, *height),
            Operation::Rotate { degrees } => {
                let mut out = ptr::null_mut();
                let result =
                    unsafe { (self.api.rot)(image.raw(), &mut out, (*degrees / 90) as c_int, END) };
                self.api.output(result, out, "rotate")
            }
            Operation::Flip { axis } => {
                let mut out = ptr::null_mut();
                let direction: c_int = if *axis == Axis::Horizontal { 0 } else { 1 };
                let result = unsafe { (self.api.flip)(image.raw(), &mut out, direction, END) };
                self.api.output(result, out, "flip")
            }
            Operation::Brightness { value } => self.linear(image, 1.0, *value as f64),
            Operation::Contrast { value } => {
                let gain = ((100.0 + *value) / 100.0).powi(2);
                let table = std::array::from_fn(|i| {
                    (((i as f32 / 255.0 - 0.5) * gain + 0.5) * 255.0).clamp(0.0, 255.0) as u8
                });
                self.lookup(image, &table)
            }
            Operation::Gamma { value } => {
                let table = std::array::from_fn(|i| {
                    ((i as f32 / 255.0).powf(1.0 / *value) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8
                });
                self.lookup(image, &table)
            }
            Operation::Grayscale => self.color_only(image, |input| {
                if unsafe { (self.api.get_bands)(input.raw()) } == 1 {
                    return self.api.unary(input, self.api.copy, "copy grayscale");
                }
                let weights = [0.2126, 0.7152, 0.0722];
                let matrix = Image::new(
                    &self.api,
                    unsafe { (self.api.matrix)(3, 1, weights.as_ptr(), 3) },
                    "grayscale matrix",
                )?;
                let mut out = ptr::null_mut();
                let result = unsafe { (self.api.recomb)(input.raw(), &mut out, matrix.raw(), END) };
                let gray = self.api.output(result, out, "grayscale")?;
                let gray = self.api.cast_u8(&gray)?;
                let mut out = ptr::null_mut();
                let result = unsafe {
                    (self.api.copy)(gray.raw(), &mut out, c"interpretation".as_ptr(), BW, END)
                };
                self.api.output(result, out, "grayscale interpretation")
            }),
            Operation::Blur { sigma } => {
                self.color_only(image, |input| self.gaussian(input, *sigma))
            }
            Operation::Sharpen { sigma, threshold } => self.color_only(image, |input| {
                // vips_sharpen works on Lab L* with a soft knee, unlike the
                // schema-v1 raster operation. Keep the graph native while
                // implementing its per-channel hard-threshold USM instead:
                // d = input - blur(input); abs(d) > threshold ? input + d : input.
                let blurred = self.gaussian(input, *sigma)?;
                let mut out = ptr::null_mut();
                let result =
                    unsafe { (self.api.subtract)(input.raw(), blurred.raw(), &mut out, END) };
                let difference = self.api.output(result, out, "unsharp difference")?;
                let magnitude = self
                    .api
                    .unary(&difference, self.api.abs, "unsharp magnitude")?;
                let mut out = ptr::null_mut();
                let result = unsafe {
                    (self.api.more_const)(magnitude.raw(), &mut out, *threshold as c_double, END)
                };
                let mask = self.api.output(result, out, "unsharp hard threshold")?;
                let mut out = ptr::null_mut();
                let result =
                    unsafe { (self.api.add)(input.raw(), difference.raw(), &mut out, END) };
                let sharpened = self.api.output(result, out, "unsharp amount one")?;
                let mut out = ptr::null_mut();
                let result = unsafe {
                    (self.api.ifthenelse)(mask.raw(), sharpened.raw(), input.raw(), &mut out, END)
                };
                let selected = self
                    .api
                    .output(result, out, "unsharp threshold selection")?;
                self.api.cast_u8(&selected)
            }),
        }
    }

    fn gaussian<'a>(&'a self, image: &Image<'a>, sigma: f32) -> Result<Image<'a>> {
        // At <=0.2 the off-centre mass cannot change an U8 sample after
        // rounding. This also avoids image-0.25.10's one-tap filter bug.
        if sigma <= 0.2 {
            return self.api.unary(image, self.api.copy, "negligible U8 blur");
        }
        // Match image-0.25.10 GaussianBlurParameters::new_from_sigma support.
        // Native defaults quantize coefficients to multiples of 1/20 and use
        // a shorter mask; both are material near hard sharpen thresholds.
        let size = (((((sigma - 0.8) / 0.3) + 1.0) * 2.0 + 1.0).max(3.0)) as u32;
        let size = if size.is_multiple_of(2) {
            size + 1
        } else {
            size
        };
        let radius = f64::from(size / 2);
        let min_amplitude = (-((radius + 0.5) / f64::from(sigma)).powi(2) / 2.0)
            .exp()
            .max(0.001);
        let mut out = ptr::null_mut();
        let result = unsafe {
            (self.api.blur)(
                image.raw(),
                &mut out,
                sigma as c_double,
                c"min_ampl".as_ptr(),
                min_amplitude,
                c"precision".as_ptr(),
                1 as c_int,
                END,
            )
        };
        let blurred = self.api.output(result, out, "floating Gaussian blur")?;
        self.linear(&blurred, 1.0, 0.5)
    }

    fn crop<'a>(
        &'a self,
        image: &Image<'a>,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<Image<'a>> {
        let (source_width, source_height) = image.dimensions()?;
        if x.checked_add(width).is_none_or(|end| end > source_width)
            || y.checked_add(height).is_none_or(|end| end > source_height)
            || width == 0
            || height == 0
        {
            return Err(Error::Invalid("crop extends outside current image".into()));
        }
        let mut out = ptr::null_mut();
        let result = unsafe {
            (self.api.crop)(
                image.raw(),
                &mut out,
                x as c_int,
                y as c_int,
                width as c_int,
                height as c_int,
                END,
            )
        };
        self.api.output(result, out, "crop")
    }

    fn linear<'a>(&'a self, image: &Image<'a>, gain: f64, offset: f64) -> Result<Image<'a>> {
        let bands = unsafe { (self.api.get_bands)(image.raw()) } as usize;
        let mut gains = vec![gain; bands];
        let mut offsets = vec![offset; bands];
        if image.alpha() {
            gains[bands - 1] = 1.0;
            offsets[bands - 1] = 0.0;
        }
        let mut out = ptr::null_mut();
        let result = unsafe {
            (self.api.linear)(
                image.raw(),
                &mut out,
                gains.as_ptr(),
                offsets.as_ptr(),
                bands as c_int,
                c"uchar".as_ptr(),
                1 as c_int,
                END,
            )
        };
        self.api.output(result, out, "linear color adjustment")
    }

    fn lookup<'a>(&'a self, image: &Image<'a>, table: &[u8; 256]) -> Result<Image<'a>> {
        let lut = Image::new(
            &self.api,
            unsafe { (self.api.memory_copy)(table.as_ptr().cast(), table.len(), 256, 1, 1, UCHAR) },
            "copy U8 color lookup table",
        )?;
        self.color_only(image, |input| {
            let mut out = ptr::null_mut();
            let result = unsafe { (self.api.maplut)(input.raw(), &mut out, lut.raw(), END) };
            self.api.output(result, out, "apply U8 color lookup table")
        })
    }

    fn rgba<'a>(&'a self, image: &Image<'a>) -> Result<Image<'a>> {
        let mut out = ptr::null_mut();
        let result = unsafe { (self.api.colourspace)(image.raw(), &mut out, SRGB, END) };
        let color = self
            .api
            .output(result, out, "normalize RGB for verification")?;
        if color.alpha() {
            Ok(color)
        } else {
            self.api.unary(
                &color,
                self.api.addalpha,
                "normalize opaque alpha for verification",
            )
        }
    }

    fn color_only<'a>(
        &'a self,
        image: &Image<'a>,
        transform: impl FnOnce(&Image<'a>) -> Result<Image<'a>>,
    ) -> Result<Image<'a>> {
        if !image.alpha() {
            return transform(image);
        }
        let bands = unsafe { (self.api.get_bands)(image.raw()) };
        let color = self.api.bands(image, 0, bands - 1)?;
        let alpha = self.api.bands(image, bands - 1, 1)?;
        let transformed = transform(&color)?;
        let mut out = ptr::null_mut();
        let result = unsafe { (self.api.bandjoin2)(transformed.raw(), alpha.raw(), &mut out, END) };
        self.api.output(result, out, "restore alpha")
    }

    fn resample<'a>(
        &'a self,
        image: &Image<'a>,
        transform: impl FnOnce(&Image<'a>) -> Result<Image<'a>>,
    ) -> Result<Image<'a>> {
        if !image.alpha() {
            return transform(image);
        }
        // Interpolating straight RGB produces colored fringes at transparent
        // edges. Resample premultiplied colors and alpha together, then restore
        // the original unsigned sample format.
        let premultiplied = self
            .api
            .unary(image, self.api.premultiply, "premultiply alpha")?;
        let transformed = transform(&premultiplied)?;
        let straight =
            self.api
                .unary(&transformed, self.api.unpremultiply, "unpremultiply alpha")?;
        let rounded = self
            .api
            .unary(&straight, self.api.rint, "round resampled U8")?;
        self.api.cast_u8(&rounded)
    }

    fn save(
        &self,
        image: &Image<'_>,
        path: &Path,
        encoder: &EncoderConfig,
        icc: Option<&[u8]>,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<()> {
        if let EncoderConfig::Jpegli {
            quality,
            background,
        } = encoder
        {
            return self.save_jpegli(image, path, *quality, *background, icc, limits, cancel);
        }
        let filename = path_cstring(path)?;
        // VipsForeignKeep::ICC = 1 << 3; all other metadata stays stripped.
        let keep: c_int = if icc.is_some() { 1 << 3 } else { 0 };
        self.api.clear_error();
        let result = unsafe {
            match encoder {
                EncoderConfig::Jpeg {
                    quality,
                    background,
                } => {
                    let color;
                    let flattened;
                    let source = if image.alpha() {
                        let mut out = ptr::null_mut();
                        let result = (self.api.colourspace)(image.raw(), &mut out, SRGB, END);
                        color = self.api.output(result, out, "JPEG RGB conversion")?;
                        let values = background.map(f64::from);
                        let array = (self.api.array_double)(values.as_ptr(), 3);
                        let array = Area::new(&self.api, array)?;
                        let mut out = ptr::null_mut();
                        let result = (self.api.flatten)(
                            color.raw(),
                            &mut out,
                            c"background".as_ptr(),
                            array.0.as_ptr(),
                            END,
                        );
                        flattened = self.api.output(result, out, "JPEG alpha background")?;
                        &flattened
                    } else {
                        image
                    };
                    (self.api.jpegsave)(
                        source.raw(),
                        filename.as_ptr(),
                        c"Q".as_ptr(),
                        *quality as c_int,
                        c"keep".as_ptr(),
                        keep,
                        END,
                    )
                }
                EncoderConfig::Png { compression } => {
                    let level: c_int = match compression {
                        PngCompression::Fast => 1,
                        PngCompression::Default => 6,
                        PngCompression::Best => 9,
                    };
                    (self.api.pngsave)(
                        image.raw(),
                        filename.as_ptr(),
                        c"compression".as_ptr(),
                        level,
                        c"keep".as_ptr(),
                        keep,
                        END,
                    )
                }
                EncoderConfig::WebpLossless => (self.api.webpsave)(
                    image.raw(),
                    filename.as_ptr(),
                    c"lossless".as_ptr(),
                    1 as c_int,
                    c"exact".as_ptr(),
                    1 as c_int,
                    c"keep".as_ptr(),
                    keep,
                    END,
                ),
                EncoderConfig::Tiff => (self.api.tiffsave)(
                    image.raw(),
                    filename.as_ptr(),
                    c"compression".as_ptr(),
                    2 as c_int,
                    c"keep".as_ptr(),
                    keep,
                    END,
                ),
                _ => {
                    return Err(Error::coded(
                        ErrorKind::UnsupportedFormat,
                        "encoder is not implemented by the libvips adapter",
                    ));
                }
            }
        };
        if result != 0 {
            return Err(self.api.error("encode image"));
        }
        Ok(())
    }

    /// jpegli has no libvips saver. Materialize the planned graph as opaque
    /// 8-bit sRGB, hand RGB8 to the lazily loaded bridge, and let the normal
    /// save pathway write metadata and fully verify the encoded file.
    #[allow(clippy::too_many_arguments)]
    fn save_jpegli(
        &self,
        image: &Image<'_>,
        path: &Path,
        quality: u8,
        background: [u8; 3],
        icc: Option<&[u8]>,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<()> {
        cancel.check()?;
        let codec = self.jpegli.loaded()?;
        let color;
        let flattened;
        let source = {
            let mut out = ptr::null_mut();
            let result = unsafe { (self.api.colourspace)(image.raw(), &mut out, SRGB, END) };
            color = self.api.output(result, out, "jpegli RGB conversion")?;
            if color.alpha() {
                let values = background.map(f64::from);
                let array = unsafe { (self.api.array_double)(values.as_ptr(), 3) };
                let array = Area::new(&self.api, array)?;
                let mut out = ptr::null_mut();
                let result = unsafe {
                    (self.api.flatten)(
                        color.raw(),
                        &mut out,
                        c"background".as_ptr(),
                        array.0.as_ptr(),
                        END,
                    )
                };
                flattened = self.api.output(result, out, "jpegli alpha background")?;
                &flattened
            } else {
                &color
            }
        };
        let pixels = self.materialize_pixels(source, None, limits, cancel)?;
        let buffer = match pixels {
            image::DynamicImage::ImageRgb8(buffer) => buffer,
            other => other.to_rgb8(),
        };
        cancel.check()?;
        let mut bytes =
            codec.encode_rgb8(buffer.as_raw(), buffer.width(), buffer.height(), quality)?;
        if let Some(profile) = icc {
            embed_jpeg_icc(&mut bytes, profile)?;
        }
        cancel.check()?;
        std::fs::write(path, &bytes)?;
        Ok(())
    }
}

/// Insert the ICC profile as JPEG APP2 (`ICC_PROFILE\0`) segments directly
/// after SOI. jpegli writes a bare entropy stream without a libvips saver so
/// the application must carry the planned profile into the final container.
fn embed_jpeg_icc(jpeg: &mut Vec<u8>, profile: &[u8]) -> Result<()> {
    if profile.is_empty() || jpeg.len() < 2 || jpeg[..2] != [0xff, 0xd8] {
        return Err(Error::coded(
            ErrorKind::ProcessingFailed,
            "jpegli ICC embedding requires a non-empty profile and a JPEG SOI",
        ));
    }
    // APP2 length includes its own two length bytes and the 14-byte payload
    // header (signature, sequence, segment count).
    const MAX_CHUNK: usize = u16::MAX as usize - 2 - 14;
    let segments = profile.len().div_ceil(MAX_CHUNK);
    let total = u8::try_from(segments).map_err(|_| {
        Error::coded(
            ErrorKind::InvalidRequest,
            "ICC profile needs more than 255 JPEG APP2 segments",
        )
    })?;
    let mut output = Vec::with_capacity(jpeg.len() + profile.len() + segments * 18);
    output.extend_from_slice(&jpeg[..2]);
    for (index, chunk) in profile.chunks(MAX_CHUNK).enumerate() {
        let length = u16::try_from(chunk.len() + 16).map_err(|_| {
            Error::coded(
                ErrorKind::InvalidRequest,
                "JPEG APP2 segment length overflow",
            )
        })?;
        output.extend_from_slice(&[0xff, 0xe2]);
        output.extend_from_slice(&length.to_be_bytes());
        output.extend_from_slice(b"ICC_PROFILE\0");
        output.push(index as u8 + 1);
        output.push(total);
        output.extend_from_slice(chunk);
    }
    output.extend_from_slice(&jpeg[2..]);
    *jpeg = output;
    Ok(())
}

#[cfg(test)]
mod icc_embedding_tests {
    use super::embed_jpeg_icc;
    use imag2_core::{ErrorKind, SchedulerConfig};

    /// Smallest profile accepted by the independent ICC validator.
    fn profile(size: usize) -> Vec<u8> {
        assert!(size >= 144 && size.is_multiple_of(4));
        let mut bytes = vec![0_u8; size];
        bytes[..4].copy_from_slice(&(size as u32).to_be_bytes());
        bytes[8] = 4;
        bytes[12..16].copy_from_slice(b"mntr");
        bytes[16..20].copy_from_slice(b"RGB ");
        bytes[36..40].copy_from_slice(b"acsp");
        bytes[128..132].copy_from_slice(&1_u32.to_be_bytes());
        bytes[132..136].copy_from_slice(b"desc");
        bytes[136..140].copy_from_slice(&144_u32.to_be_bytes());
        bytes[140..144].copy_from_slice(&((size - 144) as u32).to_be_bytes());
        bytes
    }

    #[test]
    fn jpegli_icc_segments_roundtrip_single_and_multi_segment_profiles() {
        let directory = tempfile::tempdir().unwrap();
        for size in [512_usize, 70_000] {
            let profile = profile(size);
            let mut jpeg = vec![0xff, 0xd8, 0xff, 0xd9];
            embed_jpeg_icc(&mut jpeg, &profile).unwrap();
            let path = directory.path().join(format!("icc-{size}.jpg"));
            std::fs::write(&path, &jpeg).unwrap();
            let actual = crate::icc::read_profile(&path, &SchedulerConfig::default())
                .unwrap()
                .expect("embedded ICC must be readable");
            assert_eq!(actual, profile);
        }
    }

    #[test]
    fn jpegli_icc_embedding_rejects_missing_soi_and_empty_profile() {
        let mut jpeg = vec![0xff, 0xd9];
        let error = embed_jpeg_icc(&mut jpeg, &profile(512)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ProcessingFailed);
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xd9];
        assert!(embed_jpeg_icc(&mut jpeg, &[]).is_err());
        assert_eq!(jpeg, [0xff, 0xd8, 0xff, 0xd9]);
    }
}

impl ProcessingBackend for VipsBackend {
    fn id(&self) -> &str {
        "vips"
    }
    fn version(&self) -> String {
        self.api.version.clone()
    }

    fn supports(&self, job: &ImageJob) -> Result<()> {
        job.export.encoder.validate()?;
        if !matches!(
            job.export.backend,
            imag2_core::BackendPreference::Auto | imag2_core::BackendPreference::Vips
        ) {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                "a different processing backend was explicitly requested",
            ));
        }
        if native::extended(job) {
            if crate::jxl::is_pixel_source(&job.source)
                && !matches!(job.operations.first(), Some(Operation::Vips {name, ..}) if name == "jxlload")
            {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "JXL files require backend=auto or explicit jxlload",
                ));
            }
            return self.check_native(job);
        }
        crate::metadata::prepare(job, &SchedulerConfig::default())?;
        self.check_encoder_operations(job, true)?;
        let profile = if job.export.color != ColorPolicy::Unmanaged {
            crate::icc::read_profile(&job.source, &SchedulerConfig::default())?
        } else {
            None
        };
        let (image, info) = self.open(&job.source, None)?;
        self.check_source(&image, &info)?;
        self.check_profile_policy(job, &info, profile.as_deref(), Some(&image))
    }

    fn probe_job(&self, job: &ImageJob, limits: &SchedulerConfig) -> Result<ImageInfo> {
        if native::extended(job) {
            return self
                .native_open(job, limits, &CancellationToken::default())
                .map(|(_, info, _)| info);
        }
        self.probe(&job.source, limits)
    }
    fn probe(&self, source: &Path, limits: &SchedulerConfig) -> Result<ImageInfo> {
        let (image, mut info) = self.open(source, Some(limits))?;
        if info.frames == 1 {
            let oriented = self.orient(&image).map_err(source_error)?;
            (info.width, info.height) = oriented.dimensions().map_err(source_error)?;
        }
        Ok(info)
    }

    fn estimate_memory(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        // The jpegli bridge receives a fully materialized opaque RGB8 copy
        // (libvips memory sink, Rust Vec, encoder workspace and JPEG output).
        let jpegli_extra = if matches!(job.export.encoder, EncoderConfig::Jpegli { .. }) {
            (u64::from(info.width) * u64::from(info.height))
                .saturating_mul(8)
                .saturating_add(32 * MIB)
        } else {
            0
        };
        if native::extended(job) {
            return Ok(native::estimate(job, info, self.api.threads)?.saturating_add(jpegli_extra));
        }
        let mut width = info.width;
        let mut height = info.height;
        let mut largest = width as u64 * height as u64;
        for operation in &job.operations {
            match operation {
                Operation::Resize {
                    width: w,
                    height: h,
                    fit,
                    upscale,
                } => {
                    let geometry = resize_geometry(width, height, *w, *h, *fit, *upscale)?;
                    largest = largest.max(geometry.width as u64 * geometry.height as u64);
                    (width, height) = if *fit == Fit::Cover {
                        (*w, *h)
                    } else {
                        (geometry.width, geometry.height)
                    };
                }
                Operation::Crop {
                    x,
                    y,
                    width: w,
                    height: h,
                } => {
                    if x.checked_add(*w).is_none_or(|end| end > width)
                        || y.checked_add(*h).is_none_or(|end| end > height)
                    {
                        return Err(Error::Invalid("crop extends outside current image".into()));
                    }
                    (width, height) = (*w, *h);
                }
                Operation::Rotate { degrees: 90 | 270 } => (width, height) = (height, width),
                _ => {}
            }
        }
        // Conservative admission estimate, not a hard native allocator quota:
        // reserve two float RGBA planes plus codec/per-thread headroom, even
        // though the actual graph ordinarily evaluates smaller native regions.
        // Source/target/native blob and verification copies are bounded to 16 MiB.
        let estimate = largest
            .checked_mul(32)
            .and_then(|bytes| bytes.checked_add(32 * MIB + self.api.threads as u64 * 4 * MIB))
            .and_then(|bytes| bytes.checked_add(policy::reserve(job)))
            .ok_or_else(|| {
                Error::coded(
                    ErrorKind::BudgetExceeded,
                    "libvips memory estimate overflow",
                )
            })?;
        Ok(estimate.saturating_add(jpegli_extra))
    }

    fn execute(
        &self,
        job: &ImageJob,
        temporary_output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        self.check_limits(limits, cancel)?;
        self.supports(job)?;
        if native::extended(job) {
            let (graph, attachments) = self.native_file(job, limits, cancel)?;
            return export::save(
                self,
                &graph,
                job,
                temporary_output,
                &attachments,
                limits,
                cancel,
            );
        }
        let metadata = crate::metadata::prepare(job, limits)?;
        let source_profile = if job.export.color != ColorPolicy::Unmanaged {
            crate::icc::read_profile(&job.source, limits)?
        } else {
            None
        };
        let source_has_profile = source_profile.is_some();
        let (source, source_info) = self.open(&job.source, Some(limits))?;
        self.check_source(&source, &source_info)?;
        let oriented = self.orient(&source)?;
        let (graph, target_profile) = self.build_graph(
            oriented,
            &source_info,
            source_profile,
            job,
            limits,
            cancel,
            0,
        )?;
        self.save_verified(
            &graph,
            target_profile.as_deref(),
            source_has_profile,
            &metadata,
            job,
            temporary_output,
            limits,
            cancel,
        )
    }
    fn preview_pixels(
        &self,
        job: &ImageJob,
        maximum_edge: u32,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<imag2_core::PreviewPixels> {
        let display = crate::preview::display_job(job, maximum_edge);
        let thumbnail = preview::thumbnail(job, maximum_edge);
        let (image, profile) = self.file_pixels(&display, thumbnail, limits, cancel)?;
        self.finish_display(job, (image, profile), maximum_edge, limits, cancel)
    }
}

fn verification_error(error: Error) -> Error {
    match error.kind() {
        ErrorKind::Cancelled | ErrorKind::BudgetExceeded => error,
        _ => Error::coded(ErrorKind::VerificationFailed, error.to_string()),
    }
}

struct IccValidator {
    _library: Library,
    // Only successful proofs of this exact relative-colorimetric transform.
    // No mutable LCMS contexts or transform handles are shared between jobs.
    validated: std::sync::Mutex<Option<Vec<u8>>>,
    open: unsafe extern "C" fn(*const c_void, u32) -> *mut c_void,
    close: unsafe extern "C" fn(*mut c_void) -> c_int,
    intent_supported: unsafe extern "C" fn(*mut c_void, u32, u32) -> c_int,
    srgb: unsafe extern "C" fn() -> *mut c_void,
    transform: unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32, u32, u32) -> *mut c_void,
    delete_transform: unsafe extern "C" fn(*mut c_void),
    version: u32,
}
impl IccValidator {
    fn load(origin: &Path) -> std::result::Result<Self, String> {
        let path = origin
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("liblcms2-2.dll");
        let library = unsafe { load_native(&path) }
            .map_err(|error| format!("{}: {error}", path.display()))?;
        unsafe {
            let open = *library
                .get(b"cmsOpenProfileFromMem\0")
                .map_err(|e| e.to_string())?;
            let close = *library
                .get(b"cmsCloseProfile\0")
                .map_err(|e| e.to_string())?;
            let intent_supported = *library
                .get(b"cmsIsIntentSupported\0")
                .map_err(|e| e.to_string())?;
            let srgb = *library
                .get(b"cmsCreate_sRGBProfile\0")
                .map_err(|e| e.to_string())?;
            let transform = *library
                .get(b"cmsCreateTransform\0")
                .map_err(|e| e.to_string())?;
            let delete_transform = *library
                .get(b"cmsDeleteTransform\0")
                .map_err(|e| e.to_string())?;
            let get_version = *library
                .get::<unsafe extern "C" fn() -> u32>(b"cmsGetEncodedCMMversion\0")
                .map_err(|e| e.to_string())?;
            let version = get_version();
            if version < 2200 {
                return Err(format!(
                    "LCMS >=2.20 required; found encoded version {version}"
                ));
            }
            Ok(Self {
                _library: library,
                validated: Default::default(),
                open,
                close,
                intent_supported,
                srgb,
                transform,
                delete_transform,
                version,
            })
        }
    }
    fn validate(&self, profile: &[u8]) -> Result<()> {
        const MAX_CACHED_PROFILE: usize = 256 * 1024;
        let cacheable = profile.len() <= MAX_CACHED_PROFILE;
        if cacheable
            && self
                .validated
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_deref()
                == Some(profile)
        {
            return Ok(());
        }
        let input_format = match profile.get(16..20) {
            Some(b"RGB ") => (4 << 16) | (3 << 3) | 1,
            Some(b"GRAY") => (3 << 16) | (1 << 3) | 1,
            _ => {
                return Err(Error::coded(
                    ErrorKind::UnsupportedPolicy,
                    "ICC input must be RGB or GRAY",
                ));
            }
        };
        let handle = unsafe { (self.open)(profile.as_ptr().cast(), profile.len() as u32) };
        if handle.is_null() {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "LCMS rejected embedded ICC profile; no fallback allowed",
            ));
        }
        // Opening a profile and checking its intent only inspect the header/tag
        // directory. Construct a real transform to force LCMS to parse curves and
        // LUTs as well, before libvips can choose its built-in fallback profile.
        let srgb = unsafe { (self.srgb)() };
        let transform = if !srgb.is_null() && unsafe { (self.intent_supported)(handle, 1, 0) } != 0
        {
            unsafe { (self.transform)(handle, input_format, srgb, (4 << 16) | (3 << 3) | 1, 1, 0) }
        } else {
            ptr::null_mut()
        };
        let supported = !transform.is_null();
        unsafe {
            if supported {
                (self.delete_transform)(transform);
            }
            if !srgb.is_null() {
                (self.close)(srgb);
            }
            (self.close)(handle);
        }
        if !supported {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "LCMS cannot construct embedded ICC to sRGB relative colorimetric transform; no fallback allowed",
            ));
        }
        if cacheable {
            *self.validated.lock().unwrap_or_else(|p| p.into_inner()) = Some(profile.to_vec());
        }
        Ok(())
    }
}

impl Api {
    fn icc_validator(&self) -> Result<&IccValidator> {
        self.icc_validator
            .get_or_init(|| IccValidator::load(&self.origin))
            .as_ref()
            .map_err(|error| Error::coded(ErrorKind::BackendUnavailable, error.clone()))
    }

    unsafe fn load(path: &Path, threads: usize) -> Result<Self> {
        let library = unsafe { load_native(path) }
            .map_err(|error| Error::coded(ErrorKind::BackendUnavailable, error.to_string()))?;
        let gobject_library =
            if unsafe { library.get::<unsafe extern "C" fn(*mut c_void)>(b"g_object_unref\0") }
                .is_err()
            {
                let path = path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join("libgobject-2.0-0.dll");
                Some(unsafe { load_native(&path) }.map_err(|error| {
                    Error::coded(
                        ErrorKind::BackendUnavailable,
                        format!("load {}: {error}", path.display()),
                    )
                })?)
            } else {
                None
            };
        // Windows does not resolve exports from dependent DLLs through the
        // libvips handle. Retain the matching GLib library for g_free as well.
        let glib_library =
            if unsafe { library.get::<unsafe extern "C" fn(*mut c_void)>(b"g_free\0") }.is_err() {
                let name = if cfg!(target_os = "windows") {
                    "libglib-2.0-0.dll"
                } else if cfg!(target_os = "macos") {
                    "libglib-2.0.0.dylib"
                } else {
                    "libglib-2.0.so.0"
                };
                let glib_path = path.parent().unwrap_or_else(|| Path::new(".")).join(name);
                Some(unsafe { load_native(&glib_path) }.map_err(|error| {
                    Error::coded(
                        ErrorKind::BackendUnavailable,
                        format!("load {}: {error}", glib_path.display()),
                    )
                })?)
            } else {
                None
            };
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                *unsafe { library.get::<$ty>(concat!($name, "\0").as_bytes()) }
                    .or_else(|error| {
                        if let Some(gobject) = &gobject_library {
                            unsafe { gobject.get::<$ty>(concat!($name, "\0").as_bytes()) }
                        } else {
                            Err(error)
                        }
                    })
                    .or_else(|error| {
                        if let Some(glib) = &glib_library {
                            unsafe { glib.get::<$ty>(concat!($name, "\0").as_bytes()) }
                        } else {
                            Err(error)
                        }
                    })
                    .map_err(|error| {
                        Error::coded(ErrorKind::BackendUnavailable, format!("{}: {error}", $name))
                    })?
            }};
        }
        let init = symbol!("vips_init", unsafe extern "C" fn(*const c_char) -> c_int);
        let version_number = symbol!("vips_version", unsafe extern "C" fn(c_int) -> c_int);
        let version_string = symbol!(
            "vips_version_string",
            unsafe extern "C" fn() -> *const c_char
        );
        let concurrency = symbol!("vips_concurrency_set", unsafe extern "C" fn(c_int));
        let cache_max = symbol!("vips_cache_set_max", unsafe extern "C" fn(c_int));
        let api = Self {
            origin: path.to_path_buf(),
            version: String::new(),
            threads,
            error_buffer: symbol!("vips_error_buffer", unsafe extern "C" fn() -> *const c_char),
            error_clear: symbol!("vips_error_clear", unsafe extern "C" fn()),
            type_find: symbol!(
                "vips_type_find",
                unsafe extern "C" fn(*const c_char, *const c_char) -> usize
            ),
            find_load: symbol!(
                "vips_foreign_find_load",
                unsafe extern "C" fn(*const c_char) -> *const c_char
            ),
            find_save: symbol!(
                "vips_foreign_find_save",
                unsafe extern "C" fn(*const c_char) -> *const c_char
            ),
            image_new: symbol!(
                "vips_image_new_from_file",
                unsafe extern "C" fn(*const c_char, ...) -> ImagePtr
            ),
            get_width: symbol!("vips_image_get_width", ImageInt),
            get_height: symbol!("vips_image_get_height", ImageInt),
            get_bands: symbol!("vips_image_get_bands", ImageInt),
            get_format: symbol!("vips_image_get_format", ImageInt),
            get_interpretation: symbol!("vips_image_get_interpretation", ImageInt),
            get_coding: symbol!("vips_image_get_coding", ImageInt),
            has_alpha: symbol!("vips_image_hasalpha", ImageInt),
            get_typeof: symbol!(
                "vips_image_get_typeof",
                unsafe extern "C" fn(ImagePtr, *const c_char) -> usize
            ),
            get_int: symbol!(
                "vips_image_get_int",
                unsafe extern "C" fn(ImagePtr, *const c_char, *mut c_int) -> c_int
            ),
            set_int: symbol!(
                "vips_image_set_int",
                unsafe extern "C" fn(ImagePtr, *const c_char, c_int)
            ),
            get_blob: symbol!(
                "vips_image_get_blob",
                unsafe extern "C" fn(
                    ImagePtr,
                    *const c_char,
                    *mut *const c_void,
                    *mut usize,
                ) -> c_int
            ),
            set_blob_copy: symbol!(
                "vips_image_set_blob_copy",
                unsafe extern "C" fn(ImagePtr, *const c_char, *const c_void, usize)
            ),
            icc_present: symbol!("vips_icc_present", unsafe extern "C" fn() -> c_int),
            icc_compatible: symbol!(
                "vips_icc_is_compatible_profile",
                unsafe extern "C" fn(ImagePtr, *const c_void, usize) -> c_int
            ),
            icc_transform: symbol!(
                "vips_icc_transform",
                unsafe extern "C" fn(ImagePtr, ImageOut, *const c_char, ...) -> c_int
            ),
            icc_validator: OnceLock::new(),
            object_unref: symbol!("g_object_unref", unsafe extern "C" fn(*mut c_void)),
            copy: symbol!("vips_copy", Unary),
            autorot: symbol!("vips_autorot", Unary),
            resize: symbol!("vips_resize", DoubleUnary),
            crop: symbol!(
                "vips_extract_area",
                unsafe extern "C" fn(ImagePtr, ImageOut, c_int, c_int, c_int, c_int, ...) -> c_int
            ),
            rot: symbol!("vips_rot", IntUnary),
            flip: symbol!("vips_flip", IntUnary),
            linear: symbol!(
                "vips_linear",
                unsafe extern "C" fn(
                    ImagePtr,
                    ImageOut,
                    *const c_double,
                    *const c_double,
                    c_int,
                    ...
                ) -> c_int
            ),
            memory_copy: symbol!(
                "vips_image_new_from_memory_copy",
                unsafe extern "C" fn(*const c_void, usize, c_int, c_int, c_int, c_int) -> ImagePtr
            ),
            write_memory: symbol!(
                "vips_image_write_to_memory",
                unsafe extern "C" fn(ImagePtr, *mut usize) -> *mut c_void
            ),
            free: symbol!("g_free", unsafe extern "C" fn(*mut c_void)),
            maplut: symbol!(
                "vips_maplut",
                unsafe extern "C" fn(ImagePtr, ImageOut, ImagePtr, ...) -> c_int
            ),
            equal: symbol!(
                "vips_equal",
                unsafe extern "C" fn(ImagePtr, ImagePtr, ImageOut, ...) -> c_int
            ),
            minimum: symbol!(
                "vips_min",
                unsafe extern "C" fn(ImagePtr, *mut c_double, ...) -> c_int
            ),
            addalpha: symbol!("vips_addalpha", Unary),
            blur: symbol!("vips_gaussblur", DoubleUnary),
            subtract: symbol!("vips_subtract", Binary),
            add: symbol!("vips_add", Binary),
            abs: symbol!("vips_abs", Unary),
            more_const: symbol!("vips_more_const1", DoubleUnary),
            ifthenelse: symbol!(
                "vips_ifthenelse",
                unsafe extern "C" fn(ImagePtr, ImagePtr, ImagePtr, ImageOut, ...) -> c_int
            ),
            extract_band: symbol!("vips_extract_band", IntUnary),
            bandjoin2: symbol!(
                "vips_bandjoin2",
                unsafe extern "C" fn(ImagePtr, ImagePtr, ImageOut, ...) -> c_int
            ),
            matrix: symbol!(
                "vips_image_new_matrix_from_array",
                unsafe extern "C" fn(c_int, c_int, *const c_double, c_int) -> ImagePtr
            ),
            recomb: symbol!(
                "vips_recomb",
                unsafe extern "C" fn(ImagePtr, ImageOut, ImagePtr, ...) -> c_int
            ),
            cast: symbol!("vips_cast", IntUnary),
            rint: symbol!("vips_rint", Unary),
            colourspace: symbol!("vips_colourspace", IntUnary),
            flatten: symbol!("vips_flatten", Unary),
            premultiply: symbol!("vips_premultiply", Unary),
            unpremultiply: symbol!("vips_unpremultiply", Unary),
            array_double: symbol!(
                "vips_array_double_new",
                unsafe extern "C" fn(*const c_double, c_int) -> *mut c_void
            ),
            area_unref: symbol!("vips_area_unref", unsafe extern "C" fn(*mut c_void)),
            jpegload: symbol!(
                "vips_jpegload",
                unsafe extern "C" fn(*const c_char, ImageOut, ...) -> c_int
            ),
            webpload: symbol!(
                "vips_webpload",
                unsafe extern "C" fn(*const c_char, ImageOut, ...) -> c_int
            ),
            jpegsave: symbol!("vips_jpegsave", Save),
            pngsave: symbol!("vips_pngsave", Save),
            webpsave: symbol!("vips_webpsave", Save),
            tiffsave: symbol!("vips_tiffsave", Save),
            avg: symbol!(
                "vips_avg",
                unsafe extern "C" fn(ImagePtr, *mut c_double, ...) -> c_int
            ),
            set_progress: symbol!(
                "vips_image_set_progress",
                unsafe extern "C" fn(ImagePtr, c_int)
            ),
            set_kill: symbol!("vips_image_set_kill", unsafe extern "C" fn(ImagePtr, c_int)),
            connect: symbol!(
                "g_signal_connect_data",
                unsafe extern "C" fn(
                    *mut c_void,
                    *const c_char,
                    Option<Callback>,
                    *mut c_void,
                    Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
                    u32,
                ) -> c_ulong
            ),
            disconnect: symbol!(
                "g_signal_handler_disconnect",
                unsafe extern "C" fn(*mut c_void, c_ulong)
            ),
            _library: library,
            _gobject_library: gobject_library,
            _glib_library: glib_library,
        };
        if unsafe { version_number(0) } != 8 || unsafe { version_number(1) } < 19 {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                "libvips >=8.19 with ABI 42 is required; install the pinned latest runtime",
            ));
        }
        #[cfg(windows)]
        let modules = if unsafe { version_number(1) } == 19 {
            AllModules::prepare(path)?
        } else {
            None
        };
        if unsafe { init(c"imag2".as_ptr()) } != 0 {
            return Err(api.error("initialize libvips"));
        }
        #[cfg(windows)]
        if let Some(modules) = modules {
            modules.register();
        }
        unsafe {
            concurrency(threads as c_int);
            cache_max(0);
        }
        let version = c_text(unsafe { version_string() }).ok_or_else(|| {
            Error::coded(ErrorKind::BackendUnavailable, "libvips returned no version")
        })?;
        Ok(Self { version, ..api })
    }

    fn clear_error(&self) {
        unsafe { (self.error_clear)() }
    }
    fn error(&self, context: &str) -> Error {
        let text = c_text(unsafe { (self.error_buffer)() })
            .unwrap_or_else(|| "no native error detail".into());
        self.clear_error();
        Error::Processing(format!("libvips {context}: {}", text.trim()))
    }
    fn require_operation(&self, name: &str) -> Result<()> {
        let name_c =
            CString::new(name).map_err(|_| Error::Invalid("operation name contains NUL".into()))?;
        if unsafe { (self.type_find)(c"VipsOperation".as_ptr(), name_c.as_ptr()) } == 0 {
            return Err(Error::coded(
                ErrorKind::UnsupportedOperation,
                format!("libvips operation {name} is not registered"),
            ));
        }
        Ok(())
    }
    fn loader(&self, path: &CStr) -> Result<String> {
        self.clear_error();
        c_text(unsafe { (self.find_load)(path.as_ptr()) }).ok_or_else(|| {
            Error::coded(
                ErrorKind::UnsupportedFormat,
                self.error("find source loader").to_string(),
            )
        })
    }
    fn saver(&self, suffix: &str) -> Result<String> {
        let suffix =
            CString::new(suffix).map_err(|_| Error::Invalid("suffix contains NUL".into()))?;
        self.clear_error();
        c_text(unsafe { (self.find_save)(suffix.as_ptr()) }).ok_or_else(|| {
            Error::coded(
                ErrorKind::UnsupportedFormat,
                self.error("find output saver").to_string(),
            )
        })
    }
    fn output(&self, result: c_int, raw: ImagePtr, context: &str) -> Result<Image<'_>> {
        if result != 0 {
            if !raw.is_null() {
                unsafe { (self.object_unref)(raw) };
            }
            return Err(self.error(context));
        }
        Image::new(self, raw, context)
    }
    fn unary(&self, image: &Image<'_>, function: Unary, context: &str) -> Result<Image<'_>> {
        self.clear_error();
        let mut out = ptr::null_mut();
        let result = unsafe { function(image.raw(), &mut out, END) };
        self.output(result, out, context)
    }
    fn cast_u8(&self, image: &Image<'_>) -> Result<Image<'_>> {
        let mut out = ptr::null_mut();
        let result = unsafe { (self.cast)(image.raw(), &mut out, UCHAR, END) };
        self.output(result, out, "cast unsigned 8-bit")
    }
    fn bands(&self, image: &Image<'_>, first: c_int, count: c_int) -> Result<Image<'_>> {
        let mut out = ptr::null_mut();
        let result =
            unsafe { (self.extract_band)(image.raw(), &mut out, first, c"n".as_ptr(), count, END) };
        self.output(result, out, "extract color/alpha bands")
    }
}

struct Image<'a> {
    raw: NonNull<c_void>,
    api: &'a Api,
}
impl<'a> Image<'a> {
    fn new(api: &'a Api, raw: ImagePtr, context: &str) -> Result<Self> {
        Ok(Self {
            raw: NonNull::new(raw).ok_or_else(|| api.error(context))?,
            api,
        })
    }
    fn raw(&self) -> ImagePtr {
        self.raw.as_ptr()
    }
    fn dimensions(&self) -> Result<(u32, u32)> {
        let width = unsafe { (self.api.get_width)(self.raw()) };
        let height = unsafe { (self.api.get_height)(self.raw()) };
        if width <= 0 || height <= 0 {
            return Err(Error::Processing("invalid native image dimensions".into()));
        }
        Ok((width as u32, height as u32))
    }
    fn alpha(&self) -> bool {
        unsafe { (self.api.has_alpha)(self.raw()) != 0 }
    }
    fn integer(&self, name: &CStr) -> Result<Option<c_int>> {
        if unsafe { (self.api.get_typeof)(self.raw(), name.as_ptr()) } == 0 {
            return Ok(None);
        }
        let mut value = 0;
        if unsafe { (self.api.get_int)(self.raw(), name.as_ptr(), &mut value) } != 0 {
            return Err(self.api.error("read image metadata"));
        }
        Ok(Some(value))
    }
    fn profile(&self) -> Result<Option<Vec<u8>>> {
        if unsafe { (self.api.get_typeof)(self.raw(), c"icc-profile-data".as_ptr()) } == 0 {
            return Ok(None);
        }
        let mut data = ptr::null();
        let mut length = 0;
        if unsafe {
            (self.api.get_blob)(
                self.raw(),
                c"icc-profile-data".as_ptr(),
                &mut data,
                &mut length,
            )
        } != 0
        {
            return Err(self.api.error("read ICC profile blob"));
        }
        if data.is_null() || length == 0 || length > 16 * 1024 * 1024 {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "native ICC profile is empty or exceeds 16 MiB",
            ));
        }
        // The image owns the bytes; copy while its reference is held.
        Ok(Some(
            unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length) }.to_vec(),
        ))
    }
    fn set_profile(&self, profile: &[u8]) {
        // set_blob_copy transfers an independent native copy, never a Rust borrow.
        unsafe {
            (self.api.set_blob_copy)(
                self.raw(),
                c"icc-profile-data".as_ptr(),
                profile.as_ptr().cast(),
                profile.len(),
            )
        };
    }
    fn info(&self, format: &str) -> Result<ImageInfo> {
        let (width, height) = self.dimensions()?;
        let bands = unsafe { (self.api.get_bands)(self.raw()) };
        if !(1..=255).contains(&bands) {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "unsupported native band count",
            ));
        }
        let band_format = unsafe { (self.api.get_format)(self.raw()) };
        let bits = match band_format {
            0 | 1 => 8,
            2 | 3 => 16,
            4..=6 => 32,
            7 | 8 => 64,
            9 => 128,
            _ => return Err(Error::Processing("unknown native sample format".into())),
        };
        let pages = self.integer(c"n-pages")?.unwrap_or(1);
        if pages <= 0 {
            return Err(Error::Processing("invalid image page count".into()));
        }
        let page_height = self.integer(c"page-height")?.unwrap_or(height as c_int);
        if page_height <= 0 {
            return Err(Error::Processing("invalid image page height".into()));
        }
        Ok(ImageInfo {
            width,
            height: if pages > 1 {
                page_height as u32
            } else {
                height
            },
            channels: bands as u8,
            bits_per_channel: bits,
            frames: pages as u32,
            format: format.into(),
            has_alpha: self.alpha(),
        })
    }
}
impl Drop for Image<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.object_unref)(self.raw()) }
    }
}

struct Area<'a>(NonNull<c_void>, &'a Api);
impl<'a> Area<'a> {
    fn new(api: &'a Api, raw: *mut c_void) -> Result<Self> {
        Ok(Self(
            NonNull::new(raw).ok_or_else(|| api.error("allocate option array"))?,
            api,
        ))
    }
}
impl Drop for Area<'_> {
    fn drop(&mut self) {
        unsafe { (self.1.area_unref)(self.0.as_ptr()) }
    }
}

struct ProgressState {
    cancel: CancellationToken,
    kill: unsafe extern "C" fn(ImagePtr, c_int),
}
struct ProgressGuard<'a, 'b> {
    image: &'a Image<'b>,
    id: c_ulong,
    _state: Box<ProgressState>,
}
unsafe extern "C" fn progress_callback(image: ImagePtr, _progress: *mut c_void, data: *mut c_void) {
    // No unwinding, allocation, UI access, or borrowed Rust stack data crosses
    // this callback. libvips may emit it from a native evaluation thread.
    let state = unsafe { &*data.cast::<ProgressState>() };
    if state.cancel.is_cancelled() {
        unsafe { (state.kill)(image, 1) };
    }
}
impl<'a, 'b> ProgressGuard<'a, 'b> {
    fn new(image: &'a Image<'b>, cancel: &CancellationToken) -> Result<Self> {
        let mut state = Box::new(ProgressState {
            cancel: cancel.clone(),
            kill: image.api.set_kill,
        });
        let callback: Callback = unsafe {
            std::mem::transmute::<unsafe extern "C" fn(ImagePtr, *mut c_void, *mut c_void), Callback>(
                progress_callback,
            )
        };
        unsafe {
            (image.api.set_progress)(image.raw(), 1);
        }
        let id = unsafe {
            (image.api.connect)(
                image.raw(),
                c"eval".as_ptr(),
                Some(callback),
                (&mut *state as *mut ProgressState).cast(),
                None,
                0,
            )
        };
        if id == 0 {
            return Err(Error::Processing(
                "could not connect libvips cancellation callback".into(),
            ));
        }
        Ok(Self {
            image,
            id,
            _state: state,
        })
    }
}
impl Drop for ProgressGuard<'_, '_> {
    fn drop(&mut self) {
        // Savers and avg are synchronous sinks: their workers have completed
        // before disconnecting and freeing the callback state.
        unsafe {
            (self.image.api.disconnect)(self.image.raw(), self.id);
            (self.image.api.set_progress)(self.image.raw(), 0);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ResizeGeometry {
    width: u32,
    height: u32,
}
fn resize_geometry(
    width: u32,
    height: u32,
    target_width: u32,
    target_height: u32,
    fit: Fit,
    upscale: bool,
) -> Result<ResizeGeometry> {
    if width == 0 || height == 0 || target_width == 0 || target_height == 0 {
        return Err(Error::Invalid("resize dimensions must be positive".into()));
    }
    if fit == Fit::Exact {
        if !upscale && (target_width > width || target_height > height) {
            return Err(Error::Invalid(
                "exact resize requires upscaling on at least one axis".into(),
            ));
        }
        return Ok(ResizeGeometry {
            width: target_width,
            height: target_height,
        });
    }
    let x = target_width as f64 / width as f64;
    let y = target_height as f64 / height as f64;
    let mut scale = if fit == Fit::Inside {
        x.min(y)
    } else {
        x.max(y)
    };
    if !upscale {
        if fit == Fit::Cover && scale > 1.0 {
            return Err(Error::Invalid(
                "cover resize requires upscaling to fill the requested dimensions".into(),
            ));
        }
        scale = scale.min(1.0);
    }
    let scaled_width = width as f64 * scale;
    let scaled_height = height as f64 * scale;
    let (new_width, new_height) = if fit == Fit::Cover {
        (scaled_width.ceil(), scaled_height.ceil())
    } else {
        (scaled_width.round(), scaled_height.round())
    };
    if new_width > c_int::MAX as f64 || new_height > c_int::MAX as f64 {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "native resize coordinate overflow",
        ));
    }
    Ok(ResizeGeometry {
        width: (new_width as u32).max(1),
        height: (new_height as u32).max(1),
    })
}

fn check_pixels(width: u32, height: u32, limits: Option<&SchedulerConfig>) -> Result<()> {
    if width == 0 || height == 0 || width > c_int::MAX as u32 || height > c_int::MAX as u32 {
        return Err(Error::Invalid(
            "image dimensions exceed native coordinate range".into(),
        ));
    }
    if let Some(limits) = limits
        && u64::from(width) * u64::from(height) > limits.max_pixels
    {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            limits.pixel_shortfall(width, height, 1),
        ));
    }
    Ok(())
}
fn c_text(pointer: *const c_char) -> Option<String> {
    if pointer.is_null() {
        None
    } else {
        Some(
            unsafe { CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned(),
        )
    }
}
fn path_cstring(path: &Path) -> Result<CString> {
    let path = path
        .to_str()
        .ok_or_else(|| Error::Invalid("libvips path is not Unicode".into()))?;
    // vips_image_new_from_file interprets [..] as loader options. Reject this
    // ambiguity rather than opening a different path or injecting options.
    if path.contains(['[', ']']) {
        return Err(Error::coded(
            ErrorKind::UnsupportedFormat,
            "libvips filename contains reserved square brackets",
        ));
    }
    CString::new(path).map_err(|_| Error::Invalid("image path contains NUL".into()))
}
fn normalized_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
fn format_for_loader(loader: &str) -> Option<&'static str> {
    match loader {
        "VipsForeignLoadJpegFile" => Some("jpeg"),
        "VipsForeignLoadPngFile" => Some("png"),
        "VipsForeignLoadWebpFile" => Some("webp"),
        "VipsForeignLoadTiffFile" => Some("tiff"),
        _ => None,
    }
}
// The official Windows build derives the plugin directory from the loaded
// DLL, regardless of argv[0]. Its mixed-separator scan fails on verbatim
// Windows paths, and GModule alone cannot resolve imports one level up.
// Pin the four plugins and their dependencies before init, then let GModule
// invoke their registration hooks once the base types exist.
#[cfg(windows)]
struct AllModules {
    _libraries: Vec<Library>,
    paths: Vec<CString>,
    open: unsafe extern "C" fn(*const c_char, c_int) -> *mut c_void,
    make_resident: unsafe extern "C" fn(*mut c_void),
}

#[cfg(windows)]
impl AllModules {
    fn prepare(path: &Path) -> Result<Option<Self>> {
        let dll = normalized_path(path);
        let Some(bin) = dll.parent().filter(|dir| dir.is_absolute()) else {
            return Ok(None);
        };
        let directory = bin.join("vips-modules-8.19");
        let plugins = ["jxl", "magick", "openslide", "poppler"]
            .map(|name| directory.join(format!("vips-{name}.dll")));
        // Explicit custom builds may have a different set of built-ins.
        if !path.ends_with(crate::runtime::VIPS) && !plugins.iter().all(|p| p.is_file()) {
            return Ok(None);
        }
        let load = |file: &Path| {
            // SAFETY: fixed filenames under the selected native installation.
            unsafe { load_native(file) }.map_err(|error| {
                Error::coded(
                    ErrorKind::BackendUnavailable,
                    format!("load {}: {error}", file.display()),
                )
            })
        };
        let gmodule = load(&bin.join("libgmodule-2.0-0.dll"))?;
        let mut libraries = Vec::new();
        for name in [
            "libjxl.dll",
            "libjxl_threads.dll",
            "libMagickCore-7.Q16HDRI-10.dll",
            "libopenslide-1.dll",
            "libpoppler-glib-8.dll",
        ] {
            libraries.push(load(&bin.join(name))?);
        }
        let mut paths = Vec::new();
        for file in plugins {
            libraries.push(load(&file)?);
            let text = file
                .to_str()
                .ok_or_else(|| Error::Invalid("libvips module path is not Unicode".into()))?;
            paths
                .push(CString::new(text).map_err(|_| Error::Invalid("NUL in module path".into()))?);
        }
        let symbol_error = |e: libloading::Error| {
            Error::coded(ErrorKind::BackendUnavailable, format!("GModule: {e}"))
        };
        // SAFETY: GLib's gmodule.h ABI. The handle outlives both calls.
        let open = *unsafe { gmodule.get(b"g_module_open\0") }.map_err(symbol_error)?;
        let make_resident =
            *unsafe { gmodule.get(b"g_module_make_resident\0") }.map_err(symbol_error)?;
        libraries.push(gmodule);
        Ok(Some(Self {
            _libraries: libraries,
            paths,
            open,
            make_resident,
        }))
    }

    fn register(&self) {
        for path in &self.paths {
            // SAFETY: absolute UTF-8 name and G_MODULE_BIND_LAZY, as in
            // vips_load_plugins(). GModule retains the DLLs for process life.
            let module = unsafe { (self.open)(path.as_ptr(), 1) };
            if !module.is_null() {
                unsafe { (self.make_resident)(module) };
            }
        }
    }
}

unsafe fn load_native(path: &Path) -> std::result::Result<Library, libloading::Error> {
    #[cfg(windows)]
    {
        let absolute = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if absolute.is_absolute() {
            // Search dependencies beside the selected DLL, never mutate PATH.
            return unsafe {
                libloading::os::windows::Library::load_with_flags(
                    &absolute,
                    0x00000100 | 0x00001000,
                )
            }
            .map(Into::into);
        }
    }
    unsafe { Library::new(path) }
}

fn library_candidates() -> Vec<PathBuf> {
    let mut candidates: Vec<_> = crate::runtime::roots()
        .into_iter()
        .flat_map(|root| {
            [
                root.join(imag2_core::native_path(crate::runtime::VIPS)),
                root.join("bin").join("libvips-42.dll"),
                root.join("bin").join("vips-42.dll"),
            ]
        })
        .collect();
    if let Some(root) = std::env::var_os("VIPSHOME")
        .map(imag2_core::native_path)
        .filter(|p| p.is_absolute())
    {
        for name in ["libvips-42.dll", "vips-42.dll"] {
            candidates.push(root.join("lib").join(name));
            candidates.push(root.join("bin").join(name));
            candidates.push(root.join(name));
        }
    }
    if cfg!(target_os = "windows") {
        if let Some(directory) = crate::runtime::system32() {
            for name in ["libvips-42.dll", "vips-42.dll"] {
                let path = directory.join(name);
                if path.is_file() {
                    candidates.push(path);
                }
            }
        }
    } else if cfg!(target_os = "macos") {
        candidates.push(PathBuf::from("libvips.42.dylib"));
    } else {
        candidates.push(PathBuf::from("libvips.so.42"));
    }
    candidates
}

/// The ordinary libvips PNG loader may expose only the default image of an
/// APNG. Read acTL before IDAT, with bounded allocation and checked seeks, so
/// animation cannot accidentally turn into a single-frame export.
fn source_error(error: impl std::fmt::Display) -> Error {
    Error::coded(ErrorKind::SourceUnreadable, error.to_string())
}

fn png_frames(path: &Path) -> Result<u32> {
    let mut file = File::open(path).map_err(source_error)?;
    let length = file.metadata().map_err(source_error)?.len();
    let mut signature = [0u8; 8];
    file.read_exact(&mut signature).map_err(source_error)?;
    if signature != *b"\x89PNG\r\n\x1a\n" {
        return Err(Error::coded(
            ErrorKind::SourceUnreadable,
            "invalid PNG signature",
        ));
    }
    for _ in 0..100_000 {
        let mut header = [0u8; 8];
        file.read_exact(&mut header).map_err(source_error)?;
        let size = u32::from_be_bytes(header[..4].try_into().expect("four PNG size bytes")) as u64;
        let position = file.stream_position().map_err(source_error)?;
        let end = position
            .checked_add(size)
            .and_then(|value| value.checked_add(4))
            .ok_or_else(|| Error::coded(ErrorKind::SourceUnreadable, "PNG chunk size overflow"))?;
        if end > length {
            return Err(Error::coded(
                ErrorKind::SourceUnreadable,
                "PNG chunk exceeds file length",
            ));
        }
        match &header[4..] {
            b"acTL" => {
                if size != 8 {
                    return Err(Error::coded(
                        ErrorKind::SourceUnreadable,
                        "invalid APNG control chunk",
                    ));
                }
                let mut count = [0u8; 4];
                file.read_exact(&mut count).map_err(source_error)?;
                let frames = u32::from_be_bytes(count);
                if frames == 0 {
                    return Err(Error::coded(
                        ErrorKind::SourceUnreadable,
                        "invalid APNG frame count",
                    ));
                }
                return Ok(frames);
            }
            b"IDAT" | b"IEND" => return Ok(1),
            _ => {
                file.seek(SeekFrom::Start(end)).map_err(source_error)?;
            }
        }
    }
    Err(Error::coded(
        ErrorKind::BudgetExceeded,
        "PNG header has too many chunks",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::{BackendPreference, ExportSpec};

    #[test]
    fn verification_boundary_preserves_cancellation_and_budget() {
        for kind in [ErrorKind::Cancelled, ErrorKind::BudgetExceeded] {
            let error = verification_error(Error::coded(kind, "detail"));
            assert_eq!(error.kind(), kind);
            assert_eq!(error.to_string(), "detail");
        }
        for kind in [
            ErrorKind::ProcessingFailed,
            ErrorKind::SourceUnreadable,
            ErrorKind::UnsupportedFormat,
        ] {
            let error = verification_error(Error::coded(kind, "native detail"));
            assert_eq!(error.kind(), ErrorKind::VerificationFailed);
            assert_eq!(error.to_string(), "native detail");
        }
        assert_eq!(
            verification_error(Error::Cancelled).kind(),
            ErrorKind::Cancelled
        );
    }

    #[test]
    fn preflight_errors_have_contextual_categories() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("invalid.png");
        std::fs::write(&path, b"not a PNG").unwrap();
        assert_eq!(
            png_frames(&path).unwrap_err().kind(),
            ErrorKind::SourceUnreadable
        );
        assert_eq!(
            png_frames(&directory.path().join("missing.png"))
                .unwrap_err()
                .kind(),
            ErrorKind::SourceUnreadable
        );
        let limits = SchedulerConfig {
            max_pixels: 5,
            ..SchedulerConfig::default()
        };
        assert_eq!(
            check_pixels(3, 2, Some(&limits)).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
    }

    #[test]
    fn hundred_megapixel_source_reports_actionable_budget_before_resize() {
        let mut limits = SchedulerConfig::default();
        let error = check_pixels(8742, 11656, Some(&limits)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BudgetExceeded);
        let message = error.to_string();
        for detail in ["8742×11656", "101896752", "100000000", "--max-pixels"] {
            assert!(message.contains(detail), "{message}");
        }
        limits.max_pixels = 101_896_752;
        assert!(check_pixels(8742, 11656, Some(&limits)).is_ok());
        assert!(check_pixels(8742, 11657, Some(&limits)).is_err());
        // Reducing the output never waives admission of the full source image.
        let job = native_job(
            Path::new("large.jpg"),
            EncoderConfig::Png {
                compression: PngCompression::Fast,
            },
            vec![Operation::Resize {
                width: 8192,
                height: 8192,
                fit: Fit::Inside,
                upscale: false,
            }],
        );
        let info = ImageInfo {
            width: 8742,
            height: 11656,
            channels: 3,
            bits_per_channel: 8,
            frames: 1,
            format: "jpeg".into(),
            has_alpha: false,
        };
        assert!(VipsBackend::native_dimensions(&job, &info, 100_000_000).is_err());
        let (width, height, _) =
            VipsBackend::native_dimensions(&job, &info, limits.max_pixels).unwrap();
        assert_eq!((width, height), (6144, 8192));
    }

    fn native_job(source: &Path, encoder: EncoderConfig, operations: Vec<Operation>) -> ImageJob {
        ImageJob {
            source: source.to_path_buf(),
            operations,
            export: ExportSpec {
                encoder,
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                backend: BackendPreference::Vips,
                naming: "{stem}.{ext}".into(),
            },
        }
    }

    #[test]
    #[ignore = "requires the official libvips All bundle"]
    fn all_bundle_renders_pdf_and_transforms_pixels() -> Result<()> {
        let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads)?;
        let api = &backend.api;
        for name in ["pdfload", "jxlload", "openslideload", "magickload", "fwfft"] {
            api.require_operation(name)?;
        }
        // A single blank page with a real cross-reference table, no fonts.
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("page.pdf");
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offsets = String::from("0000000000 65535 f \n");
        for (i, obj) in [
            "/Type /Catalog /Pages 2 0 R",
            "/Type /Pages /Kids [3 0 R] /Count 1",
            "/Type /Page /Parent 2 0 R /MediaBox [0 0 16 8] /Resources <<>>",
        ]
        .iter()
        .enumerate()
        {
            offsets.push_str(&format!("{:010} 00000 n \n", pdf.len()));
            pdf.push_str(&format!("{} 0 obj\n<< {obj} >>\nendobj\n", i + 1));
        }
        pdf.push_str(&format!(
            "xref\n0 4\n{offsets}trailer\n<< /Root 1 0 R /Size 4 >>\nstartxref\n{}\n%%EOF\n",
            pdf.len()
        ));
        fs::write(&file, pdf).unwrap();
        // Exercise plugins outside the workflow allowlist only with fixed fixtures.
        let inventory: Vec<imag2_core::vips::Spec> =
            serde_json::from_str(include_str!("../../imag2-core/src/vips_catalog.json")).unwrap();
        let render = |name: &str, image, path: Option<&Path>| {
            dispatch::invoke(
                api,
                inventory.iter().find(|s| s.name == name).unwrap(),
                &Default::default(),
                image,
                None,
                path,
            )
            .map(Option::unwrap)
        };
        let page = render("pdfload", None, Some(&file))?;
        assert_eq!(page.dimensions()?, (16, 8));
        let spectrum = render("fwfft", Some(&page), None)?;
        assert_eq!(spectrum.dimensions()?, (16, 8));
        let mut mean = 0.;
        if unsafe { (api.avg)(spectrum.raw(), &mut mean, END) } != 0 {
            return Err(api.error("evaluate PDF spectrum"));
        }
        assert!(mean.is_finite() && mean > 0.);
        for (filename, saver, loader) in [
            ("page.jxl", "jxlsave", "jxlload"),
            ("page.ppm", "ppmsave", "magickload"),
            ("slide.tiff", "tiffsave", "openslideload"),
        ] {
            let path = temp.path().join(filename);
            let mut args = imag2_core::vips::Args::new();
            if saver == "tiffsave" {
                args.insert("tile".into(), "true".into());
            }
            dispatch::invoke(
                api,
                imag2_core::vips::find(saver).unwrap(),
                &args,
                Some(&page),
                None,
                Some(&path),
            )?;
            let decoded = render(loader, None, Some(&path))?;
            assert_eq!(decoded.dimensions()?, (16, 8), "{loader}");
            if unsafe { (api.avg)(decoded.raw(), &mut mean, END) } != 0 {
                return Err(api.error(loader));
            }
            assert!(mean.is_finite() && mean > 0., "{loader}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires libvips >=8.19 and the vendored jpegli bridge DLL"]
    fn jpegli_encodes_rgba_with_background_and_full_readback() {
        use image::{GenericImageView, ImageReader, Rgba, RgbaImage};
        let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
        let limits = SchedulerConfig::default();
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("alpha.png");
        let pixels = RgbaImage::from_fn(64, 48, |x, y| {
            Rgba([
                (x * 4) as u8,
                (y * 5) as u8,
                ((x + y) * 3) as u8,
                [0, 64, 128, 255][((x + y) % 4) as usize],
            ])
        });
        pixels.save(&source).unwrap();
        let output = directory.path().join("jpegli.jpg");
        let job = native_job(
            &source,
            EncoderConfig::Jpegli {
                quality: 90,
                background: [241, 227, 213],
            },
            vec![],
        );
        backend.supports(&job).unwrap();
        let verification = backend
            .execute(&job, &output, &limits, &CancellationToken::default())
            .unwrap();
        assert_eq!(
            (verification.width, verification.height),
            (Some(64), Some(48))
        );
        let bytes = fs::read(&output).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8], "jpegli must write a JPEG SOI");
        assert_eq!(
            &bytes[bytes.len() - 2..],
            &[0xFF, 0xD9],
            "jpegli must write a complete EOI"
        );
        let decoded = ImageReader::open(&output)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .decode()
            .unwrap();
        assert_eq!(decoded.dimensions(), (64, 48));
        // JPEG carries no alpha; transparent pixels must have been composited
        // over the requested background instead of reaching the encoder as RGBA.
        assert_eq!(decoded.color(), image::ColorType::Rgb8);
        let top_left = decoded.to_rgba8().get_pixel(0, 0).0;
        for (channel, expected) in top_left[..3].iter().zip([241u8, 227, 213]) {
            let difference = channel.abs_diff(expected);
            assert!(difference <= 24, "background {channel} vs {expected}");
        }
    }

    #[test]
    #[ignore = "requires installed libvips >=8.19; set IMAG2_VIPS_DLL or VIPSHOME"]
    fn native_round_trip_and_alpha() {
        use image::{GenericImageView, ImageReader, Rgba, RgbaImage};
        let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads)
            .expect("load installed libvips");
        let limits = SchedulerConfig::default();
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.png");
        let pixels = RgbaImage::from_fn(32, 24, |x, y| {
            Rgba([
                ((x * 29 + y * 7) % 256) as u8,
                ((x * 3 + y * 43) % 256) as u8,
                ((x * 17 + y * 11) % 256) as u8,
                [0, 64, 128, 255][((x + y) % 4) as usize],
            ])
        });
        pixels.save(&source).unwrap();
        let info = backend.probe(&source, &limits).unwrap();
        assert_eq!(
            (info.width, info.height, info.channels, info.frames),
            (32, 24, 4, 1)
        );

        // Exercise concurrent file jobs with one fixed native thread setting.
        // Lossless output is additionally decoded by Rust's independent codecs.
        std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for (index, encoder) in [
                EncoderConfig::Png {
                    compression: PngCompression::Best,
                },
                EncoderConfig::WebpLossless,
                EncoderConfig::Tiff,
                EncoderConfig::Jpeg {
                    quality: 94,
                    background: [241, 227, 213],
                },
            ]
            .into_iter()
            .enumerate()
            {
                let backend = &backend;
                let source = &source;
                let limits = &limits;
                let expected = &pixels;
                let output = directory
                    .path()
                    .join(format!("native-{index}.{}", encoder.extension()));
                workers.push(scope.spawn(move || {
                    let job = native_job(source, encoder, vec![]);
                    backend.supports(&job).unwrap();
                    let verification = backend.execute(&job, &output, limits, &CancellationToken::default()).unwrap();
                    assert_eq!((verification.width, verification.height), (Some(32), Some(24)));
                    let decoded = ImageReader::open(&output).unwrap().with_guessed_format().unwrap().decode().unwrap();
                    assert_eq!(decoded.dimensions(), (32, 24));
                    if !matches!(job.export.encoder, EncoderConfig::Jpeg { .. }) {
                        assert_eq!(decoded.to_rgba8(), *expected, "independent decoder must recover all colors and alpha, including transparent RGB");
                    }
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });

        let operations = vec![
            Operation::Brightness { value: 9 },
            Operation::Contrast { value: -13.5 },
            Operation::Gamma { value: 1.7 },
        ];
        let reference = crate::raster::apply_operations(
            image::DynamicImage::ImageRgba8(pixels.clone()),
            &operations,
            &limits,
            &CancellationToken::default(),
        )
        .unwrap()
        .to_rgba8();
        let job = native_job(
            &source,
            EncoderConfig::Png {
                compression: PngCompression::Default,
            },
            operations,
        );
        let output = directory.path().join("native-color.png");
        backend
            .execute(&job, &output, &limits, &CancellationToken::default())
            .unwrap();
        assert_eq!(
            image::open(&output).unwrap().to_rgba8(),
            reference,
            "U8 color formulas and alpha agree with the reference adapter"
        );

        let operations = vec![
            Operation::Resize {
                width: 24,
                height: 24,
                fit: Fit::Inside,
                upscale: false,
            },
            Operation::Crop {
                x: 2,
                y: 1,
                width: 20,
                height: 16,
            },
            Operation::Rotate { degrees: 90 },
            Operation::Flip {
                axis: Axis::Horizontal,
            },
            Operation::Flip {
                axis: Axis::Vertical,
            },
            Operation::Grayscale,
            Operation::Blur { sigma: 0.8 },
        ];
        let job = native_job(
            &source,
            EncoderConfig::Png {
                compression: PngCompression::Fast,
            },
            operations,
        );
        let output = directory.path().join("native-geometry.png");
        backend
            .execute(&job, &output, &limits, &CancellationToken::default())
            .unwrap();
        let decoded = image::open(&output).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (16, 20));
        assert!(
            decoded
                .pixels()
                .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2])
        );

        for (name, fit, width, height) in
            [("exact", Fit::Exact, 17, 13), ("cover", Fit::Cover, 10, 10)]
        {
            let job = native_job(
                &source,
                EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                vec![Operation::Resize {
                    width,
                    height,
                    fit,
                    upscale: false,
                }],
            );
            let output = directory.path().join(format!("native-{name}.png"));
            backend
                .execute(&job, &output, &limits, &CancellationToken::default())
                .unwrap();
            assert_eq!(image::open(&output).unwrap().dimensions(), (width, height));
        }

        let mut rejected = native_job(&source, EncoderConfig::Tiff, vec![]);
        rejected.export.color = ColorPolicy::PreserveIcc;
        assert!(backend.supports(&rejected).is_ok());
        rejected.export.color = ColorPolicy::Unmanaged;
        rejected.export.metadata = MetadataPolicy::RemoveGps;
        assert!(backend.supports(&rejected).is_ok());
        let cancelled = CancellationToken::default();
        cancelled.cancel();
        assert!(matches!(
            backend.execute(
                &job,
                &directory.path().join("cancelled.png"),
                &limits,
                &cancelled
            ),
            Err(Error::Cancelled)
        ));
        assert!(!directory.path().join("cancelled.png").exists());
    }

    #[test]
    fn cover_never_crops_beyond_resized_native_image() {
        for (width, height, target_width, target_height) in
            [(4000, 3000, 333, 400), (2, 100, 99, 99), (101, 97, 37, 83)]
        {
            let geometry =
                resize_geometry(width, height, target_width, target_height, Fit::Cover, true)
                    .unwrap();
            assert!(geometry.width >= target_width && geometry.height >= target_height);
        }
    }
    #[test]
    fn cover_rejects_an_impossible_no_upscale_request() {
        assert!(resize_geometry(100, 40, 80, 80, Fit::Cover, false).is_err());
    }
    #[test]
    fn inside_and_exact_respect_no_upscale() {
        assert_eq!(
            resize_geometry(100, 40, 200, 200, Fit::Inside, false).unwrap(),
            ResizeGeometry {
                width: 100,
                height: 40
            }
        );
        assert!(resize_geometry(100, 40, 200, 20, Fit::Exact, false).is_err());
        assert_eq!(
            resize_geometry(100, 40, 50, 20, Fit::Exact, false).unwrap(),
            ResizeGeometry {
                width: 50,
                height: 20
            }
        );
    }
}
