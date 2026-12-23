//! Deferred jpegli discovery and its RGB8 encode bridge.
//!
//! The library is opened on the first Jpegli encode preflight (or an explicit
//! doctor probe). Registration and ordinary JPEG jobs never load it.
use imag2_core::{ComponentStatus, Error, ErrorKind, Result, native_path};
use std::{
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    path::{Path, PathBuf},
    ptr,
    sync::OnceLock,
};

type BridgeAbi = unsafe extern "C" fn() -> u32;
type BridgeVersion = unsafe extern "C" fn() -> *const c_char;
type BridgeLastError = unsafe extern "C" fn() -> *const c_char;
type BridgeFree = unsafe extern "C" fn(*mut c_void);
type BridgeEncode = unsafe extern "C" fn(
    rgb: *const u8,
    rgb_len: usize,
    width: c_uint,
    height: c_uint,
    quality: c_int,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> c_int;

/// ABI implemented by the bridge compiled in `third_party/jpegli-bridge`.
const BRIDGE_ABI: u32 = 1;

enum LibrarySource {
    Explicit(PathBuf),
    EmptyEnvironment,
    DefaultSearch,
}

struct LoadFailure {
    kind: ErrorKind,
    message: String,
}

struct Api {
    // Own the library so the copied function pointers stay valid.
    _library: libloading::Library,
    last_error: BridgeLastError,
    free: BridgeFree,
    encode: BridgeEncode,
}

pub struct JpegliCodec {
    api: Api,
    path: PathBuf,
    version: String,
}

impl JpegliCodec {
    fn load(candidate: &Path) -> Result<Self> {
        let path = native_path(candidate);
        // SAFETY: the path is either an explicit operator choice or one of
        // imag2's own runtime roots; the bridge ABI is verified below.
        let library = unsafe { libloading::Library::new(&path) }.map_err(|error| {
            Error::coded(
                ErrorKind::BackendUnavailable,
                format!(
                    "jpegli could not be loaded from {}: {error}",
                    path.display()
                ),
            )
        })?;
        let symbol = |name: &[u8]| -> Result<*const c_void> {
            unsafe { library.get::<*const c_void>(name) }
                .map(|value| *value)
                .map_err(|error| {
                    Error::coded(
                        ErrorKind::BackendUnavailable,
                        format!(
                            "jpegli bridge symbol {} missing from {}: {error}",
                            String::from_utf8_lossy(&name[..name.len() - 1]),
                            path.display()
                        ),
                    )
                })
        };
        let abi: BridgeAbi = unsafe { std::mem::transmute(symbol(b"imag2_jpegli_bridge_abi\0")?) };
        let version: BridgeVersion =
            unsafe { std::mem::transmute(symbol(b"imag2_jpegli_version\0")?) };
        let last_error: BridgeLastError =
            unsafe { std::mem::transmute(symbol(b"imag2_jpegli_last_error\0")?) };
        let free: BridgeFree = unsafe { std::mem::transmute(symbol(b"imag2_jpegli_free\0")?) };
        let encode: BridgeEncode =
            unsafe { std::mem::transmute(symbol(b"imag2_jpegli_encode_rgb8\0")?) };
        let found = unsafe { abi() };
        if found != BRIDGE_ABI {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                format!("jpegli bridge ABI {found} is not supported (expected {BRIDGE_ABI})"),
            ));
        }
        let version = unsafe { CStr::from_ptr(version()) }
            .to_string_lossy()
            .into_owned();
        if version.is_empty() {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                "jpegli bridge reported an empty version",
            ));
        }
        Ok(Self {
            api: Api {
                _library: library,
                last_error,
                free,
                encode,
            },
            path,
            version,
        })
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn library_path(&self) -> &Path {
        &self.path
    }

    /// Encode tightly packed, opaque 8-bit sRGB samples as a complete JPEG.
    pub fn encode_rgb8(&self, rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(3))
            .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "jpegli RGB8 size overflow"))?;
        if width == 0 || height == 0 || rgb.len() != expected {
            return Err(Error::Invalid(format!(
                "jpegli RGB8 input shape mismatch: {width}x{height} needs {expected} bytes, got {}",
                rgb.len()
            )));
        }
        if !(1..=100).contains(&quality) {
            return Err(Error::Invalid("JPEG quality must be 1..=100".into()));
        }
        let mut out: *mut u8 = ptr::null_mut();
        let mut out_len: usize = 0;
        let code = unsafe {
            (self.api.encode)(
                rgb.as_ptr(),
                rgb.len(),
                width,
                height,
                i32::from(quality),
                &mut out,
                &mut out_len,
            )
        };
        if code != 0 {
            let message = unsafe {
                let last = (self.api.last_error)();
                if last.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(last).to_string_lossy().into_owned()
                }
            };
            return Err(Error::coded(
                ErrorKind::ProcessingFailed,
                format!("jpegli encode failed ({code}): {message}"),
            ));
        }
        if out.is_null() || out_len == 0 {
            if !out.is_null() {
                unsafe { (self.api.free)(out.cast()) };
            }
            return Err(Error::coded(
                ErrorKind::ProcessingFailed,
                "jpegli bridge returned no encoded bytes",
            ));
        }
        // SAFETY: a non-zero return promises `out`/`out_len` own the buffer.
        let bytes = unsafe { std::slice::from_raw_parts(out, out_len) }.to_vec();
        unsafe { (self.api.free)(out.cast()) };
        Ok(bytes)
    }
}

