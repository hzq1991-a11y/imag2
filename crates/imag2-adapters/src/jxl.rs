//! Strict JPEG byte reconstruction and separate JPEG XL pixel workflows.
//!
//! The strict path uses opaque C objects only. The pixel module pins its C
//! struct layouts to libjxl 0.13.0 and checks the encoder/decoder ABI before use.
mod pipeline;
mod pixels;
mod threads;
use imag2_core::{
    BackendPreference, CancellationToken, ColorPolicy, EncoderConfig, Error, ErrorKind, ImageInfo,
    ImageJob, MetadataPolicy, ProcessingBackend, Result, SchedulerConfig, Verification,
};
use image::{ImageDecoder, codecs::jpeg::JpegDecoder};
use libloading::Library;
use pipeline::is_jxl;
use std::{
    ffi::{c_int, c_void},
    fs::{File, OpenOptions},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    sync::OnceLock,
};

const ENC_SUCCESS: c_int = 0;
const ENC_ERROR: c_int = 1;
const ENC_NEED_MORE_OUTPUT: c_int = 2;
const DEC_SUCCESS: c_int = 0;
const DEC_ERROR: c_int = 1;
const DEC_NEED_MORE_INPUT: c_int = 2;
const DEC_NEED_IMAGE_OUT_BUFFER: c_int = 5;
const DEC_JPEG_NEED_MORE_OUTPUT: c_int = 6;
const DEC_FULL_IMAGE: c_int = 0x1000;
const DEC_JPEG_RECONSTRUCTION: c_int = 0x2000;
const FRAME_SETTING_EFFORT: c_int = 0;
const INITIAL_BUFFER: usize = 64 * 1024;
const MAX_OUTPUT_BUFFER: u64 = 1024 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;
const JXL_CONTAINER_SIGNATURE: &[u8] = b"\0\0\0\x0cJXL \x0d\x0a\x87\x0a";

type Create = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);
type Version = unsafe extern "C" fn() -> u32;
type SetBool = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type EncoderGetError = unsafe extern "C" fn(*mut c_void) -> c_int;
type FrameSettingsCreate = unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void;
type FrameSettingsSetOption = unsafe extern "C" fn(*mut c_void, c_int, i64) -> c_int;
type SetBytes = unsafe extern "C" fn(*mut c_void, *const u8, usize) -> c_int;
type AddJpegFrame = unsafe extern "C" fn(*const c_void, *const u8, usize) -> c_int;
type CloseInput = unsafe extern "C" fn(*mut c_void);
type ProcessOutput = unsafe extern "C" fn(*mut c_void, *mut *mut u8, *mut usize) -> c_int;
type SubscribeEvents = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type SetJpegBuffer = unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> c_int;
type ReleaseJpegBuffer = unsafe extern "C" fn(*mut c_void) -> usize;
type ProcessInput = unsafe extern "C" fn(*mut c_void) -> c_int;

struct Api {
    encoder_version: Version,
    encoder_set_parallel_runner: threads::SetParallelRunner,
    decoder_set_parallel_runner: threads::SetParallelRunner,
    encoder_create: Create,
    encoder_destroy: Destroy,
    encoder_get_error: EncoderGetError,
    encoder_store_jpeg_metadata: SetBool,
    encoder_use_container: SetBool,
    frame_settings_create: FrameSettingsCreate,
    frame_settings_set_option: FrameSettingsSetOption,
    encoder_add_jpeg_frame: AddJpegFrame,
    encoder_close_input: CloseInput,
    encoder_process_output: ProcessOutput,
    decoder_version: Version,
    decoder_create: Create,
    decoder_destroy: Destroy,
    decoder_subscribe_events: SubscribeEvents,
    decoder_set_input: SetBytes,
    decoder_close_input: CloseInput,
    decoder_process_input: ProcessInput,
    decoder_set_jpeg_buffer: SetJpegBuffer,
    decoder_release_jpeg_buffer: ReleaseJpegBuffer,
}

impl Api {
    fn load(library: &Library) -> Result<Self> {
        // SAFETY: these signatures use only pointers to opaque objects and C
        // scalar types, matching the v0.13.0 headers linked above. Symbols are
        // copied, and JxlBackend retains this library for their entire lifetime.
        unsafe {
            Ok(Self {
                encoder_version: symbol(library, b"JxlEncoderVersion\0")?,
                encoder_set_parallel_runner: symbol(library, b"JxlEncoderSetParallelRunner\0")?,
                decoder_set_parallel_runner: symbol(library, b"JxlDecoderSetParallelRunner\0")?,
                encoder_create: symbol(library, b"JxlEncoderCreate\0")?,
                encoder_destroy: symbol(library, b"JxlEncoderDestroy\0")?,
                encoder_get_error: symbol(library, b"JxlEncoderGetError\0")?,
                encoder_store_jpeg_metadata: symbol(library, b"JxlEncoderStoreJPEGMetadata\0")?,
                encoder_use_container: symbol(library, b"JxlEncoderUseContainer\0")?,
                frame_settings_create: symbol(library, b"JxlEncoderFrameSettingsCreate\0")?,
                frame_settings_set_option: symbol(library, b"JxlEncoderFrameSettingsSetOption\0")?,
                encoder_add_jpeg_frame: symbol(library, b"JxlEncoderAddJPEGFrame\0")?,
                encoder_close_input: symbol(library, b"JxlEncoderCloseInput\0")?,
                encoder_process_output: symbol(library, b"JxlEncoderProcessOutput\0")?,
                decoder_version: symbol(library, b"JxlDecoderVersion\0")?,
                decoder_create: symbol(library, b"JxlDecoderCreate\0")?,
                decoder_destroy: symbol(library, b"JxlDecoderDestroy\0")?,
                decoder_subscribe_events: symbol(library, b"JxlDecoderSubscribeEvents\0")?,
                decoder_set_input: symbol(library, b"JxlDecoderSetInput\0")?,
                decoder_close_input: symbol(library, b"JxlDecoderCloseInput\0")?,
                decoder_process_input: symbol(library, b"JxlDecoderProcessInput\0")?,
                decoder_set_jpeg_buffer: symbol(library, b"JxlDecoderSetJPEGBuffer\0")?,
                decoder_release_jpeg_buffer: symbol(library, b"JxlDecoderReleaseJPEGBuffer\0")?,
            })
        }
    }

