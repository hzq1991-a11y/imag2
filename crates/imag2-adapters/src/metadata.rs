//! Bounded ordinary metadata transport, independent of ICC and pixel codecs.
//!
//! Encode pixels first, then rewrite only the temporary container. Preserve
//! retains raw payloads except for the primary EXIF Orientation. RemoveGps also
//! erases a validated GPS subset. TIFF never guesses retained IFD relocation.
use imag2_core::*;
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::{BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
};

const MIB: u64 = 1024 * 1024;
pub(crate) const MAX_METADATA_BYTES: u64 = 16 * MIB;
const MAX_CONTAINER_ITEMS: usize = 100_000;
const XMP_JPEG: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const EXT_XMP: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const PHOTOSHOP: &[u8] = b"Photoshop 3.0\0";
const PNG_XMP: &[u8] = b"XML:com.adobe.xmp";

fn source(error: impl std::fmt::Display) -> Error {
    Error::coded(
        ErrorKind::SourceUnreadable,
        format!("invalid metadata: {error}"),
    )
}
fn unsupported(message: impl Into<String>) -> Error {
    Error::coded(ErrorKind::UnsupportedPolicy, message)
}
fn budget(message: &str) -> Error {
    Error::coded(ErrorKind::BudgetExceeded, message)
}
fn cap(limits: &SchedulerConfig) -> u64 {
    MAX_METADATA_BYTES
        .min(limits.max_input_bytes)
        .min(limits.memory_budget_mb.saturating_mul(MIB) / 16)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Metadata {
    pub(crate) exif: Option<Vec<u8>>,
    pub(crate) xmp: Option<Vec<u8>>,
    photoshop: Option<Vec<u8>>,
    iptc: Option<Vec<u8>>,
    flat: Vec<(u16, u16, Vec<u8>)>,
    pub(crate) orientation: Option<u8>,
}
impl Metadata {
    pub(crate) fn from_heif(exif: Option<Vec<u8>>, xmp: Option<Vec<u8>>) -> Self {
        Self {
            exif,
            xmp,
            ..Self::default()
        }
    }
    pub(crate) fn detail(&self, policy: MetadataPolicy) -> &'static str {
        if policy == MetadataPolicy::Strip {
            "metadata strip: independent EXIF/IPTC/XMP readback confirms absence"
        } else if policy == MetadataPolicy::RemoveGps {
            "metadata remove_gps: EXIF GPS directories/payloads removed; retained fields verified; not full location anonymization"
        } else if self.orientation.is_some_and(|v| v != 1) {
            "metadata preserve: payload bytes verified; EXIF Orientation normalized to 1"
        } else {
            "metadata preserve: EXIF/IPTC/XMP payload bytes verified (or absent)"
        }
    }
    fn total(&self) -> u64 {
        [&self.exif, &self.xmp, &self.photoshop, &self.iptc]
            .into_iter()
            .filter_map(|v| v.as_ref())
            .map(|v| v.len() as u64)
            .sum::<u64>()
            + self.flat.iter().map(|v| v.2.len() as u64).sum::<u64>()
    }
    fn check_target(&self, encoder: &EncoderConfig) -> Result<()> {
        // Native saver options affect compression, not the container's tag slots.
        let native = match encoder {
            EncoderConfig::Vips { name, .. } => name.as_str(),
            _ => "",
        };
        if self.orientation.is_some()
            && self.exif.is_none()
            && !matches!(encoder, EncoderConfig::Tiff)
            && native != "tiffsave"
        {
            return Err(unsupported(
                "flat TIFF Orientation requires EXIF translation for this target; choose TIFF or strip",
            ));
        }
        match (encoder, native) {
            (EncoderConfig::Jpeg { .. } | EncoderConfig::Jpegli { .. }, _) | (_, "jpegsave") => {
                for (value, prefix) in [
                    (&self.exif, 6),
                    (&self.xmp, XMP_JPEG.len()),
                    (&self.photoshop, PHOTOSHOP.len()),
                ] {
                    if value.as_ref().is_some_and(|v| v.len() + prefix > 65_533) {
                        return Err(unsupported(
                            "metadata block cannot fit one JPEG APP segment",
                        ));
                    }
                }
                if self.iptc.is_some() || !self.flat.is_empty() {
                    return Err(unsupported(
                        "raw TIFF IPTC/flat tags cannot be copied into JPEG without translating metadata",
                    ));
                }
            }
            (EncoderConfig::Png { .. }, _) | (_, "pngsave") => {
                if !self.flat.is_empty() {
                    return Err(unsupported(
                        "flat TIFF tags cannot be copied into PNG without translating metadata",
                    ));
                }
            }
            (EncoderConfig::Avif { .. } | EncoderConfig::Heic { .. }, _) => {
                if self.iptc.is_some() || self.photoshop.is_some() || !self.flat.is_empty() {
                    return Err(unsupported(
                        "AVIF/HEIC preserves EXIF and XMP only. IPTC, Photoshop or flat TIFF tags require another target or strip",
                    ));
                }
            }
            (EncoderConfig::WebpLossless, _) | (_, "webpsave") => {
                if self.iptc.is_some() || self.photoshop.is_some() || !self.flat.is_empty() {
                    return Err(unsupported(
                        "WebP has no accepted IPTC/Photoshop/flat TIFF metadata slot; choose PNG/TIFF or strip",
                    ));
                }
            }
            (EncoderConfig::Tiff, _) | (_, "tiffsave") => {
                if self.exif.is_some() {
                    return Err(unsupported(
                        "standalone EXIF to TIFF requires IFD relocation; choose JPEG/PNG/WebP or strip",
                    ));
                }
            }
            _ => {
                return Err(unsupported(
                    "metadata transport requires an accepted pixel encoder",
                ));
            }
        }
        Ok(())
    }
}

