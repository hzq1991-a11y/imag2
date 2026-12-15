//! Independent HEIC readback and bounded third-party source decoding. ABI from
//! libheif 1.23.7
//! (heif_context.h, heif_decoding.h, heif_image.h, heif_image_handle.h).
use imag2_core::{CancellationToken, Error, Result, SchedulerConfig};
use image::{DynamicImage, RgbImage};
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
    decode(path, size, depth, limits, cancel, false)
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
    decode(path, size, depth, limits, cancel, true)
}

fn decode(
    path: &Path,
    size: (u32, u32),
    depth: u8,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
    ignore_transforms: bool,
) -> Result<DynamicImage> {
    cancel.check()?;
    let (lib, _) = library().map_err(Error::Unavailable)?;
    macro_rules! symbol {
        ($name:literal,$ty:ty) => {
            *lib.get::<$ty>(concat!("heif_", $name, "\0").as_bytes())
                .map_err(|e| Error::Unavailable(e.to_string()))?
        };
    }
    let (w, h) = size;
    // Bound the private encoded buffer independently of file metadata changes.
    let max = limits.max_input_bytes.min(
        u64::from(w) * u64::from(h) * 6
            + 65536
            + crate::metadata::MAX_METADATA_BYTES
            + crate::icc::MAX_PROFILE_BYTES,
    );
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > max {
        return Err(Error::Processing("oversized HEIC readback".into()));
    }
    // SAFETY: C declarations match the pinned headers. The input bytes and
    // library outlive all objects. Drop order is image, options, handle, ctx.
    unsafe {
        let alloc = symbol!("context_alloc", unsafe extern "C" fn() -> Ptr);
        let free = symbol!("context_free", Release);
        let ctx = Owned::new(alloc(), free)?;
        let threads = symbol!(
            "context_set_max_decoding_threads",
            unsafe extern "C" fn(Ptr, i32)
        );
        threads(ctx.0, limits.backend_threads as i32);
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
        primary(ctx.0, &mut p).check()?;
        let handle = Owned::new(p, release)?;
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
        const RGB: i32 = 1;
        const INTERLEAVED_RGB: i32 = 10;
        const CHANNEL: i32 = 10;
        decode(handle.0, &mut p, RGB, INTERLEAVED_RGB, opts.0).check()?;
        let image = Owned::new(p, release)?;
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
        if warnings(image.0, 0, ptr::null_mut(), 0) != 0
            || width(image.0, CHANNEL) != w as i32
            || height(image.0, CHANNEL) != h as i32
            || bpp(image.0, CHANNEL) != 24
        {
            return Err(Error::Processing(
                "HEIC decode warning or unexpected RGB layout".into(),
            ));
        }
        let plane = symbol!(
            "image_get_plane_readonly2",
            unsafe extern "C" fn(Ptr, i32, *mut usize) -> *const u8
        );
        let mut stride = 0;
        let pixels = plane(image.0, CHANNEL, &mut stride);
        let row = w as usize * 3;
        if pixels.is_null()
            || stride < row
            || stride
                .checked_mul(h as usize)
                .is_none_or(|n| n > isize::MAX as usize)
        {
            return Err(Error::Processing("invalid HEIC plane".into()));
        }
        let mut rgb = RgbImage::new(w, h);
        for (y, dst) in rgb.as_mut().chunks_exact_mut(row).enumerate() {
            if y % 128 == 0 {
                cancel.check()?;
            }
            dst.copy_from_slice(std::slice::from_raw_parts(pixels.add(y * stride), row));
        }
        Ok(DynamicImage::ImageRgb8(rgb))
    }
}
