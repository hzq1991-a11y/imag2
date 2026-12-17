//! NVIDIA JPEG Hybrid (CUDA + CPU) decoder seam. The native routine validates
//! and decodes one baseline JPEG to NV12; the same full-range BT.601 conversion
//! as the Intel path produces host RGB8. NVIDIA provides no producer here.
use super::jpeg_native::color;
use imag2_core::{CancellationToken, Error, ErrorKind, Result};
use image::RgbImage;

const MAX_BYTES: usize = 512 * 1024 * 1024;

fn raw_lengths(width: u32, height: u32) -> Result<usize> {
    if !(16..=8192).contains(&width) || !(16..=8192).contains(&height) || (width | height) & 1 != 0
    {
        return Err(Error::Invalid(
            "NVIDIA JPEG Hybrid requires even dimensions from 16 through 8192".into(),
        ));
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "JPEG extent overflow"))?;
    let rgb = pixels
        .checked_mul(3)
        .filter(|&n| n <= MAX_BYTES)
        .ok_or_else(|| {
            Error::coded(
                ErrorKind::BudgetExceeded,
                "JPEG exceeds 512 MiB RGB buffer limit",
            )
        })?;
    Ok(rgb / 2)
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
unsafe extern "C" {
    fn imag2_nv_jpeg_decode(
        width: i32,
        height: i32,
        input: *const u8,
        input_len: usize,
        output: *mut u8,
        capacity: usize,
        error: *mut u8,
        error_cap: usize,
    ) -> i32;
}

pub(crate) fn decode_rgb8(
    data: &[u8],
    size: (u32, u32),
    threads: usize,
    cancel: &CancellationToken,
) -> Result<RgbImage> {
    cancel.check()?;
    let (width, height) = size;
    let raw_len = raw_lengths(width, height)?;
    if data.len() > MAX_BYTES {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "JPEG input exceeds 512 MiB byte limit",
        ));
    }
    if data.len() < 4 || !data.starts_with(&[0xff, 0xd8]) || !data.ends_with(&[0xff, 0xd9]) {
        return Err(Error::Invalid("invalid JPEG input".into()));
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    {
        let mut raw = Vec::new();
        raw.try_reserve_exact(raw_len).map_err(|_| {
            Error::coded(
                ErrorKind::BudgetExceeded,
                "NVIDIA JPEG Hybrid could not allocate its NV12 output",
            )
        })?;
        raw.resize(raw_len, 0);
        let mut error = [0u8; 512];
        // SAFETY: validated extents bound every pointer slice. Both buffers stay
        // alive for the synchronous native call; the production routine checks
        // its status and all driver calls before reporting success. Cancellation
        // cannot interrupt the native call, and is checked on both sides.
        let status = unsafe {
            imag2_nv_jpeg_decode(
                width as i32,
                height as i32,
                data.as_ptr(),
                data.len(),
                raw.as_mut_ptr(),
                raw.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        cancel.check()?;
        if status != 0 {
            let end = error
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(error.len());
            let message = String::from_utf8_lossy(&error[..end]);
            return Err(Error::Processing(if message.is_empty() {
                "NVIDIA JPEG Hybrid decode failed".into()
            } else {
                format!("NVIDIA JPEG Hybrid decode failed: {message}")
            }));
        }
        color::unpack(&raw, size, threads, cancel)
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    {
        let _ = (data, width, height, threads);
        Err(Error::Unavailable(
            "NVIDIA JPEG Hybrid requires Windows x64 MSVC and NVIDIA drivers".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_jpeg_buffer_limits_are_checked_before_native_calls() {
        assert_eq!(raw_lengths(16, 16).unwrap(), 384);
        assert_eq!(raw_lengths(8192, 8192).unwrap(), 100_663_296);
        for (width, height) in [(14, 16), (17, 16), (8194, 16), (16, 15)] {
            assert_eq!(
                raw_lengths(width, height).unwrap_err().kind(),
                ErrorKind::InvalidRequest
            );
        }
        let cancel = CancellationToken::default();
        assert!(matches!(
            decode_rgb8(&vec![0; MAX_BYTES + 1], (16, 16), 1, &cancel)
                .unwrap_err()
                .kind(),
            ErrorKind::BudgetExceeded
        ));
        assert_eq!(
            decode_rgb8(&[0; 4], (16, 16), 1, &cancel)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidRequest
        );
        cancel.cancel();
        assert_eq!(
            decode_rgb8(&[0xff, 0xd8, 0xff, 0xd9], (16, 16), 1, &cancel)
                .unwrap_err()
                .kind(),
            ErrorKind::Cancelled
        );
    }

    #[test]
    #[ignore = "requires NVIDIA JPEG Hybrid (CUDA+CPU) and NVIDIA drivers"]
    fn corrupt_payload_is_rejected_without_poisoning_the_next_decode() {
        let bytes = include_bytes!("jpeg-baseline-420.jpg");
        let cancel = CancellationToken::default();
        let before = decode_rgb8(bytes, (512, 288), 2, &cancel).unwrap();
        // Keep a syntactically valid EOI while removing compressed data so the
        // strict NVIDIA decoder itself, not the host profile parser, rejects it.
        let mut truncated = bytes[..bytes.len() - 24].to_vec();
        truncated.extend_from_slice(&[0xff, 0xd9]);
        assert!(
            decode_rgb8(&truncated, (512, 288), 2, &cancel).is_err(),
            "a truncated scan must not be accepted as a successful decode"
        );
        // Failure evicts the cached context; a subsequent call must recover.
        let after = decode_rgb8(bytes, (512, 288), 2, &cancel).unwrap();
        assert_eq!(before.as_raw(), after.as_raw());
    }

    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    #[test]
    #[ignore = "requires NVIDIA JPEG Hybrid; concurrent context borrowers and explicit shutdown"]
    fn shared_context_concurrent_failure_recovery_and_shutdown() {
        unsafe extern "C" {
            fn imag2_nv_jpeg_release_idle() -> i32;
        }
        let bytes = include_bytes!("jpeg-baseline-420.jpg");
        let cancel = CancellationToken::default();
        let reference = decode_rgb8(bytes, (512, 288), 2, &cancel).unwrap();
        let mut truncated = bytes[..bytes.len() - 24].to_vec();
        truncated.extend_from_slice(&[0xff, 0xd9]);
        let barrier = std::sync::Barrier::new(3);
        std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for worker in 0..3 {
                let (barrier, reference, truncated, cancel) =
                    (&barrier, &reference, &truncated, &cancel);
                workers.push(scope.spawn(move || {
                    barrier.wait();
                    for round in 0..4 {
                        if worker == 0 && round == 1 {
                            assert!(decode_rgb8(truncated, (512, 288), 2, cancel).is_err());
                        }
                        let actual = decode_rgb8(bytes, (512, 288), 2, cancel).unwrap();
                        assert_eq!(actual.as_raw(), reference.as_raw());
                    }
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        // SAFETY: all native borrowers above have joined. Release is idempotent;
        // a later decode must reacquire and recreate the primary context.
        assert_eq!(unsafe { imag2_nv_jpeg_release_idle() }, 0);
        assert_eq!(unsafe { imag2_nv_jpeg_release_idle() }, 0);
        let after = decode_rgb8(bytes, (512, 288), 2, &cancel).unwrap();
        assert_eq!(after.as_raw(), reference.as_raw());
        assert_eq!(unsafe { imag2_nv_jpeg_release_idle() }, 0);
    }
}