    fn encoder_status(&self, encoder: *mut c_void, status: c_int, operation: &str) -> Result<()> {
        if status == ENC_SUCCESS {
            return Ok(());
        }
        if status != ENC_ERROR {
            return Err(Error::Processing(format!(
                "libjxl {operation} returned unexpected encoder status {status}"
            )));
        }
        // SAFETY: only called with a live encoder belonging to this API.
        let code = unsafe { (self.encoder_get_error)(encoder) };
        let reason = match code {
            1 => "generic failure",
            2 => "out of memory",
            3 => "JPEG reconstruction metadata cannot be represented",
            4 => "invalid JPEG input or ICC profile",
            0x80 => "feature not supported by this libjxl build",
            0x81 => "invalid encoder API usage",
            _ => "unknown encoder error",
        };
        let message = format!("libjxl {operation}: {reason} (encoder error {code:#x})");
        if code == 0x80 {
            Err(Error::coded(ErrorKind::UnsupportedFormat, message))
        } else {
            Err(Error::coded(
                match code {
                    2 => ErrorKind::BudgetExceeded,
                    3 => ErrorKind::UnsupportedFormat,
                    4 => ErrorKind::SourceUnreadable,
                    _ => ErrorKind::ProcessingFailed,
                },
                message,
            ))
        }
    }
}

unsafe fn symbol<T: Copy>(library: &Library, name: &[u8]) -> Result<T> {
    // SAFETY: the caller provides the exact exported symbol's C signature.
    unsafe { library.get::<T>(name) }
        .map(|value| *value)
        .map_err(|error| {
            Error::coded(
                ErrorKind::BackendUnavailable,
                format!(
                    "libjxl symbol {}: {error}",
                    String::from_utf8_lossy(&name[..name.len().saturating_sub(1)])
                ),
            )
        })
}

/// Strict reconstruction never falls back to the separate pixel API.
/// Library is Send + Sync; native contexts are local to each call and never shared.
pub struct JxlBackend {
    api: Api,
    library_path: PathBuf,
    version: String,
    pixels: OnceLock<std::result::Result<pixels::PixelApi, (ErrorKind, String)>>,
    threads: OnceLock<std::result::Result<threads::ThreadApi, (ErrorKind, String)>>,
    pixel_backend: Option<crate::VipsBackend>,
    preview_frame: std::sync::Mutex<Option<pipeline::PreviewFrame>>,
    // This must outlive all copied function pointers and all native contexts.
    _library: Library,
}

