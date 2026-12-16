//! Strict single-item HEIC. The private MP4 is only a carrier for NVENC's
//! decoder configuration and length-prefixed IDR. No video boxes are copied.
use super::{ImageCodec, Layout, heif, hevc};
use imag2_core::{CancellationToken, Error, ErrorKind, ImageInfo, Result, SchedulerConfig};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

pub(super) const MAX_BYTES: u64 = 512 * 1024 * 1024;
pub(super) const MAX_HEADER: usize = 64 * 1024;
pub(super) const MAX_CONFIG: usize = 8192;
const COLOR: &[u8] = b"nclx\0\x01\0\x0d\0\x01\0";
const ONE: &[u8] = b"\0\0\0\0\0\0\0\x01";
const LOCATION: &[u8] = &[0, 0, 0, 0, 0x44, 0, 0, 1, 0, 1, 0, 0, 0, 1];

fn invalid() -> Error {
    Error::coded(
        ErrorKind::SourceUnreadable,
        "malformed HEIC box, extent or NAL unit",
    )
}
fn unsupported() -> Error {
    Error::coded(
        ErrorKind::UnsupportedFormat,
        "expected one local HEIC hvc1 image, single IDR, 8/10-bit 4:2:0 nclx 1/13/1 limited",
    )
}
fn budget() -> Error {
    Error::coded(
        ErrorKind::BudgetExceeded,
        "HEIC exceeds byte, header or pixel limit",
    )
}
fn word(data: &[u8]) -> u32 {
    u32::from_be_bytes(data.try_into().unwrap())
}

/// One accepted HEIC primary item: its layout, hvcC configuration and IDR.
pub(super) struct Parsed<'a> {
    pub layout: Layout,
    pub config: &'a [u8],
    pub idr: (u32, u32),
}

// Only 32-bit box sizes are needed in this bounded profile. Container
// traversal is non-recursive, always within a previously checked slice.
pub(super) fn take_box<'a>(data: &mut &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    let head = data.get(..8).ok_or_else(invalid)?;
    if &head[4..] != kind {
        return Err(unsupported());
    }
    let end = word(&head[..4]) as usize;
    let payload = data.get(8..end).ok_or_else(invalid)?;
    *data = &data[end..];
    Ok(payload)
}
pub(super) fn child<'a>(mut data: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    let mut found = None;
    while !data.is_empty() {
        let tag: &[u8; 4] = data.get(4..8).ok_or_else(invalid)?.try_into().unwrap();
        let payload = take_box(&mut data, tag)?;
        if tag == kind && found.replace(payload).is_some() {
            return Err(unsupported());
        }
    }
    found.ok_or_else(unsupported)
}

pub(super) fn dimensions((width, height): (u32, u32), depth: u8, limit: u64) -> Result<()> {
    if u64::from(width) * u64::from(height) > limit {
        return Err(budget());
    }
    if !matches!(depth, 8 | 10)
        || [width, height]
            .iter()
            .any(|n| !(1..=8192).contains(n) || n % 2 != 0)
    {
        return Err(unsupported());
    }
    Ok(())
}

// FFmpeg writes a single constant-size sample in one chunk. The sample must
// cover the entire mdat, so no other track or unreferenced data can ride along.
fn mp4_config(moov: &[u8], offset: u32, length: u32, size: (u32, u32)) -> Result<&[u8]> {
    let mdia = child(child(moov, b"trak")?, b"mdia")?;
    if child(mdia, b"hdlr")?.get(8..12) != Some(b"vide") {
        return Err(unsupported());
    }
    let table = child(child(mdia, b"minf")?, b"stbl")?;
    let stsz = child(table, b"stsz")?;
    let stco = child(table, b"stco")?;
    let stts = child(table, b"stts")?;
    if stsz.len() != 12
        || stsz[..4] != [0; 4]
        || word(&stsz[4..8]) != length
        || word(&stsz[8..]) != 1
        || stco.len() != 12
        || !stco.starts_with(ONE)
        || word(&stco[8..]) != offset
        || stts.len() != 16
        || !stts.starts_with(ONE)
        || word(&stts[8..12]) != 1
        || child(table, b"stsc")? != [0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1]
    {
        return Err(unsupported());
    }
    let mut entries = child(table, b"stsd")?
        .strip_prefix(ONE)
        .ok_or_else(unsupported)?;
    let video = take_box(&mut entries, b"hvc1")?;
    if !entries.is_empty()
        || video.len() < 78
        || &video[..8] != ONE
        || (
            u32::from(u16::from_be_bytes([video[24], video[25]])),
            u32::from(u16::from_be_bytes([video[26], video[27]])),
        ) != size
        || child(&video[78..], b"colr")? != COLOR
    {
        return Err(unsupported());
    }
    child(&video[78..], b"hvcC")
}

