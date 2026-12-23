//! File-only native savers. The engine owns the sole destination and publishes it
//! only after this module returns a verification record.
use super::*;
use imag2_core::vips::{Spec, find, readback, saver_operation};
use std::collections::BTreeMap;

type Args = BTreeMap<String, String>;

fn operation(name: &str) -> Result<&'static Spec> {
    find(name).ok_or_else(|| Error::Unavailable(format!("missing libvips operation {name}")))
}

fn strict_tiff_metadata(name: &str, args: &Args) -> bool {
    name == "tiffsave"
        && !["pyramid", "subifd", "bigtiff", "properties"]
            .iter()
            .any(|key| {
                args.get(*key)
                    .is_some_and(|value| matches!(value.as_str(), "true" | "1"))
            })
}

fn strict_tiff_job(job: &ImageJob) -> bool {
    match &job.export.encoder {
        EncoderConfig::Tiff => true,
        EncoderConfig::Vips { name, args } => strict_tiff_metadata(name, args),
        _ => false,
    }
}

pub(super) fn save(
    backend: &VipsBackend,
    image: &Image<'_>,
    job: &ImageJob,
    output: &Path,
    attachments: &Attachments,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<Verification> {
    cancel.check()?;
    let encoder = &job.export.encoder;
    encoder.validate()?;
    let (name, mut args) = match encoder {
        EncoderConfig::Jpeg { .. } => ("jpegsave", Args::new()),
        EncoderConfig::Jpegli { .. } => ("jpegsave", Args::new()),
        EncoderConfig::Png { .. } => ("pngsave", Args::new()),
        EncoderConfig::WebpLossless => ("webpsave", Args::new()),
        EncoderConfig::Tiff => ("tiffsave", Args::new()),
        EncoderConfig::Vips { name, args } => (name.as_str(), args.clone()),
        _ => {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "unsupported libvips graph encoder",
            ));
        }
    };
    let loader = readback(name).unwrap_or_default();
    let strict_tiff = strict_tiff_metadata(name, &args);
    match name {
        "vipssave" => {
            // vipssave dispatches by extension internally, even when directly invoked.
            if !matches!(
                output.extension().and_then(|s| s.to_str()),
                Some("v" | "vips")
            ) {
                return Err(Error::Invalid(
                    "vipssave requires a .v or .vips destination".into(),
                ));
            }
        }
        "ppmsave" | "pgmsave" | "pbmsave" | "pfmsave" => {
            args.insert("format".into(), encoder.extension().into());
        }
        "avifsave" => {
            args.insert("compression".into(), "av1".into());
        }
        "dzsave" => {
            args.insert("container".into(), "zip".into());
            args.insert("imagename".into(), "image".into());
        }
        _ if loader.is_empty() => {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                format!("unsupported libvips saver {name}"),
            ));
        }
        _ => {}
    };
    let api = &backend.api;
    let mut expected = image.dimensions()?;
    let mut read_args = Args::from([("fail-on".into(), "error".into())]);
    let mut raw_length = None;
    match name {
        "rawsave" | "vipssave" => {
            let (length, format, bands) = pixel_layout(image)?;
            raw_length = Some(length);
            if name == "rawsave" {
                read_args.insert("width".into(), expected.0.to_string());
                read_args.insert("height".into(), expected.1.to_string());
                read_args.insert("bands".into(), bands.to_string());
                read_args.insert("format".into(), format.to_owned());
            }
        }
        "csvsave" => {
            if let Some(separator) = args.get("separator") {
                read_args.insert("separator".into(), separator.clone());
                read_args.insert("whitespace".into(), String::new());
            }
        }
        "dzsave" if matches!(args.get("angle").map(String::as_str), Some("d90" | "d270")) => {
            expected = (expected.1, expected.0);
        }
        _ => {}
    }
    let mut clean = strip(image)?;
    let profile = attachments.profile.as_deref();
    if let Some(bytes) = profile {
        clean.set_profile(bytes);
    }
    if name == "uhdrsave" {
        // Make the encoder derive a new gain map, never reuse an input blob.
        const SCRGB: c_int = 28;
        let mut out = ptr::null_mut();
        let result = unsafe { (api.colourspace)(clean.raw(), &mut out, SCRGB, END) };
        clean = api.output(result, out, "convert Ultra HDR input to scRGB")?;
    }
    // CFITSIO unlinks existing files. NIfTI derives its layout from the suffix.
    // Give both private fixed filenames to preserve the engine's temporary inode.
    let staging = matches!(name, "fitssave" | "niftisave")
        .then(tempfile::tempdir)
        .transpose()?;
    let staged = staging
        .as_ref()
        .map(|d| d.path().join(format!("pixels.{}", encoder.extension())));
    let destination = staged.as_deref().unwrap_or(output);
    if name == "niftisave" && !destination.as_os_str().is_ascii() {
        return Err(Error::Invalid(
            "NIfTI requires an ASCII temporary directory".into(),
        ));
    }
    let progress = ProgressGuard::new(&clean, cancel)?;
    let result = if matches!(encoder, EncoderConfig::Vips { .. }) {
        args.insert(
            "keep".into(),
            if profile.is_some() { "icc" } else { "none" }.into(),
        );
        let spec = operation(saver_operation(name))?;
        dispatch::invoke(api, spec, &args, Some(&clean), None, Some(destination)).map(drop)
    } else {
        backend.save(&clean, output, encoder, profile, limits, cancel)
    };
    drop(progress);
    cancel.check()?;
    result?;
    if staged.is_some() {
        use std::io::Write;
        let mut from = File::open(destination)?;
        let mut to = File::create(output)?;
        let mut buf = [0; 65536];
        loop {
            cancel.check()?;
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            to.write_all(&buf[..n])?;
        }
    }
    if policy::active(job) || strict_tiff {
        // TIFF may synthesize orientation and descriptive tags even with keep=none.
        if job.export.metadata != MetadataPolicy::Strip || name == "tiffsave" {
            crate::metadata::write(output, &attachments.metadata, expected, limits, cancel)?;
        }
        crate::metadata::verify(output, &attachments.metadata, limits, job.export.metadata)?;
        crate::icc::verify_profile(output, profile, limits)?;
        cancel.check()?;
    }
    let mut verify = || -> Result<Verification> {
        if saver_operation(name) == "ppmsave" {
            let mut magic = [0; 2];
            File::open(output)?.read_exact(&mut magic)?;
            let allowed = match name {
                "pbmsave" => [*b"P1", *b"P4"],
                "pgmsave" => [*b"P2", *b"P5"],
                "ppmsave" => [*b"P3", *b"P6"],
                _ => [*b"Pf", *b"PF"],
            };
            if !allowed.contains(&magic) {
                return Err(Error::Processing("incorrect Netpbm encoding".into()));
            }
        }
        if let Some(bytes) = raw_length {
            let size = fs::metadata(output)?.len();
            if name == "vipssave" {
                // Native uncoded VIPS is a 64-byte header and contiguous pixels,
                // optionally followed by XML. The latter can contain source history
                // even with keep=none. Remove it in-place, keeping the engine's inode.
                let end = bytes
                    .checked_add(64)
                    .ok_or_else(|| Error::Processing("VIPS length overflow".into()))?;
                if size < end {
                    return Err(Error::Processing("truncated VIPS pixel data".into()));
                }
                File::options().write(true).open(output)?.set_len(end)?;
            } else if size != bytes {
                return Err(Error::Processing(format!(
                    "raw length {size} differs from {bytes}"
                )));
            }
        }
        let method = if name == "dzsave" {
            verify_zip(
                output,
                expected,
                args.get("layout").is_some_and(|s| s == "google"),
                cancel,
            )?;
            "ZIP directory, entry CRCs and pyramid dimensions verified. Source metadata and ICC stripped".to_owned()
        } else {
            let spec = operation(loader)?;
            // Read back the engine file even if niftiio cannot address its Unicode path.
            let verify_copy = if name == "niftisave" && !output.as_os_str().is_ascii() {
                let copy = destination.with_file_name("verify.nii");
                fs::copy(output, &copy)?;
                Some(copy)
            } else {
                None
            };
            let decode = |args: &Args| {
                cancel.check()?;
                dispatch::invoke(
                    api,
                    spec,
                    args,
                    None,
                    None,
                    Some(verify_copy.as_deref().unwrap_or(output)),
                )?
                .ok_or_else(|| Error::Processing(format!("{loader} returned no image")))
            };
            let decoded = decode(&read_args)?;
            let pages = decoded.integer(c"n-pages")?.unwrap_or(1);
            let subifds = decoded.integer(c"n-subifds")?.unwrap_or(0);
            let pyramid = name == "jp2ksave"
                || (name == "tiffsave" && args.get("pyramid").is_some_and(|s| s == "true"));
            if !(1..=32).contains(&pages)
                || !(0..32).contains(&subifds)
                || (pages > 1 && subifds != 0)
                || (!pyramid && (pages != 1 || subifds != 0))
            {
                return Err(Error::Processing("unexpected encoded page count".into()));
            }
            let detail = check_decoded(&decoded, expected, name, job, attachments, cancel)?;
            // TIFF pyramids can consist of additional IFDs or sub-IFDs.
            let mut dims = expected;
            for level in 1..pages + subifds {
                dims = if name == "jp2ksave" {
                    (dims.0.div_ceil(2), dims.1.div_ceil(2))
                } else {
                    ((dims.0 / 2).max(1), (dims.1 / 2).max(1))
                };
                if subifds > 0 {
                    read_args.insert("subifd".into(), (level - 1).to_string());
                } else {
                    read_args.insert("page".into(), level.to_string());
                }
                check_decoded(&decode(&read_args)?, dims, name, job, attachments, cancel)?;
            }
            format!(
                "independent {loader} full decode, dimensions and page count verified, {detail}"
            )
        };
        Ok(Verification {
            width: Some(expected.0),
            height: Some(expected.1),
            method: format!("libvips {name} {method}"),
        })
    };
    verify().map_err(verification_error)
}