impl JxlBackend {
    /// Explicit and environment paths are authoritative. An invalid override
    /// never silently selects another DLL from the system search path.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        if let Some(path) = path {
            return Self::load_one(&imag2_core::native_path(path));
        }
        if let Some(path) = std::env::var_os("IMAG2_JXL_DLL") {
            if path.is_empty() {
                return Err(Error::coded(
                    ErrorKind::BackendUnavailable,
                    "IMAG2_JXL_DLL is empty",
                ));
            }
            return Self::load_one(&imag2_core::native_path(path));
        }
        Self::load_default()
    }

    pub(crate) fn load_default() -> Result<Self> {
        let mut candidates = Vec::new();
        for root in crate::runtime::roots() {
            push_unique(
                &mut candidates,
                root.join(imag2_core::native_path(crate::runtime::JXL)),
            );
            for name in ["jxl.dll", "libjxl.dll"] {
                push_unique(&mut candidates, root.join("bin").join(name));
            }
        }
        #[cfg(windows)]
        if let Some(directory) = crate::runtime::system32() {
            for name in ["jxl.dll", "libjxl.dll"] {
                let candidate = directory.join(name);
                if candidate.is_file() {
                    push_unique(&mut candidates, candidate);
                }
            }
        }
        #[cfg(target_os = "linux")]
        for name in ["libjxl.so.0.13", "libjxl.so"] {
            push_unique(&mut candidates, PathBuf::from(name));
        }
        #[cfg(target_os = "macos")]
        for name in ["libjxl.0.13.dylib", "libjxl.dylib"] {
            push_unique(&mut candidates, PathBuf::from(name));
        }
        let mut errors = Vec::new();
        for candidate in candidates {
            match Self::load_one(&candidate) {
                Ok(backend) => return Ok(backend),
                Err(error) => errors.push(format!("{}: {error}", candidate.display())),
            }
        }
        Err(Error::coded(
            ErrorKind::BackendUnavailable,
            format!(
                "libjxl JPEG reconstruction library not found; set IMAG2_JXL_DLL. {}",
                errors.join("; ")
            ),
        ))
    }

    fn load_one(path: &Path) -> Result<Self> {
        // SAFETY: loading native code is restricted to the explicitly selected
        // library or the documented bundled/system candidates. No Rust object
        // layout is passed to its C API.
        let library = open_library(path)?;
        let api = Api::load(&library)?;
        // SAFETY: version functions take no arguments and have no state.
        let (encoder, decoder) = unsafe { ((api.encoder_version)(), (api.decoder_version)()) };
        if encoder < 13_000
            || decoder < 13_000
            || encoder / 1_000_000 != 0
            || decoder / 1_000_000 != 0
        {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                format!(
                    "libjxl requires the 0.x C API at least v0.13.0; encoder {}, decoder {}",
                    format_version(encoder),
                    format_version(decoder)
                ),
            ));
        }
        let version = if encoder == decoder {
            format_version(encoder)
        } else {
            format!(
                "encoder {}; decoder {}",
                format_version(encoder),
                format_version(decoder)
            )
        };
        Ok(Self {
            api,
            library_path: path.to_owned(),
            version,
            pixels: OnceLock::new(),
            threads: OnceLock::new(),
            pixel_backend: None,
            preview_frame: Default::default(),
            _library: library,
        })
    }

    pub fn library_path(&self) -> &Path {
        &self.library_path
    }

    pub(crate) fn with_pixel_backend(mut self, backend: Option<crate::VipsBackend>) -> Self {
        self.pixel_backend = backend;
        self
    }

    pub(crate) fn probe_pixel_api(&self) -> Result<()> {
        self.pixels().map(|_| ())
    }

    pub(crate) fn pixel_failure(&self) -> Option<&(ErrorKind, String)> {
        self.pixels.get().and_then(|state| state.as_ref().err())
    }

    fn pixels(&self) -> Result<&pixels::PixelApi> {
        self.pixels
            .get_or_init(|| {
                pixels::PixelApi::load(&self._library, &self.library_path)
                    .map_err(|error| (error.kind(), error.to_string()))
            })
            .as_ref()
            .map_err(|(kind, message)| Error::coded(*kind, message.clone()))
    }

    fn thread_api(&self) -> Result<&threads::ThreadApi> {
        self.threads
            .get_or_init(|| {
                threads::ThreadApi::load(&self.library_path)
                    .map_err(|error| (error.kind(), error.to_string()))
            })
            .as_ref()
            .map_err(|(kind, message)| Error::coded(*kind, message.clone()))
    }

    pub(crate) fn encode_jpeg(
        &self,
        jpeg: &[u8],
        effort: u8,
        limit: usize,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        cancel.check()?;
        require_signature(jpeg, InputKind::Jpeg)?;
        let api = self.thread_api()?;
        // Runner must outlive the encoder, including every error return.
        let runner = threads::Runner::new(api, threads)?;
        let encoder = Encoder::new(&self.api)?;
        let enc = encoder.pointer.as_ptr();
        // SAFETY: all calls use this live encoder, null default settings, and
        // live byte buffers. AddJPEGFrame copies its input and infers basic
        // information/color encoding directly from the original JPEG.
        unsafe {
            self.api.encoder_status(
                enc,
                (self.api.encoder_set_parallel_runner)(enc, Some(api.run), runner.pointer.as_ptr()),
                "SetParallelRunner",
            )?;
            self.api.encoder_status(
                enc,
                (self.api.encoder_use_container)(enc, 1),
                "UseContainer",
            )?;
            self.api.encoder_status(
                enc,
                (self.api.encoder_store_jpeg_metadata)(enc, 1),
                "StoreJPEGMetadata",
            )?;
            let settings = (self.api.frame_settings_create)(enc, ptr::null());
            if settings.is_null() {
                return Err(Error::Processing(
                    "libjxl FrameSettingsCreate returned null".into(),
                ));
            }
            self.api.encoder_status(
                enc,
                (self.api.frame_settings_set_option)(
                    settings,
                    FRAME_SETTING_EFFORT,
                    i64::from(effort),
                ),
                "FrameSettingsSetOption(effort)",
            )?;
            cancel.check()?;
            self.api.encoder_status(
                enc,
                (self.api.encoder_add_jpeg_frame)(settings, jpeg.as_ptr(), jpeg.len()),
                "AddJPEGFrame",
            )?;
            (self.api.encoder_close_input)(enc);
        }
        let mut output = Vec::new();
        grow_buffer(&mut output, limit)?;
        let mut used = 0;
        loop {
            cancel.check()?;
            // The encoder requires at least 32 available output bytes per call.
            if output.len() - used < 32 {
                grow_buffer(&mut output, limit)?;
                if output.len() - used < 32 {
                    return Err(output_limit_error(limit));
                }
            }
            let available = output.len() - used;
            // SAFETY: used <= len and libjxl may write at most available bytes.
            let mut next = unsafe { output.as_mut_ptr().add(used) };
            let mut remaining = available;
            let status =
                unsafe { (self.api.encoder_process_output)(enc, &mut next, &mut remaining) };
            if remaining > available {
                return Err(Error::Processing(
                    "libjxl returned an invalid output byte count".into(),
                ));
            }
            used += available - remaining;
            match status {
                ENC_SUCCESS => {
                    if used == 0 {
                        return Err(Error::Processing(
                            "libjxl produced an empty JPEG XL output".into(),
                        ));
                    }
                    output.truncate(used);
                    require_signature(&output, InputKind::Jxl)?;
                    return Ok(output);
                }
                ENC_NEED_MORE_OUTPUT => grow_buffer(&mut output, limit)?,
                _ => self.api.encoder_status(enc, status, "ProcessOutput")?,
            }
        }
    }

    pub(crate) fn reconstruct_jpeg(
        &self,
        jxl: &[u8],
        limit: usize,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        cancel.check()?;
        require_signature(jxl, InputKind::Jxl)?;
        // Declared BEFORE decoder: on every early return the decoder is
        // destroyed before its borrowed output allocation is freed.
        let mut output = Vec::new();
        let api = self.thread_api()?;
        let runner = threads::Runner::new(api, threads)?;
        let decoder = Decoder::new(&self.api)?;
        let dec = decoder.pointer.as_ptr();
        // SAFETY: the entire input remains borrowed until decoder destruction.
        unsafe {
            decoder_status(
                (self.api.decoder_set_parallel_runner)(dec, Some(api.run), runner.pointer.as_ptr()),
                "SetParallelRunner",
            )?;
            decoder_status(
                (self.api.decoder_subscribe_events)(dec, DEC_JPEG_RECONSTRUCTION | DEC_FULL_IMAGE),
                "SubscribeEvents",
            )?;
            decoder_status(
                (self.api.decoder_set_input)(dec, jxl.as_ptr(), jxl.len()),
                "SetInput",
            )?;
            (self.api.decoder_close_input)(dec);
        }
        let mut reconstructed = false;
        let mut complete = false;
        let mut used = 0;
        let mut buffer_set = false;
        loop {
            cancel.check()?;
            // SAFETY: dec is live, and any registered buffer is still allocated.
            let status = unsafe { (self.api.decoder_process_input)(dec) };
            match status {
                DEC_JPEG_RECONSTRUCTION => {
                    if reconstructed {
                        return Err(Error::Processing("libjxl reported JPEG reconstruction twice".into()));
                    }
                    reconstructed = true;
                    grow_buffer(&mut output, limit)?;
                    // SAFETY: the Vec cannot move/reallocate before release.
                    decoder_status(unsafe { (self.api.decoder_set_jpeg_buffer)(dec, output.as_mut_ptr(), output.len()) }, "SetJPEGBuffer")?;
                    buffer_set = true;
                }
                DEC_JPEG_NEED_MORE_OUTPUT => {
                    if !buffer_set || !reconstructed || complete {
                        return Err(Error::Processing("libjxl requested JPEG output outside reconstruction".into()));
                    }
                    // Release returns UNUSED bytes in the current slice. The
                    // old pointer must be released before the Vec can grow.
                    let remaining = unsafe { (self.api.decoder_release_jpeg_buffer)(dec) };
                    used = released_length(used, output.len(), remaining)?;
                    grow_buffer(&mut output, limit)?;
                    decoder_status(unsafe { (self.api.decoder_set_jpeg_buffer)(dec, output.as_mut_ptr().add(used), output.len() - used) }, "SetJPEGBuffer")?;
                }
                DEC_FULL_IMAGE => {
                    if !reconstructed || !buffer_set || complete {
                        return Err(Error::Processing("JPEG XL has no single complete JPEG reconstruction".into()));
                    }
                    let remaining = unsafe { (self.api.decoder_release_jpeg_buffer)(dec) };
                    used = released_length(used, output.len(), remaining)?;
                    buffer_set = false;
                    complete = true;
                    // Continue to SUCCESS; FULL_IMAGE alone is not completion.
                }
                DEC_SUCCESS => {
                    if !reconstructed || !complete || used == 0 {
                        return Err(Error::coded(ErrorKind::UnsupportedFormat, "JPEG XL does not contain complete JPEG reconstruction data; pixel fallback is unavailable"));
                    }
                    output.truncate(used);
                    require_signature(&output, InputKind::Jpeg)?;
                    return Ok(output);
                }
                DEC_NEED_IMAGE_OUT_BUFFER => return Err(Error::coded(ErrorKind::UnsupportedFormat, "JPEG XL lacks usable JPEG reconstruction data; pixel fallback is unavailable")),
                DEC_NEED_MORE_INPUT => return Err(Error::Processing("truncated JPEG XL: decoder needs input after CloseInput".into())),
                DEC_ERROR => return Err(Error::Processing("libjxl ProcessInput failed (decoder status 1; v0.13.0 has no decoder error-detail API)".into())),
                _ => return Err(Error::Processing(format!("libjxl returned unexpected decoder status {status:#x}"))),
            }
        }
    }
}

