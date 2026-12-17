//! Intel hardware JPEG seam. Raw frames use full-range BT.601 NV12, not the
//! limited-range BT.709 used by the AVIF/HEIC adapters. No software fallback.
use imag2_core::{CancellationToken, Error, ErrorKind, Result};

pub(crate) mod color;

const MAX_BYTES: usize = 512 * 1024 * 1024;

fn lengths(width: u32, height: u32) -> Result<(usize, usize)> {
    if !(16..=8192).contains(&width) || !(16..=8192).contains(&height) || (width | height) & 1 != 0
    {
        return Err(Error::Invalid(
            "Intel JPEG requires even dimensions from 16 through 8192".into(),
        ));
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "JPEG extent overflow"))?;
    let rgb = pixels
        .checked_mul(3)
        .filter(|&n| n <= MAX_BYTES)
        .ok_or_else(|| {
            Error::coded(ErrorKind::BudgetExceeded, "JPEG exceeds 512 MiB byte limit")
        })?;
    Ok((rgb, rgb / 2))
}

fn buffer(length: usize) -> Result<Vec<u8>> {
    if length > MAX_BYTES {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "JPEG exceeds 512 MiB byte limit",
        ));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| Error::coded(ErrorKind::BudgetExceeded, "JPEG allocation failed"))?;
    bytes.resize(length, 0);
    Ok(bytes)
}

fn uninit_buffer(length: usize) -> Result<Vec<std::mem::MaybeUninit<u8>>> {
    if length > MAX_BYTES {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "JPEG exceeds 512 MiB byte limit",
        ));
    }
    let mut bytes = Vec::<std::mem::MaybeUninit<u8>>::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| Error::coded(ErrorKind::BudgetExceeded, "JPEG allocation failed"))?;
    // SAFETY: an uninitialized u8 is a valid MaybeUninit<u8>. The allocation
    // size is charged above, and no byte is read before the native call fills
    // it and reports a validated length.
    unsafe {
        bytes.set_len(length);
    }
    Ok(bytes)
}

pub(crate) fn encode_rgb8(
    image: &image::RgbImage,
    quality: u8,
    threads: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    cancel.check()?;
    let (width, height) = image.dimensions();
    let (rgb_len, _) = lengths(width, height)?;
    if image.as_raw().len() != rgb_len || !(1..=100).contains(&quality) {
        return Err(Error::Invalid(
            "invalid JPEG RGB input length or quality".into(),
        ));
    }
    let raw = color::pack(image, threads, cancel)?;
    let capacity = encoded_capacity(width, height)?;
    call(true, width, height, quality, &raw, capacity, cancel)
}

fn encoded_capacity(width: u32, height: u32) -> Result<usize> {
    let pixels = width as usize * height as usize;
    // Eight bytes per pixel plus headers bounds baseline JPEG's worst case
    // without allocating the global 512 MiB limit for a small picture.
    pixels
        .checked_mul(8)
        .and_then(|n| n.checked_add(65536))
        .filter(|&n| n <= MAX_BYTES)
        .ok_or_else(|| {
            Error::coded(
                ErrorKind::BudgetExceeded,
                "JPEG encoded capacity exceeds 512 MiB",
            )
        })
}

/// Caller validates the same byte slice as baseline interleaved YCbCr 4:2:0.
/// Native DecodeHeader independently checks profile, chroma and dimensions.
pub(crate) fn decode_rgb8(
    data: &[u8],
    size: (u32, u32),
    threads: usize,
    cancel: &CancellationToken,
) -> Result<image::RgbImage> {
    cancel.check()?;
    let (width, height) = size;
    let (_, raw_len) = lengths(width, height)?;
    if data.len() > MAX_BYTES {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "JPEG input exceeds 512 MiB byte limit",
        ));
    }
    if data.len() < 4 || !data.starts_with(&[0xff, 0xd8]) || !data.ends_with(&[0xff, 0xd9]) {
        return Err(Error::Invalid("invalid JPEG input".into()));
    }
    let raw = call(false, width, height, 95, data, raw_len, cancel)?;
    if raw.len() != raw_len {
        return Err(Error::Processing(
            "Intel JPEG returned an invalid NV12 extent".into(),
        ));
    }
    color::unpack(&raw, size, threads, cancel)
}