struct Input {
    file: BufReader<File>,
    len: u64,
    cap: u64,
    read_bytes: u64,
}
impl Input {
    fn extent(&self, offset: u64, length: u64) -> Result<u64> {
        offset
            .checked_add(length)
            .filter(|v| *v <= self.len)
            .ok_or_else(|| source("container extent outside file"))
    }
    fn at<const N: usize>(&mut self, offset: u64) -> Result<[u8; N]> {
        self.extent(offset, N as u64)?;
        self.file.seek(SeekFrom::Start(offset)).map_err(source)?;
        let mut bytes = [0; N];
        self.file.read_exact(&mut bytes).map_err(source)?;
        Ok(bytes)
    }
    fn bytes(&mut self, offset: u64, length: u64) -> Result<Vec<u8>> {
        self.extent(offset, length)?;
        self.read_bytes = self.read_bytes.saturating_add(length);
        if self.read_bytes > self.cap {
            return Err(budget(
                "ordinary metadata exceeds the aggregate byte budget",
            ));
        }
        let size = usize::try_from(length).map_err(|_| budget("metadata size overflow"))?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|_| budget("cannot allocate metadata block"))?;
        bytes.resize(size, 0);
        self.file.seek(SeekFrom::Start(offset)).map_err(source)?;
        self.file.read_exact(&mut bytes).map_err(source)?;
        Ok(bytes)
    }
}
fn single(slot: &mut Option<Vec<u8>>, value: Vec<u8>) -> Result<()> {
    if slot.replace(value).is_some() {
        return Err(source("duplicate ordinary metadata block"));
    }
    Ok(())
}
#[derive(Clone, Copy, Debug)]
struct Segment {
    start: u64,
    data: u64,
    length: u64,
    end: u64,
    kind: [u8; 4],
}
fn jpeg_segments(input: &mut Input) -> Result<(Vec<Segment>, u64)> {
    let mut offset = 2;
    let mut segments = Vec::new();
    let mut marker_bytes = 0usize;
    for _ in 0..MAX_CONTAINER_ITEMS {
        let start = offset;
        if input.at::<1>(offset)? != [0xff] {
            return Err(source("invalid JPEG marker"));
        }
        offset += 1;
        let marker = loop {
            marker_bytes += 1;
            if marker_bytes > MAX_CONTAINER_ITEMS {
                return Err(budget("JPEG marker/fill work budget exceeded"));
            }
            let b = input.at::<1>(offset)?[0];
            offset += 1;
            if b != 0xff {
                break b;
            }
        };
        if matches!(marker, 0xda | 0xd9) {
            return Ok((segments, start));
        }
        if matches!(marker, 0x01 | 0xd0..=0xd7) {
            continue;
        }
        if matches!(marker, 0x00 | 0xd8) {
            return Err(source("invalid JPEG marker before scan"));
        }
        let size = u64::from(u16::from_be_bytes(input.at::<2>(offset)?));
        if size < 2 {
            return Err(source("invalid JPEG segment length"));
        }
        let end = input.extent(offset, size)?;
        segments.push(Segment {
            start,
            data: offset + 2,
            length: size - 2,
            end,
            kind: [marker, 0, 0, 0],
        });
        offset = end;
    }
    Err(budget("JPEG marker work budget exceeded"))
}
fn png_segments(input: &mut Input) -> Result<Vec<Segment>> {
    let mut offset = 8;
    let mut chunks = Vec::new();
    for _ in 0..MAX_CONTAINER_ITEMS {
        let header = input.at::<8>(offset)?;
        let kind = header[4..8].try_into().unwrap();
        let length = u64::from(u32::from_be_bytes(header[..4].try_into().unwrap()));
        let end = input.extent(offset + 8, length + 4)?;
        chunks.push(Segment {
            start: offset,
            data: offset + 8,
            length,
            end,
            kind,
        });
        if &kind == b"IEND" {
            if length != 0 || end != input.len {
                return Err(source("invalid PNG end/trailing data"));
            }
            return Ok(chunks);
        }
        offset = end;
    }
    Err(budget("PNG chunk work budget exceeded"))
}
fn webp_segments(input: &mut Input) -> Result<Vec<Segment>> {
    if u64::from(u32::from_le_bytes(input.at::<4>(4)?)) + 8 != input.len {
        return Err(source("WebP RIFF length mismatch"));
    }
    let mut offset = 12;
    let mut chunks = Vec::new();
    while offset < input.len {
        if chunks.len() >= MAX_CONTAINER_ITEMS {
            return Err(budget("WebP chunk work budget exceeded"));
        }
        let header = input.at::<8>(offset)?;
        let kind = header[..4].try_into().unwrap();
        let length = u64::from(u32::from_le_bytes(header[4..].try_into().unwrap()));
        let end = input.extent(offset + 8, length + (length & 1))?;
        chunks.push(Segment {
            start: offset,
            data: offset + 8,
            length,
            end,
            kind,
        });
        offset = end;
    }
    Ok(chunks)
}
fn prefix(input: &mut Input, segment: &Segment, text: &[u8]) -> Result<bool> {
    if segment.length < text.len() as u64 {
        return Ok(false);
    }
    // Prefix reads are bounded to a few dozen bytes, not charged as payload copies.
    let mut bytes = vec![0; text.len()];
    input
        .file
        .seek(SeekFrom::Start(segment.data))
        .map_err(source)?;
    input.file.read_exact(&mut bytes).map_err(source)?;
    Ok(bytes == text)
}
fn reject_late_jpeg_metadata(input: &mut Input, scan: u64) -> Result<()> {
    input.file.seek(SeekFrom::Start(scan)).map_err(source)?;
    let mut position = scan;
    let byte = |input: &mut Input, position: &mut u64| -> Result<u8> {
        input.extent(*position, 1)?;
        let mut b = [0];
        input.file.read_exact(&mut b).map_err(source)?;
        *position += 1;
        Ok(b[0])
    };
    let mut entropy = false;
    let mut markers = 0usize;
    let mut fill = 0usize;
    loop {
        let marker = loop {
            let b = byte(input, &mut position)?;
            if b != 0xff {
                if entropy {
                    continue;
                }
                return Err(source("invalid JPEG marker after scan header"));
            }
            let next = loop {
                let next = byte(input, &mut position)?;
                if next != 0xff {
                    break next;
                }
                fill += 1;
                if fill > MAX_CONTAINER_ITEMS {
                    return Err(budget("JPEG scan fill work budget exceeded"));
                }
            };
            if entropy && matches!(next, 0 | 0xd0..=0xd7) {
                continue;
            }
            break next;
        };
        markers += 1;
        if markers > MAX_CONTAINER_ITEMS {
            return Err(budget("JPEG scan marker work budget exceeded"));
        }
        if matches!(marker, 0xe1 | 0xed) {
            return Err(unsupported(
                "JPEG metadata after the first SOS is not accepted; move metadata before scans or use strip",
            ));
        }
        if marker == 0xd9 {
            return if position == input.len {
                Ok(())
            } else {
                Err(unsupported(
                    "JPEG trailing data cannot be preserved by the pixel path",
                ))
            };
        }
        if matches!(marker, 0 | 0xd8) {
            return Err(source("invalid JPEG marker in scan sequence"));
        }
        if marker == 1 {
            continue;
        }
        let high = byte(input, &mut position)?;
        let low = byte(input, &mut position)?;
        let size = u64::from(u16::from_be_bytes([high, low]));
        if size < 2 {
            return Err(source("invalid JPEG scan segment length"));
        }
        position = input.extent(position, size - 2)?;
        input.file.seek(SeekFrom::Start(position)).map_err(source)?;
        entropy = marker == 0xda;
    }
}
fn read_jpeg(input: &mut Input, metadata: &mut Metadata) -> Result<()> {
    let (segments, scan) = jpeg_segments(input)?;
    reject_late_jpeg_metadata(input, scan)?;
    for s in segments {
        match s.kind[0] {
            0xe1 if prefix(input, &s, b"Exif\0\0")? => {
                single(&mut metadata.exif, input.bytes(s.data + 6, s.length - 6)?)?;
            }
            0xe1 if prefix(input, &s, XMP_JPEG)? => {
                single(
                    &mut metadata.xmp,
                    input.bytes(
                        s.data + XMP_JPEG.len() as u64,
                        s.length - XMP_JPEG.len() as u64,
                    )?,
                )?;
            }
            0xe1 if prefix(input, &s, EXT_XMP)? => {
                return Err(unsupported(
                    "extended JPEG XMP reassembly is not implemented",
                ));
            }
            0xed if prefix(input, &s, PHOTOSHOP)? => {
                single(
                    &mut metadata.photoshop,
                    input.bytes(
                        s.data + PHOTOSHOP.len() as u64,
                        s.length - PHOTOSHOP.len() as u64,
                    )?,
                )?;
            }
            0xed => {
                return Err(unsupported(
                    "unrecognized JPEG APP13 metadata cannot be preserved",
                ));
            }
            _ => {}
        }
    }
    Ok(())
}
fn decompress(bytes: &[u8], limit: u64) -> Result<Vec<u8>> {
    let mut decoder = flate2::read::ZlibDecoder::new(bytes);
    let mut decoded = Vec::new();
    decoder
        .by_ref()
        .take(limit + 1)
        .read_to_end(&mut decoded)
        .map_err(source)?;
    if decoded.len() as u64 > limit {
        return Err(budget("PNG text decompression exceeds metadata budget"));
    }
    if decoder.total_in() != bytes.len() as u64 {
        return Err(source("PNG compressed text has trailing data"));
    }
    Ok(decoded)
}
fn split_zero(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    let at = bytes
        .iter()
        .position(|b| *b == 0)
        .ok_or_else(|| source("PNG text field lacks terminator"))?;
    Ok((&bytes[..at], &bytes[at + 1..]))
}
fn raw_profile(bytes: &[u8], expected: &[u8], limit: u64) -> Result<Vec<u8>> {
    let text = std::str::from_utf8(bytes).map_err(source)?;
    let mut words = text.split_ascii_whitespace();
    if words.next().map(str::as_bytes) != Some(expected) {
        return Err(source("PNG raw profile name mismatch"));
    }
    let count: usize = words
        .next()
        .ok_or_else(|| source("PNG raw profile missing size"))?
        .parse()
        .map_err(source)?;
    if count as u64 > limit {
        return Err(budget("PNG raw profile exceeds metadata budget"));
    }
    let mut result = Vec::with_capacity(count);
    let mut high = None;
    for b in words.flat_map(str::bytes) {
        let digit = (b as char)
            .to_digit(16)
            .ok_or_else(|| source("invalid PNG raw profile hex"))? as u8;
        if let Some(h) = high.take() {
            if result.len() == count {
                return Err(source("PNG raw profile length mismatch"));
            }
            result.push(h * 16 + digit);
        } else {
            high = Some(digit);
        }
    }
    if high.is_some() || result.len() != count {
        return Err(source("PNG raw profile length mismatch"));
    }
    Ok(result)
}
fn read_png(input: &mut Input, metadata: &mut Metadata) -> Result<()> {
    let payload_cap = input.cap;
    // Hex raw profiles expand by about 2.03x. Reserve finite wrapper room;
    // the original aggregate payload limit is still enforced after decoding.
    input.cap = payload_cap.saturating_mul(3);
    for s in png_segments(input)? {
        if !matches!(&s.kind, b"eXIf" | b"iTXt" | b"zTXt" | b"tEXt") {
            continue;
        }
        let bytes = input.bytes(s.data, s.length)?;
        let mut crc = crc32fast::Hasher::new();
        crc.update(&s.kind);
        crc.update(&bytes);
        if crc.finalize() != u32::from_be_bytes(input.at::<4>(s.data + s.length)?) {
            return Err(source("PNG metadata CRC mismatch"));
        }
        if &s.kind == b"eXIf" {
            single(&mut metadata.exif, bytes)?;
            continue;
        }
        let (key, mut text) = split_zero(&bytes)?;
        let known = matches!(
            key,
            b"XML:com.adobe.xmp"
                | b"Raw profile type iptc"
                | b"Raw profile type 8bim"
                | b"Raw profile type exif"
                | b"Raw profile type xmp"
        );
        if !known {
            continue;
        }
        if key == PNG_XMP && &s.kind != b"iTXt" {
            return Err(unsupported(
                "PNG XMP must use the standard iTXt keyword/container",
            ));
        }
        let mut compressed = false;
        if &s.kind == b"iTXt" {
            if text.len() < 2 || text[0] > 1 || text[1] != 0 {
                return Err(source("invalid PNG iTXt compression"));
            }
            compressed = text[0] == 1;
            let (_, rest) = split_zero(&text[2..])?;
            let (_, rest) = split_zero(rest)?;
            text = rest;
        } else if &s.kind == b"zTXt" {
            if text.first() != Some(&0) {
                return Err(source("invalid PNG zTXt compression"));
            }
            text = &text[1..];
            compressed = true;
        }
        let decoded;
        if compressed {
            decoded = decompress(
                text,
                if key == PNG_XMP {
                    payload_cap
                } else {
                    input.cap
                },
            )?;
            text = &decoded;
        }
        match key {
            b"XML:com.adobe.xmp" => single(&mut metadata.xmp, text.to_vec())?,
            b"Raw profile type iptc" => {
                single(&mut metadata.iptc, raw_profile(text, b"iptc", payload_cap)?)?
            }
            b"Raw profile type 8bim" => single(
                &mut metadata.photoshop,
                raw_profile(text, b"8bim", payload_cap)?,
            )?,
            _ => {
                return Err(unsupported(
                    "legacy raw EXIF/XMP PNG profiles require explicit migration",
                ));
            }
        }
        if metadata.total() > payload_cap {
            return Err(budget("decoded PNG metadata exceeds aggregate budget"));
        }
    }
    input.cap = payload_cap;
    Ok(())
}
fn read_webp(input: &mut Input, metadata: &mut Metadata) -> Result<()> {
    let mut flags = 0;
    let mut extended = false;
    for s in webp_segments(input)? {
        match &s.kind {
            b"VP8X" => {
                if extended || s.start != 12 || s.length != 10 {
                    return Err(source("invalid WebP extended header"));
                }
                extended = true;
                flags = input.at::<1>(s.data)?[0];
            }
            b"EXIF" => {
                let mut bytes = input.bytes(s.data, s.length)?;
                if bytes.starts_with(b"Exif\0\0") {
                    bytes.drain(..6);
                }
                single(&mut metadata.exif, bytes)?;
            }
            b"XMP " => single(&mut metadata.xmp, input.bytes(s.data, s.length)?)?,
            _ => {}
        }
    }
    if metadata.exif.is_some() != (flags & 8 != 0) || metadata.xmp.is_some() != (flags & 4 != 0) {
        return Err(source("WebP EXIF/XMP flags disagree with chunks"));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Endian(bool);
impl Endian {
    fn u16(self, b: &[u8]) -> u16 {
        let b = b.try_into().unwrap();
        if self.0 {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    }
    fn u32(self, b: &[u8]) -> u32 {
        let b = b.try_into().unwrap();
        if self.0 {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    }
    fn put16(self, n: u16) -> [u8; 2] {
        if self.0 {
            n.to_le_bytes()
        } else {
            n.to_be_bytes()
        }
    }
    fn put32(self, n: u32) -> [u8; 4] {
        if self.0 {
            n.to_le_bytes()
        } else {
            n.to_be_bytes()
        }
    }
}
fn tiff_header(input: &mut Input) -> Result<(Endian, u64)> {
    let h = input.at::<8>(0)?;
    let endian = match &h[..2] {
        b"II" => Endian(true),
        b"MM" => Endian(false),
        _ => return Err(source("invalid TIFF byte order")),
    };
    if endian.u16(&h[2..4]) != 42 {
        return Err(unsupported(
            "ordinary metadata preserve currently requires classic TIFF; BigTIFF relocation is not implemented",
        ));
    }
    let offset = u64::from(endian.u32(&h[4..8]));
    if offset < 8 {
        return Err(source("invalid TIFF IFD offset"));
    }
    Ok((endian, offset))
}
fn flat_tag(tag: u16) -> bool {
    matches!(tag, 269..=272 | 285 | 305 | 306 | 315 | 316 | 33432 | 40091..=40095)
}
fn pixel_tag(tag: u16) -> bool {
    matches!(tag, 254..=259 | 262..=266 | 273 | 277..=284 | 286..=293 | 296 | 297 | 300 | 301 | 317..=325 | 332..=334 | 336 | 338..=342 | 347 | 512..=521 | 529..=532 | 34675)
}
mod gps_tiff;

fn read_tiff(input: &mut Input, metadata: &mut Metadata, remove_gps: bool) -> Result<()> {
    let (endian, offset) = tiff_header(input)?;
    if remove_gps {
        gps_tiff::validate(input, offset)?;
    }
    let count = usize::from(endian.u16(&input.at::<2>(offset)?));
    if count > 4096 {
        return Err(budget("TIFF metadata directory work budget exceeded"));
    }
    input.extent(offset + 2, count as u64 * 12 + 4)?;
    if endian.u32(&input.at::<4>(offset + 2 + count as u64 * 12)?) != 0 {
        return Err(unsupported(
            "multi-page TIFF metadata preservation is not implemented",
        ));
    }
    let mut seen = BTreeSet::new();
    for i in 0..count {
        let position = offset + 2 + i as u64 * 12;
        let entry = input.at::<12>(position)?;
        let tag = endian.u16(&entry[..2]);
        if !seen.insert(tag) {
            return Err(source("duplicate TIFF tag"));
        }
        let kind = endian.u16(&entry[2..4]);
        let n = u64::from(endian.u32(&entry[4..8]));
        if tag == 274 {
            if kind != 3 || n != 1 {
                return Err(source("invalid TIFF Orientation type/count"));
            }
            let value = endian.u16(&entry[8..10]);
            if !(1..=8).contains(&value) {
                return Err(source("invalid TIFF Orientation value"));
            }
            metadata.orientation = Some(value as u8);
            continue;
        }
        if tag == 34853 && remove_gps {
            // gps_tiff proved this leaf and every erased/retained extent above.
            // Only selected ordinary fields reach the re-encoded output.
            continue;
        }
        if matches!(tag, 330 | 34665 | 34853 | 40965) || kind == 13 {
            return Err(unsupported(
                "TIFF metadata sub-IFD/EXIF/GPS pointers require relocation; preserve is unavailable for this layout",
            ));
        }
        if !matches!(tag, 700 | 33723 | 34377) && !flat_tag(tag) {
            if pixel_tag(tag) {
                continue;
            }
            return Err(unsupported(format!(
                "unknown TIFF metadata tag {tag} cannot be safely preserved"
            )));
        }
        let unit = match kind {
            1 | 2 | 7 => 1,
            4 if tag == 33723 => 4,
            _ => return Err(unsupported("TIFF metadata field type needs translation")),
        };
        let length = n
            .checked_mul(unit)
            .ok_or_else(|| source("TIFF metadata size overflow"))?;
        let start = if length <= 4 {
            position + 8
        } else {
            u64::from(endian.u32(&entry[8..12]))
        };
        if length > 4 {
            let end = input.extent(start, length)?;
            let directory_end = offset + 2 + count as u64 * 12 + 4;
            if start < 8 || (start < directory_end && offset < end) {
                return Err(source("TIFF metadata payload overlaps header/directory"));
            }
        }
        let mut bytes = input.bytes(start, length)?;
        if kind == 4 && !endian.0 {
            for word in bytes.as_chunks_mut::<4>().0 {
                word.reverse();
            }
        }
        match tag {
            700 => single(&mut metadata.xmp, bytes)?,
            33723 => single(&mut metadata.iptc, bytes)?,
            34377 => single(&mut metadata.photoshop, bytes)?,
            _ => metadata.flat.push((tag, kind, bytes)),
        }
    }
    metadata.flat.sort_by_key(|v| v.0);
    Ok(())
}

// XMP is opaque transport. If it requests a non-identity orientation, copying it
// unchanged would conflict with autorot. Reject that subset without XML rewriting.
pub(crate) fn validate_xmp(bytes: &[u8]) -> Result<()> {
    use quick_xml::events::Event;
    std::str::from_utf8(bytes).map_err(|_| unsupported("XMP preserve requires UTF-8 XML"))?;
    let mut reader = quick_xml::Reader::from_reader(bytes);
    let mut depth = 0usize;
    let mut orientation_depth = None;
    let mut orientation_value_seen = false;
    for _ in 0..MAX_CONTAINER_ITEMS {
        let event = reader.read_event().map_err(source)?;
        let empty = matches!(&event, Event::Empty(_));
        match event {
            Event::Start(e) | Event::Empty(e) => {
                let orientation = e.local_name().as_ref() == b"Orientation";
                if orientation_depth.is_some()
                    || (orientation && (empty || e.attributes().next().is_some()))
                {
                    return Err(unsupported(
                        "structured/empty XMP Orientation is not accepted after autorotation; use strip",
                    ));
                }
                for (index, attr) in e.attributes().enumerate() {
                    if index >= 128 {
                        return Err(budget("XMP per-element attribute budget exceeded"));
                    }
                    let attr = attr.map_err(source)?;
                    if attr.key.local_name().as_ref() == b"Orientation" {
                        let value = attr
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .map_err(source)?;
                        if value.trim() != "1" {
                            return Err(unsupported(
                                "non-identity XMP Orientation cannot be preserved after pixel autorotation; use strip",
                            ));
                        }
                    }
                }
                if !empty {
                    depth += 1;
                    if depth > 64 {
                        return Err(budget("XMP nesting budget exceeded"));
                    }
                    if orientation {
                        orientation_depth = Some(depth);
                        orientation_value_seen = false;
                    }
                }
            }
            Event::Text(text) if orientation_depth.is_some() => {
                if text.decode().map_err(source)?.trim() != "1" {
                    return Err(unsupported(
                        "non-identity XMP Orientation cannot be preserved after pixel autorotation; use strip",
                    ));
                }
                orientation_value_seen = true;
            }
            Event::CData(text) if orientation_depth.is_some() => {
                if text.as_ref() != b"1" {
                    return Err(unsupported(
                        "non-identity XMP Orientation cannot be preserved after pixel autorotation; use strip",
                    ));
                }
                orientation_value_seen = true;
            }
            Event::GeneralRef(_) if orientation_depth.is_some() => {
                return Err(unsupported(
                    "XMP Orientation entity requires normalization; use strip",
                ));
            }
            Event::End(_) => {
                if orientation_depth == Some(depth) {
                    if !orientation_value_seen {
                        return Err(unsupported("empty XMP Orientation cannot be preserved"));
                    }
                    orientation_depth = None;
                }
                depth = depth.saturating_sub(1);
            }
            Event::DocType(_) => {
                return Err(unsupported("XMP DTD/entity declarations are not accepted"));
            }
            Event::Eof => {
                return if depth == 0 {
                    Ok(())
                } else {
                    Err(source("truncated XMP XML"))
                };
            }
            _ => {}
        }
    }
    Err(budget("XMP event work budget exceeded"))
}
fn validate_photoshop(bytes: &[u8]) -> Result<()> {
    let mut position = 0usize;
    let mut count = 0usize;
    while position < bytes.len() {
        count += 1;
        if count > 4096 {
            return Err(budget("Photoshop resource work budget exceeded"));
        }
        let h = bytes
            .get(position..position + 7)
            .ok_or_else(|| source("truncated Photoshop resource"))?;
        if &h[..4] != b"8BIM" {
            return Err(unsupported("unknown Photoshop resource signature"));
        }
        let id = u16::from_be_bytes(h[4..6].try_into().unwrap());
        if matches!(id, 0x0422..=0x0424) {
            return Err(unsupported(
                "nested Photoshop EXIF/XMP resources require normalization",
            ));
        }
        let name = 1 + usize::from(h[6]);
        position = position
            .checked_add(6 + name + (name & 1))
            .ok_or_else(|| source("Photoshop name overflow"))?;
        let size = bytes
            .get(position..position + 4)
            .ok_or_else(|| source("truncated Photoshop size"))?;
        let length = u32::from_be_bytes(size.try_into().unwrap()) as usize;
        position = position
            .checked_add(4)
            .and_then(|p| p.checked_add(length))
            .and_then(|p| p.checked_add(length & 1))
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| source("Photoshop resource outside payload"))?;
    }
    Ok(())
}
fn read_policy(path: &Path, limits: &SchedulerConfig, remove_gps: bool) -> Result<Metadata> {
    let file = File::open(path).map_err(source)?;
    let len = file.metadata().map_err(source)?.len();
    if len > limits.max_input_bytes {
        return Err(budget("metadata source exceeds max_input_bytes"));
    }
    let mut input = Input {
        file: BufReader::new(file),
        len,
        cap: cap(limits),
        read_bytes: 0,
    };
    let sig = input.at::<2>(0)?;
    let mut data = Metadata::default();
    match &sig {
        b"\xff\xd8" => read_jpeg(&mut input, &mut data)?,
        b"II" | b"MM" => read_tiff(&mut input, &mut data, remove_gps)?,
        _ => {
            let sig = input.at::<12>(0)?;
            if &sig[..8] == b"\x89PNG\r\n\x1a\n" {
                read_png(&mut input, &mut data)?;
            } else if &sig[..4] == b"RIFF" && &sig[8..] == b"WEBP" {
                read_webp(&mut input, &mut data)?;
            } else {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "metadata transport supports JPEG/PNG/WebP/TIFF",
                ));
            }
        }
    }
    if data.total() > input.cap {
        return Err(budget("ordinary metadata exceeds aggregate payload budget"));
    }
    Ok(data)
}

pub(crate) fn prepare(job: &ImageJob, limits: &SchedulerConfig) -> Result<Metadata> {
    match job.export.metadata {
        MetadataPolicy::Strip => Ok(Metadata::default()),
        MetadataPolicy::Preserve | MetadataPolicy::RemoveGps => {
            let remove_gps = job.export.metadata == MetadataPolicy::RemoveGps;
            let data = read_policy(&job.source, limits, remove_gps)?;
            prepare_payloads(job, limits, data)
        }
    }
}

pub(crate) fn prepare_payloads(
    job: &ImageJob,
    limits: &SchedulerConfig,
    mut data: Metadata,
) -> Result<Metadata> {
    if job.export.metadata == MetadataPolicy::Strip {
        return Ok(Metadata::default());
    }
    if data.total() > cap(limits) {
        return Err(budget("ordinary metadata exceeds aggregate payload budget"));
    }
    let remove_gps = job.export.metadata == MetadataPolicy::RemoveGps;
    if remove_gps && (data.xmp.is_some() || data.photoshop.is_some() || data.iptc.is_some()) {
        return Err(unsupported(
            "remove_gps cannot safely preserve XMP/IPTC/Photoshop location data; use strip",
        ));
    }
    if let Some(exif) = &mut data.exif {
        data.orientation = if remove_gps {
            crate::exif::remove_gps(exif, !job.operations.is_empty())?
        } else {
            crate::exif::normalize(exif, !job.operations.is_empty())?
        };
    }
    if let Some(xmp) = &data.xmp {
        validate_xmp(xmp)?;
    }
    if let Some(photoshop) = &data.photoshop {
        validate_photoshop(photoshop)?;
    }
    data.check_target(&job.export.encoder)?;
    Ok(data)
}

fn copy_range(
    input: &mut Input,
    output: &mut File,
    start: u64,
    end: u64,
    cancel: &CancellationToken,
) -> Result<()> {
    input.extent(
        start,
        end.checked_sub(start)
            .ok_or_else(|| source("invalid copy range"))?,
    )?;
    input.file.seek(SeekFrom::Start(start))?;
    let mut remaining = end - start;
    let mut buffer = [0; 64 * 1024];
    while remaining > 0 {
        cancel.check()?;
        let size = remaining.min(buffer.len() as u64) as usize;
        input.file.read_exact(&mut buffer[..size])?;
        output.write_all(&buffer[..size])?;
        remaining -= size as u64;
    }
    Ok(())
}
fn app(output: &mut File, marker: u8, prefix: &[u8], bytes: &[u8]) -> Result<()> {
    let length = u16::try_from(prefix.len() + bytes.len() + 2)
        .map_err(|_| unsupported("JPEG metadata segment overflow"))?;
    output.write_all(&[0xff, marker])?;
    output.write_all(&length.to_be_bytes())?;
    output.write_all(prefix)?;
    output.write_all(bytes)?;
    Ok(())
}
fn png_chunk(output: &mut File, kind: &[u8; 4], bytes: &[u8]) -> Result<()> {
    let length = u32::try_from(bytes.len()).map_err(|_| budget("PNG metadata chunk overflow"))?;
    output.write_all(&length.to_be_bytes())?;
    output.write_all(kind)?;
    output.write_all(bytes)?;
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(bytes);
    output.write_all(&crc.finalize().to_be_bytes())?;
    Ok(())
}
fn raw_text(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut text = format!("Raw profile type {name}\0\n{name}\n{:8}\n", bytes.len()).into_bytes();
    const HEX: &[u8] = b"0123456789abcdef";
    for (i, b) in bytes.iter().enumerate() {
        text.push(HEX[usize::from(b >> 4)]);
        text.push(HEX[usize::from(b & 15)]);
        if i % 36 == 35 {
            text.push(b'\n');
        }
    }
    text.push(b'\n');
    text
}
fn riff_chunk(output: &mut File, kind: &[u8; 4], bytes: &[u8]) -> Result<()> {
    output.write_all(kind)?;
    output.write_all(&(bytes.len() as u32).to_le_bytes())?;
    output.write_all(bytes)?;
    if bytes.len() & 1 != 0 {
        output.write_all(&[0])?;
    }
    Ok(())
}
fn rewrite(
    input: &mut Input,
    output: &mut File,
    data: &Metadata,
    dimensions: (u32, u32),
    cancel: &CancellationToken,
) -> Result<()> {
    let sig = input.at::<2>(0)?;
    if sig == [0xff, 0xd8] {
        let (segments, scan) = jpeg_segments(input)?;
        output.write_all(&[0xff, 0xd8])?;
        if let Some(v) = &data.exif {
            app(output, 0xe1, b"Exif\0\0", v)?;
        }
        if let Some(v) = &data.xmp {
            app(output, 0xe1, XMP_JPEG, v)?;
        }
        if let Some(v) = &data.photoshop {
            app(output, 0xed, PHOTOSHOP, v)?;
        }
        for s in segments {
            if matches!(s.kind[0], 0xe1 | 0xed) {
                continue;
            }
            copy_range(input, output, s.start, s.end, cancel)?;
        }
        return copy_range(input, output, scan, input.len, cancel);
    }
    if matches!(&sig, b"II" | b"MM") {
        return rewrite_tiff(input, output, data, cancel);
    }
    let sig = input.at::<12>(0)?;
    if &sig[..8] == b"\x89PNG\r\n\x1a\n" {
        output.write_all(&sig[..8])?;
        for s in png_segments(input)? {
            if matches!(&s.kind, b"eXIf" | b"iTXt" | b"zTXt" | b"tEXt") {
                continue;
            }
            copy_range(input, output, s.start, s.end, cancel)?;
            if &s.kind == b"IHDR" {
                if let Some(v) = &data.exif {
                    png_chunk(output, b"eXIf", v)?;
                }
                if let Some(v) = &data.xmp {
                    let mut text = PNG_XMP.to_vec();
                    text.extend_from_slice(&[0, 0, 0, 0, 0]);
                    text.extend_from_slice(v);
                    png_chunk(output, b"iTXt", &text)?;
                }
                if let Some(v) = &data.photoshop {
                    png_chunk(output, b"tEXt", &raw_text("8bim", v))?;
                }
                if let Some(v) = &data.iptc {
                    png_chunk(output, b"tEXt", &raw_text("iptc", v))?;
                }
            }
        }
        return Ok(());
    }
    if &sig[..4] != b"RIFF" || &sig[8..] != b"WEBP" {
        return Err(source("unknown encoded container"));
    }
    let chunks = webp_segments(input)?;
    output.write_all(b"RIFF\0\0\0\0WEBP")?;
    let flags = (u8::from(data.exif.is_some()) * 8) | (u8::from(data.xmp.is_some()) * 4);
    if !chunks.iter().any(|s| &s.kind == b"VP8X") && flags != 0 {
        let mut extended = [0; 10];
        extended[0] = flags;
        if let Some(s) = chunks.iter().find(|s| &s.kind == b"VP8L") {
            // VP8L's packed header has alpha-is-used at bit 28.
            if s.length >= 5 && u32::from_le_bytes(input.at::<4>(s.data + 1)?) & (1 << 28) != 0 {
                extended[0] |= 0x10;
            }
        }
        for (axis, value) in [dimensions.0, dimensions.1].into_iter().enumerate() {
            if value == 0 || value > 1 << 24 {
                return Err(source("invalid WebP canvas"));
            }
            extended[4 + axis * 3..7 + axis * 3].copy_from_slice(&(value - 1).to_le_bytes()[..3]);
        }
        riff_chunk(output, b"VP8X", &extended)?;
    }
    for s in chunks {
        if matches!(&s.kind, b"EXIF" | b"XMP ") {
            continue;
        }
        if &s.kind == b"VP8X" {
            let mut bytes = input.at::<10>(s.data)?;
            bytes[0] = (bytes[0] & !12) | flags;
            riff_chunk(output, b"VP8X", &bytes)?;
        } else {
            copy_range(input, output, s.start, s.end, cancel)?;
        }
    }
    if let Some(v) = &data.exif {
        riff_chunk(output, b"EXIF", v)?;
    }
    if let Some(v) = &data.xmp {
        riff_chunk(output, b"XMP ", v)?;
    }
    let end = output.stream_position()?;
    let size = u32::try_from(end - 8).map_err(|_| budget("WebP RIFF size overflow"))?;
    output.seek(SeekFrom::Start(4))?;
    output.write_all(&size.to_le_bytes())?;
    Ok(())
}
fn rewrite_tiff(
    input: &mut Input,
    output: &mut File,
    data: &Metadata,
    cancel: &CancellationToken,
) -> Result<()> {
    let (endian, offset) = tiff_header(input)?;
    let count = usize::from(endian.u16(&input.at::<2>(offset)?));
    if count > 4096 {
        return Err(budget("encoded TIFF directory budget exceeded"));
    }
    input.extent(offset + 2, count as u64 * 12 + 4)?;
    // Copy encoded pixels and their existing offsets verbatim, then point the
    // header at a fresh directory. No relocation of image/ICC payloads is needed.
    copy_range(input, output, 0, input.len, cancel)?;
    let mut entries: Vec<(u16, [u8; 12])> = Vec::new();
    for index in 0..count {
        let entry = input.at::<12>(offset + 2 + index as u64 * 12)?;
        let tag = endian.u16(&entry[..2]);
        if matches!(tag, 274 | 700 | 33723 | 34377) || flat_tag(tag) {
            continue;
        }
        entries.push((tag, entry));
    }
    let mut fields = data.flat.clone();
    if data.orientation.is_some() {
        fields.push((274, 3, endian.put16(1).to_vec()));
    }
    if let Some(v) = &data.xmp {
        fields.push((700, 1, v.clone()));
    }
    if let Some(v) = &data.iptc {
        fields.push((33723, 7, v.clone()));
    }
    if let Some(v) = &data.photoshop {
        fields.push((34377, 1, v.clone()));
    }
    for (tag, kind, bytes) in fields {
        let mut entry = [0; 12];
        entry[..2].copy_from_slice(&endian.put16(tag));
        entry[2..4].copy_from_slice(&endian.put16(kind));
        let n = if kind == 3 {
            bytes.len() / 2
        } else {
            bytes.len()
        };
        entry[4..8].copy_from_slice(
            &endian.put32(u32::try_from(n).map_err(|_| budget("TIFF tag size overflow"))?),
        );
        if bytes.len() <= 4 {
            entry[8..8 + bytes.len()].copy_from_slice(&bytes);
        } else {
            if output.stream_position()? & 1 != 0 {
                output.write_all(&[0])?;
            }
            let at = u32::try_from(output.stream_position()?)
                .map_err(|_| budget("classic TIFF offset overflow"))?;
            entry[8..12].copy_from_slice(&endian.put32(at));
            output.write_all(&bytes)?;
        }
        entries.push((tag, entry));
    }
    entries.sort_by_key(|v| v.0);
    if output.stream_position()? & 1 != 0 {
        output.write_all(&[0])?;
    }
    let directory =
        u32::try_from(output.stream_position()?).map_err(|_| budget("TIFF IFD offset overflow"))?;
    let count = u16::try_from(entries.len()).map_err(|_| budget("TIFF tag count overflow"))?;
    output.write_all(&endian.put16(count))?;
    for (_, entry) in entries {
        output.write_all(&entry)?;
    }
    output.write_all(&endian.put32(0))?;
    output.seek(SeekFrom::Start(4))?;
    output.write_all(&endian.put32(directory))?;
    Ok(())
}

/// Rewrite within a temporary sibling, then copy into the engine-owned temporary
/// file. Never rename over an existing destination or touch the source image.
pub(crate) fn write(
    path: &Path,
    data: &Metadata,
    dimensions: (u32, u32),
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<()> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let file_cap = limits.memory_budget_mb.saturating_mul(MIB);
    if len > file_cap {
        return Err(budget(
            "encoded container exceeds metadata rewrite file budget",
        ));
    }
    let mut input = Input {
        file: BufReader::new(file),
        len,
        cap: cap(limits),
        read_bytes: 0,
    };
    let mut temporary = tempfile::tempfile_in(path.parent().unwrap_or_else(|| Path::new(".")))?;
    rewrite(&mut input, &mut temporary, data, dimensions, cancel)?;
    if temporary.metadata()?.len() > file_cap {
        return Err(budget("rewritten metadata exceeds output file budget"));
    }
    cancel.check()?;
    drop(input);
    temporary.seek(SeekFrom::Start(0))?;
    let mut destination = OpenOptions::new().write(true).truncate(true).open(path)?;
    std::io::copy(&mut temporary, &mut destination)?;
    destination.flush()?;
    Ok(())
}

pub(crate) fn verify(
    path: &Path,
    expected: &Metadata,
    limits: &SchedulerConfig,
    policy: MetadataPolicy,
) -> Result<()> {
    let mut output_limits = limits.clone();
    output_limits.max_input_bytes = limits.memory_budget_mb.saturating_mul(MIB);
    let result = || -> Result<()> {
        let mut actual = read_policy(path, &output_limits, false)?;
        // Compare normalized payloads but never normalize the actual output:
        // leaving Orientation=6 in its encoded bytes must fail verification.
        let mut normalized = expected.clone();
        normalized.orientation = normalized.orientation.map(|_| 1);
        if let Some(exif) = &mut actual.exif {
            if policy == MetadataPolicy::RemoveGps {
                crate::exif::verify_gps_absent(exif)?;
            }
            let original = exif.clone();
            actual.orientation = crate::exif::normalize(exif, false)?;
            if *exif != original {
                return Err(source("encoded EXIF Orientation was not normalized"));
            }
        }
        if actual != normalized {
            return Err(source(
                "independent EXIF/IPTC/XMP readback differs from expected bytes/absence",
            ));
        }
        Ok(())
    };
    result().map_err(|e| {
        if e.kind() == ErrorKind::BudgetExceeded {
            e
        } else {
            Error::coded(ErrorKind::VerificationFailed, e.to_string())
        }
    })
}
