//! Select a single transport before probing. Never retry through another codec.
use super::{ImageCodec, Layout, avif, heic, native::Vendor, readback};
use crate::VipsBackend;
use imag2_core::{
    CancellationToken, Chroma, Error, ErrorKind, Quantization, Result, SchedulerConfig, Speed,
};
use image::{DynamicImage, RgbImage};
use std::{
    env, fs,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(super) struct EncodeOptions {
    pub format: ImageCodec,
    pub depth: u8,
    pub quality: u8,
    pub speed: Speed,
    pub chroma: Chroma,
    pub quantization: Quantization,
}

pub(super) struct Codec {
    transport: Transport,
    pub version: String,
}
enum Transport {
    Direct(Vendor),
    Ffmpeg(PathBuf),
}

pub fn ffmpeg_path() -> Result<PathBuf> {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let path = match env::var_os("IMAG2_FFMPEG") {
        Some(p) => imag2_core::native_path(p),
        None => crate::runtime::roots()
            .into_iter()
            .flat_map(|root| {
                [
                    root.join("bin"),
                    root.join("ffmpeg-9.1").join("bin"),
                    root.join("ffmpeg").join("bin"),
                ]
            })
            .chain(crate::runtime::system_dirs())
            .map(|p| p.join(name))
            .find(|p| p.is_file())
            .ok_or_else(|| {
                Error::Unavailable(
                    "FFmpeg missing from PATH. Set IMAG2_FFMPEG to an absolute executable path"
                        .into(),
                )
            })?,
    };
    if !path.is_absolute()
        || !path.is_file()
        || (cfg!(windows)
            && !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
    {
        return Err(Error::Unavailable(format!(
            "invalid IMAG2_FFMPEG executable: {}",
            path.display()
        )));
    }
    Ok(path)
}

fn run(cmd: &mut Command, cancel: &CancellationToken, action: &str) -> Result<()> {
    cancel.check()?;
    let mut log = tempfile::tempfile()?;
    cmd.stderr(log.try_clone()?).env_remove("FFREPORT");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| {
        Error::Unavailable(format!(
            "{action}: {}: {e}",
            cmd.get_program().to_string_lossy()
        ))
    })?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                cancel.check()?;
                if status.success() {
                    return Ok(());
                }
                log.rewind()?;
                let mut bytes = Vec::new();
                log.take(1536).read_to_end(&mut bytes)?;
                return Err(Error::Processing(format!(
                    "{action} ({status}): {}",
                    String::from_utf8_lossy(&bytes).trim()
                )));
            }
            Ok(None) if !cancel.is_cancelled() && start.elapsed() < Duration::from_secs(30) => {
                thread::sleep(Duration::from_millis(10))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                cancel.check()?;
                result?;
                return Err(Error::Processing(format!("{action} timed out after 30 s")));
            }
        }
    }
}