/// Re-encode a strict baseline JPEG straight from the Intel decoder's D3D11
/// NV12 surface into the Intel encoder. Returns the JPEG and the original
/// decoded NV12 samples for an independent RGB quality check. The caller must
/// already have checked that the source has no orientation to apply and no
/// requested operations.
pub(crate) fn transcode_rgb8(
    data: &[u8],
    size: (u32, u32),
    quality: u8,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, Vec<u8>)> {
    cancel.check()?;
    let (width, height) = size;
    lengths(width, height)?;
    if data.len() > MAX_BYTES {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "JPEG input exceeds 512 MiB byte limit",
        ));
    }
    if data.len() < 4
        || !data.starts_with(&[0xff, 0xd8])
        || !data.ends_with(&[0xff, 0xd9])
        || !(1..=100).contains(&quality)
    {
        return Err(Error::Invalid(
            "invalid JPEG transcode input, size or quality".into(),
        ));
    }
    let capacity = encoded_capacity(width, height)?;
    let raw_len = lengths(width, height)?.1;
    call_transcode(
        width, height, quality, data, capacity, raw_len, None, cancel,
    )
}

/// Decode, crop/rotate/mirror through oneVPL VPP in D3D11 memory, then encode
/// the transformed NV12 surface directly as JPEG. `region.size` is the final
/// output extent and the returned NV12 reference has that visible extent.
pub(crate) fn transcode_rgb8_region(
    data: &[u8],
    size: (u32, u32),
    quality: u8,
    region: &super::yuv::Region,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, Vec<u8>)> {
    cancel.check()?;
    let (width, height) = size;
    let (out_w, out_h) = region.size;
    lengths(width, height)?;
    lengths(out_w, out_h)?;
    if data.len() > MAX_BYTES {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "JPEG input exceeds 512 MiB byte limit",
        ));
    }
    if data.len() < 4
        || !data.starts_with(&[0xff, 0xd8])
        || !data.ends_with(&[0xff, 0xd9])
        || !(1..=100).contains(&quality)
    {
        return Err(Error::Invalid(
            "invalid JPEG transformed transcode input, size or quality".into(),
        ));
    }
    let capacity = encoded_capacity(width, height)?;
    let raw_len = lengths(out_w, out_h)?.1;
    let transform = super::native::Transcode {
        src_hevc: 0,
        dst_hevc: 0,
        width: width as i32,
        height: height as i32,
        depth: 8,
        quality: i32::from(quality),
        speed: 0,
        out_w: out_w as i32,
        out_h: out_h as i32,
        x: region.origin[0],
        y: region.origin[1],
        xx: region.du[0],
        xy: region.dv[0],
        yx: region.du[1],
        yy: region.dv[1],
        quantization: 0,
    };
    call_transcode(
        width,
        height,
        quality,
        data,
        capacity,
        raw_len,
        Some(&transform),
        cancel,
    )
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
unsafe extern "C" {
    fn imag2_vpl_jpeg(
        encode: i32,
        width: i32,
        height: i32,
        quality: i32,
        input: *const u8,
        input_len: usize,
        output: *mut u8,
        capacity: usize,
        written: *mut usize,
        error: *mut u8,
        error_cap: usize,
    ) -> i32;
    fn imag2_vpl_jpeg_transcode(
        width: i32,
        height: i32,
        quality: i32,
        input: *const u8,
        input_len: usize,
        output: *mut u8,
        capacity: usize,
        reference: *mut u8,
        reference_capacity: usize,
        written: *mut usize,
        error: *mut u8,
        error_cap: usize,
    ) -> i32;
    fn imag2_vpl_jpeg_transcode_region(
        transform: *const super::native::Transcode,
        quality: i32,
        input: *const u8,
        input_len: usize,
        output: *mut u8,
        capacity: usize,
        reference: *mut u8,
        reference_capacity: usize,
        written: *mut usize,
        error: *mut u8,
        error_cap: usize,
    ) -> i32;
}