// Return the complete IDR extent including its four-byte length prefix.
// Discard only prefix/suffix SEI in the private MP4. In a HEIC source the
// extent must be exactly one first slice, with layer/temporal/PPS IDs zero.
pub(super) fn find_idr(
    file: &mut (impl Read + Seek),
    start: u32,
    length: u32,
    strip_sei: bool,
) -> Result<(u32, u32)> {
    let end = start.checked_add(length).ok_or_else(invalid)?;
    let mut pos = start;
    let mut idr = None;
    for _ in 0..16 {
        if pos == end {
            return idr.ok_or_else(unsupported);
        }
        if end - pos < 7 {
            return Err(invalid());
        }
        file.seek(SeekFrom::Start(pos.into()))?;
        let mut bytes = [0u8; 7];
        file.read_exact(&mut bytes).map_err(crate::source_error)?;
        let len = word(&bytes[..4]).checked_add(4).ok_or_else(invalid)?;
        if len < 7 || len > end - pos {
            return Err(invalid());
        }
        if bytes[5] != 1 {
            return Err(unsupported());
        }
        match bytes[4] {
            0x26 | 0x28 if idr.is_none() && bytes[6] & 0xa0 == 0xa0 && len >= 8 => {
                idr = Some((pos, len))
            }
            0x4e if strip_sei && idr.is_none() => (),
            0x50 if strip_sei && idr.is_some() => (),
            _ => return Err(unsupported()),
        }
        pos += len;
    }
    Err(unsupported())
}

// Reject Annex B start codes concealed inside a single declared NAL. Check
// emulation prevention across read boundaries without allocating a whole frame.
#[derive(Default)]
struct EmulationCheck {
    zeros: u8,
    escaped: bool,
}