impl ProcessingBackend for JxlBackend {
    fn id(&self) -> &str {
        "jxl"
    }
    fn version(&self) -> String {
        self.version.clone()
    }

    fn supports(&self, job: &ImageJob) -> Result<()> {
        check_support(job)?;
        if !job.export.encoder.is_reconstruction() {
            self.pixel_supports(job, &SchedulerConfig::default())?;
        }
        Ok(())
    }

    fn probe(&self, source: &Path, limits: &SchedulerConfig) -> Result<ImageInfo> {
        limits.validate()?;
        let cancel = CancellationToken::default();
        let signature = read_signature(source)?;
        if is_jxl(&signature) {
            self.pixels()?.probe(
                &read_bounded(source, limits.max_input_bytes, &cancel)?,
                limits,
            )
        } else if let Some(backend) = &self.pixel_backend {
            backend.probe(source, limits)
        } else {
            // Strict JPEG reconstruction needs only a bounded header probe.
            jpeg_info(
                &read_bounded(source, limits.max_input_bytes, &cancel)?,
                limits,
                "jpeg",
            )
        }
    }

    fn probe_job(&self, job: &ImageJob, limits: &SchedulerConfig) -> Result<ImageInfo> {
        limits.validate()?;
        if job.export.encoder.is_reconstruction() {
            return self.probe(&job.source, limits);
        }
        self.probe_pixel_job(job, limits)
    }

    fn estimate_memory(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        if !job.export.encoder.is_reconstruction() {
            return self.pixel_estimate(job, info);
        }
        validate_job(job)?;
        let input_bytes = std::fs::metadata(&job.source).map_err(source_error)?.len();
        let workspace = if matches!(job.export.encoder, EncoderConfig::JpegToJxl { .. }) {
            StrictWorkspace::Encode
        } else {
            StrictWorkspace::Restore
        };
        workspace.estimate(info, input_bytes)
    }

    fn execute(
        &self,
        job: &ImageJob,
        temporary_output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        cancel.check()?;
        limits.validate()?;
        if !job.export.encoder.is_reconstruction() {
            return self.execute_pixels(job, temporary_output, limits, cancel);
        }
        let kind = validate_job(job)?;
        let input = read_bounded(&job.source, limits.max_input_bytes, cancel)?;
        require_signature(&input, kind)?;
        let cap = output_limit(limits)?;
        let (info, method) = match job.export.encoder {
            EncoderConfig::JpegToJxl { effort } => {
                let info = jpeg_info(&input, limits, "jpeg")?;
                StrictWorkspace::Encode.check(&info, input.len() as u64, limits)?;
                let encoded =
                    self.encode_jpeg(&input, effort, cap, limits.backend_threads, cancel)?;
                write_output(temporary_output, &encoded, cancel)?;
                drop(encoded);
                // Read the actual temporary file and independently reconstruct
                // it. Comparing the entire original also verifies ICC/metadata.
                let written = read_bounded(temporary_output, cap as u64, cancel)
                    .map_err(verification_error)?;
                let comparison_cap = input
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "JPEG length overflow"))?
                    .min(cap);
                let reconstructed = self
                    .reconstruct_jpeg(&written, comparison_cap, limits.backend_threads, cancel)
                    .map_err(verification_error)?;
                cancel.check()?;
                if reconstructed != input {
                    return Err(Error::coded(
                        ErrorKind::VerificationFailed,
                        "JPEG XL verification failed: reconstructed JPEG differs from original bytes",
                    ));
                }
                (
                    info,
                    "libjxl JPEG reconstruction of temporary JXL; full byte-for-byte comparison with original JPEG",
                )
            }
            EncoderConfig::JxlToJpeg => {
                // This single result is both the source of the output bytes and
                // the comparison reference. Never decode RGB and re-encode JPEG.
                let reconstructed =
                    self.reconstruct_jpeg(&input, cap, limits.backend_threads, cancel)?;
                let info = jpeg_info(&reconstructed, limits, "jpeg")?;
                // Planning and execution use the same source byte count. Its
                // multiplier is sized to cover the reconstructed output and
                // verification read-back buffers too.
                StrictWorkspace::Restore.check(&info, input.len() as u64, limits)?;
                write_output(temporary_output, &reconstructed, cancel)?;
                verify_written_bytes(temporary_output, &reconstructed, cancel)?;
                (
                    info,
                    "libjxl stored JPEG reconstruction; temporary JPEG compared byte-for-byte with the same reconstruction result",
                )
            }
            _ => unreachable!("validated by validate_job"),
        };
        cancel.check()?;
        Ok(Verification {
            width: Some(info.width),
            height: Some(info.height),
            method: method.into(),
        })
    }

    fn preview_pixels(
        &self,
        job: &ImageJob,
        maximum_edge: u32,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<imag2_core::PreviewPixels> {
        if job.export.encoder.is_reconstruction() {
            return Err(Error::coded(
                ErrorKind::UnsupportedOperation,
                "strict JPEG reconstruction has no decoded display preview",
            ));
        }
        self.preview_display(job, maximum_edge, limits, cancel)
    }
}

struct Encoder<'a> {
    pointer: NonNull<c_void>,
    api: &'a Api,
}
impl<'a> Encoder<'a> {
    fn new(api: &'a Api) -> Result<Self> {
        // SAFETY: null selects libjxl's default allocator.
        let pointer = NonNull::new(unsafe { (api.encoder_create)(ptr::null()) })
            .ok_or_else(|| Error::Processing("libjxl EncoderCreate returned null".into()))?;
        Ok(Self { pointer, api })
    }
}
impl Drop for Encoder<'_> {
    fn drop(&mut self) {
        // SAFETY: this guard exclusively owns the live encoder, including its
        // frame settings. The API's Library remains held by JxlBackend.
        unsafe { (self.api.encoder_destroy)(self.pointer.as_ptr()) };
    }
}
struct Decoder<'a> {
    pointer: NonNull<c_void>,
    api: &'a Api,
}
impl<'a> Decoder<'a> {
    fn new(api: &'a Api) -> Result<Self> {
        let pointer = NonNull::new(unsafe { (api.decoder_create)(ptr::null()) })
            .ok_or_else(|| Error::Processing("libjxl DecoderCreate returned null".into()))?;
        Ok(Self { pointer, api })
    }
}
impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        // SAFETY: this guard exclusively owns the decoder; its input and any
        // active output allocation are still alive when the guard is dropped.
        unsafe { (self.api.decoder_destroy)(self.pointer.as_ptr()) };
    }
}

#[derive(Clone, Copy)]
enum InputKind {
    Jpeg,
    Jxl,
}

fn source_error(error: impl std::fmt::Display) -> Error {
    Error::coded(ErrorKind::SourceUnreadable, error.to_string())
}

