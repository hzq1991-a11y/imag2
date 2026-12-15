//! One synchronous frame per call. No global driver initialization at startup.
use super::{ImageCodec, Layout, codec::EncodeOptions, stream, yuv};
use imag2_core::{CancellationToken, Chroma, Error, Quantization, Result, Speed};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Vendor {
    Nvidia,
    Intel,
}

#[repr(C)]
struct Transcode {
    src_hevc: i32,
    dst_hevc: i32,
    width: i32,
    height: i32,
    depth: i32,
    quality: i32,
    speed: i32,
    out_w: i32,
    out_h: i32,
    x: i32,
    y: i32,
    xx: i32,
    xy: i32,
    yx: i32,
    yy: i32,
    quantization: i32,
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

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
mod ffi {
    unsafe extern "C" {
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
    pub fn encode_yuv(
        self,
        src: &[u8],
        size: (u32, u32),
        path: &Path,
        options: EncodeOptions,
        cancel: &CancellationToken,
    ) -> Result<()> {
        cancel.check()?;
        let bytes = self.frame(true, size, options, src, None)?;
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
        let bytes = self.frame(true, region.size, options, &src, Some(&t))?;
        drop(src);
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

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::{Axis, Operation};
    use std::fs;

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