impl EmulationCheck {
    fn update(&mut self, block: &[u8]) -> Result<()> {
        for &byte in block {
            if self.escaped && byte > 3 || self.zeros == 2 && byte < 3 {
                return Err(invalid());
            }
            self.escaped = self.zeros == 2 && byte == 3;
            self.zeros = if byte == 0 { self.zeros + 1 } else { 0 };
        }
        Ok(())
    }
    fn finish(self) -> Result<()> {
        if self.escaped || self.zeros != 0 {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(super) fn check_payload(payload: &[u8]) -> Result<()> {
    let mut check = EmulationCheck::default();
    check.update(payload)?;
    check.finish()
}

pub(super) fn transfer_idr(
    file: &mut (impl Read + Seek),
    (pos, len): (u32, u32),
    mut writer: impl Write,
    cancel: &CancellationToken,
) -> Result<()> {
    file.seek(SeekFrom::Start(pos.into()))?;
    let mut prefix = [0; 6];
    file.read_exact(&mut prefix).map_err(crate::source_error)?;
    writer.write_all(&prefix)?;
    let mut remaining = (len - 6) as usize;
    let mut buf = vec![0; 64 * 1024];
    let mut check = EmulationCheck::default();
    while remaining > 0 {
        cancel.check()?;
        let count = remaining.min(buf.len());
        let block = &mut buf[..count];
        file.read_exact(block).map_err(crate::source_error)?;
        check.update(block)?;
        writer.write_all(block)?;
        remaining -= count;
    }
    check.finish()?;
    cancel.check()
}

// Only small fixed fields and a bounded hvcC enter these builders.
pub(super) fn atom(kind: &[u8; 4], fields: &[&[u8]]) -> Vec<u8> {
    let len = 8 + fields.iter().map(|f| f.len()).sum::<usize>();
    let mut bytes = Vec::with_capacity(len);
    bytes.extend_from_slice(&(len as u32).to_be_bytes());
    bytes.extend_from_slice(kind);
    for field in fields {
        bytes.extend_from_slice(field);
    }
    bytes
}
pub(super) fn header(
    format: ImageCodec,
    config: &[u8],
    (w, h): (u32, u32),
    depth: u8,
    length: u32,
) -> Vec<u8> {
    let (brand, item_type, tag) = match format {
        ImageCodec::Av1 => (b"avif", b"av01", b"av1C"),
        ImageCodec::Hevc => (if depth == 8 { b"heic" } else { b"heix" }, b"hvc1", b"hvcC"),
    };
    let mut result = if format == ImageCodec::Av1 {
        atom(b"ftyp", &[brand, &[0; 4], brand, b"mif1", b"miaf"])
    } else {
        atom(b"ftyp", &[brand, &[0; 4], brand, b"mif1"])
    };
    let handler = atom(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]);
    let primary = atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]);
    let item = atom(b"infe", &[b"\x02\0\0\0\0\x01\0\0", item_type, &[0]]);
    let items = atom(b"iinf", &[&[0, 0, 0, 0, 0, 1], &item]);
    let spatial = atom(b"ispe", &[&[0; 4], &w.to_be_bytes(), &h.to_be_bytes()]);
    let pixels = atom(b"pixi", &[&[0, 0, 0, 0, 3, depth, depth, depth]]);
    let codec = atom(tag, &[config]);
    let color = atom(b"colr", &[COLOR]);
    let props = atom(b"ipco", &[&spatial, &pixels, &codec, &color]);
    let map = atom(b"ipma", &[ONE, &[0, 1, 4, 1, 2, 0x83, 4]]);
    let iprp = atom(b"iprp", &[&props, &map]);
    let location = atom(b"iloc", &[LOCATION, &[0; 4], &length.to_be_bytes()]);
    let patch = result.len() + 12 + handler.len() + primary.len() + 8 + LOCATION.len();
    let meta = atom(
        b"meta",
        &[&[0; 4], &handler, &primary, &location, &items, &iprp],
    );
    result.extend_from_slice(&meta);
    result.extend_from_slice(&(length + 8).to_be_bytes());
    result.extend_from_slice(b"mdat");
    let offset = result.len() as u32;
    result[patch..patch + 4].copy_from_slice(&offset.to_be_bytes());
    result
}

pub(super) fn mux(
    mp4: &Path,
    output: &Path,
    size: (u32, u32),
    depth: u8,
    cancel: &CancellationToken,
) -> Result<()> {
    cancel.check()?;
    dimensions(size, depth, u64::MAX)?;
    let mut file = File::open(mp4)?;
    let total = file.metadata()?.len();
    if total > MAX_BYTES {
        return Err(budget());
    }
    let mut prefix = [0; 128];
    file.read_exact(&mut prefix).map_err(crate::source_error)?;
    let mut top = &prefix[..];
    take_box(&mut top, b"ftyp")?;
    if top.get(4..8) == Some(b"free") {
        take_box(&mut top, b"free")?;
    }
    if top.get(4..8) != Some(b"mdat") {
        return Err(unsupported());
    }
    let start = (prefix.len() - top.len() + 8) as u32;
    let length = word(&top[..4]).checked_sub(8).ok_or_else(invalid)?;
    let end = u64::from(start) + u64::from(length);
    let rest = total.checked_sub(end).ok_or_else(invalid)?;
    if rest > MAX_HEADER as u64 {
        return Err(budget());
    }
    file.seek(SeekFrom::Start(end))?;
    let mut bytes = vec![0; rest as usize];
    file.read_exact(&mut bytes)?;
    let mut tail = &bytes[..];
    let moov = take_box(&mut tail, b"moov")?;
    if !tail.is_empty() {
        return Err(unsupported());
    }
    let config = mp4_config(moov, start, length, size)?;
    if config.len() > MAX_CONFIG {
        return Err(budget());
    }
    hevc::validate(config, size, depth)?;
    let idr = find_idr(&mut file, start, length, true)?;
    let head = header(ImageCodec::Hevc, config, size, depth, idr.1);
    if head.len() as u64 + u64::from(idr.1) > MAX_BYTES {
        return Err(budget());
    }
    cancel.check()?;
    // Private staging path owned by the caller. The engine commits only after
    // a successful independent decode. Never truncate an existing target.
    let mut out = File::create_new(output)?;
    out.write_all(&head)?;
    transfer_idr(&mut file, idr, &mut out, cancel)?;
    out.flush()?;
    cancel.check()
}

