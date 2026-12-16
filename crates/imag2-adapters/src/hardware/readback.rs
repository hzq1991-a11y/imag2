//! Independent HEIC readback and bounded third-party source decoding. ABI from
//! libheif 1.23.7
//! (heif_context.h, heif_decoding.h, heif_image.h, heif_image_handle.h).
use super::alpha::{self, same_layout};
use imag2_core::{CancellationToken, Error, ErrorKind, Result, SchedulerConfig};
use image::{DynamicImage, RgbImage, RgbaImage};
use libloading::Library;
use std::{
    env,
    ffi::{CStr, c_char, c_void},
    io::Read,
    path::{Path, PathBuf},
    ptr,
    sync::OnceLock,
};

type Ptr = *mut c_void;
type Release = unsafe extern "C" fn(Ptr);
#[repr(C)]
struct Status {
    code: i32,
    subcode: i32,
    message: *const c_char,
}
impl Status {
    fn check(self) -> Result<()> {
        if self.code == 0 {
            return Ok(());
        }
        // SAFETY: copy the library's error before the next call on its owner.
        let detail = if self.message.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(self.message) }
                .to_string_lossy()
                .into_owned()
        };
        Err(Error::Processing(format!(
            "HEIC readback {}.{}: {detail}",
            self.code, self.subcode
        )))
    }
}
// Only the public prefix through v4. The complete object is allocated and
// initialized by libheif. Progress callbacks are left at their null defaults.
#[repr(C)]
struct Options {
    version: u8,
    ignore_transforms: u8,
    progress: [Ptr; 4],
    convert: u8,
    strict: u8,
    decoder: *const c_char,
}
// Public security-limits prefix through v2, owned and initialized by libheif.
#[repr(C)]
struct SecurityLimits {
    version: u8,
    max_image_size_pixels: u64,
    max_number_of_tiles: u64,
    max_bayer_pattern_pixels: u32,
    max_items: u32,
    max_color_profile_size: u32,
    max_memory_block_size: u64,
    max_components: u32,
    max_iloc_extents_per_item: u32,
    max_size_entity_group: u32,
    max_children_per_box: u32,
    max_total_memory: u64,
}
struct Owned(Ptr, Release);
impl Owned {
    fn new(p: Ptr, release: Release) -> Result<Self> {
        if p.is_null() {
            return Err(Error::Processing("null libheif object".into()));
        }
        Ok(Self(p, release))
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: unique non-null object, paired with its owning API's destructor.
        unsafe { (self.1)(self.0) }
    }
}
fn load() -> std::result::Result<(Library, PathBuf), String> {
    let path = if let Some(file) = env::var_os("IMAG2_HEIF_DLL") {
        let file = imag2_core::native_path(file);
        if !file.is_absolute() {
            return Err("IMAG2_HEIF_DLL must be absolute".into());
        }
        file
    } else {
        crate::runtime::roots()
            .into_iter()
            .map(|dir| dir.join(imag2_core::native_path(crate::runtime::HEIF)))
            .find(|p| p.is_file())
            .ok_or("缺少 HEIC 验证库，请重新解压完整测试包或设置 IMAG2_HEIF_DLL")?
    };
    let path = path
        .canonicalize()
        .map_err(|e| format!("HEIC verifier {}: {e}", path.display()))?;
    // SAFETY: explicit app-local or operator-selected library. Do not change PATH.
    #[cfg(windows)]
    let lib: Library = {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library as Win,
        };
        unsafe {
            Win::load_with_flags(
                &path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map(Into::into)
    }
    .map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(not(windows))]
    let lib = unsafe { Library::new(&path) }.map_err(|e| e.to_string())?;
    // SAFETY: stable version and decoder availability functions. Built-in
    // codecs work without heif_init and its global plugin discovery.
    unsafe {
        let version = lib
            .get::<unsafe extern "C" fn() -> u32>(b"heif_get_version_number\0")
            .map_err(|e| e.to_string())?;
        let decoder = lib
            .get::<unsafe extern "C" fn(i32) -> i32>(b"heif_have_decoder_for_format\0")
            .map_err(|e| e.to_string())?;
        if version() != 0x01170700 || decoder(1) == 0 {
            return Err(format!(
                "{}: require libheif 1.23.7 with HEVC",
                path.display()
            ));
        }
    }
    Ok((lib, path))
}