pub(crate) fn is_pixel_source(source: &Path) -> bool {
    pipeline::jxl_source(source)
}

pub(crate) fn check_support(job: &ImageJob) -> Result<()> {
    if !job.export.encoder.is_reconstruction() {
        return pipeline::check_pixel_job(job);
    }
    let kind = validate_job(job)?;
    require_signature(&read_signature(&job.source)?, kind)
}

pub(crate) fn check_job(job: &ImageJob) -> Result<()> {
    if !job.export.encoder.is_reconstruction() {
        return pipeline::check_pixel_job(job);
    }
    validate_job(job).map(|_| ())
}

pub(crate) fn check_probe(source: &Path) -> Result<()> {
    let signature = read_signature(source)?;
    if is_jpeg(&signature) {
        Ok(())
    } else {
        require_signature(&signature, InputKind::Jxl)
    }
}

fn read_signature(source: &Path) -> Result<Vec<u8>> {
    let mut source = File::open(source).map_err(source_error)?;
    let mut signature = [0_u8; 12];
    let mut used = 0;
    while used < signature.len() {
        let count = source.read(&mut signature[used..]).map_err(source_error)?;
        if count == 0 {
            break;
        }
        used += count;
    }
    Ok(signature[..used].to_vec())
}

fn validate_job(job: &ImageJob) -> Result<InputKind> {
    if job.export.backend != BackendPreference::Auto {
        return Err(Error::coded(
            ErrorKind::BackendUnavailable,
            "jxl byte reconstruction requires backend=auto",
        ));
    }
    let kind = match job.export.encoder {
        EncoderConfig::JpegToJxl { .. } => InputKind::Jpeg,
        EncoderConfig::JxlToJpeg => InputKind::Jxl,
        _ => {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "jxl backend supports only JPEG-to-JXL and JXL-to-JPEG byte reconstruction",
            ));
        }
    };
    job.export.encoder.validate()?;
    if !job.operations.is_empty() {
        return Err(Error::coded(
            ErrorKind::UnsupportedOperation,
            "JPEG byte reconstruction does not allow image operations",
        ));
    }
    if job.export.metadata != MetadataPolicy::Preserve {
        return Err(Error::coded(
            ErrorKind::UnsupportedPolicy,
            "JPEG byte reconstruction requires metadata=preserve",
        ));
    }
    if job.export.color != ColorPolicy::PreserveIcc {
        return Err(Error::coded(
            ErrorKind::UnsupportedPolicy,
            "JPEG byte reconstruction requires color=preserve_icc",
        ));
    }
    Ok(kind)
}

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xd8, 0xff])
}
fn require_signature(bytes: &[u8], kind: InputKind) -> Result<()> {
    let valid = match kind {
        InputKind::Jpeg => is_jpeg(bytes),
        InputKind::Jxl => {
            bytes.starts_with(JXL_CONTAINER_SIGNATURE) || bytes.starts_with(&[0xff, 0x0a])
        }
    };
    if valid {
        Ok(())
    } else {
        Err(Error::coded(
            ErrorKind::UnsupportedFormat,
            match kind {
                InputKind::Jpeg => {
                    "JPEG reconstruction requires a JPEG signature, regardless of the filename extension"
                }
                InputKind::Jxl => "JPEG reconstruction requires a JPEG XL signature",
            },
        ))
    }
}

fn jpeg_info(bytes: &[u8], limits: &SchedulerConfig, format: &str) -> Result<ImageInfo> {
    require_signature(bytes, InputKind::Jpeg)?;
    let decoder = JpegDecoder::new(Cursor::new(bytes)).map_err(|error| {
        Error::coded(
            ErrorKind::SourceUnreadable,
            format!("cannot read JPEG dimensions: {error}"),
        )
    })?;
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "JPEG pixel count overflow"))?;
    if pixels == 0 || pixels > limits.max_pixels {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            limits.pixel_shortfall(width, height, 1),
        ));
    }
    let color = decoder.color_type();
    let channels = color.channel_count();
    Ok(ImageInfo {
        width,
        height,
        channels,
        bits_per_channel: (color.bits_per_pixel() / u16::from(channels)) as u8,
        frames: 1,
        format: format.into(),
        has_alpha: color.has_alpha(),
    })
}

fn decoder_status(status: c_int, operation: &str) -> Result<()> {
    if status == DEC_SUCCESS {
        Ok(())
    } else {
        Err(Error::Processing(format!(
            "libjxl {operation} failed (decoder status {status}; v0.13.0 has no decoder error-detail API)"
        )))
    }
}

fn released_length(used: usize, len: usize, unused: usize) -> Result<usize> {
    let available = len
        .checked_sub(used)
        .ok_or_else(|| Error::Processing("invalid JPEG output offset".into()))?;
    if unused > available {
        return Err(Error::Processing(
            "libjxl returned an invalid JPEG buffer remainder".into(),
        ));
    }
    Ok(used + available - unused)
}

fn grow_buffer(buffer: &mut Vec<u8>, limit: usize) -> Result<()> {
    if buffer.len() >= limit {
        return Err(output_limit_error(limit));
    }
    let next = if buffer.is_empty() {
        INITIAL_BUFFER.min(limit)
    } else {
        buffer.len().saturating_mul(2).min(limit)
    };
    buffer
        .try_reserve_exact(next - buffer.len())
        .map_err(|error| {
            Error::coded(
                ErrorKind::BudgetExceeded,
                format!("cannot allocate libjxl output buffer: {error}"),
            )
        })?;
    buffer.resize(next, 0);
    Ok(())
}
fn output_limit_error(limit: usize) -> Error {
    Error::coded(
        ErrorKind::BudgetExceeded,
        format!("libjxl output exceeds bounded buffer limit of {limit} bytes"),
    )
}
fn output_limit(limits: &SchedulerConfig) -> Result<usize> {
    // Keep several concurrent byte buffers plus libjxl working memory within a
    // finite budget. Input size remains independently capped by max_input_bytes.
    let cap = (limits.memory_budget_mb.saturating_mul(MIB) / 4).min(MAX_OUTPUT_BUFFER);
    usize::try_from(cap).map_err(|_| {
        Error::coded(
            ErrorKind::BudgetExceeded,
            "libjxl output limit does not fit this platform",
        )
    })
}

#[derive(Clone, Copy, Debug)]
enum StrictWorkspace {
    Encode,
    Restore,
}