/// Registered at startup, initialized only by a Jpegli encode or explicit probe.
pub struct LazyJpegli {
    source: LibrarySource,
    codec: OnceLock<std::result::Result<JpegliCodec, LoadFailure>>,
}

impl LazyJpegli {
    pub fn new(path: Option<&Path>) -> Self {
        let source = if let Some(path) = path {
            LibrarySource::Explicit(native_path(path))
        } else {
            match std::env::var_os("IMAG2_JPEGLI_DLL") {
                Some(path) if path.is_empty() => LibrarySource::EmptyEnvironment,
                Some(path) => LibrarySource::Explicit(native_path(Path::new(&path))),
                None => LibrarySource::DefaultSearch,
            }
        };
        Self {
            source,
            codec: OnceLock::new(),
        }
    }

    pub(crate) fn loaded(&self) -> Result<&JpegliCodec> {
        match self.codec.get_or_init(|| {
            let result = match &self.source {
                LibrarySource::Explicit(path) => JpegliCodec::load(path),
                LibrarySource::EmptyEnvironment => Err(Error::coded(
                    ErrorKind::BackendUnavailable,
                    "IMAG2_JPEGLI_DLL is empty",
                )),
                LibrarySource::DefaultSearch => {
                    let mut failures = Vec::new();
                    for root in crate::runtime::roots() {
                        let candidate = root.join(imag2_core::native_path(crate::runtime::JPEGLI));
                        match JpegliCodec::load(&candidate) {
                            Ok(codec) => return Ok(codec),
                            Err(error) => failures.push(error.to_string()),
                        }
                    }
                    Err(Error::coded(
                        ErrorKind::BackendUnavailable,
                        format!(
                            "jpegli could not be loaded: {}",
                            if failures.is_empty() {
                                "no runtime roots".into()
                            } else {
                                failures.join("; ")
                            }
                        ),
                    ))
                }
            };
            result.map_err(|error| LoadFailure {
                kind: error.kind(),
                message: error.to_string(),
            })
        }) {
            Ok(codec) => Ok(codec),
            Err(error) => Err(Error::coded(error.kind, error.message.clone())),
        }
    }

    /// Inspect the cached state without starting discovery or loading a DLL.
    pub fn status(&self) -> ComponentStatus {
        match self.codec.get() {
            Some(Ok(codec)) => ComponentStatus {
                id: "jpegli".into(),
                available: true,
                version: Some(codec.version().to_owned()),
                detail: format!(
                    "JPEG encoding (RGB8 to JPEG through the jpegli bridge); {}",
                    codec.library_path().display()
                ),
            },
            Some(Err(error)) => ComponentStatus {
                id: "jpegli".into(),
                available: false,
                version: None,
                detail: error.message.clone(),
            },
            None => ComponentStatus {
                id: "jpegli".into(),
                available: false,
                version: None,
                detail: "not probed; loaded on first JPEG (jpegli) encode supports/probe/execute or explicit doctor probe".into(),
            },
        }
    }

    /// Doctor explicitly requests native library discovery; success and
    /// failure are both cached for subsequent requests.
    pub fn probe_component(&self) -> ComponentStatus {
        let _ = self.loaded();
        self.status()
    }

    /// Path of the loaded bridge, if discovery has succeeded.
    pub fn library_path(&self) -> Option<&Path> {
        self.codec
            .get()
            .and_then(|result| result.as_ref().ok())
            .map(JpegliCodec::library_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_never_loads_and_failure_is_cached() {
        let lazy = LazyJpegli::new(Some(Path::new("missing-jpegli.dll")));
        let before = lazy.status();
        assert!(!before.available);
        assert!(before.detail.contains("not probed"));
        assert!(lazy.codec.get().is_none());
        let error = lazy.loaded().err().unwrap();
        assert_eq!(error.kind(), ErrorKind::BackendUnavailable);
        let after = lazy.status();
        assert!(!after.available);
        assert!(!after.detail.contains("not probed"));
        assert!(lazy.library_path().is_none());
        // The failure is cached; later preflight does not probe the path again.
        let again = lazy.loaded().err().unwrap();
        assert_eq!(again.to_string(), error.to_string());
    }

    #[test]
    fn empty_environment_override_does_not_fall_back_to_default_search() {
        let lazy = LazyJpegli {
            source: LibrarySource::EmptyEnvironment,
            codec: OnceLock::new(),
        };
        let error = lazy.loaded().err().unwrap();
        assert_eq!(error.kind(), ErrorKind::BackendUnavailable);
        assert!(error.to_string().contains("IMAG2_JPEGLI_DLL is empty"));
    }
}