pub(super) fn inspect(path: &Path, limits: &SchedulerConfig) -> Result<Layout> {
    if let Some(layout) = super::alpha::inspect(path, limits)? {
        return Ok(layout);
    }
    limits.validate()?;
    let mut file = File::open(path).map_err(crate::source_error)?;
    let total = file.metadata()?.len();
    if total > MAX_BYTES.min(limits.max_input_bytes) {
        return Err(budget());
    }
    let mut bytes = vec![0; (total as usize).min(MAX_HEADER)];
    file.read_exact(&mut bytes).map_err(crate::source_error)?;
    super::bmff::extend_header(&mut file, &mut bytes, total, limits)?;
    if super::bmff::tagged(&bytes) {
        return Ok(strict(&bytes, total, limits.max_pixels, &mut file)?.layout);
    }
    match strict(&bytes, total, limits.max_pixels, &mut file) {
        Ok(parsed) => Ok(parsed.layout),
        Err(_) => Ok(heif::parse(&bytes, total, limits.max_pixels)?.layout),
    }
}

pub(super) fn parse<'a>(
    bytes: &'a [u8],
    total: u64,
    max_pixels: u64,
    file: &mut (impl Read + Seek),
) -> Result<Parsed<'a>> {
    if super::alpha::tagged(bytes) {
        return Err(unsupported());
    }
    if super::bmff::tagged(bytes) {
        return strict(bytes, total, max_pixels, file);
    }
    match strict(bytes, total, max_pixels, file) {
        Ok(parsed) => Ok(parsed),
        Err(_) => {
            // The private writer's byte-exact profile did not match: try the
            // general ISO/IEC 23008-12 single-item layout instead.
            let item = heif::parse(bytes, total, max_pixels)?;
            if item.layout.info.has_alpha {
                return Err(unsupported());
            }
            let start = u32::try_from(item.extent.0).map_err(|_| invalid())?;
            let length = u32::try_from(item.extent.1).map_err(|_| invalid())?;
            let idr = find_idr(file, start, length, true)?;
            transfer_idr(file, idr, std::io::sink(), &CancellationToken::default())?;
            Ok(Parsed {
                layout: item.layout,
                config: item.config,
                idr,
            })
        }
    }
}

/// Annex B parameter-set prefix for a generic hvcC record. The strict writer
/// path builds its prefix from `hevc::take_nal`; libheif may set
/// `array_completeness = 0`, which that reader rejects, so the generic path
/// rebuilds the prefix from `heif::parameter_sets` instead.
pub(super) fn annex_b_prefix(config: &[u8]) -> Result<Vec<u8>> {
    let [vps, sps, pps] = heif::parameter_sets(config)?;
    let mut prefix = Vec::with_capacity(16 + vps.len() + sps.len() + pps.len());
    for nal in [vps, sps, pps] {
        prefix.extend_from_slice(&[0, 0, 0, 1]);
        prefix.extend_from_slice(nal);
    }
    // The frame itself follows without a length prefix.
    prefix.extend_from_slice(&[0, 0, 0, 1]);
    Ok(prefix)
}