impl StrictWorkspace {
    fn estimate(self, info: &ImageInfo, input_bytes: u64) -> Result<u64> {
        // Encoding keeps its coefficient/entropy workspace and full-size
        // verification buffers. Restoring only reconstructs JPEG bytes, so it
        // needs a smaller coefficient workspace; real-photo peak commit stays
        // below 32 B/px. The 8x byte allowance covers bounded input, output and
        // read-back buffers. Both stages keep the same fixed process overhead.
        let (pixel_bytes, multiplier, fixed_bytes) = match self {
            Self::Encode => (96, 8, 64 * MIB),
            Self::Restore => (32, 8, 64 * MIB),
        };
        u64::from(info.width)
            .checked_mul(u64::from(info.height))
            .and_then(|pixels| pixels.checked_mul(pixel_bytes))
            .and_then(|pixels| {
                input_bytes
                    .checked_mul(multiplier)
                    .and_then(|bytes| pixels.checked_add(bytes))
            })
            .and_then(|bytes| bytes.checked_add(fixed_bytes))
            .ok_or_else(|| {
                Error::coded(ErrorKind::BudgetExceeded, "libjxl memory estimate overflow")
            })
    }

    fn check(self, info: &ImageInfo, input_bytes: u64, limits: &SchedulerConfig) -> Result<()> {
        let estimate = self.estimate(info, input_bytes)?;
        let budget = limits.memory_budget_mb.saturating_mul(MIB);
        if estimate > budget {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                format!("libjxl conservative memory estimate {estimate} exceeds budget {budget}"),
            ));
        }
        Ok(())
    }
}

fn read_bounded(path: &Path, limit: u64, cancel: &CancellationToken) -> Result<Vec<u8>> {
    cancel.check()?;
    let mut file = File::open(path).map_err(source_error)?;
    let metadata = file.metadata().map_err(source_error)?;
    if !metadata.is_file() {
        return Err(Error::coded(
            ErrorKind::SourceUnreadable,
            "libjxl requires a regular input file",
        ));
    }
    if metadata.len() > limit {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            format!("input exceeds byte limit {limit}: {}", path.display()),
        ));
    }
    let mut output = Vec::new();
    let mut block = [0_u8; INITIAL_BUFFER];
    loop {
        cancel.check()?;
        let count = file.read(&mut block).map_err(source_error)?;
        if count == 0 {
            break;
        }
        let next = output
            .len()
            .checked_add(count)
            .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "input length overflow"))?;
        // Recheck actual reads: a file may grow after the metadata query.
        if next as u64 > limit {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                format!("input exceeds byte limit {limit}: {}", path.display()),
            ));
        }
        if next > output.capacity() {
            let maximum = usize::try_from(limit).unwrap_or(usize::MAX);
            let target = output.capacity().saturating_mul(2).max(next).min(maximum);
            output
                .try_reserve_exact(target - output.len())
                .map_err(|error| {
                    Error::coded(
                        ErrorKind::BudgetExceeded,
                        format!("cannot allocate bounded input buffer: {error}"),
                    )
                })?;
        }
        output.extend_from_slice(&block[..count]);
    }
    cancel.check()?;
    Ok(output)
}

fn write_output(path: &Path, bytes: &[u8], cancel: &CancellationToken) -> Result<()> {
    cancel.check()?;
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    for block in bytes.chunks(INITIAL_BUFFER) {
        cancel.check()?;
        file.write_all(block)?;
    }
    file.flush()?;
    cancel.check()
}

fn verification_error(error: Error) -> Error {
    match error.kind() {
        ErrorKind::Cancelled | ErrorKind::BudgetExceeded => error,
        _ => Error::coded(ErrorKind::VerificationFailed, error.to_string()),
    }
}

fn verify_written_bytes(path: &Path, expected: &[u8], cancel: &CancellationToken) -> Result<()> {
    verify_written_bytes_inner(path, expected, cancel).map_err(verification_error)
}

fn verify_written_bytes_inner(
    path: &Path,
    expected: &[u8],
    cancel: &CancellationToken,
) -> Result<()> {
    cancel.check()?;
    let mut file = File::open(path).map_err(source_error)?;
    if file.metadata()?.len() != expected.len() as u64 {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "temporary JPEG size differs from reconstructed JPEG",
        ));
    }
    let mut offset = 0_usize;
    let mut block = [0_u8; INITIAL_BUFFER];
    loop {
        cancel.check()?;
        let count = file.read(&mut block).map_err(source_error)?;
        if count == 0 {
            break;
        }
        let end = offset.checked_add(count).ok_or_else(|| {
            Error::coded(
                ErrorKind::VerificationFailed,
                "JPEG verification length overflow",
            )
        })?;
        if expected.get(offset..end) != Some(&block[..count]) {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "temporary JPEG differs from the libjxl reconstruction bytes",
            ));
        }
        offset = end;
    }
    if offset != expected.len() {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "temporary JPEG was truncated during verification",
        ));
    }
    cancel.check()
}

fn open_library(path: &Path) -> Result<Library> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
            Library as WindowsLibrary,
        };
        if path.components().count() > 1 || path.is_absolute() || path.is_file() {
            let absolute = std::fs::canonicalize(path).map_err(|error| {
                Error::coded(
                    ErrorKind::BackendUnavailable,
                    format!("cannot locate libjxl {}: {error}", path.display()),
                )
            })?;
            // SAFETY: an absolute selected path is required by DLL_LOAD_DIR.
            // Dependent Brotli/CMS DLLs are resolved beside this DLL without
            // mutating the process-wide PATH or DLL search directory.
            return unsafe {
                WindowsLibrary::load_with_flags(
                    absolute,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                )
            }
            .map(Into::into)
            .map_err(|error| {
                Error::coded(
                    ErrorKind::BackendUnavailable,
                    format!("cannot load libjxl {}: {error}", path.display()),
                )
            });
        }
    }
    // SAFETY: a bare library name deliberately uses the documented OS search
    // path. Selected native libraries must expose the checked C ABI.
    unsafe { Library::new(path) }.map_err(|error| {
        Error::coded(
            ErrorKind::BackendUnavailable,
            format!("cannot load libjxl {}: {error}", path.display()),
        )
    })
}