impl Codec {
    pub fn discover(vendor: Vendor) -> Result<Self> {
        // An explicit FFmpeg path retains its historical meaning. The Intel
        // backend is independent of NVIDIA transport configuration.
        if vendor == Vendor::Intel || (Vendor::SUPPORTED && env::var_os("IMAG2_FFMPEG").is_none()) {
            if !Vendor::SUPPORTED {
                return Err(Error::Unavailable(
                    "oneVPL requires Windows x64 MSVC".into(),
                ));
            }
            return Ok(Self {
                transport: Transport::Direct(vendor),
                version: vendor.name().into(),
            });
        }
        let path = ffmpeg_path()?;
        let mut version = tempfile::tempfile()?;
        run(
            Command::new(&path)
                .arg("-version")
                .stdin(Stdio::null())
                .stdout(version.try_clone()?),
            &CancellationToken::default(),
            "FFmpeg version",
        )?;
        version.rewind()?;
        let mut bytes = Vec::new();
        version.take(256).read_to_end(&mut bytes)?;
        let version = String::from_utf8_lossy(&bytes)
            .lines()
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .nth(2)
            .ok_or_else(|| Error::Unavailable("unknown FFmpeg version".into()))?
            .to_owned();
        Ok(Self {
            transport: Transport::Ffmpeg(path),
            version: format!("FFmpeg {version} / GPU 0"),
        })
    }
    pub fn direct(&self) -> Option<Vendor> {
        match self.transport {
            Transport::Direct(vendor) => Some(vendor),
            Transport::Ffmpeg(_) => None,
        }
    }
    pub fn label(&self, format: ImageCodec, encode: bool) -> String {
        match self.transport {
            Transport::Ffmpeg(_) => format!(
                "{} {} GPU 0",
                if encode { "NVENC" } else { "NVDEC" },
                if encode {
                    format.encoder()
                } else {
                    format.decoder()
                }
            ),
            Transport::Direct(vendor) => {
                let api = match (vendor, encode) {
                    (Vendor::Nvidia, true) => "NVENC SDK",
                    (Vendor::Nvidia, false) => "NVDEC SDK",
                    (Vendor::Intel, true) => "oneVPL HW encode",
                    (Vendor::Intel, false) => "oneVPL HW decode",
                };
                format!(
                    "{api} {}",
                    match format {
                        ImageCodec::Av1 => "AV1",
                        ImageCodec::Hevc => "HEVC",
                    }
                )
            }
        }
    }
    fn command(path: &Path, threads: usize) -> Command {
        let mut cmd = Command::new(path);
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-v",
            "error",
            "-xerror",
            "-n",
            "-filter_threads",
            &threads.to_string(),
            "-threads",
            &threads.to_string(),
            "-protocol_whitelist",
            "file,pipe",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null());
        cmd
    }
    pub fn decode(
        &self,
        format: ImageCodec,
        source: &Path,
        layout: &Layout,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<(DynamicImage, String)> {
        if layout.info.has_alpha {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "HEIC alpha requires the bounded RGBA decode route",
            ));
        }
        // Report the transport that actually produced the pixels: the libheif
        // fallback below is a different decoder from the probed device one.
        let mut direct_label = self.label(format, false);
        // Match libheif for an untagged AVIF. Resolve the assumption only at
        // RGB conversion, leaving the declared range and layout intact.
        let matrix = if format == ImageCodec::Av1 && layout.matrix == 2 {
            direct_label.push_str(" (nclx 2/2/2, assuming BT.601 matrix and sRGB)");
            6
        } else {
            layout.matrix
        };
        let path = match &self.transport {
            Transport::Direct(vendor) => {
                let bytes = match vendor.decode_yuv(format, source, layout, cancel) {
                    Ok(bytes) => bytes,
                    // A structurally valid HEIF image can still sit outside the
                    // one-IDR hardware profile (several slices, in-band
                    // parameter sets). Decode that picture with libheif on the
                    // CPU instead of failing a file the container reader
                    // accepted; the layout was produced by the same parser.
                    Err(error)
                        if format == ImageCodec::Hevc
                            && (error.kind() == ErrorKind::UnsupportedFormat
                                // The SDK also refuses pictures below its own
                                // minimum size. That limit says nothing about a
                                // file this program never wrote.
                                || (layout.third_party
                                    && error.kind() == ErrorKind::ProcessingFailed)) =>
                    {
                        let limits = SchedulerConfig {
                            backend_threads: threads.clamp(1, 64),
                            max_input_bytes: layout.file_len.max(1),
                            ..SchedulerConfig::default()
                        };
                        let image = readback::decode_source(
                            source,
                            (layout.info.width, layout.info.height),
                            layout.info.bits_per_channel,
                            &limits,
                            cancel,
                        )?;
                        return Ok((image, "libheif CPU HEVC".into()));
                    }
                    Err(error) => return Err(error),
                };
                let size = (layout.info.width, layout.info.height);
                let image = super::yuv::unpack(
                    &bytes,
                    size,
                    layout.info.bits_per_channel,
                    matrix,
                    layout.full_range,
                    threads,
                    cancel,
                )?;
                return Ok((DynamicImage::ImageRgb8(image), direct_label));
            }
            Transport::Ffmpeg(path) => path,
        };
        let mut raw = tempfile::tempfile()?;
        let (w, h) = (layout.info.width, layout.info.height);
        let matrix = match matrix {
            1 => "bt709",
            6 => "bt601",
            _ => return Err(Error::Processing("unsupported AVIF color matrix".into())),
        };
        let range = if layout.full_range { "full" } else { "tv" };
        let len = u64::from(w) * u64::from(h) * 3;
        run(
            Self::command(path,threads)
                .args([
                    "-max_pixels",
                    // CUVID aligns decoder surfaces (e.g. 6000 -> 6016).
                    // The visible pixel budget is checked separately in inspect.
                    &(w.next_multiple_of(64) * h.next_multiple_of(64)).to_string(),
                    "-f",
                    "mov",
                    "-c:v",
                    format.decoder(),
                    "-gpu",
                    "0",
                    "-noautorotate",
                    "-i",
                ])
                .arg(source.canonicalize()?)
                .args([
                    "-map",
                    "0:v:0",
                    "-frames:v",
                    "1",
                    "-vf",
                    &format!("select='eq(iw,{w})*eq(ih,{h})',scale=in_color_matrix={matrix}:in_range={range}:out_range=full"),
                    "-pix_fmt",
                    "rgb24",
                    "-threads",
                    "1",
                    "-f",
                    "rawvideo",
                    "pipe:1",
                ])
                .stdout(raw.try_clone()?),
            cancel,
            &format!("NVDEC {} GPU 0",format.decoder()),
        )?;
        if raw.metadata()?.len() != len {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "NVDEC output size differs from image dimensions",
            ));
        }
        raw.rewind()?;
        let mut image = RgbImage::new(w, h);
        raw.read_exact(image.as_mut())?;
        cancel.check()?;
        Ok((DynamicImage::ImageRgb8(image), direct_label))
    }
    pub fn encode(
        &self,
        image: &RgbImage,
        output: &Path,
        options: EncodeOptions,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<()> {
        if options.quantization != Quantization::Standard && self.direct().is_none() {
            return Err(Error::coded(
                ErrorKind::UnsupportedPolicy,
                "IQ requires a native NVIDIA or Intel encoder",
            ));
        }
        // The standard FFmpeg path retains its original RGB24 conversion.
        // HQ always supplies the very same packed frame to both transports.
        let packed = match options.chroma {
            Chroma::Cs420Hq => Some(super::yuv::pack_hq(image, options.depth, threads, cancel)?),
            Chroma::Cs420 if self.direct().is_some() => {
                Some(super::yuv::pack(image, options.depth, threads, cancel)?)
            }
            Chroma::Cs420 => None,
            Chroma::Cs444 => {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "hardware encoding requires 4:2:0",
                ));
            }
        };
        let bytes = packed.as_deref().unwrap_or(image.as_raw());
        let path = match &self.transport {
            Transport::Direct(vendor) => {
                return vendor.encode_yuv(bytes, image.dimensions(), output, options, cancel);
            }
            Transport::Ffmpeg(path) => path,
        };
        let EncodeOptions {
            format: codec,
            depth,
            quality,
            speed,
            ..
        } = options;
        let (w, h) = image.dimensions();
        let preset = match speed {
            Speed::Fast => "p1",
            Speed::Balanced => "p4",
            Speed::Quality => "p7",
        };
        let loss = 100 - u16::from(quality);
        let qp = match codec {
            ImageCodec::Av1 => 1 + loss * 2,
            ImageCodec::Hevc => 1 + (loss * 50 + 49) / 99,
        };
        let mut raw = tempfile::tempfile()?;
        for chunk in bytes.chunks(4 * 1024 * 1024) {
            cancel.check()?;
            raw.write_all(chunk)?;
        }
        let preconverted = packed.is_some();
        drop(packed);
        raw.rewind()?;
        let (pixel_format, conversion) = match (preconverted, depth) {
            (true, 8) => ("nv12", ""),
            (true, 10) => ("p010le", ""),
            (false, 8) => (
                "rgb24",
                "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,",
            ),
            (false, 10) => (
                "rgb24",
                "scale=out_color_matrix=bt709:out_range=tv,format=p010le,",
            ),
            _ => return Err(Error::Invalid("unsupported NVENC bit depth".into())),
        };
        let filter = format!(
            "{conversion}setparams=range=limited:color_primaries=bt709:color_trc=iec61966-2-1:colorspace=bt709"
        );
        let mut command = Self::command(path, threads);
        command
            .args([
                "-f",
                "rawvideo",
                "-pixel_format",
                pixel_format,
                "-video_size",
                &format!("{w}x{h}"),
                "-i",
                "pipe:0",
                "-frames:v",
                "1",
                "-vf",
                &filter,
                "-c:v",
                codec.encoder(),
                "-gpu",
                "0",
                "-bf",
                "0",
                "-preset",
                preset,
                "-rc",
                "constqp",
                "-qp",
                &qp.to_string(),
            ])
            .stdin(raw);
        let mp4 = output.with_extension("mp4");
        match codec {
            ImageCodec::Av1 => command.args(["-f", "avif"]).arg(output),
            ImageCodec::Hevc => command.args(["-tag:v", "hvc1", "-f", "mp4"]).arg(&mp4),
        };
        run(
            &mut command,
            cancel,
            &format!("NVENC {} GPU 0", codec.encoder()),
        )?;
        if codec == ImageCodec::Hevc {
            heic::mux(&mp4, output, (w, h), depth, cancel)?;
        }
        Ok(())
    }
    /// A separate doctor-only exercise of the surface handoff. Its result
    /// must not disable unrelated standalone encoders or decoders.
    pub fn test_surface(
        &self,
        vips: &VipsBackend,
        format: ImageCodec,
        depth: u8,
        threads: usize,
    ) -> Result<()> {
        use imag2_core::Operation;
        let vendor = self
            .direct()
            .ok_or_else(|| Error::Unavailable("requires direct SDK".into()))?;
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("probe.input");
        let token = CancellationToken::default();
        let limits = SchedulerConfig {
            backend_threads: threads,
            ..Default::default()
        };
        let options = EncodeOptions {
            format,
            depth,
            quality: 85,
            speed: Speed::Balanced,
            chroma: Chroma::Cs420,
            quantization: Quantization::Standard,
        };
        let rgb = RgbImage::from_fn(512, 288, |x, _| {
            image::Rgb(if (192..320).contains(&x) {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            })
        });
        self.encode(&rgb, &source, options, threads, &token)?;
        let layout = format.inspect(&source, &limits)?;
        let mut ops = vec![Operation::Crop {
            x: 192,
            y: 16,
            width: 256,
            height: 256,
        }];
        ops.push(Operation::Rotate { degrees: 90 });
        for (name, operations) in [("full", &[][..]), ("geometry", ops.as_slice())] {
            let output = dir
                .path()
                .join(name)
                .with_extension(format.name().to_ascii_lowercase());
            let region = super::yuv::Region::plan(&layout, depth, operations)
                .ok_or_else(|| Error::Processing("probe ineligible for device transcode".into()))?;
            vendor.transcode(
                (format, &source, &layout),
                &region,
                &output,
                options,
                &token,
            )?;
            let result = verify(vips, &output, region.size, options, &limits, &token)?.into_rgb8();
            for (i, expected) in [(64, [255, 0, 0]), (192, [0, 0, 255])] {
                let (x, y) = if operations.is_empty() {
                    (192 + i, 144)
                } else {
                    (128, i)
                };
                if result
                    .get_pixel(x, y)
                    .0
                    .into_iter()
                    .zip(expected)
                    .any(|(a, b)| a.abs_diff(b) > 16)
                {
                    return Err(Error::Processing(format!(
                        "{name} surface color/position mismatch"
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn test(
        &self,
        vips: &VipsBackend,
        format: ImageCodec,
        encode: bool,
        depth: u8,
        threads: usize,
        quantization: Quantization,
    ) -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir
            .path()
            .join("probe")
            .with_extension(format.name().to_ascii_lowercase());
        let cancel = CancellationToken::default();
        let limits = SchedulerConfig {
            backend_threads: threads,
            ..Default::default()
        };
        let image = if encode {
            let rgb = RgbImage::from_fn(256, 256, |x, y| {
                if quantization != Quantization::Standard && y < 64 {
                    image::Rgb([((x * 53 + y * 127) & 255) as u8; 3])
                } else if x < 128 {
                    image::Rgb([255, 0, 0])
                } else {
                    image::Rgb([0, 0, 255])
                }
            });
            let options = EncodeOptions {
                format,
                quality: 85,
                speed: Speed::Balanced,
                depth,
                chroma: Chroma::Cs420,
                quantization,
            };
            self.encode(&rgb, &path, options, threads, &cancel)?;
            let image = verify(vips, &path, (256, 256), options, &limits, &cancel)?;
            if quantization != Quantization::Standard {
                // NVENC has no effective RC config getter. Reject a driver that
                // accepts the request but ignores it on this mixed-activity probe.
                let control = dir
                    .path()
                    .join("standard")
                    .with_extension(format.name().to_ascii_lowercase());
                self.encode(
                    &rgb,
                    &control,
                    EncodeOptions {
                        quantization: Quantization::Standard,
                        ..options
                    },
                    threads,
                    &cancel,
                )?;
                let baseline = verify(vips, &control, (256, 256), options, &limits, &cancel)?;
                if baseline.as_bytes() == image.as_bytes() {
                    return Err(Error::Processing(format!(
                        "{} {quantization:?} probe decoded to unchanged pixels",
                        self.label(format, true)
                    )));
                }
            }
            image
        } else {
            let sample: &[u8] = match (format, depth) {
                (ImageCodec::Av1, 8) => avif::SAMPLE,
                (ImageCodec::Av1, 10) => avif::SAMPLE_10,
                (ImageCodec::Hevc, 8) => include_bytes!("red-blue.heic"),
                (ImageCodec::Hevc, 10) => include_bytes!("red-blue-10.heic"),
                _ => return Err(Error::Invalid("unsupported probe depth".into())),
            };
            fs::write(&path, sample)?;
            let layout = format.inspect(&path, &limits)?;
            if (
                layout.info.width,
                layout.info.height,
                layout.info.bits_per_channel,
            ) != (256, 256, depth)
            {
                return Err(Error::Processing(
                    "hardware decode probe fixture mismatch".into(),
                ));
            }
            self.decode(format, &path, &layout, threads, &cancel)?.0
        }
        .into_rgb8();
        for (x, expected) in [(64, [255, 0, 0]), (192, [0, 0, 255])] {
            if image
                .get_pixel(x, 128)
                .0
                .into_iter()
                .zip(expected)
                .any(|(a, b)| a.abs_diff(b) > 16)
            {
                return Err(Error::Processing(format!(
                    "{} probe failed red/blue sample verification",
                    format.name()
                )));
            }
        }
        Ok(())
    }
}

pub(super) fn verify(
    vips: &VipsBackend,
    path: &Path,
    size: (u32, u32),
    options: EncodeOptions,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<DynamicImage> {
    let check = || {
        let depth = options.depth;
        let mut bounds = limits.clone();
        bounds.max_input_bytes = (limits.memory_budget_mb * 1024 * 1024) / 2;
        let layout = options.format.inspect(path, &bounds)?;
        let info = layout.info;
        if (info.width, info.height) != size
            || !layout.transforms.is_identity()
            || info.bits_per_channel != depth
            || layout.matrix != 1
            || layout.full_range
        {
            return Err(Error::Processing(
                "AVIF/HEIC dimensions, depth or nclx differ from requested output".into(),
            ));
        }
        match options.format {
            ImageCodec::Av1 => vips.read_back_avif(path, size, depth, limits, cancel),
            ImageCodec::Hevc => super::readback::verify(path, size, depth, &bounds, cancel),
        }
    };
    check().map_err(|error| {
        if error.kind() == ErrorKind::Cancelled {
            error
        } else {
            Error::coded(ErrorKind::VerificationFailed, error.to_string())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Intel AV1 hardware and libvips; full-decodes a 50MP portrait"]
    fn intel_large_portrait_avif_has_independent_full_decode() {
        for depth in [8, 10] {
            intel_large_portrait(depth);
        }
    }

    fn intel_large_portrait(depth: u8) {
        let size = (6144, 8192);
        let pixels = size.0 as usize * size.1 as usize;
        let mut yuv = vec![128; pixels * 3 / 2];
        for (y, row) in yuv[..pixels].chunks_exact_mut(size.0 as usize).enumerate() {
            row.fill(16 + (y / 64 % 220) as u8);
        }
        if depth == 10 {
            yuv = yuv
                .iter()
                .flat_map(|&v| (u16::from(v) << 8).to_le_bytes())
                .collect();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("intel-6144x8192.avif");
        let options = EncodeOptions {
            format: ImageCodec::Av1,
            depth,
            quality: 88,
            speed: Speed::Balanced,
            chroma: Chroma::Cs420,
            quantization: Quantization::Standard,
        };
        let cancel = CancellationToken::default();
        Vendor::Intel
            .encode_yuv(&yuv, size, &path, options, &cancel)
            .unwrap();
        drop(yuv);
        if let Some(root) = env::var_os("IMAG2_LARGE_AVIF_DIR") {
            fs::create_dir_all(&root).unwrap();
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(Path::new(&root).join(format!("intel-6144x8192-{depth}.avif")))
                .unwrap();
            std::io::copy(&mut fs::File::open(&path).unwrap(), &mut output).unwrap();
        }
        let vips = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
        let decoded = verify(
            &vips,
            &path,
            size,
            options,
            &SchedulerConfig::default(),
            &cancel,
        )
        .unwrap()
        .into_rgb8();
        assert_eq!(decoded.dimensions(), size);
        for y in [0, 1024, 4096, 8191] {
            let expected = ((16 + (y / 64 % 220)) as f32 - 16.) * 255. / 219.;
            for value in decoded.get_pixel(3072, y).0 {
                assert!((f32::from(value) - expected).abs() <= 4.);
            }
        }
        drop(decoded);
        let layout = options
            .format
            .inspect(&path, &SchedulerConfig::default())
            .unwrap();
        let region = super::super::yuv::Region::plan(&layout, depth, &[]).unwrap();
        let direct = dir.path().join("direct.avif");
        Vendor::Intel
            .transcode(
                (ImageCodec::Av1, &path, &layout),
                &region,
                &direct,
                options,
                &cancel,
            )
            .unwrap();
        let decoded = verify(
            &vips,
            &direct,
            size,
            options,
            &SchedulerConfig::default(),
            &cancel,
        )
        .unwrap();
        assert_eq!((decoded.width(), decoded.height()), size);
    }

    #[test]
    fn libheif_source_decode_keeps_the_coded_geometry_of_a_clean_aperture() {
        let library = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/heif-verify/bin/heif.dll");
        if !library.is_file() {
            eprintln!("skipping: bundled libheif is absent");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sample = dir.path().join("aperture.heic");
        fs::write(&sample, include_bytes!("aperture-512x384.heic")).unwrap();
        let limits = SchedulerConfig::default();
        let layout = ImageCodec::Hevc.inspect(&sample, &limits).unwrap();
        assert_eq!((layout.info.width, layout.info.height), (512, 384));
        assert_eq!(
            (layout.display_info().width, layout.display_info().height),
            (256, 192)
        );
        // `ignore_transforms` must skip the clean aperture as well: the RGB
        // graph applies it once, from the coded frame.
        let image = readback::decode_source(
            &sample,
            (layout.info.width, layout.info.height),
            layout.info.bits_per_channel,
            &limits,
            &CancellationToken::default(),
        )
        .unwrap();
        assert_eq!((image.width(), image.height()), (512, 384));
    }

    #[test]
    fn libheif_readback_keeps_the_coded_geometry_of_a_rotated_item() {
        let library = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/heif-verify/bin/heif.dll");
        if !library.is_file() {
            eprintln!("skipping: bundled libheif is absent");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sample = dir.path().join("rotated.heic");
        fs::write(&sample, include_bytes!("rotated-256x192.heic")).unwrap();
        let limits = SchedulerConfig::default();
        let layout = ImageCodec::Hevc.inspect(&sample, &limits).unwrap();
        assert_eq!((layout.info.width, layout.info.height), (256, 192));
        assert!(!layout.transforms.is_identity());
        assert_eq!(
            (layout.display_info().width, layout.display_info().height),
            (192, 256)
        );
        // Source decoding must hand the RGB graph the pixels the bitstream
        // holds; applying the item properties here would rotate them twice.
        let image = readback::decode_source(
            &sample,
            (layout.info.width, layout.info.height),
            layout.info.bits_per_channel,
            &limits,
            &CancellationToken::default(),
        )
        .unwrap();
        assert_eq!(image.width(), 256);
        assert_eq!(image.height(), 192);
    }

    #[test]
    fn libheif_fallback_decodes_a_thirdparty_single_image() {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../out/thirdparty-heic/libheif-single.heic");
        let library = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/heif-verify/bin/heif.dll");
        if !sample.is_file() || !library.is_file() {
            eprintln!("skipping: sample or bundled libheif is absent");
            return;
        }
        let image = readback::verify(
            &sample,
            (1024, 768),
            8,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap();
        assert_eq!((image.width(), image.height()), (1024, 768));
        assert_eq!(image.to_rgb8().dimensions(), (1024, 768));
    }

    #[test]
    fn a_thirdparty_picture_below_the_sdk_minimum_still_decodes() {
        let library = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/heif-verify/bin/heif.dll");
        if !library.is_file() {
            eprintln!("skipping: bundled libheif is absent");
            return;
        }
        let codec = Codec::discover(Vendor::Nvidia).unwrap();
        if codec.direct().is_none() {
            eprintln!("skipping: no direct NVIDIA transport");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sample = dir.path().join("small.heic");
        fs::write(&sample, include_bytes!("small-96x64.heic")).unwrap();
        let limits = SchedulerConfig::default();
        let layout = ImageCodec::Hevc.inspect(&sample, &limits).unwrap();
        assert!(layout.third_party);
        // 96x64 is below the size where cuvidCreateDecoder accepts a picture;
        // the general parser must therefore hand this file to libheif instead
        // of failing it.
        let (image, decoder) = codec
            .decode(
                ImageCodec::Hevc,
                &sample,
                &layout,
                1,
                &CancellationToken::default(),
            )
            .unwrap();
        assert_eq!(image.width(), 96);
        assert_eq!(image.height(), 64);
        assert_eq!(decoder, "libheif CPU HEVC");
    }
}
