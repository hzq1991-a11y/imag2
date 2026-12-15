//! Fail closed on unhandled AVIF features. Accept one self-contained AV1 item,
//! with all display properties explicitly associated and no tracks/auxiliaries.
use imag2_core::{Error, ErrorKind, ImageInfo, Result, SchedulerConfig};
use std::{fs::File, io::Read, path::Path};

pub(super) const SAMPLE: &[u8] = include_bytes!("red-blue.avif");
pub(super) const SAMPLE_10: &[u8] = include_bytes!("red-blue-10.avif");

use super::Layout;

fn unsupported() -> Error {
    Error::coded(
        ErrorKind::UnsupportedFormat,
        "expected single-item AVIF, 8/10-bit 4:2:0, matching nclx 1/13/1, 1/13/6 or 2/2/2, without alpha, transforms or auxiliary data",
    )
}
fn invalid() -> Error {
    Error::coded(
        ErrorKind::SourceUnreadable,
        "invalid or truncated AVIF item layout",
    )
}
fn word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().unwrap())
}

// The accepted profile has a compact front-loaded meta box and one mdat.
// Never allocate from a box length or read the entire compressed image here.
fn take<'a>(bytes: &mut &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    let header = bytes.get(..8).ok_or_else(invalid)?;
    if &header[4..] != kind {
        return Err(unsupported());
    }
    let size = word(&header[..4]) as usize;
    let payload = bytes.get(8..size).ok_or_else(invalid)?;
    *bytes = &bytes[size..];
    Ok(payload)
}

pub(super) fn inspect(path: &Path, limits: &SchedulerConfig) -> Result<Layout> {
    limits.validate()?;
    let mut file = File::open(path).map_err(crate::source_error)?;
    let len = file.metadata()?.len();
    if len > limits.max_input_bytes {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "AVIF exceeds max_input_bytes",
        ));
    }
    let mut header = Vec::new();
    (&mut file)
        .take(65536)
        .read_to_end(&mut header)
        .map_err(crate::source_error)?;
    super::bmff::extend_header(&mut file, &mut header, len, limits)?;
    parse(&header, len, limits.max_pixels).map(|(layout, _)| layout)
}

// Low-overhead OBU length. A header-only probe may only have the first
// bytes of the last OBU, so its declared end is checked against item size.
pub(super) fn obu_range(data: &[u8], mut pos: usize, length: u64) -> Result<(usize, usize)> {
    let mut size = 0u64;
    for i in 0..8 {
        let b = *data.get(pos).ok_or_else(invalid)?;
        pos += 1;
        size |= u64::from(b & 127) << (7 * i);
        if b & 128 == 0 {
            let end = pos as u64 + size;
            if end > length {
                return Err(invalid());
            }
            return Ok((pos, usize::try_from(end).map_err(|_| invalid())?));
        }
    }
    Err(invalid())
}

// NVENC uses either one frame OBU or a frame header and tile group.
// Parse the small headers only. The final OBU must consume the entire item.
fn check_obus(data: &[u8], length: u64) -> Result<&[u8]> {
    // libavif may prepend one empty temporal delimiter.
    let first = if data.starts_with(&[0x12, 0]) { 2 } else { 0 };
    let obu = |pos: usize, expected: u8| -> Result<(usize, usize)> {
        if data.get(pos) != Some(&expected) {
            return Err(unsupported());
        }
        let (start, end) = obu_range(data, pos + 1, length)?;
        if start == end {
            return Err(invalid());
        }
        Ok((start, end))
    };
    let (seq, after_sequence) = obu(first, 0x0a)?;
    let flags = *data.get(seq).ok_or_else(invalid)?;
    if flags >> 5 != 0 {
        return Err(unsupported());
    }
    let split = data.get(after_sequence) == Some(&0x1a);
    let (frame, end) = obu(after_sequence, if split { 0x1a } else { 0x32 })?;
    if flags & 8 == 0 && data.get(frame).is_none_or(|b| b & 0xf0 != 0x10) {
        return Err(unsupported());
    }
    let pos = if split { obu(end, 0x22)?.1 } else { end };
    if pos as u64 != length {
        return Err(unsupported());
    }
    data.get(seq..after_sequence).ok_or_else(invalid)
}

pub(super) fn parse(header: &[u8], len: u64, max_pixels: u64) -> Result<(Layout, usize)> {
    if let Some(extra) = super::bmff::parse(super::ImageCodec::Av1, header, len)? {
        let mut plain = extra.plain;
        let total = plain.len() as u64 + len - extra.offset as u64;
        let sample = &header[extra.offset..];
        plain.extend_from_slice(&sample[..sample.len().min(65536)]);
        let (mut layout, _) = parse_plain(&plain, total, max_pixels)?;
        // Only plain, untagged sources may use the unspecified color default.
        if layout.matrix == 2 {
            return Err(unsupported());
        }
        layout.payloads = extra.payloads;
        layout.file_len = len;
        return Ok((layout, extra.offset));
    }
    parse_plain(header, len, max_pixels)
}