fn library() -> std::result::Result<&'static (Library, PathBuf), String> {
    static LIB: OnceLock<std::result::Result<(Library, PathBuf), String>> = OnceLock::new();
    LIB.get_or_init(load).as_ref().map_err(Clone::clone)
}

pub fn probe_heif() -> std::result::Result<PathBuf, String> {
    library().map(|(_, path)| path.clone())
}

pub(super) fn verify(
    path: &Path,
    size: (u32, u32),
    depth: u8,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<DynamicImage> {
    decode_rgb(path, size, depth, limits, cancel, false)
}

/// Decode a third-party source whose coded geometry the caller already parsed.
/// Return the coded image: the RGB graph applies the item properties itself, so
/// the rotation and mirror must not also happen here.
pub(super) fn decode_source(
    path: &Path,
    size: (u32, u32),
    depth: u8,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<DynamicImage> {
    decode_rgb(path, size, depth, limits, cancel, true)
}

/// Read back the primary image without discarding its auxiliary alpha channel.
pub(super) fn decode_alpha(
    path: &Path,
    expected: &super::Layout,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<DynamicImage> {
    let size = (expected.info.width, expected.info.height);
    let depth = expected.info.bits_per_channel;
    decode(
        path,
        size,
        depth,
        limits,
        cancel,
        Mode::Rgba { expected },
        |plane| {
            let pixels = copy_plane(plane, cancel)?;
            let image = RgbaImage::from_raw(size.0, size.1, pixels)
                .ok_or_else(|| Error::Processing("invalid HEIC RGBA buffer".into()))?;
            Ok(DynamicImage::ImageRgba8(image))
        },
    )
}

/// Compare native full-range alpha samples, before any RGB/color conversion.
pub(super) fn verify_alpha(
    path: &Path,
    expected: &RgbaImage,
    depth: u8,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<String> {
    decode(
        path,
        expected.dimensions(),
        depth,
        limits,
        cancel,
        Mode::NativeAlpha,
        |plane| {
            let mut sum = 0u64;
            let mut max = 0u16;
            let mut endpoint_counts = [0u64; 2];
            let mut endpoint_max = [0u16; 2];
            let sample_bytes = if depth == 8 { 1 } else { 2 };
            let expected_row = expected.width() as usize * 4;
            let ceiling = (1u16 << depth) - 1;
            for (y, reference) in expected.as_raw().chunks_exact(expected_row).enumerate() {
                if y % 128 == 0 {
                    cancel.check()?;
                }
                for (sample, rgba) in plane
                    .row(y)
                    .chunks_exact(sample_bytes)
                    .zip(reference.as_chunks::<4>().0)
                {
                    let value = if depth == 8 {
                        u16::from(sample[0])
                    } else {
                        // libheif planar high-depth samples use host-endian uint16_t.
                        u16::from_ne_bytes([sample[0], sample[1]])
                    };
                    if value > ceiling {
                        return Err(Error::coded(
                            ErrorKind::VerificationFailed,
                            "HEIC alpha sample exceeds native depth",
                        ));
                    }
                    let error = value.abs_diff(alpha_reference(rgba[3], depth));
                    sum += u64::from(error);
                    max = max.max(error);
                    let endpoint = match rgba[3] {
                        0 => Some(0),
                        255 => Some(1),
                        _ => None,
                    };
                    if let Some(endpoint) = endpoint {
                        endpoint_counts[endpoint] += 1;
                        endpoint_max[endpoint] = endpoint_max[endpoint].max(error);
                    }
                }
            }
            cancel.check()?;
            let report = alpha_report(
                sum,
                max,
                u64::from(expected.width()) * u64::from(expected.height()),
                depth,
            );
            let scale = 255.0 / f64::from(ceiling);
            let endpoints = format!(
                "alpha=0 count={} max={:.6}; alpha=255 count={} max={:.6} (8-bit code values)",
                endpoint_counts[0],
                f64::from(endpoint_max[0]) * scale,
                endpoint_counts[1],
                f64::from(endpoint_max[1]) * scale,
            );
            match report {
                Ok(report) => Ok(format!("{report}; {endpoints}")),
                Err(error) => Err(Error::coded(
                    ErrorKind::VerificationFailed,
                    format!("{error}; {endpoints}"),
                )),
            }
        },
    )
    .map_err(|error| {
        if error.kind() == ErrorKind::ProcessingFailed {
            Error::coded(ErrorKind::VerificationFailed, error.to_string())
        } else {
            error
        }
    })
}

fn alpha_reference(value: u8, depth: u8) -> u16 {
    let value = u16::from(value);
    if depth == 8 {
        value
    } else {
        4 * value + value / 64
    }
}

fn alpha_report(sum: u64, max: u16, count: u64, depth: u8) -> Result<String> {
    let scale = 255.0 / f64::from((1u16 << depth) - 1);
    let mae = sum as f64 / count as f64 * scale;
    let max = f64::from(max) * scale;
    let report = format!(
        "alpha lossy/full-range, depth={depth}, MAE={mae:.6}, max={max:.6} (8-bit code values)"
    );
    if max > 4.0 || mae > 0.5 {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            format!("{report}; requires max<=4 and MAE<=0.5"),
        ));
    }
    Ok(report)
}

fn decode_rgb(
    path: &Path,
    size: (u32, u32),
    depth: u8,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
    ignore_transforms: bool,
) -> Result<DynamicImage> {
    decode(
        path,
        size,
        depth,
        limits,
        cancel,
        Mode::Rgb { ignore_transforms },
        |plane| {
            let pixels = copy_plane(plane, cancel)?;
            let image = RgbImage::from_raw(size.0, size.1, pixels)
                .ok_or_else(|| Error::Processing("invalid HEIC RGB buffer".into()))?;
            Ok(DynamicImage::ImageRgb8(image))
        },
    )
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    Rgb { ignore_transforms: bool },
    Rgba { expected: &'a super::Layout },
    NativeAlpha,
}

struct Plane<'a> {
    // The borrow prevents any plane view escaping the native image's lifetime.
    _owner: &'a Owned,
    pixels: *const u8,
    stride: usize,
    row_bytes: usize,
    height: usize,
}
impl Plane<'_> {
    fn row(&self, y: usize) -> &[u8] {
        assert!(y < self.height);
        // SAFETY: dimensions/stride and addressable extent were checked before
        // constructing this view; its owner remains alive throughout the borrow.
        unsafe { std::slice::from_raw_parts(self.pixels.add(y * self.stride), self.row_bytes) }
    }
}

fn copy_plane(plane: &Plane<'_>, cancel: &CancellationToken) -> Result<Vec<u8>> {
    let mut pixels = Vec::new();
    let len = plane
        .row_bytes
        .checked_mul(plane.height)
        .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "HEIC plane size overflow"))?;
    pixels
        .try_reserve_exact(len)
        .map_err(|e| Error::coded(ErrorKind::BudgetExceeded, e.to_string()))?;
    for y in 0..plane.height {
        if y % 128 == 0 {
            cancel.check()?;
        }
        pixels.extend_from_slice(plane.row(y));
    }
    cancel.check()?;
    Ok(pixels)
}