fn format_version(version: u32) -> String {
    format!(
        "{}.{}.{}",
        version / 1_000_000,
        (version / 1_000) % 1_000,
        version % 1_000
    )
}
fn push_unique(candidates: &mut Vec<PathBuf>, path: PathBuf) {
    if !candidates.contains(&path) {
        candidates.push(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::{ExportSpec, Operation};

    fn job(encoder: EncoderConfig) -> ImageJob {
        ImageJob {
            source: "unused.jpg".into(),
            operations: vec![],
            export: ExportSpec {
                encoder,
                metadata: MetadataPolicy::Preserve,
                color: ColorPolicy::PreserveIcc,
                backend: BackendPreference::Auto,
                naming: "{stem}.{ext}".into(),
            },
        }
    }

    #[test]
    fn explicit_missing_library_is_unavailable_without_fallback() {
        let directory = tempfile::tempdir().unwrap();
        let error = JxlBackend::load(Some(&directory.path().join("missing-jxl.dll")))
            .err()
            .expect("missing DLL must fail");
        assert_eq!(error.kind(), ErrorKind::BackendUnavailable);
        assert!(error.to_string().contains("missing-jxl.dll"));
    }

    #[test]
    fn reject_other_formats_and_invalid_effort() {
        for encoder in [
            EncoderConfig::WebpLossless,
            EncoderConfig::DngJxl { effort: 7 },
            EncoderConfig::JpegToJxl { effort: 0 },
            EncoderConfig::JpegToJxl { effort: 10 },
        ] {
            assert!(validate_job(&job(encoder)).is_err());
        }
        assert!(validate_job(&job(EncoderConfig::JpegToJxl { effort: 7 })).is_ok());
        assert!(validate_job(&job(EncoderConfig::JxlToJpeg)).is_ok());
    }

    #[test]
    fn strict_memory_estimates_separate_encode_and_restore() {
        let info = ImageInfo {
            width: 8742,
            height: 11656,
            channels: 3,
            bits_per_channel: 8,
            frames: 1,
            format: "jxl".into(),
            has_alpha: false,
        };
        let pixels = u64::from(info.width) * u64::from(info.height);
        let jpeg_bytes = 49_095_241;
        let jxl_bytes = 41_745_098;
        let encode = StrictWorkspace::Encode.estimate(&info, jpeg_bytes).unwrap();
        let restore = StrictWorkspace::Restore.estimate(&info, jxl_bytes).unwrap();
        assert_eq!(encode, pixels * 96 + jpeg_bytes * 8 + 64 * MIB);
        assert_eq!(restore, pixels * 32 + jxl_bytes * 8 + 64 * MIB);
        assert_eq!(encode, 10_241_958_984);
        assert_eq!(restore, 3_661_765_712);
        let mut limits = SchedulerConfig::default();
        StrictWorkspace::Restore
            .check(&info, jxl_bytes, &limits)
            .unwrap();
        assert!(matches!(
            StrictWorkspace::Encode.check(&info, jpeg_bytes, &limits),
            Err(error) if error.kind() == ErrorKind::BudgetExceeded
        ));
        limits.memory_budget_mb = restore.div_ceil(MIB);
        StrictWorkspace::Restore
            .check(&info, jxl_bytes, &limits)
            .unwrap();
        limits.memory_budget_mb -= 1;
        assert!(matches!(
            StrictWorkspace::Restore.check(&info, jxl_bytes, &limits),
            Err(error) if error.kind() == ErrorKind::BudgetExceeded
        ));
    }

    #[test]
    fn strict_memory_estimates_reject_overflow() {
        let huge = ImageInfo {
            width: u32::MAX,
            height: u32::MAX,
            channels: 3,
            bits_per_channel: 8,
            frames: 1,
            format: "jxl".into(),
            has_alpha: false,
        };
        for workspace in [StrictWorkspace::Encode, StrictWorkspace::Restore] {
            assert!(
                matches!(
                    workspace.estimate(&huge, u64::MAX),
                    Err(error) if error.kind() == ErrorKind::BudgetExceeded
                ),
                "{workspace:?}"
            );
        }
    }

    #[test]
    fn reject_semantic_changes_for_both_directions() {
        for encoder in [
            EncoderConfig::JpegToJxl { effort: 7 },
            EncoderConfig::JxlToJpeg,
        ] {
            let base = job(encoder);
            let mut changed = base.clone();
            changed.operations.push(Operation::Grayscale);
            assert_eq!(
                validate_job(&changed).err().unwrap().kind(),
                ErrorKind::UnsupportedOperation
            );
            for policy in [MetadataPolicy::Strip, MetadataPolicy::RemoveGps] {
                let mut changed = base.clone();
                changed.export.metadata = policy;
                assert!(validate_job(&changed).is_err());
            }
            for policy in [ColorPolicy::Unmanaged, ColorPolicy::ConvertSrgb] {
                let mut changed = base.clone();
                changed.export.color = policy;
                assert!(validate_job(&changed).is_err());
            }
            for backend in [
                BackendPreference::Raster,
                BackendPreference::Vips,
                BackendPreference::Intel,
                BackendPreference::Nvidia,
            ] {
                let mut changed = base.clone();
                changed.export.backend = backend;
                changed.export.metadata = MetadataPolicy::Strip;
                assert_eq!(
                    validate_job(&changed).err().unwrap().kind(),
                    ErrorKind::BackendUnavailable
                );
            }
        }
    }

    #[test]
    fn signatures_do_not_trust_extensions() {
        assert_eq!(
            require_signature(b"not a JPEG", InputKind::Jpeg)
                .unwrap_err()
                .kind(),
            ErrorKind::UnsupportedFormat
        );
        assert!(require_signature(b"\xff\xd8", InputKind::Jpeg).is_err());
        assert!(require_signature(b"\xff\xd8\xff", InputKind::Jpeg).is_ok());
        assert!(require_signature(JXL_CONTAINER_SIGNATURE, InputKind::Jxl).is_ok());
        assert!(require_signature(b"\xff\x0a", InputKind::Jxl).is_ok());
        assert!(require_signature(b"\xff\xd8\xff", InputKind::Jxl).is_err());
    }

    #[test]
    fn jpeg_release_counts_only_the_current_remaining_slice() {
        assert_eq!(released_length(0, 100, 10).unwrap(), 90);
        assert_eq!(released_length(90, 200, 7).unwrap(), 193);
        assert!(released_length(90, 200, 111).is_err());
        assert!(released_length(201, 200, 0).is_err());
    }

    #[test]
    fn bounded_reads_and_cancellation_are_enforced() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bytes.bin");
        std::fs::write(&path, [1, 2, 3, 4]).unwrap();
        let cancel = CancellationToken::default();
        assert!(matches!(
            read_bounded(&path, 3, &cancel),
            Err(error) if error.kind() == ErrorKind::BudgetExceeded
        ));
        assert_eq!(read_bounded(&path, 4, &cancel).unwrap(), [1, 2, 3, 4]);
        cancel.cancel();
        assert!(matches!(
            read_bounded(&path, 4, &cancel),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    fn output_comparison_detects_same_length_corruption() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("output.jpg");
        let cancel = CancellationToken::default();
        write_output(&path, b"original", &cancel).unwrap();
        verify_written_bytes(&path, b"original", &cancel).unwrap();
        std::fs::write(&path, b"changed!").unwrap();
        assert_eq!(
            verify_written_bytes(&path, b"original", &cancel)
                .unwrap_err()
                .kind(),
            ErrorKind::VerificationFailed
        );
    }

    #[test]
    fn pixel_limit_uses_real_jpeg_header_dimensions() {
        let mut encoded = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut encoded)
            .encode(&[128_u8; 18], 3, 2, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut limits = SchedulerConfig {
            max_pixels: 5,
            ..SchedulerConfig::default()
        };
        assert!(matches!(
            jpeg_info(&encoded, &limits, "jxl"),
            Err(error) if error.kind() == ErrorKind::BudgetExceeded
        ));
        limits.max_pixels = 6;
        let info = jpeg_info(&encoded, &limits, "jxl").unwrap();
        assert_eq!(
            (
                info.width,
                info.height,
                info.channels,
                info.bits_per_channel
            ),
            (3, 2, 3, 8)
        );
    }

    #[test]
    #[ignore = "requires libjxl v0.13.0+ via IMAG2_JXL_DLL or third_party/bin"]
    fn native_round_trip() {
        let backend = JxlBackend::load(None).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.dat");
        let compressed = directory.path().join("compressed.jxl");
        let restored = directory.path().join("restored.jpg");
        let (width, height) = (384_u32, 256_u32);
        let mut state = 0x1234_5678_u32;
        let pixels: Vec<u8> = (0..width * height * 3)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode(&pixels, width, height, image::ExtendedColorType::Rgb8)
            .unwrap();
        let comment = b"imag2 metadata reconstruction";
        let mut original = jpeg[..2].to_vec();
        original.extend_from_slice(&[0xff, 0xfe]);
        original.extend_from_slice(&((comment.len() + 2) as u16).to_be_bytes());
        original.extend_from_slice(comment);
        original.extend_from_slice(&jpeg[2..]);
        original.extend_from_slice(b"imag2 preserved tail\0");
        assert!(
            original.len() > INITIAL_BUFFER,
            "exercise decoder buffer growth"
        );
        std::fs::write(&source, &original).unwrap();
        let mut forward = job(EncoderConfig::JpegToJxl { effort: 3 });
        forward.source = source.clone();
        let limits = SchedulerConfig::default();
        let cancel = CancellationToken::default();
        backend.supports(&forward).unwrap();
        let verification = backend
            .execute(&forward, &compressed, &limits, &cancel)
            .unwrap();
        assert_eq!(
            (verification.width, verification.height),
            (Some(width), Some(height))
        );
        assert!(verification.method.contains("original JPEG"));
        let info = backend.probe(&compressed, &limits).unwrap();
        assert_eq!(
            (info.width, info.height, info.format.as_str()),
            (width, height, "jxl")
        );
        let mut reverse = job(EncoderConfig::JxlToJpeg);
        reverse.source = compressed.clone();
        backend.supports(&reverse).unwrap();
        backend
            .execute(&reverse, &restored, &limits, &cancel)
            .unwrap();
        assert_eq!(std::fs::read(&restored).unwrap(), original);
        let encoded = std::fs::read(&compressed).unwrap();
        assert!(
            encoded.len() > INITIAL_BUFFER,
            "exercise encoder buffer growth"
        );
        assert!(backend.reconstruct_jpeg(&encoded, 32, 2, &cancel).is_err());
        assert!(backend.encode_jpeg(&original, 3, 32, 2, &cancel).is_err());
        assert!(
            backend
                .reconstruct_jpeg(
                    &encoded[..encoded.len() / 2],
                    original.len() + 1,
                    2,
                    &cancel
                )
                .is_err()
        );
        let cancelled = CancellationToken::default();
        cancelled.cancel();
        assert!(matches!(
            backend.execute(&reverse, &restored, &limits, &cancelled),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    #[ignore = "requires libjxl v0.13.0+ and its sibling thread runner"]
    fn native_threaded_reconstruction_is_exact_and_contexts_are_independent() {
        let backend = JxlBackend::load(None).unwrap();
        let image = image::RgbImage::from_fn(1024, 768, |x, y| {
            image::Rgb([
                (x ^ y) as u8,
                x.wrapping_mul(17) as u8,
                y.wrapping_mul(31) as u8,
            ])
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
            .encode_image(&image)
            .unwrap();
        let cancel = CancellationToken::default();
        let limit = 16 * 1024 * 1024;
        std::thread::scope(|scope| {
            for threads in [1, 2, 4, 12] {
                let backend = &backend;
                let jpeg = &jpeg;
                let cancel = &cancel;
                scope.spawn(move || {
                    let encoded = backend
                        .encode_jpeg(jpeg, 3, limit, threads, cancel)
                        .unwrap();
                    let restored = backend
                        .reconstruct_jpeg(&encoded, jpeg.len() + 1, threads, cancel)
                        .unwrap();
                    assert_eq!(&restored, jpeg);
                    assert!(
                        backend
                            .reconstruct_jpeg(&encoded, 32, threads, cancel)
                            .is_err()
                    );
                    // A failed local context must not poison another call/runner.
                    assert_eq!(
                        backend
                            .reconstruct_jpeg(&encoded, jpeg.len() + 1, threads, cancel)
                            .unwrap(),
                        *jpeg
                    );
                });
            }
        });
        for threads in [0, 65, usize::MAX] {
            assert!(
                backend
                    .encode_jpeg(&jpeg, 3, limit, threads, &cancel)
                    .is_err()
            );
        }
        // Strict opaque-object reconstruction must not initialize the pixel ABI.
        assert!(backend.pixels.get().is_none());
    }

    #[test]
    #[ignore = "requires libjxl v0.13.0+ and its sibling thread runner"]
    fn native_restore_admission_uses_restore_workspace() {
        let backend = JxlBackend::load(None).unwrap();
        let cancel = CancellationToken::default();
        let image = image::RgbImage::from_fn(1024, 768, |x, y| {
            image::Rgb([
                (x ^ y) as u8,
                x.wrapping_mul(17) as u8,
                y.wrapping_mul(31) as u8,
            ])
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
            .encode_image(&image)
            .unwrap();
        let encoded = backend
            .encode_jpeg(&jpeg, 3, 32 * 1024 * 1024, 2, &cancel)
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.jxl");
        let output = directory.path().join("restored.jpg");
        std::fs::write(&source, encoded).unwrap();
        let mut reverse = job(EncoderConfig::JxlToJpeg);
        reverse.source = source.clone();
        let info = backend.probe(&source, &SchedulerConfig::default()).unwrap();
        let restore = backend.estimate_memory(&reverse, &info).unwrap();
        let restore_budget_mb = restore.div_ceil(MIB);
        let limits = SchedulerConfig {
            memory_budget_mb: restore_budget_mb,
            ..SchedulerConfig::default()
        };
        assert!(backend.estimate_memory(&reverse, &info).unwrap() <= limits.memory_budget_mb * MIB);
        backend
            .execute(&reverse, &output, &limits, &cancel)
            .unwrap();
        assert_eq!(std::fs::read(output).unwrap(), jpeg);
        let smaller_limits = SchedulerConfig {
            memory_budget_mb: restore_budget_mb - 1,
            ..SchedulerConfig::default()
        };
        assert!(matches!(
            backend.execute(
                &reverse,
                &directory.path().join("failed.jpg"),
                &smaller_limits,
                &cancel
            ),
            Err(error) if error.kind() == ErrorKind::BudgetExceeded
        ));
    }

    #[test]
    fn backend_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<JxlBackend>();
    }
}