fn parse_plain(header: &[u8], len: u64, max_pixels: u64) -> Result<(Layout, usize)> {
    let mut data = header;
    let brand = take(&mut data, b"ftyp")?;
    if brand.len() < 12
        || !brand.starts_with(b"avif")
        || !brand.len().is_multiple_of(4)
        || brand[8..].as_chunks::<4>().0.contains(b"avis")
    {
        return Err(unsupported());
    }
    let mut meta = take(&mut data, b"meta")?
        .strip_prefix(&[0; 4])
        .ok_or_else(unsupported)?;
    let handler = take(&mut meta, b"hdlr")?;
    if handler.get(8..12) != Some(b"pict") || take(&mut meta, b"pitm")? != [0, 0, 0, 0, 0, 1] {
        return Err(unsupported());
    }
    let loc = take(&mut meta, b"iloc")?;
    // Version 0, 32-bit offset/length, no base offset, one local extent for item 1.
    if loc.len() != 22 || loc[..14] != [0, 0, 0, 0, 0x44, 0, 0, 1, 0, 1, 0, 0, 0, 1] {
        return Err(unsupported());
    }
    let offset = word(&loc[14..18]) as u64;
    let length = word(&loc[18..]) as u64;
    let mut items = take(&mut meta, b"iinf")?
        .strip_prefix(&[0, 0, 0, 0, 0, 1])
        .ok_or_else(unsupported)?;
    if !take(&mut items, b"infe")?.starts_with(b"\x02\0\0\0\0\x01\0\0av01") || !items.is_empty() {
        return Err(unsupported());
    }
    let mut properties = take(&mut meta, b"iprp")?;
    let mut entries = take(&mut properties, b"ipco")?;
    let ispe = take(&mut entries, b"ispe")?;
    if ispe.len() != 12 || ispe[..4] != [0; 4] {
        return Err(invalid());
    }
    let width = word(&ispe[4..8]);
    let height = word(&ispe[8..]);
    if u64::from(width) * u64::from(height) > max_pixels {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "AVIF exceeds max_pixels",
        ));
    }
    if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
        return Err(unsupported());
    }
    let depth = match take(&mut entries, b"pixi")? {
        [0, 0, 0, 0, 3, 8, 8, 8] => 8,
        [0, 0, 0, 0, 3, 10, 10, 10] => 10,
        _ => return Err(unsupported()),
    };
    let config = take(&mut entries, b"av1C")?;
    let color = take(&mut entries, b"colr")?;
    // Keep the declared matrix through stream revalidation. Matrix 2 must
    // never qualify for direct YUV transcode or verified 1/13/1 output.
    let (matrix, full_range) = match color.strip_prefix(b"nclx") {
        Some([0, 1, 0, 13, 0, matrix @ (1 | 6), range @ (0 | 128)]) => (*matrix, *range == 128),
        Some([0, 2, 0, 2, 0, 2, range @ (0 | 128)]) => (2, *range == 128),
        _ => return Err(unsupported()),
    };
    let map = take(&mut properties, b"ipma")?;
    if map.len() != 15
        || map[..11] != [0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 4]
        || !map[11..].iter().map(|v| v & 127).eq(1..=4)
        || !entries.is_empty()
        || !properties.is_empty()
        || !meta.is_empty()
    {
        return Err(unsupported());
    }
    if data.len() < 9
        || &data[4..8] != b"mdat"
        || offset != (header.len() - data.len() + 8) as u64
        || length + 8 != u64::from(word(&data[..4]))
        || offset + length != len
    {
        return Err(invalid());
    }
    let sequence = check_obus(&data[8..], length)?;
    if config != super::sequence::validate(sequence, width, height, depth, full_range, matrix)? {
        return Err(unsupported());
    }
    Ok((
        Layout {
            payloads: Default::default(),
            transforms: Default::default(),
            third_party: false,
            file_len: len,
            matrix,
            full_range,
            chroma_position: config[2] & 3,
            info: ImageInfo {
                width,
                height,
                channels: 3,
                bits_per_channel: depth,
                frames: 1,
                format: "avif".into(),
                has_alpha: false,
            },
        },
        offset as usize,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_frame_only_including_split_tile_layout() {
        let split = [0x0a, 1, 0, 0x1a, 1, 0x10, 0x22, 3, 1, 2, 3];
        check_obus(&split, 11).unwrap();
        let two = [0x0a, 1, 0, 0x32, 1, 0x10, 0x32, 1, 0x10];
        assert!(check_obus(&two, 9).is_err());
        assert!(check_obus(&split, 10).is_err());
        assert!(check_obus(&[0x0a, 0x80, 0x80], 3).is_err());
    }
    #[test]
    fn unspecified_color_requires_agreement_and_cannot_be_muxed_as_bt709() {
        let pos = |tag: &[u8]| SAMPLE.windows(4).position(|b| b == tag).unwrap();
        let nclx = pos(b"nclx");
        let item = pos(b"mdat") + 4;
        let seq = item + 2;
        let parse_sample = |data: &[u8]| parse(data, data.len() as u64, 65536);
        let mut image = SAMPLE.to_vec();
        image[nclx + 4..nclx + 10].copy_from_slice(&[0, 2, 0, 2, 0, 2]);
        assert!(parse_sample(&image).is_err()); // AV1 still signals sRGB
        // This fixture has three byte-wide CICP values starting at bit 78.
        image[seq + 10..seq + 13].copy_from_slice(&[8, 8, 8]);
        let (layout, offset) = parse_sample(&image).unwrap();
        assert_eq!((offset, layout.matrix, layout.full_range), (item, 2, false));
        assert!(super::super::yuv::Region::plan(&layout, 8, &[]).is_none());
        for (index, value) in [
            (nclx + 5, 1),
            (nclx + 7, 13),
            (nclx + 9, 6),
            (nclx + 10, 128),
            (seq + 11, 16 << 2), // PQ
            (seq + 11, 18 << 2), // HLG
        ] {
            let mut bad = image.clone();
            bad[index] = value;
            assert!(parse_sample(&bad).is_err());
        }
        // Clear color_description_present_flag and remove its three bytes.
        image[seq + 9] &= !4;
        image.drain(seq + 10..seq + 13);
        for index in [pos(b"iloc") + 25, item - 5, item + 1] {
            image[index] -= 3;
        }
        let (layout, offset) = parse_sample(&image).unwrap();
        assert_eq!(layout.matrix, 2);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.avif");
        assert!(
            super::super::stream::mux(
                super::super::ImageCodec::Av1,
                &image[offset..],
                &path,
                (256, 256),
                8,
            )
            .is_err()
        );
        assert!(!path.exists());
        image[nclx + 4..nclx + 10].copy_from_slice(&[0, 1, 0, 13, 0, 1]);
        assert!(parse_sample(&image).is_err());
    }

    #[test]
    fn single_item_bounds_and_properties() {
        let parse_sample =
            |data: &[u8]| parse(data, data.len() as u64, 65536).map(|(layout, _)| layout);
        let info = parse_sample(SAMPLE).unwrap().info;
        let ten = parse_sample(SAMPLE_10).unwrap();
        assert_eq!(
            (ten.info.bits_per_channel, ten.full_range, ten.matrix),
            (10, false, 1)
        );
        let pillow = parse_sample(include_bytes!("pillow.avif")).unwrap();
        assert_eq!(
            (
                pillow.info.bits_per_channel,
                pillow.full_range,
                pillow.matrix
            ),
            (8, true, 6)
        );
        let pos = |tag: &[u8]| SAMPLE.windows(4).position(|b| b == tag).unwrap();
        let mut mislabeled = SAMPLE.to_vec();
        let start = pos(b"pixi") + 9;
        mislabeled[start..start + 3].fill(10);
        mislabeled[pos(b"av1C") + 6] |= 0x40;
        assert!(parse_sample(&mislabeled).is_err());
        for (index, value) in [(9, 6), (10, 128)] {
            let mut bad = SAMPLE.to_vec();
            bad[pos(b"nclx") + index] = value;
            assert!(parse_sample(&bad).is_err());
        }
        assert_eq!((info.width, info.height), (256, 256));
        assert_eq!(
            parse(SAMPLE, SAMPLE.len() as u64, 65535)
                .unwrap_err()
                .kind(),
            ErrorKind::BudgetExceeded
        );
        for n in 0..SAMPLE.len() {
            assert!(parse_sample(&SAMPLE[..n]).is_err());
        }
        for (tag, shift) in [
            (b"iloc", 21),
            (b"iinf", 9),
            (b"av01", 3),
            (b"pixi", 10),
            (b"av1C", 6),
            (b"nclx", 7),
            (b"ipma", 18),
            (b"mdat", 4),
        ] {
            let mut bad = SAMPLE.to_vec();
            let i = bad.windows(4).position(|b| b == tag).unwrap();
            bad[i + shift] ^= if tag == b"av1C" { 0x40 } else { 1 };
            assert!(parse_sample(&bad).is_err(), "{tag:?}");
        }
        let mut movie = SAMPLE.to_vec();
        movie.extend_from_slice(b"\0\0\0\x08moov");
        assert!(parse_sample(&movie).is_err());
    }
}