fn check_decoded(
    decoded: &Image<'_>,
    expected: (u32, u32),
    name: &str,
    job: &ImageJob,
    attachments: &Attachments,
    cancel: &CancellationToken,
) -> Result<String> {
    let api = decoded.api;
    if decoded.dimensions()? != expected {
        return Err(Error::Processing(format!(
            "unexpected {name} dimensions: {:?}, expected {expected:?}",
            decoded.dimensions()?
        )));
    }
    let has = |key: &CStr| unsafe { (api.get_typeof)(decoded.raw(), key.as_ptr()) != 0 };
    for field in [c"exif-data", c"xmp-data", c"iptc-data", c"photoshop-data"] {
        if job.export.metadata == MetadataPolicy::Strip && has(field) {
            return Err(Error::Processing(format!("unexpected metadata {field:?}")));
        }
    }
    let detail = if policy::active(job) {
        if let Some(profile) = &attachments.profile {
            let info = decoded.info(name)?;
            crate::icc::validate_color_channels(profile, info.channels - u8::from(info.has_alpha))?;
        }
        format!(
            "{}; {}",
            policy::detail(job.export.color, attachments.had_profile),
            attachments.metadata.detail(job.export.metadata)
        )
    } else if name == "uhdrsave" {
        if !has(c"gainmap-data") {
            return Err(Error::Processing("missing Ultra HDR gain map".into()));
        }
        "source metadata and ICC stripped. Encoder-generated Ultra HDR gain map and color profile allowed".into()
    } else if name == "tiffsave" && !strict_tiff_job(job) {
        "source metadata and ICC stripped; encoder-generated TIFF directory tags retained for complex layout".into()
    } else if name == "jxlsave" {
        // jxlload generates the data profile from the codestream color encoding.
        "source metadata and ICC stripped. JPEG XL decoded color profile allowed".into()
    } else {
        if has(c"icc-profile-data") {
            return Err(Error::Processing("unexpected embedded ICC profile".into()));
        }
        "metadata and ICC stripped".into()
    };
    let progress = ProgressGuard::new(decoded, cancel)?;
    let mut mean = 0.0;
    let status = unsafe { (api.avg)(decoded.raw(), &mut mean, END) };
    drop(progress);
    cancel.check()?;
    if status != 0 {
        return Err(api.error("fully decode saved image"));
    }
    if !mean.is_finite() {
        return Err(Error::Processing("non-finite output mean".into()));
    }
    Ok(detail)
}

