//! Prefer a camera JPEG. Admit a separate RAW display graph only if none qualifies.
use super::*;
use imag2_core::{CancellationToken, ImageInfo, ImageJob, PreviewPixels, SchedulerConfig};
use image::{
    ColorType, DynamicImage, ImageDecoder, codecs::jpeg::JpegDecoder, metadata::Orientation,
};
use std::io::Cursor;

const MIB: u64 = 1024 * 1024;
const BASE_BYTES: u64 = 32 * MIB;

pub struct EmbeddedPreview {
    pub source_info: ImageInfo,
    pub jpeg_size: (u32, u32),
    pub pixels: PreviewPixels,
}

pub enum SourcePreview {
    Embedded(EmbeddedPreview),
    Develop(ImageInfo),
}

fn unsupported(message: &str) -> Error {
    Error::coded(ErrorKind::UnsupportedFormat, message)
}

pub(crate) fn raw_info(doc: &DngInspection, max_pixels: u64) -> Result<ImageInfo> {
    let mut primary = doc.ifds.iter().filter(|d| d.role == "primary_raw");
    let raw = primary
        .next()
        .filter(|_| primary.next().is_none())
        .ok_or_else(|| unsupported("DNG development requires one primary RAW image"))?;
    let (Some(width @ 1..), Some(height @ 1..)) = (raw.width, raw.height) else {
        return Err(invalid("missing DNG RAW dimensions"));
    };
    if width > u32::MAX.into() || height > u32::MAX.into() || width * height > max_pixels {
        return Err(budget("DNG RAW dimensions exceed pixel limits"));
    }
    let bits = raw
        .bits_per_sample
        .first()
        .filter(|&&b| {
            (1..=64).contains(&b)
                && raw.bits_per_sample.len() as u64 == raw.samples_per_pixel
                && raw.bits_per_sample.iter().all(|&v| v == b)
        })
        .ok_or_else(|| unsupported("unsupported DNG RAW sample layout"))?;
    Ok(ImageInfo {
        width: width as u32,
        height: height as u32,
        channels: raw.samples_per_pixel as u8,
        bits_per_channel: *bits as u8,
        frames: 1,
        format: "dng".into(),
        has_alpha: raw.extra_samples.iter().any(|v| matches!(v, 1 | 2)),
    })
}

// Read these display-only fields on demand. A bad preview tag must not
// introduce new eligibility rules for lossless RAW transport.
fn scalar(
    file: &mut File,
    order: ByteOrder,
    ifd: &DngIfd,
    id: u16,
    kind: u16,
) -> Result<Option<u32>> {
    let Some(tag) = ifd.tags.iter().find(|t| t.id == id) else {
        return Ok(None);
    };
    if tag.count != 1 || tag.field_type != kind {
        return Err(invalid(format!("invalid DNG preview tag {id}")));
    }
    let mut data = [0; 4];
    file.seek(SeekFrom::Start(tag.value_offset))
        .map_err(source_error)?;
    file.read_exact(&mut data[..tag.byte_length as usize])
        .map_err(source_error)?;
    Ok(Some(if kind == 3 {
        order.u16(&data).into()
    } else {
        order.u32(&data)
    }))
}

// DNG specifies Orientation in IFD0, even when the sensor is a SubIFD.
// Keep this display check separate from bit-preserving archival inspection.
pub(crate) fn development_header(path: &Path) -> Result<(DngInspection, Option<i32>)> {
    let mut file = File::open(path).map_err(source_error)?;
    let doc = inspect_file(file.try_clone().map_err(source_error)?)?;
    let order = if doc.byte_order == "little_endian" {
        ByteOrder::Little
    } else {
        ByteOrder::Big
    };
    let orientation = match scalar(&mut file, order, &doc.ifds[0], 274, 3)? {
        Some(value @ 1..=8) => Some(value as i32),
        None => None,
        Some(_) => return Err(invalid("invalid DNG IFD0 orientation")),
    };
    Ok((doc, orientation))
}

struct Candidate<'a> {
    ifd: &'a DngIfd,
    range: &'a DngDataRange,
    size: (u32, u32),
}

fn candidate(ifd: &DngIfd) -> Option<Candidate<'_>> {
    let (width, height) = (ifd.width?, ifd.height?);
    let strips = ifd.strips.as_ref()?;
    if ifd.role != "reduced_resolution_preview"
        || ifd.new_subfile_type != 1
        || ifd.compression != 7
        || !matches!(ifd.photometric, Some(2 | 6))
        || ifd.bits_per_sample != [8; 3]
        || ifd.samples_per_pixel != 3
        || ifd.sample_format != [1; 3]
        || !ifd.extra_samples.is_empty()
        || ifd.planar_configuration != 1
        || ifd.predictor != 1
        || ifd.fill_order != 1
        || ifd.tiles.is_some()
        || strips.count != 1
        || strips.rows_per_strip.is_some_and(|r| r < height)
        || ifd.tags.iter().any(|t| matches!(t.id, 347 | 34675))
        || !(1..=65535).contains(&width)
        || !(1..=65535).contains(&height)
    {
        return None;
    }
    Some(Candidate {
        ifd,
        range: &strips.ranges[0],
        size: (width as u32, height as u32),
    })
}

