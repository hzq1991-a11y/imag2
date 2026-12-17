//! One synchronous frame per call. No global driver initialization at startup.
use super::{ImageCodec, Layout, alpha, codec::EncodeOptions, stream, yuv};
use imag2_core::{CancellationToken, Chroma, Error, Quantization, Result, SchedulerConfig, Speed};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Vendor {
    Nvidia,
    Intel,
}

#[repr(C)]
pub(super) struct Transcode {
    pub(super) src_hevc: i32,
    pub(super) dst_hevc: i32,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) depth: i32,
    pub(super) quality: i32,
    pub(super) speed: i32,
    pub(super) out_w: i32,
    pub(super) out_h: i32,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) xx: i32,
    pub(super) xy: i32,
    pub(super) yx: i32,
    pub(super) yy: i32,
    pub(super) quantization: i32,
}
const _: () = assert!(size_of::<Transcode>() == 64);

fn quantization(mode: Quantization) -> i32 {
    match mode {
        Quantization::Standard => 0,
        Quantization::Iq => 1,
        Quantization::IqPlus => 2,
    }
}

fn preset(speed: Speed) -> i32 {
    match speed {
        Speed::Fast => 1,
        Speed::Balanced => 4,
        Speed::Quality => 7,
    }
}

/// Alpha is a full-range luma plane, not RGB converted to limited-range YUV.
fn alpha_yuv(alpha: &image::GrayImage, depth: u8, cancel: &CancellationToken) -> Result<Vec<u8>> {
    cancel.check()?;
    let (w, h) = alpha.dimensions();
    if !(256..=8192).contains(&w) || !(256..=8192).contains(&h) || (w | h) & 1 != 0 {
        return Err(Error::Invalid(
            "HEVC alpha requires even dimensions from 256 through 8192".into(),
        ));
    }
    let length = yuv::extent(w as usize, h as usize, depth)?;
    let pixels = w as usize * h as usize;
    if alpha.as_raw().len() != pixels {
        return Err(Error::Invalid("invalid HEVC alpha plane length".into()));
    }
    let mut output = vec![0; length];
    if depth == 8 {
        output[..pixels].copy_from_slice(alpha.as_raw());
        output[pixels..].fill(128);
    } else {
        for (row, input) in output[..pixels * 2]
            .chunks_exact_mut(w as usize * 2)
            .zip(alpha.as_raw().chunks_exact(w as usize))
        {
            cancel.check()?;
            for (sample, &value) in row.as_chunks_mut::<2>().0.iter_mut().zip(input) {
                let value = u16::from(value);
                sample.copy_from_slice(&((value * 4 + value / 64) << 6).to_le_bytes());
            }
        }
        for sample in output[pixels * 2..].as_chunks_mut::<2>().0 {
            sample.copy_from_slice(&(512u16 << 6).to_le_bytes());
        }
    }
    cancel.check()?;
    Ok(output)
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
mod ffi {
    unsafe extern "C" {
        pub(super) fn imag2_nv_hevc_alpha(
            width: i32,
            height: i32,
            depth: i32,
            speed: i32,
            input: *const u8,
            len: usize,
            output: *mut u8,
            capacity: usize,
            written: *mut usize,
            error: *mut u8,
            error_cap: usize,
        ) -> i32;
        pub(super) fn imag2_vpl_hevc_alpha(
            width: i32,
            height: i32,
            depth: i32,
            speed: i32,
            input: *const u8,
            len: usize,
            output: *mut u8,
            capacity: usize,
            written: *mut usize,
            error: *mut u8,
            error_cap: usize,
        ) -> i32;
        pub(super) fn imag2_nv_transcode(
            t: *const super::Transcode,
            input: *const u8,
            len: usize,
            output: *mut u8,
            capacity: usize,
            written: *mut usize,
            error: *mut u8,
            error_cap: usize,
        ) -> i32;
        pub(super) fn imag2_vpl_transcode(
            t: *const super::Transcode,
            input: *const u8,
            len: usize,
            output: *mut u8,
            capacity: usize,
            written: *mut usize,
            error: *mut u8,
            error_cap: usize,
        ) -> i32;
        pub(super) fn imag2_nv(
            encode: i32,
            hevc: i32,
            w: i32,
            h: i32,
            depth: i32,
            quality: i32,
            speed: i32,
            quantization: i32,
            input: *const u8,
            len: usize,
            output: *mut u8,
            capacity: usize,
            written: *mut usize,
            error: *mut u8,
            error_cap: usize,
        ) -> i32;
        pub(super) fn imag2_vpl(
            encode: i32,
            hevc: i32,
            w: i32,
            h: i32,
            depth: i32,
            quality: i32,
            speed: i32,
            quantization: i32,
            input: *const u8,
            len: usize,
            output: *mut u8,
            capacity: usize,
            written: *mut usize,
            error: *mut u8,
            error_cap: usize,
        ) -> i32;
        #[cfg(test)]
        pub(super) fn imag2_vpl_probe(report: *mut u8, capacity: usize) -> i32;
        #[cfg(test)]
        pub(super) fn imag2_nv_alpha_encode(
            hevc: i32,
            depth: i32,
            input: *const u8,
            len: usize,
            output: *mut u8,
            capacity: usize,
            written: *mut usize,
            error: *mut u8,
            error_cap: usize,
        ) -> i32;
        #[cfg(test)]
        pub(super) fn imag2_nv_alpha_probe(
            hevc: i32,
            depth: i32,
            report: *mut u8,
            capacity: usize,
        ) -> i32;
        #[cfg(test)]
        pub(super) fn imag2_vpl_alpha_probe(
            hevc: i32,
            depth: i32,
            report: *mut u8,
            capacity: usize,
        ) -> i32;
    }
}

impl Vendor {
    pub const SUPPORTED: bool = cfg!(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc"
    ));
    pub fn name(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA Video Codec SDK 13.1 / CUDA 0",
            Self::Intel => "Intel oneVPL HW / D3D11",
        }
    }
    /// Encode independent HEVC alpha as raw Annex B, with fixed quality 100 and
    /// standard quantization. This entry point does not support AV1/AVIF alpha.
    pub fn encode_alpha(
        self,
        alpha: &image::GrayImage,
        depth: u8,
        speed: Speed,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let input = alpha_yuv(alpha, depth, cancel)?;
        cancel.check()?;
        let result = self.alpha_frame(alpha.dimensions(), depth, speed, &input);
        cancel.check()?;
        result
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    fn alpha_frame(
        self,
        (w, h): (u32, u32),
        depth: u8,
        speed: Speed,
        input: &[u8],
    ) -> Result<Vec<u8>> {
        // alpha_yuv validated dimensions, depth and input extent before allocation.
        let capacity = w as usize * h as usize * 4 + 1024 * 1024;
        let mut output = vec![0; capacity];
        let mut written = 0;
        let mut message = [0u8; 512];
        let call = match self {
            Self::Nvidia => ffi::imag2_nv_hevc_alpha,
            Self::Intel => ffi::imag2_vpl_hevc_alpha,
        };
        // SAFETY: separate live buffers match the synchronous, bounded C ABI;
        // both implementations validate dimensions/lengths and catch exceptions.
        let status = unsafe {
            call(
                w as i32,
                h as i32,
                depth.into(),
                preset(speed),
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                capacity,
                &mut written,
                message.as_mut_ptr(),
                message.len(),
            )
        };
        if status != 0 {
            let end = message
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(message.len());
            return Err(Error::Processing(format!(
                "{} HEVC alpha ({status}): {}",
                self.name(),
                String::from_utf8_lossy(&message[..end])
            )));
        }
        if written == 0 || written > capacity {
            return Err(Error::Processing("invalid HEVC alpha output length".into()));
        }
        output.truncate(written);
        if !output.starts_with(&[0, 0, 0, 1]) && !output.starts_with(&[0, 0, 1]) {
            return Err(Error::Processing("HEVC alpha output is not Annex B".into()));
        }
        Ok(output)
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    fn alpha_frame(self, _: (u32, u32), _: u8, _: Speed, _: &[u8]) -> Result<Vec<u8>> {
        Err(Error::Unavailable(
            "direct HEVC alpha SDK requires Windows x64 MSVC".into(),
        ))
    }
    pub fn encode_yuv(
        self,
        src: &[u8],
        size: (u32, u32),
        path: &Path,
        options: EncodeOptions,
        cancel: &CancellationToken,
    ) -> Result<()> {
        cancel.check()?;
        let mut bytes = self.frame(true, size, options, src, None)?;
        if self == Self::Intel && options.format == ImageCodec::Av1 {
            stream::intel_large_av1_level(&mut bytes, size, options.depth)?;
        }
        cancel.check()?;
        stream::mux(options.format, &bytes, path, size, options.depth)
    }
    pub fn decode_yuv(
        self,
        format: ImageCodec,
        path: &Path,
        layout: &Layout,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        cancel.check()?;
        let size = (layout.info.width, layout.info.height);
        let depth = layout.info.bits_per_channel;
        let src = stream::extract(format, path, layout)?;
        cancel.check()?;
        let options = EncodeOptions {
            format,
            depth,
            quality: 0,
            speed: Speed::Balanced,
            chroma: Chroma::Cs420,
            quantization: Quantization::Standard,
        };
        let bytes = self.frame(false, size, options, &src, None)?;
        drop(src);
        cancel.check()?;
        Ok(bytes)
    }
    /// Decode the two independently coded HEVC items with the selected device.
    /// Only the primary passes through YUV color conversion; alpha is raw Y.
    pub fn decode_alpha(
        self,
        path: &Path,
        layout: &Layout,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<image::DynamicImage> {
        let [primary, auxiliary] = alpha::extract(path, layout, limits, cancel)?;
        let size = (layout.info.width, layout.info.height);
        let depth = layout.info.bits_per_channel;
        let options = EncodeOptions {
            format: ImageCodec::Hevc,
            depth,
            quality: 0,
            speed: Speed::Balanced,
            chroma: Chroma::Cs420,
            quantization: Quantization::Standard,
        };
        let yuv = self.frame(false, size, options, &primary, None)?;
        drop(primary);
        cancel.check()?;
        let rgb = yuv::unpack(
            &yuv,
            size,
            depth,
            layout.matrix,
            layout.full_range,
            limits.backend_threads,
            cancel,
        )?;
        drop(yuv);
        let mut rgba = image::DynamicImage::ImageRgb8(rgb).into_rgba8();
        let yuv = self.frame(false, size, options, &auxiliary, None)?;
        drop(auxiliary);
        cancel.check()?;
        attach_alpha(&mut rgba, &yuv, depth, cancel)?;
        Ok(image::DynamicImage::ImageRgba8(rgba))
    }
    pub fn transcode(
        self,
        (format, path, layout): (ImageCodec, &Path, &Layout),
        region: &yuv::Region,
        output: &Path,
        options: EncodeOptions,
        cancel: &CancellationToken,
    ) -> Result<()> {
        cancel.check()?;
        let src = stream::extract(format, path, layout)?;
        cancel.check()?;
        let t = Transcode {
            src_hevc: (format == ImageCodec::Hevc).into(),
            dst_hevc: (options.format == ImageCodec::Hevc).into(),
            width: layout.info.width as i32,
            height: layout.info.height as i32,
            depth: options.depth.into(),
            quality: options.quality.into(),
            speed: preset(options.speed),
            out_w: region.size.0 as i32,
            out_h: region.size.1 as i32,
            x: region.origin[0],
            y: region.origin[1],
            xx: region.du[0],
            xy: region.dv[0],
            yx: region.du[1],
            yy: region.dv[1],
            quantization: quantization(options.quantization),
        };
        let mut bytes = self.frame(true, region.size, options, &src, Some(&t))?;
        drop(src);
        if self == Self::Intel && options.format == ImageCodec::Av1 {
            stream::intel_large_av1_level(&mut bytes, region.size, options.depth)?;
        }
        cancel.check()?;
        stream::mux(options.format, &bytes, output, region.size, options.depth)
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    fn frame(
        self,
        encode: bool,
        (w, h): (u32, u32),
        options: EncodeOptions,
        input: &[u8],
        transcode: Option<&Transcode>,
    ) -> Result<Vec<u8>> {
        let raw = yuv::extent(w as usize, h as usize, options.depth)?;
        if input.is_empty() || (encode && transcode.is_none() && input.len() != raw) {
            return Err(Error::Processing("invalid SDK frame input length".into()));
        }
        let capacity = if encode {
            w as usize * h as usize * 4 + 1024 * 1024
        } else {
            raw
        };
        let mut out = vec![0u8; capacity];
        let mut written = 0;
        let mut message = [0u8; 512];
        // SAFETY: all buffers are disjoint and live for this synchronous call. The
        // native functions check lengths, catch exceptions and retain no pointers.
        let status = unsafe {
            if let Some(t) = transcode {
                let call = match self {
                    Self::Nvidia => ffi::imag2_nv_transcode,
                    Self::Intel => ffi::imag2_vpl_transcode,
                };
                call(
                    t,
                    input.as_ptr(),
                    input.len(),
                    out.as_mut_ptr(),
                    capacity,
                    &mut written,
                    message.as_mut_ptr(),
                    message.len(),
                )
            } else {
                let call = match self {
                    Self::Nvidia => ffi::imag2_nv,
                    Self::Intel => ffi::imag2_vpl,
                };
                call(
                    encode.into(),
                    (options.format == ImageCodec::Hevc).into(),
                    w as i32,
                    h as i32,
                    options.depth.into(),
                    options.quality.into(),
                    preset(options.speed),
                    quantization(options.quantization),
                    input.as_ptr(),
                    input.len(),
                    out.as_mut_ptr(),
                    capacity,
                    &mut written,
                    message.as_mut_ptr(),
                    message.len(),
                )
            }
        };
        if status != 0 {
            let end = message
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(message.len());
            return Err(Error::Processing(format!(
                "{} ({status}): {}",
                self.name(),
                String::from_utf8_lossy(&message[..end])
            )));
        }
        if written == 0 || written > capacity || (!encode && written != raw) {
            return Err(Error::Processing("invalid SDK frame output length".into()));
        }
        out.truncate(written);
        Ok(out)
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    fn frame(
        self,
        _: bool,
        _: (u32, u32),
        _: EncodeOptions,
        _: &[u8],
        _: Option<&Transcode>,
    ) -> Result<Vec<u8>> {
        Err(Error::Unavailable(
            "direct video SDK requires Windows x64 MSVC".into(),
        ))
    }
}

/// Decode-only capability probe: checked-in bitstreams do not require the
/// selected device to have a working encoder to establish decoder support.
pub(super) fn test_alpha_decode(vendor: Vendor, depth: u8, threads: usize) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let primary = dir.path().join("primary.heic");
    let path = dir.path().join("alpha.heic");
    let (picture, auxiliary): (&[u8], &[u8]) = match depth {
        8 => (
            include_bytes!("alpha-primary-8.heic"),
            include_bytes!("alpha-plane-8.hevc"),
        ),
        10 => (
            include_bytes!("alpha-primary-10.heic"),
            include_bytes!("alpha-plane-10.hevc"),
        ),
        _ => return Err(Error::Invalid("HEIC alpha requires 8/10-bit depth".into())),
    };
    std::fs::write(&primary, picture)?;
    let cancel = CancellationToken::default();
    let limits = SchedulerConfig {
        backend_threads: threads,
        ..Default::default()
    };
    alpha::write(
        &primary,
        auxiliary,
        (512, 320),
        depth,
        &path,
        &Default::default(),
        &cancel,
    )?;
    let layout = ImageCodec::Hevc.inspect(&path, &limits)?;
    let actual = vendor
        .decode_alpha(&path, &layout, &limits, &cancel)?
        .into_rgba8();
    let expected = super::readback::decode_alpha(&path, &layout, &limits, &cancel)?.into_rgba8();
    for (pixel, reference) in actual.pixels().zip(expected.pixels()) {
        if pixel[3] != reference[3] || (0..3).any(|c| pixel[c].abs_diff(reference[c]) > 3) {
            return Err(Error::Processing(
                "HEIC hardware alpha decode differs from independent libheif reference".into(),
            ));
        }
    }
    Ok(())
}

fn attach_alpha(
    rgba: &mut image::RgbaImage,
    yuv: &[u8],
    depth: u8,
    cancel: &CancellationToken,
) -> Result<()> {
    cancel.check()?;
    let (w, h) = rgba.dimensions();
    if yuv.len() != yuv::extent(w as usize, h as usize, depth)? {
        return Err(Error::Processing(
            "invalid decoded HEIC alpha plane length".into(),
        ));
    }
    let stride = w as usize * if depth == 8 { 1 } else { 2 };
    for (row, luma) in rgba
        .as_mut()
        .chunks_exact_mut(w as usize * 4)
        .zip(yuv[..stride * h as usize].chunks_exact(stride))
    {
        cancel.check()?;
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            // libheif reduces native 10-bit alpha to 8 bits by truncation.
            // P010 stores the ten valid bits in the high bits of each word.
            pixel[3] = if depth == 8 { luma[x] } else { luma[x * 2 + 1] };
        }
    }
    cancel.check()
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::{Axis, Operation};
    use std::fs;

    #[test]
    fn decoded_alpha_uses_full_range_y_and_truncates_p010_without_changing_rgb() {
        let cancel = CancellationToken::default();
        for depth in [8, 10] {
            let mut rgba = image::RgbaImage::from_pixel(256, 256, image::Rgba([23, 57, 199, 0]));
            let mut plane = vec![0; yuv::extent(256, 256, depth).unwrap()];
            for i in 0..65536 {
                if depth == 8 {
                    plane[i] = i as u8;
                } else {
                    plane[i * 2..i * 2 + 2]
                        .copy_from_slice(&(((i % 1024) as u16) << 6).to_le_bytes());
                }
            }
            attach_alpha(&mut rgba, &plane, depth, &cancel).unwrap();
            for (i, pixel) in rgba.pixels().enumerate() {
                assert_eq!(&pixel.0[..3], &[23, 57, 199]);
                assert_eq!(
                    pixel[3],
                    if depth == 8 {
                        i as u8
                    } else {
                        ((i % 1024) >> 2) as u8
                    }
                );
            }
            assert!(attach_alpha(&mut rgba, &plane[..plane.len() - 1], depth, &cancel).is_err());
            let cancelled = CancellationToken::default();
            cancelled.cancel();
            assert!(attach_alpha(&mut rgba, &plane, depth, &cancelled).is_err());
        }
    }

    #[test]
    #[ignore = "requires NVIDIA/Intel HEVC hardware and pinned libheif reference"]
    fn dual_item_alpha_hardware_decode_matches_independent_reference() {
        for vendor in [Vendor::Nvidia, Vendor::Intel] {
            for depth in [8, 10] {
                println!("HEIC alpha decode: {} {depth}", vendor.name());
                test_alpha_decode(vendor, depth, 2).unwrap();
            }
        }
    }

    #[test]
    fn hevc_alpha_planes_preserve_full_range_and_neutral_chroma() {
        let alpha = image::GrayImage::from_fn(256, 256, |x, _| image::Luma([x as u8]));
        let cancel = CancellationToken::default();
        let pixels = 256 * 256;
        let nv12 = alpha_yuv(&alpha, 8, &cancel).unwrap();
        assert_eq!(nv12.len(), pixels * 3 / 2);
        assert_eq!(&nv12[..pixels], alpha.as_raw());
        assert!(nv12[pixels..].iter().all(|&value| value == 128));
        let p010 = alpha_yuv(&alpha, 10, &cancel).unwrap();
        assert_eq!(p010.len(), pixels * 3);
        for (sample, &value) in p010[..pixels * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .zip(alpha.as_raw())
        {
            let actual = u16::from_le_bytes([sample[0], sample[1]]);
            let value = u16::from(value);
            assert_eq!(actual >> 6, value * 4 + value / 64);
            assert_eq!(actual & 63, 0);
        }
        assert_eq!(u16::from_le_bytes([p010[510], p010[511]]), 1023 << 6);
        assert!(
            p010[pixels * 2..]
                .as_chunks::<2>()
                .0
                .iter()
                .all(|sample| u16::from_le_bytes([sample[0], sample[1]]) == 512 << 6)
        );
    }

    #[test]
    fn hevc_alpha_rejects_invalid_layout_and_cancelled_requests() {
        let cancel = CancellationToken::default();
        for (w, h) in [(0, 256), (254, 256), (256, 255), (257, 256), (8194, 256)] {
            assert!(alpha_yuv(&image::GrayImage::new(w, h), 8, &cancel).is_err());
        }
        let alpha = image::GrayImage::new(256, 256);
        for depth in [0, 9, 12, 16] {
            assert!(alpha_yuv(&alpha, depth, &cancel).is_err());
        }
        cancel.cancel();
        for vendor in [Vendor::Nvidia, Vendor::Intel] {
            assert!(matches!(
                vendor.encode_alpha(&alpha, 8, Speed::Balanced, &cancel),
                Err(Error::Cancelled)
            ));
        }
    }

    #[test]
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    #[ignore = "requires NVIDIA and Intel HEVC hardware; writes production raw alpha to temp"]
    fn hevc_alpha_production_raw_encode() {
        let root = tempfile::tempdir().unwrap().keep();
        println!("HEVC alpha raw artifacts: {}", root.display());
        let alpha = image::GrayImage::from_fn(512, 320, |x, y| {
            image::Luma([match x {
                0..64 => 0,
                64..128 => 255,
                128..384 => (x - 128) as u8,
                _ => (((x / 8 + y / 8) % 2) * 255) as u8,
            }])
        });
        fs::write(root.join("reference.gray"), alpha.as_raw()).unwrap();
        for (name, vendor) in [("nvidia", Vendor::Nvidia), ("intel", Vendor::Intel)] {
            for depth in [8, 10] {
                let raw = vendor
                    .encode_alpha(
                        &alpha,
                        depth,
                        Speed::Balanced,
                        &CancellationToken::default(),
                    )
                    .unwrap();
                let path = root.join(format!("{name}-{depth}.hevc"));
                fs::write(&path, &raw).unwrap();
                println!("{}: {} bytes", path.display(), raw.len());
            }
        }
    }

    #[test]
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    #[ignore = "requires NVENC; emits raw streams for independent monochrome checks"]
    fn alpha_monochrome_raw_probe() {
        use std::io::Write;
        let temporary = tempfile::tempdir().unwrap();
        let root = std::env::var_os("IMAG2_ALPHA_RAW_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| temporary.path().to_owned());
        fs::create_dir_all(&root).unwrap();
        let save = |name: &str, bytes: &[u8]| {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(root.join(name))
                .unwrap()
                .write_all(bytes)
                .unwrap();
        };
        let plane: Vec<u8> = (0..320)
            .flat_map(|y| {
                (0..512).map(move |x| match x {
                    0..64 => 0,
                    64..128 => 255,
                    128..384 => (x - 128) as u8,
                    _ => (((x / 8 + y / 8) % 2) * 255) as u8,
                })
            })
            .collect();
        save("reference.gray", &plane);
        for hevc in [0, 1] {
            for depth in [8, 10] {
                let mut input = if depth == 8 {
                    plane.clone()
                } else {
                    plane
                        .iter()
                        .flat_map(|&v| ((u16::from(v) * 4 + u16::from(v) / 64) << 6).to_le_bytes())
                        .collect()
                };
                if depth == 8 {
                    input.resize(512 * 320 * 3 / 2, 128);
                } else {
                    for _ in 0..512 * 320 / 2 {
                        input.extend_from_slice(&(512u16 << 6).to_le_bytes());
                    }
                }
                let mut output = vec![0u8; 2 * 1024 * 1024];
                let mut written = 0;
                let mut error = [0u8; 1024];
                // SAFETY: fixed-size, separate live buffers match the synchronous C ABI.
                let status = unsafe {
                    ffi::imag2_nv_alpha_encode(
                        hevc,
                        depth,
                        input.as_ptr(),
                        input.len(),
                        output.as_mut_ptr(),
                        output.len(),
                        &mut written,
                        error.as_mut_ptr(),
                        error.len(),
                    )
                };
                let end = error.iter().position(|&b| b == 0).unwrap_or(error.len());
                assert_eq!(status, 0, "{}", String::from_utf8_lossy(&error[..end]));
                assert!(written > 0 && written <= output.len());
                let name = format!("nv-{depth}.{}", if hevc == 1 { "hevc" } else { "obu" });
                save(&name, &output[..written]);
                println!(
                    "{}: {written} bytes; mono flag requires independent parser confirmation",
                    root.join(name).display()
                );
            }
        }
    }

    /// Unsupported monochrome is a diagnostic result, not a test failure.
    /// Successful initialization alone does not prove valid auxiliary output.
    #[test]
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    #[ignore = "requires NVIDIA and Intel hardware; reports monochrome initialization only"]
    fn alpha_monochrome_capability_probe() {
        let mut rows = Vec::new();
        for (vendor, call) in [
            (
                "nvidia",
                ffi::imag2_nv_alpha_probe as unsafe extern "C" fn(i32, i32, *mut u8, usize) -> i32,
            ),
            (
                "intel",
                ffi::imag2_vpl_alpha_probe as unsafe extern "C" fn(i32, i32, *mut u8, usize) -> i32,
            ),
        ] {
            for hevc in [0, 1] {
                for depth in [8, 10] {
                    println!("alpha init probe: {vendor} hevc={hevc} depth={depth}");
                    let mut buffer = vec![0u8; 16384];
                    // SAFETY: the bounded report lives through the synchronous diagnostic.
                    let status = unsafe { call(hevc, depth, buffer.as_mut_ptr(), buffer.len()) };
                    let end = buffer
                        .iter()
                        .position(|&b| b == 0)
                        .expect("terminated report");
                    let text = std::str::from_utf8(&buffer[..end]).unwrap();
                    println!("{text}");
                    rows.push(serde_json::json!({
                        "vendor": vendor, "hevc": hevc, "depth": depth,
                        "status": status, "report": text,
                    }));
                }
            }
        }
        if let Some(path) = std::env::var_os("IMAG2_ALPHA_PROBE_REPORT") {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .unwrap();
            file.write_all(serde_json::to_string_pretty(&rows).unwrap().as_bytes())
                .unwrap();
        }
        assert!(
            rows.iter().all(|row| row["status"] == 0),
            "diagnostic infrastructure failed"
        );
    }

    #[test]
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    #[ignore = "requires Intel oneVPL VPP on the integrated GPU"]
    fn vpl_vpp_capability_probe() {
        let mut report = vec![0u8; 32 * 1024];
        let status = unsafe { ffi::imag2_vpl_probe(report.as_mut_ptr(), report.len()) };
        assert_eq!(status, 0);
        let end = report.iter().position(|&b| b == 0).unwrap_or(report.len());
        println!("{}", String::from_utf8_lossy(&report[..end]));
    }

    // Rewrites one decoded NV12/P010 frame into the requested output window by
    // applying the same affine map plane by plane. Chroma uses the identical
    // steps on the half-resolution grid, which is what the GPU kernels do.
    fn permute(data: &[u8], size: (u32, u32), depth: u8, region: &yuv::Region) -> Vec<u8> {
        let bytes = if depth == 10 { 2usize } else { 1 };
        let (width, height) = (size.0 as usize, size.1 as usize);
        let stride = width * bytes;
        let chroma = width * height * bytes;
        let mut out = Vec::new();
        for scale in [1usize, 2] {
            let ow = region.size.0 as usize / scale;
            let oh = region.size.1 as usize / scale;
            let sample = if scale == 1 { bytes } else { 2 * bytes };
            for y in 0..oh {
                for x in 0..ow {
                    let sx = region.origin[0] / scale as i32
                        + region.du[0] * x as i32
                        + region.dv[0] * y as i32;
                    let sy = region.origin[1] / scale as i32
                        + region.du[1] * x as i32
                        + region.dv[1] * y as i32;
                    let pos = if scale == 1 {
                        sy as usize * stride + sx as usize * bytes
                    } else {
                        chroma + sy as usize * stride + sx as usize * 2 * bytes
                    };
                    out.extend_from_slice(&data[pos..pos + sample]);
                }
            }
        }
        out
    }

    #[test]
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    #[ignore = "requires Intel oneVPL VPP plus hardware AV1 encode/decode on the integrated GPU"]
    fn vpl_geometry_matches_host_permutations_including_p010_low_bits() {
        let vendor = Vendor::Intel;
        let token = CancellationToken::default();
        let size = (384, 320);
        let rgb = image::RgbImage::from_fn(size.0, size.1, |x, y| {
            image::Rgb([x as u8, (y * 5 + x * 3) as u8, (x ^ (y * 7)) as u8])
        });
        let crop = |width, height| Operation::Crop {
            x: 16,
            y: 8,
            width,
            height,
        };
        let transforms = [
            ("translated-crop", vec![crop(320, 256)]),
            (
                "rotate-90",
                vec![crop(320, 256), Operation::Rotate { degrees: 90 }],
            ),
            (
                "rotate-180",
                vec![crop(320, 256), Operation::Rotate { degrees: 180 }],
            ),
            (
                "rotate-270",
                vec![crop(320, 256), Operation::Rotate { degrees: 270 }],
            ),
            (
                "flip-horizontal",
                vec![
                    crop(320, 256),
                    Operation::Flip {
                        axis: Axis::Horizontal,
                    },
                ],
            ),
            (
                "flip-vertical",
                vec![
                    crop(320, 256),
                    Operation::Flip {
                        axis: Axis::Vertical,
                    },
                ],
            ),
            (
                "transpose",
                vec![
                    crop(320, 256),
                    Operation::Rotate { degrees: 90 },
                    Operation::Flip {
                        axis: Axis::Horizontal,
                    },
                ],
            ),
            (
                "antitranspose",
                vec![
                    crop(320, 256),
                    Operation::Rotate { degrees: 90 },
                    Operation::Flip {
                        axis: Axis::Vertical,
                    },
                ],
            ),
        ];
        for depth in [8, 10] {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("source.avif");
            let options = EncodeOptions {
                format: ImageCodec::Av1,
                depth,
                quality: 94,
                speed: Speed::Balanced,
                chroma: Chroma::Cs420,
                quantization: Quantization::Standard,
            };
            let raw = yuv::pack(&rgb, depth, 1, &token).unwrap();
            vendor
                .encode_yuv(&raw, rgb.dimensions(), &source, options, &token)
                .unwrap();
            let layout = options
                .format
                .inspect(&source, &Default::default())
                .unwrap();
            let data = vendor
                .decode_yuv(options.format, &source, &layout, &token)
                .unwrap();
            if depth == 10 {
                assert!(
                    data.as_chunks::<2>().0.iter().any(|s| s[0] & 0xc0 != 0),
                    "10-bit source lost its low bits"
                );
            }
            for (name, ops) in &transforms {
                let region = yuv::Region::plan(&layout, depth, ops).unwrap();
                // Every transform except the plain crop must take the VPP path.
                assert_eq!(region.translated(), *name == "translated-crop", "{name}");
                let gpu = dir.path().join(format!("{depth}-{name}-gpu.avif"));
                vendor
                    .transcode(
                        (options.format, &source, &layout),
                        &region,
                        &gpu,
                        options,
                        &token,
                    )
                    .unwrap();
                let reference = permute(&data, size, depth, &region);
                let host = dir.path().join(format!("{depth}-{name}-host.avif"));
                vendor
                    .encode_yuv(&reference, region.size, &host, options, &token)
                    .unwrap();
                let decode = |path: &std::path::Path| {
                    let layout = options.format.inspect(path, &Default::default()).unwrap();
                    assert_eq!((layout.info.width, layout.info.height), region.size);
                    let yuv = vendor
                        .decode_yuv(options.format, path, &layout, &token)
                        .unwrap();
                    yuv::unpack(
                        &yuv,
                        region.size,
                        depth,
                        layout.matrix,
                        layout.full_range,
                        1,
                        &token,
                    )
                    .unwrap()
                };
                let gpu_rgb = decode(&gpu);
                let host_rgb = decode(&host);
                if gpu_rgb.as_raw() != host_rgb.as_raw() {
                    let mut differing = 0usize;
                    let mut worst = 0u8;
                    for (a, b) in gpu_rgb.as_raw().iter().zip(host_rgb.as_raw()) {
                        if a != b {
                            differing += 1;
                            worst = worst.max(a.abs_diff(*b));
                        }
                    }
                    panic!("{depth}-bit {name}: {differing} channels differ, worst {worst}");
                }
            }
        }
    }

    #[test]
    #[ignore = "requires NVDEC, CUDA JIT and NVENC on GPU 0"]
    fn cuda_iq_matches_host_and_changes_the_encoded_frame() {
        let vendor = Vendor::Nvidia;
        let token = CancellationToken::default();
        let dir = tempfile::tempdir().unwrap();
        let rgb = image::RgbImage::from_fn(390, 354, |x, y| {
            let luma = if x < 160 {
                (x + y) / 4
            } else {
                (x * 53 + y * 127) & 255
            };
            image::Rgb([luma as u8; 3])
        });
        for depth in [8, 10] {
            let source = dir.path().join(format!("source-{depth}.avif"));
            let standard = EncodeOptions {
                format: ImageCodec::Av1,
                depth,
                quality: 75,
                speed: Speed::Fast,
                chroma: Chroma::Cs420,
                quantization: Quantization::Standard,
            };
            let raw = yuv::pack(&rgb, depth, 1, &token).unwrap();
            vendor
                .encode_yuv(&raw, rgb.dimensions(), &source, standard, &token)
                .unwrap();
            let layout = standard
                .format
                .inspect(&source, &Default::default())
                .unwrap();
            let decoded = vendor
                .decode_yuv(standard.format, &source, &layout, &token)
                .unwrap();
            let crop = Operation::Crop {
                x: 14,
                y: 8,
                width: 322,
                height: 274,
            };
            for (index, ops) in [
                vec![],
                vec![crop.clone()],
                vec![crop, Operation::Rotate { degrees: 90 }],
            ]
            .into_iter()
            .enumerate()
            {
                let region = yuv::Region::plan(&layout, depth, &ops).unwrap();
                let reference = permute(&decoded, rgb.dimensions(), depth, &region);
                let mut outputs = Vec::new();
                for quantization in [
                    Quantization::Standard,
                    Quantization::Iq,
                    Quantization::IqPlus,
                ] {
                    let options = EncodeOptions {
                        quantization,
                        ..standard
                    };
                    let tag = format!("{depth}-{index}-{quantization:?}");
                    let gpu = dir.path().join(format!("gpu-{tag}.avif"));
                    let host = dir.path().join(format!("host-{tag}.avif"));
                    vendor
                        .transcode(
                            (standard.format, &source, &layout),
                            &region,
                            &gpu,
                            options,
                            &token,
                        )
                        .unwrap();
                    vendor
                        .encode_yuv(&reference, region.size, &host, options, &token)
                        .unwrap();
                    let bytes = fs::read(gpu).unwrap();
                    assert!(
                        bytes == fs::read(host).unwrap(),
                        "host/device mismatch: {tag}"
                    );
                    assert!(!outputs.contains(&bytes), "unchanged stream: {tag}");
                    outputs.push(bytes);
                }
            }
        }
    }

    #[test]
    #[ignore = "requires NVDEC, CUDA JIT and NVENC on GPU 0"]
    fn cuda_encoded_frames_match_host_permutations_including_p010_low_bits() {
        let vendor = Vendor::Nvidia;
        let token = CancellationToken::default();
        let rgb = image::RgbImage::from_fn(350, 302, |x, y| {
            image::Rgb([x as u8, (y * 7 + x) as u8, (x * y) as u8])
        });
        for depth in [8, 10] {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("source.heic");
            let options = EncodeOptions {
                format: ImageCodec::Hevc,
                quality: 94,
                speed: Speed::Balanced,
                depth,
                chroma: Chroma::Cs420,
                quantization: Quantization::Standard,
            };
            let raw = yuv::pack(&rgb, depth, 1, &token).unwrap();
            vendor
                .encode_yuv(&raw, rgb.dimensions(), &source, options, &token)
                .unwrap();
            let layout = options
                .format
                .inspect(&source, &Default::default())
                .unwrap();
            let data = vendor
                .decode_yuv(options.format, &source, &layout, &token)
                .unwrap();
            if depth == 10 {
                assert!(
                    data.as_chunks::<2>()
                        .0
                        .iter()
                        .any(|sample| sample[0] & 0xc0 != 0)
                );
            }
            let target = EncodeOptions {
                format: ImageCodec::Av1,
                ..options
            };
            for (i, op) in [
                Operation::Rotate { degrees: 90 },
                Operation::Rotate { degrees: 180 },
                Operation::Rotate { degrees: 270 },
                Operation::Flip {
                    axis: Axis::Horizontal,
                },
                Operation::Flip {
                    axis: Axis::Vertical,
                },
            ]
            .into_iter()
            .enumerate()
            {
                let ops = [
                    Operation::Crop {
                        x: 10,
                        y: 6,
                        width: 318,
                        height: 278,
                    },
                    op,
                ];
                let region = yuv::Region::plan(&layout, depth, &ops).unwrap();
                let gpu = dir.path().join(format!("gpu-{i}.avif"));
                vendor
                    .transcode(
                        (options.format, &source, &layout),
                        &region,
                        &gpu,
                        target,
                        &token,
                    )
                    .unwrap();
                let mut reference = Vec::new();
                let bytes = if depth == 10 { 2 } else { 1 };
                for s in [1, 2] {
                    let (w, h) = (318 / s, 278 / s);
                    let start = if s == 1 { 0 } else { 350 * 302 };
                    for y in 0..region.size.1 as usize / s {
                        for x in 0..region.size.0 as usize / s {
                            let (u, v) = match i {
                                0 => (y, h - 1 - x),
                                1 => (w - 1 - x, h - 1 - y),
                                2 => (w - 1 - y, x),
                                3 => (w - 1 - x, y),
                                _ => (x, h - 1 - y),
                            };
                            let pos = (start + (6 / s + v) * 350 + 10 + u * s) * bytes;
                            reference.extend_from_slice(&data[pos..pos + s * bytes]);
                        }
                    }
                }
                let host = dir.path().join(format!("host-{i}.avif"));
                vendor
                    .encode_yuv(&reference, region.size, &host, target, &token)
                    .unwrap();
                assert!(
                    fs::read(gpu).unwrap() == fs::read(host).unwrap(),
                    "{depth}-bit transform {i}"
                );
            }
        }
    }
}