// ForeignKeep only controls specific metadata families. In particular, dzsave
// also serializes arbitrary fields to vips-properties.xml. Remove optional
// fields from a private, uncached graph copy before handing it to any saver.
fn strip<'a>(image: &Image<'a>) -> Result<Image<'a>> {
    let api = image.api;
    let copy = api.unary(image, api.copy, "copy graph for metadata stripping")?;
    type Fields = unsafe extern "C" fn(ImagePtr) -> *mut *mut c_char;
    type Remove = unsafe extern "C" fn(ImagePtr, *const c_char) -> c_int;
    type Free = unsafe extern "C" fn(*mut *mut c_char);
    let unavailable = |e: libloading::Error| Error::Unavailable(e.to_string());
    // SAFETY: public vips/header.h signatures. get_fields returns an owned
    // NULL-terminated string vector. Removing built-in header fields is a no-op.
    unsafe {
        let fields = api
            ._library
            .get::<Fields>(b"vips_image_get_fields\0")
            .map_err(unavailable)?;
        let remove = api
            ._library
            .get::<Remove>(b"vips_image_remove\0")
            .map_err(unavailable)?;
        let glib = api._glib_library.as_ref().unwrap_or(&api._library);
        let free = glib.get::<Free>(b"g_strfreev\0").map_err(unavailable)?;
        let names = fields(copy.raw());
        if names.is_null() {
            return Err(api.error("enumerate metadata"));
        }
        let mut name = names;
        while !(*name).is_null() {
            remove(copy.raw(), *name);
            name = name.add(1);
        }
        free(names);
    }
    Ok(copy)
}