fn strict<'a>(
    bytes: &'a [u8],
    total: u64,
    max_pixels: u64,
    file: &mut (impl Read + Seek),
) -> Result<Parsed<'a>> {
    let mut top = bytes;
    let brand = take_box(&mut top, b"ftyp")?;
    let depth = match brand.get(..4) {
        Some(b"heic") => 8,
        Some(b"heix") => 10,
        _ => return Err(unsupported()),
    };
    let meta = take_box(&mut top, b"meta")?
        .strip_prefix(&[0; 4])
        .ok_or_else(unsupported)?;
    let properties = child(child(meta, b"iprp")?, b"ipco")?;
    let spatial = child(properties, b"ispe")?;
    if spatial.len() != 12 {
        return Err(invalid());
    }
    let width = word(&spatial[4..8]);
    let height = word(&spatial[8..]);
    dimensions((width, height), depth, max_pixels)?;
    let config = child(properties, b"hvcC")?;
    if config.len() > MAX_CONFIG {
        return Err(budget());
    }
    hevc::validate(config, (width, height), depth)?;
    // Reconstruct the exact supported header. This checks every property and
    // association, the primary item ID, local extent and end of mdat in one
    // comparison, including absence of extra items, transforms and tracks.
    let extra = super::bmff::parse(ImageCodec::Hevc, bytes, total)?;
    let offset = extra
        .as_ref()
        .map_or(bytes.len() - top.len() + 8, |e| e.offset);
    let length = total.checked_sub(offset as u64).ok_or_else(invalid)? as u32;
    let expected = header(ImageCodec::Hevc, config, (width, height), depth, length);
    if extra.is_none() && (!bytes.starts_with(&expected) || expected.len() != offset) {
        return Err(unsupported());
    }
    let idr = find_idr(file, offset as u32, length, false)?;
    transfer_idr(file, idr, std::io::sink(), &CancellationToken::default())?;
    Ok(Parsed {
        layout: Layout {
            payloads: extra.map(|e| e.payloads).unwrap_or_default(),
            transforms: Default::default(),
            third_party: false,
            file_len: total,
            info: ImageInfo {
                width,
                height,
                channels: 3,
                bits_per_channel: depth,
                frames: 1,
                format: "heic".into(),
                has_alpha: false,
            },
            matrix: 1,
            full_range: false,
            chroma_position: 0, // HEVC validation disallows explicit chroma location
        },
        config,
        idr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strict_sample(bytes: &'static [u8]) -> Parsed<'static> {
        let mut file = std::io::Cursor::new(bytes);
        strict(bytes, bytes.len() as u64, u64::MAX, &mut file).unwrap()
    }

    #[test]
    fn strict_profile_still_accepts_the_private_writer_layout() {
        for (bytes, depth) in [
            (include_bytes!("red-blue.heic").as_slice(), 8),
            (include_bytes!("red-blue-10.heic").as_slice(), 10),
        ] {
            let parsed = strict_sample(bytes);
            assert_eq!(
                (
                    parsed.layout.info.width,
                    parsed.layout.info.height,
                    parsed.layout.info.bits_per_channel
                ),
                (256, 256, depth)
            );
            assert_eq!((parsed.layout.matrix, parsed.layout.full_range), (1, false));
            assert!(parsed.config.len() > 23);
            assert!(parsed.idr.1 > 0);
        }
    }

    #[test]
    fn generic_prefix_ends_with_the_frame_start_code() {
        let bytes = include_bytes!("red-blue.heic").as_slice();
        let parsed = strict_sample(bytes);
        let prefix = annex_b_prefix(parsed.config).unwrap();
        assert_eq!(&prefix[..4], &[0, 0, 0, 1]);
        assert_eq!(prefix[4] >> 1, 32);
        assert_eq!(&prefix[prefix.len() - 4..], &[0, 0, 0, 1]);
    }
}