#[allow(clippy::too_many_arguments)]
fn call(
    encode: bool,
    width: u32,
    height: u32,
    quality: u8,
    input: &[u8],
    capacity: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    cancel.check()?;
    if input.is_empty() {
        return Err(Error::Invalid("invalid JPEG native buffer length".into()));
    }
    if input.len() > MAX_BYTES || capacity == 0 || capacity > MAX_BYTES {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "JPEG native buffer exceeds capacity limit",
        ));
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    {
        // MFX writes the encoded bytes, or copies the complete NV12 frame. Do
        // not zero-fill the worst-case JPEG capacity (up to 512 MiB) first.
        let mut output = uninit_buffer(capacity)?;
        let mut written = 0;
        let mut error = [0u8; 256];
        // Buffers remain alive until the native call returns. Successful work
        // is synchronized; on failure, session closure aborts outstanding tasks
        // before the driver-visible buffers can be dropped.
        let status = unsafe {
            imag2_vpl_jpeg(
                i32::from(encode),
                width as i32,
                height as i32,
                i32::from(quality),
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr().cast::<u8>(),
                output.len(),
                &mut written,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        cancel.check()?;
        if status != 0 {
            let end = error.iter().position(|&c| c == 0).unwrap_or(error.len());
            return Err(Error::Processing(
                String::from_utf8_lossy(&error[..end]).into_owned(),
            ));
        }
        if written == 0 || written > output.len() {
            return Err(Error::Processing(
                "Intel JPEG returned an invalid output length".into(),
            ));
        }
        // SAFETY: the successful native call initialized exactly `written`
        // bytes (encode validates both JPEG markers; decode requires the full
        // NV12 extent). Vec<MaybeUninit<u8>> and Vec<u8> have the same layout
        // and allocator request. Only the initialized prefix becomes the length.
        Ok(unsafe { initialized(output, written) })
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    {
        let _ = (encode, width, height, quality);
        Err(Error::Unavailable(
            "Intel JPEG requires Windows x64 MSVC and Intel D3D11 hardware".into(),
        ))
    }
}

/// SAFETY: the successful native call must initialize the first `written`
/// bytes, and `output.len()` must be at least `written`.
unsafe fn initialized(mut output: Vec<std::mem::MaybeUninit<u8>>, written: usize) -> Vec<u8> {
    debug_assert!(written <= output.len());
    // Vec<MaybeUninit<u8>> and Vec<u8> have the same layout and allocator
    // request. Only the initialized prefix becomes the safe vector's length.
    unsafe {
        let bytes =
            Vec::from_raw_parts(output.as_mut_ptr().cast::<u8>(), written, output.capacity());
        std::mem::forget(output);
        bytes
    }
}

#[allow(clippy::too_many_arguments)]
fn call_transcode(
    width: u32,
    height: u32,
    quality: u8,
    input: &[u8],
    capacity: usize,
    raw_len: usize,
    transform: Option<&super::native::Transcode>,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, Vec<u8>)> {
    cancel.check()?;
    let expected_raw = if let Some(t) = transform {
        lengths(t.out_w as u32, t.out_h as u32)?.1
    } else {
        lengths(width, height)?.1
    };
    if input.is_empty() || raw_len != expected_raw {
        return Err(Error::Invalid(
            "invalid JPEG transcode native buffer length".into(),
        ));
    }
    if input.len() > MAX_BYTES || capacity == 0 || capacity > MAX_BYTES {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "JPEG native buffer exceeds capacity limit",
        ));
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    {
        let mut output = uninit_buffer(capacity)?;
        let mut reference = uninit_buffer(raw_len)?;
        let mut written = 0;
        let mut error = [0u8; 256];
        let status = unsafe {
            if let Some(t) = transform {
                imag2_vpl_jpeg_transcode_region(
                    t,
                    i32::from(quality),
                    input.as_ptr(),
                    input.len(),
                    output.as_mut_ptr().cast::<u8>(),
                    output.len(),
                    reference.as_mut_ptr().cast::<u8>(),
                    reference.len(),
                    &mut written,
                    error.as_mut_ptr(),
                    error.len(),
                )
            } else {
                imag2_vpl_jpeg_transcode(
                    width as i32,
                    height as i32,
                    i32::from(quality),
                    input.as_ptr(),
                    input.len(),
                    output.as_mut_ptr().cast::<u8>(),
                    output.len(),
                    reference.as_mut_ptr().cast::<u8>(),
                    reference.len(),
                    &mut written,
                    error.as_mut_ptr(),
                    error.len(),
                )
            }
        };
        cancel.check()?;
        if status != 0 {
            let end = error.iter().position(|&c| c == 0).unwrap_or(error.len());
            return Err(Error::Processing(
                String::from_utf8_lossy(&error[..end]).into_owned(),
            ));
        }
        if written == 0 || written > output.len() {
            return Err(Error::Processing(
                "Intel JPEG transcode returned an invalid output length".into(),
            ));
        }
        // SAFETY: on success the native seam validates and writes `written`
        // encoded bytes and the complete visible NV12 frame (raw_len bytes).
        Ok(unsafe {
            (
                initialized(output, written),
                initialized(reference, raw_len),
            )
        })
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    {
        let _ = (quality, capacity);
        Err(Error::Unavailable(
            "Intel JPEG requires Windows x64 MSVC and Intel D3D11 hardware".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_budget_rejects_before_allocating() {
        assert_eq!(
            uninit_buffer(MAX_BYTES + 1).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
        assert_eq!(
            call(
                false,
                16,
                16,
                95,
                &[1],
                MAX_BYTES + 1,
                &CancellationToken::default()
            )
            .unwrap_err()
            .kind(),
            ErrorKind::BudgetExceeded
        );
    }

    #[test]
    fn dimension_boundaries_preserve_input_classification() {
        assert_eq!(lengths(16, 16).unwrap(), (768, 384));
        assert_eq!(lengths(8192, 8192).unwrap(), (201326592, 100663296));
        for size in [(14, 16), (17, 16), (16, 8194)] {
            assert_eq!(
                lengths(size.0, size.1).unwrap_err().kind(),
                ErrorKind::InvalidRequest
            );
        }
    }
}