fn decode<T>(
    path: &Path,
    size: (u32, u32),
    depth: u8,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
    mode: Mode<'_>,
    consume: impl FnOnce(&Plane<'_>) -> Result<T>,
) -> Result<T> {
    cancel.check()?;
    let (w, h) = size;
    let count = u64::from(w) * u64::from(h);
    let budget = || {
        Error::coded(
            ErrorKind::BudgetExceeded,
            "HEIC readback exceeds geometry, pixel or memory budget",
        )
    };
    if w == 0 || h == 0 || w > i32::MAX as u32 || h > i32::MAX as u32 || count > limits.max_pixels {
        return Err(budget());
    }
    if !matches!(depth, 8 | 10) {
        return Err(Error::Processing(
            "HEIC readback requires 8/10-bit depth".into(),
        ));
    }
    // Reserve a conservative working set for decoder surfaces, color conversion,
    // output pixels and the caller's expected RGBA buffer, plus encoded bytes.
    let working = count.checked_mul(32).ok_or_else(budget)?;
    let memory = limits
        .memory_budget_mb
        .checked_mul(1024 * 1024)
        .ok_or_else(budget)?;
    let available = memory.checked_sub(working).ok_or_else(budget)?;
    let (lib, _) = library().map_err(Error::Unavailable)?;
    macro_rules! symbol {
        ($name:literal,$ty:ty) => {
            *lib.get::<$ty>(concat!("heif_", $name, "\0").as_bytes())
                .map_err(|e| Error::Unavailable(e.to_string()))?
        };
    }
    // Bound the private encoded buffer independently of file metadata changes.
    let encoded_bound = count
        .checked_mul(if matches!(mode, Mode::Rgb { .. }) {
            6
        } else {
            12
        })
        .and_then(|n| n.checked_add(65536))
        .and_then(|n| n.checked_add(crate::metadata::MAX_METADATA_BYTES))
        .and_then(|n| n.checked_add(crate::icc::MAX_PROFILE_BYTES))
        .ok_or_else(budget)?;
    let max = limits.max_input_bytes.min(available).min(encoded_bound);
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(max.saturating_add(1))
        .read_to_end(&mut data)?;
    if data.len() as u64 > max {
        return Err(budget());
    }
    cancel.check()?;
    let expected = match mode {
        Mode::Rgba { expected } => Some(expected),
        _ => None,
    };
    if !matches!(mode, Mode::Rgb { .. }) {
        let actual = alpha::inspect_bytes(&data, limits)?.ok_or_else(|| {
            Error::coded(
                ErrorKind::SourceChanged,
                "HEIC alpha bytes lost canonical layout",
            )
        })?;
        if let Some(expected) = expected
            && !same_layout(&actual, expected)
        {
            return Err(Error::coded(
                ErrorKind::SourceChanged,
                "HEIC alpha layout or metadata changed after preflight",
            ));
        }
        if !actual.info.has_alpha
            || (actual.info.width, actual.info.height) != (w, h)
            || actual.info.bits_per_channel != depth
        {
            return Err(Error::Processing(
                "HEIC alpha bytes differ from requested decode layout".into(),
            ));
        }
    }
    // SAFETY: C declarations match the pinned headers. The input bytes and
    // library outlive all objects. Drop order is image, options, handle, ctx.
    unsafe {
        let alloc = symbol!("context_alloc", unsafe extern "C" fn() -> Ptr);
        let free = symbol!("context_free", Release);
        let ctx = Owned::new(alloc(), free)?;
        let security = symbol!(
            "context_get_security_limits",
            unsafe extern "C" fn(Ptr) -> *mut SecurityLimits
        );
        let security = security(ctx.0)
            .as_mut()
            .ok_or_else(|| Error::Processing("null libheif security limits".into()))?;
        if security.version < 2 {
            return Err(Error::Processing("unsupported HEIC security ABI".into()));
        }
        let tighten = |current: u64, maximum: u64| {
            if current == 0 {
                maximum
            } else {
                current.min(maximum)
            }
        };
        // Keep native allocations bounded even when coded SPS dimensions disagree
        // with the item's declared geometry. Zero means unlimited in this ABI.
        security.max_image_size_pixels = tighten(
            security.max_image_size_pixels,
            limits.max_pixels.min(memory / 32),
        );
        let native_budget = memory
            .checked_sub(data.len() as u64)
            .and_then(|n| n.checked_sub(count.checked_mul(8)?))
            .filter(|n| *n != 0)
            .ok_or_else(budget)?;
        security.max_memory_block_size = tighten(security.max_memory_block_size, native_budget);
        security.max_total_memory = tighten(security.max_total_memory, native_budget);
        let threads = symbol!(
            "context_set_max_decoding_threads",
            unsafe extern "C" fn(Ptr, i32)
        );
        threads(ctx.0, limits.backend_threads.clamp(1, 64) as i32);
        let read = symbol!(
            "context_read_from_memory_without_copy",
            unsafe extern "C" fn(Ptr, *const u8, usize, Ptr) -> Status
        );
        read(ctx.0, data.as_ptr(), data.len(), ptr::null_mut()).check()?;
        let primary = symbol!(
            "context_get_primary_image_handle",
            unsafe extern "C" fn(Ptr, *mut Ptr) -> Status
        );
        let release = symbol!("image_handle_release", Release);
        let mut p = ptr::null_mut();
        let status = primary(ctx.0, &mut p);
        // Own even a partial result before propagating a decoder failure.
        let handle = if p.is_null() {
            None
        } else {
            Some(Owned::new(p, release)?)
        };
        status.check()?;
        let handle = handle.ok_or_else(|| Error::Processing("null libheif image handle".into()))?;
        let has_alpha = symbol!(
            "image_handle_has_alpha_channel",
            unsafe extern "C" fn(Ptr) -> i32
        );
        if (has_alpha(handle.0) != 0) != !matches!(mode, Mode::Rgb { .. }) {
            return Err(Error::Processing("HEIC alpha presence mismatch".into()));
        }
        let ignore_transforms = matches!(
            mode,
            Mode::Rgb {
                ignore_transforms: true
            }
        );
        let handle_width = if ignore_transforms {
            symbol!(
                "image_handle_get_ispe_width",
                unsafe extern "C" fn(Ptr) -> i32
            )
        } else {
            symbol!("image_handle_get_width", unsafe extern "C" fn(Ptr) -> i32)
        };
        let handle_height = if ignore_transforms {
            symbol!(
                "image_handle_get_ispe_height",
                unsafe extern "C" fn(Ptr) -> i32
            )
        } else {
            symbol!("image_handle_get_height", unsafe extern "C" fn(Ptr) -> i32)
        };
        if handle_width(handle.0) != w as i32 || handle_height(handle.0) != h as i32 {
            return Err(Error::Processing("HEIC handle geometry mismatch".into()));
        }
        let bits = symbol!(
            "image_handle_get_luma_bits_per_pixel",
            unsafe extern "C" fn(Ptr) -> i32
        );
        if bits(handle.0) != i32::from(depth) {
            return Err(Error::Processing("HEIC depth mismatch".into()));
        }
        let new_options = symbol!("decoding_options_alloc", unsafe extern "C" fn() -> Ptr);
        let free_options = symbol!("decoding_options_free", Release);
        let opts = Owned::new(new_options(), free_options)?;
        let prefix = &mut *opts.0.cast::<Options>();
        if prefix.version < 4 {
            return Err(Error::Processing("unsupported HEIC decoder ABI".into()));
        }
        prefix.ignore_transforms = u8::from(ignore_transforms);
        prefix.strict = 1;
        prefix.decoder = c"libde265".as_ptr();
        let decode = symbol!(
            "decode_image",
            unsafe extern "C" fn(Ptr, *mut Ptr, i32, i32, Ptr) -> Status
        );
        let release = symbol!("image_release", Release);
        let mut p = ptr::null_mut();
        cancel.check()?;
        let (colorspace, chroma, channel, storage, range) = match mode {
            Mode::Rgb { .. } => (1, 10, 10, 24, 8),
            Mode::Rgba { .. } => (1, 11, 10, 32, 8),
            // Undefined colorspace/chroma preserves native channel 6 (alpha).
            Mode::NativeAlpha => (99, 99, 6, if depth == 8 { 8 } else { 16 }, i32::from(depth)),
        };
        let status = decode(handle.0, &mut p, colorspace, chroma, opts.0);
        let image = if p.is_null() {
            None
        } else {
            Some(Owned::new(p, release)?)
        };
        status.check()?;
        let image = image.ok_or_else(|| Error::Processing("null libheif image".into()))?;
        cancel.check()?;
        let warnings = symbol!(
            "image_get_decoding_warnings",
            unsafe extern "C" fn(Ptr, i32, *mut Status, i32) -> i32
        );
        let width = symbol!("image_get_width", unsafe extern "C" fn(Ptr, i32) -> i32);
        let height = symbol!("image_get_height", unsafe extern "C" fn(Ptr, i32) -> i32);
        let bpp = symbol!(
            "image_get_bits_per_pixel",
            unsafe extern "C" fn(Ptr, i32) -> i32
        );
        let bit_range = symbol!(
            "image_get_bits_per_pixel_range",
            unsafe extern "C" fn(Ptr, i32) -> i32
        );
        if warnings(image.0, 0, ptr::null_mut(), 0) != 0
            || width(image.0, channel) != w as i32
            || height(image.0, channel) != h as i32
            || bpp(image.0, channel) != storage
            || bit_range(image.0, channel) != range
        {
            return Err(Error::Processing(
                "HEIC decode warning or unexpected plane geometry/depth".into(),
            ));
        }
        let plane = symbol!(
            "image_get_plane_readonly2",
            unsafe extern "C" fn(Ptr, i32, *mut usize) -> *const u8
        );
        let mut stride = 0;
        let pixels = plane(image.0, channel, &mut stride);
        let row = (w as usize)
            .checked_mul(storage as usize / 8)
            .ok_or_else(budget)?;
        if pixels.is_null()
            || stride < row
            || stride
                .checked_mul(h as usize)
                .is_none_or(|n| n > isize::MAX as usize)
        {
            return Err(Error::Processing("invalid HEIC plane".into()));
        }
        consume(&Plane {
            _owner: &image,
            pixels,
            stride,
            row_bytes: row,
            height: h as usize,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_integer_reference_replicates_high_bits() {
        for value in 0..=255u8 {
            assert_eq!(alpha_reference(value, 8), u16::from(value));
            assert_eq!(
                alpha_reference(value, 10),
                (u16::from(value) << 2) | u16::from(value >> 6)
            );
        }
        assert_eq!(alpha_reference(255, 10), 1023);
    }

    #[test]
    fn alpha_threshold_checks_mean_and_max_in_eight_bit_units() {
        assert!(alpha_report(4, 4, 8, 8).is_ok());
        assert_eq!(
            alpha_report(5, 5, 100, 8).unwrap_err().kind(),
            ErrorKind::VerificationFailed
        );
        assert_eq!(
            alpha_report(5, 1, 8, 8).unwrap_err().kind(),
            ErrorKind::VerificationFailed
        );
        assert!(alpha_report(16, 16, 8, 10).is_ok());
        assert_eq!(
            alpha_report(17, 17, 100, 10).unwrap_err().kind(),
            ErrorKind::VerificationFailed
        );
        assert_eq!(
            alpha_report(17, 3, 8, 10).unwrap_err().kind(),
            ErrorKind::VerificationFailed
        );
    }
}