/// JPEG-only API for callers that require a camera-rendered preview.
pub fn embedded_preview(
    job: &ImageJob,
    edge: u32,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<EmbeddedPreview> {
    match select(job, edge, limits, cancel)? {
        SourcePreview::Embedded(preview) => Ok(preview),
        SourcePreview::Develop(_) => Err(unsupported(
            "DNG has no supported single-strip sRGB JPEG preview",
        )),
    }
}

/// A damaged selected stream or an exhausted JPEG budget is a hard failure.
pub fn source_preview(
    job: &ImageJob,
    edge: u32,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<SourcePreview> {
    let preview = select(job, edge, limits, cancel)?;
    if let SourcePreview::Develop(raw) = &preview {
        // LibRaw unpacks the full sensor even for a half-size display. Admit
        // the full sensor before opening the native loader.
        let pixels = u64::from(raw.width) * u64::from(raw.height);
        let reserve = (BASE_BYTES + limits.backend_threads as u64 * 4 * MIB)
            .saturating_add(job.source.metadata().map_err(source_error)?.len())
            .saturating_add(pixels.saturating_mul(32));
        if reserve > limits.memory_budget_mb * MIB {
            return Err(budget("DNG RAW development exceeds preview budget"));
        }
    }
    Ok(preview)
}

fn select(
    job: &ImageJob,
    edge: u32,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<SourcePreview> {
    cancel.check()?;
    backend::validate(job)?;
    limits.validate()?;
    if !(1..=4096).contains(&edge) {
        return Err(Error::Invalid("preview edge must be 1..4096".into()));
    }
    let mut file = File::open(&job.source).map_err(source_error)?;
    let memory = limits.memory_budget_mb * MIB;
    if file.metadata().map_err(source_error)?.len() > limits.max_input_bytes || memory < BASE_BYTES
    {
        return Err(budget("DNG exceeds preview input or inspection budget"));
    }
    let doc = inspect_file(file.try_clone().map_err(source_error)?)?;
    cancel.check()?;
    let source_info = raw_info(&doc, limits.max_pixels)?;
    if is_cfa_archive(&doc) {
        // Verify the archive even when the camera supplied a preview.
        return Ok(SourcePreview::Develop(source_info));
    }
    let order = if doc.byte_order == "little_endian" {
        ByteOrder::Little
    } else {
        ByteOrder::Big
    };
    let mut choices = Vec::new();
    let mut over_budget = false;
    for c in doc.ifds.iter().filter_map(candidate) {
        // DNG PreviewColorSpace 2 = sRGB. Unmarked JPEGs are interpreted as sRGB.
        if !matches!(scalar(&mut file, order, c.ifd, 50970, 4)?, None | Some(2)) {
            continue;
        }
        let pixels = u64::from(c.size.0) * u64::from(c.size.1);
        let bytes = c.range.byte_count;
        if bytes > 32 * MIB
            || pixels > limits.max_pixels
            || BASE_BYTES + 4 * bytes + 24 * pixels > memory
        {
            over_budget = true;
            continue;
        }
        choices.push(c);
    }
    let Some(chosen) = choices.into_iter().min_by_key(|c| {
        let side = c.size.0.max(c.size.1);
        (side < edge, side.abs_diff(edge), c.range.byte_count)
    }) else {
        if over_budget {
            return Err(budget("DNG embedded JPEG exceeds preview budget"));
        }
        return Ok(SourcePreview::Develop(source_info));
    };
    let orientation = match scalar(&mut file, order, chosen.ifd, 274, 3)? {
        Some(v) => v,
        None => scalar(&mut file, order, &doc.ifds[0], 274, 3)?.unwrap_or(1),
    };
    let orientation = u8::try_from(orientation)
        .ok()
        .and_then(Orientation::from_exif)
        .ok_or_else(|| invalid("invalid DNG preview orientation"))?;
    file.seek(SeekFrom::Start(chosen.range.offset))
        .map_err(source_error)?;
    let mut bytes = vec![0; chosen.range.byte_count as usize];
    for chunk in bytes.chunks_mut(MIB as usize) {
        cancel.check()?;
        file.read_exact(chunk).map_err(source_error)?;
    }
    if !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
        return Err(invalid("incomplete DNG preview JPEG"));
    }
    let mut decoder = JpegDecoder::new(Cursor::new(bytes)).map_err(source_error)?;
    if decoder.dimensions() != chosen.size || decoder.color_type() != ColorType::Rgb8 {
        return Err(invalid("DNG JPEG dimensions or channels disagree with IFD"));
    }
    if decoder.icc_profile().map_err(source_error)?.is_some() {
        return Err(unsupported("profiled DNG preview JPEG is unsupported"));
    }
    cancel.check()?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(source_error)?;
    cancel.check()?;
    if image.width().max(image.height()) > edge {
        image = image.thumbnail(edge, edge);
    }
    image.apply_orientation(orientation);
    cancel.check()?;
    Ok(SourcePreview::Embedded(EmbeddedPreview {
        source_info,
        jpeg_size: chosen.size,
        pixels: PreviewPixels {
            width: image.width(),
            height: image.height(),
            rgba: image.into_rgba8().into_raw(),
        },
    }))
}