fn pixel_layout(image: &Image<'_>) -> Result<(u64, &'static str, i32)> {
    let api = image.api;
    if unsafe { (api.get_coding)(image.raw()) } != 0 {
        return Err(Error::coded(
            ErrorKind::UnsupportedFormat,
            "raw/VIPS output requires uncoded samples",
        ));
    }
    let (format, bytes) = match unsafe { (api.get_format)(image.raw()) } {
        0 => ("uchar", 1),
        1 => ("char", 1),
        2 => ("ushort", 2),
        3 => ("short", 2),
        4 => ("uint", 4),
        5 => ("int", 4),
        6 => ("float", 4),
        7 => ("complex", 8),
        8 => ("double", 8),
        9 => ("dpcomplex", 16),
        _ => return Err(Error::Processing("unknown native sample format".into())),
    };
    let bands = unsafe { (api.get_bands)(image.raw()) };
    let (w, h) = image.dimensions()?;
    let length = u64::try_from(bands)
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(u64::from(w) * u64::from(h)))
        .and_then(|n| n.checked_mul(bytes))
        .ok_or_else(|| Error::coded(ErrorKind::BudgetExceeded, "raw pixel length overflow"))?;
    Ok((length, format, bands))
}

// Check the ZIP subset emitted by dzsave. Walk local and central headers with
// independent cursors, streaming every entry without unpacking to disk.
fn verify_zip(
    path: &Path,
    expected: (u32, u32),
    padded: bool,
    cancel: &CancellationToken,
) -> Result<()> {
    fn short(buf: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([buf[at], buf[at + 1]])
    }
    fn long(buf: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(buf[at..at + 4].try_into().expect("fixed header"))
    }
    let invalid = || Error::Processing("invalid or incomplete Deep Zoom ZIP".into());
    let mut directory = File::open(path)?;
    let end = directory.seek(SeekFrom::End(-22))?;
    let mut footer = [0; 22];
    directory.read_exact(&mut footer)?;
    let count = short(&footer, 10);
    let start = u64::from(long(&footer, 16));
    if &footer[..8] != b"PK\x05\x06\0\0\0\0"
        || short(&footer, 8) != count
        || count < 2
        || short(&footer, 20) != 0
        || start + u64::from(long(&footer, 12)) != end
    {
        return Err(invalid());
    }
    directory.seek(SeekFrom::Start(start))?;
    let mut data = File::open(path)?;
    let mut properties = false;
    let mut tile = false;
    let mut buffer = [0u8; 32 * 1024];
    for _ in 0..count {
        cancel.check()?;
        let mut header = [0; 46];
        directory.read_exact(&mut header)?;
        let packed = u64::from(long(&header, 20));
        let size = u64::from(long(&header, 24));
        let n = usize::from(short(&header, 28));
        if &header[..4] != b"PK\x01\x02"
            || n == 0
            || n > 1024
            || short(&header, 8) & 1 != 0
            || size == 0
        {
            return Err(invalid());
        }
        let mut name = vec![0; n];
        directory.read_exact(&mut name)?;
        directory.seek(SeekFrom::Current(
            i64::from(short(&header, 30)) + i64::from(short(&header, 32)),
        ))?;
        let name = std::str::from_utf8(&name).map_err(|_| invalid())?;
        if name.contains(['\\', ':', '\0']) || name.split('/').any(|s| matches!(s, "" | "." | ".."))
        {
            return Err(invalid());
        }
        data.seek(SeekFrom::Start(u64::from(long(&header, 42))))?;
        let mut local = [0; 30];
        data.read_exact(&mut local)?;
        if &local[..4] != b"PK\x03\x04"
            || local[6..10] != header[8..12]
            || short(&local, 26) != short(&header, 28)
        {
            return Err(invalid());
        }
        data.read_exact(&mut buffer[..n])?;
        if &buffer[..n] != name.as_bytes()
            || data.seek(SeekFrom::Current(i64::from(short(&local, 28))))? + packed > start
        {
            return Err(invalid());
        }
        let is_properties = name.rsplit('/').next() == Some("vips-properties.xml");
        let mut xml = Vec::new();
        let mut bytes = 0u64;
        let mut crc = crc32fast::Hasher::new();
        let entry = (&mut data).take(packed);
        let mut stream: Box<dyn Read + '_> = match short(&header, 10) {
            0 if packed == size => Box::new(entry),
            8 => Box::new(flate2::read::DeflateDecoder::new(entry)),
            _ => return Err(invalid()),
        };
        loop {
            cancel.check()?;
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            bytes += read as u64;
            if bytes > size || (is_properties && bytes > MIB) {
                return Err(invalid());
            }
            crc.update(&buffer[..read]);
            if is_properties {
                xml.extend_from_slice(&buffer[..read]);
            }
        }
        if bytes != size || crc.finalize() != long(&header, 16) {
            return Err(invalid());
        }
        if is_properties {
            let xml = std::str::from_utf8(&xml).map_err(|_| invalid())?;
            let dimension = |key: &str| -> Option<u32> {
                let value = xml
                    .split_once(&format!("<name>{key}</name>"))?
                    .1
                    .trim_start();
                value
                    .strip_prefix("<value type=\"gint\">")?
                    .split_once("</value>")?
                    .0
                    .parse()
                    .ok()
            };
            let actual = (
                dimension("width").ok_or_else(invalid)?,
                dimension("height").ok_or_else(invalid)?,
            );
            if actual != expected
                && !(padded && actual.0 == actual.1 && actual.0 >= expected.0.max(expected.1))
            {
                return Err(invalid());
            }
            properties = true;
        } else if name.ends_with(".jpeg") || name.ends_with(".jpg") || name.ends_with(".png") {
            tile = true;
        }
    }
    if directory.stream_position()? != end || !properties || !tile {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::{BackendPreference, ExportSpec};

    #[test]
    #[ignore = "requires the bundled libvips 8.19 runtime"]
    fn native_file_savers_round_trip() {
        let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.png");
        let cancel = CancellationToken::default();
        image::RgbImage::from_fn(48, 36, |x, y| image::Rgb([x as u8, y as u8, 127]))
            .save(&source)
            .unwrap();
        let (image, _) = backend.open(&source, None).unwrap();
        let attachments = Attachments::default();
        let limits = SchedulerConfig::default();
        image.set_profile(b"test source ICC");
        let savers: Vec<_> = imag2_core::vips::catalog()
            .iter()
            .filter(|s| s.kind == "save")
            .collect();
        for spec in &savers {
            let name = spec.name.as_str();
            let args = match name {
                "csvsave" => Args::from([("separator".into(), ";".into())]),
                "dzsave" => Args::from([("compression".into(), "6".into())]),
                _ => Args::new(),
            };
            let encoder = EncoderConfig::Vips {
                name: name.into(),
                args,
            };
            let path = dir.path().join(format!("{name}.{}", encoder.extension()));
            let job = ImageJob {
                source: source.clone(),
                operations: vec![],
                export: ExportSpec {
                    encoder,
                    metadata: MetadataPolicy::Strip,
                    color: ColorPolicy::Unmanaged,
                    backend: BackendPreference::Vips,
                    naming: "{stem}.{ext}".into(),
                },
            };
            File::create(&path).unwrap();
            let record = save(
                &backend,
                &image,
                &job,
                &path,
                &attachments,
                &limits,
                &cancel,
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((record.width, record.height), (Some(48), Some(36)));
            assert_eq!(image.profile().unwrap().unwrap(), b"test source ICC");
            if name == "rawsave" {
                assert_eq!(path.metadata().unwrap().len(), 48 * 36 * 3);
            }
            if name == "tiffsave" {
                for subifd in [false, true] {
                    let mut pyramid = job.clone();
                    pyramid.export.encoder = EncoderConfig::Vips {
                        name: name.into(),
                        args: Args::from([
                            ("pyramid".into(), "true".into()),
                            ("subifd".into(), subifd.to_string()),
                            ("tile-width".into(), "16".into()),
                            ("tile-height".into(), "16".into()),
                        ]),
                    };
                    let out = dir.path().join(format!("pyramid-{subifd}.tiff"));
                    save(
                        &backend,
                        &image,
                        &pyramid,
                        &out,
                        &attachments,
                        &limits,
                        &cancel,
                    )
                    .unwrap();
                }
            }
            if name == "dzsave" {
                let mut zip = fs::read(&path).unwrap();
                let first_entry = 30
                    + u16::from_le_bytes([zip[26], zip[27]]) as usize
                    + u16::from_le_bytes([zip[28], zip[29]]) as usize;
                zip[first_entry + 10] ^= 0x80;
                fs::write(&path, zip).unwrap();
                assert!(verify_zip(&path, (48, 36), false, &cancel).is_err());
            }
        }
        for encoder in [
            EncoderConfig::Jpeg {
                quality: 92,
                background: [255; 3],
            },
            EncoderConfig::Png {
                compression: PngCompression::Default,
            },
            EncoderConfig::WebpLossless,
            EncoderConfig::Tiff,
        ] {
            let path = dir.path().join(format!("legacy.{}", encoder.extension()));
            let job = ImageJob {
                source: source.clone(),
                operations: vec![],
                export: ExportSpec {
                    encoder,
                    metadata: MetadataPolicy::Strip,
                    color: ColorPolicy::Unmanaged,
                    backend: BackendPreference::Vips,
                    naming: "{stem}.{ext}".into(),
                },
            };
            let verified = save(
                &backend,
                &image,
                &job,
                &path,
                &attachments,
                &limits,
                &cancel,
            )
            .unwrap();
            assert_eq!((verified.width, verified.height), (Some(48), Some(36)));
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), savers.len() + 7);
    }
}
