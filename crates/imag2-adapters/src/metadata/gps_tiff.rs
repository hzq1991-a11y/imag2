//! Conservative validation for TIFF sources whose root GPS leaf is discarded.
//!
//! The source TIFF is decoded and encoded again; none of its GPS bytes are
//! transported. Offsets here remain relative to the source file, and image data
//! is range-checked without being read into the ordinary metadata budget.
use super::{Endian, Input, budget, flat_tag, pixel_tag, source, tiff_header, unsupported};
use imag2_core::Result;
use std::{collections::BTreeSet, ops::Range};

const MAX_TAGS: usize = 4096;
const MAX_IMAGE_RANGES: usize = 4096;

struct Field {
    tag: u16,
    kind: u16,
    count: u64,
    range: Range<u64>,
    external: bool,
    inline: [u8; 4],
}

struct Directory {
    range: Range<u64>,
    fields: Vec<Field>,
    next: u32,
}

fn overlaps(left: &Range<u64>, right: &Range<u64>) -> bool {
    left.start < right.end && right.start < left.end
}

fn directory(
    input: &mut Input,
    endian: Endian,
    offset: u64,
    total_tags: &mut usize,
) -> Result<Directory> {
    if offset < 8 {
        return Err(source("TIFF GPS directory overlaps the header"));
    }
    let count = usize::from(endian.u16(&input.at::<2>(offset)?));
    *total_tags = total_tags
        .checked_add(count)
        .filter(|total| *total <= MAX_TAGS)
        .ok_or_else(|| budget("TIFF GPS total tag budget exceeded"))?;
    let length = (count as u64)
        .checked_mul(12)
        .and_then(|length| length.checked_add(6))
        .ok_or_else(|| source("TIFF GPS directory size overflow"))?;
    let end = input.extent(offset, length)?;
    let bytes = input.bytes(offset, length)?;
    let mut fields = Vec::with_capacity(count);
    let mut seen = BTreeSet::new();
    for (index, entry) in bytes[2..bytes.len() - 4]
        .as_chunks::<12>()
        .0
        .iter()
        .enumerate()
    {
        let tag = endian.u16(&entry[..2]);
        if !seen.insert(tag) {
            return Err(source("duplicate TIFF GPS/root tag"));
        }
        let kind = endian.u16(&entry[2..4]);
        let width = match kind {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 => 8,
            _ => return Err(source("unknown TIFF GPS/root field type")),
        };
        let count = u64::from(endian.u32(&entry[4..8]));
        let length = count
            .checked_mul(width)
            .ok_or_else(|| source("TIFF GPS/root value size overflow"))?;
        let external = length > 4;
        let start = if external {
            let start = u64::from(endian.u32(&entry[8..12]));
            if start < 8 {
                return Err(source("TIFF GPS/root value overlaps the header"));
            }
            start
        } else {
            offset + 2 + index as u64 * 12 + 8
        };
        let value_end = input.extent(start, length)?;
        fields.push(Field {
            tag,
            kind,
            count,
            range: start..value_end,
            external,
            inline: entry[8..12].try_into().unwrap(),
        });
    }
    Ok(Directory {
        range: offset..end,
        fields,
        next: endian.u32(&bytes[bytes.len() - 4..]),
    })
}

fn numbers(input: &mut Input, endian: Endian, field: &Field) -> Result<Vec<u64>> {
    if field.count == 0 || field.count > MAX_IMAGE_RANGES as u64 {
        return Err(if field.count == 0 {
            source("TIFF image offset/length has zero count")
        } else {
            budget("TIFF GPS image range budget exceeded")
        });
    }
    let width = match field.kind {
        3 => 2,
        4 => 4,
        _ => return Err(source("TIFF image offset/length has the wrong type")),
    };
    let bytes = if field.external {
        input.bytes(field.range.start, field.range.end - field.range.start)?
    } else {
        field.inline[..field.count as usize * width].to_vec()
    };
    Ok(bytes
        .chunks_exact(width)
        .map(|value| {
            if width == 2 {
                u64::from(endian.u16(value))
            } else {
                u64::from(endian.u32(value))
            }
        })
        .collect())
}

enum ImageKind {
    Strips,
    Tiles,
    Jpeg,
}

fn image_pair(
    input: &mut Input,
    endian: Endian,
    fields: &[Field],
    kind: ImageKind,
    ranges: &mut Vec<Range<u64>>,
) -> Result<()> {
    let (offsets_tag, lengths_tag, short_offsets, short_lengths, scalar) = match kind {
        ImageKind::Strips => (273, 279, true, true, false),
        ImageKind::Tiles => (324, 325, false, true, false),
        ImageKind::Jpeg => (513, 514, false, false, true),
    };
    let offsets = fields.iter().find(|field| field.tag == offsets_tag);
    let lengths = fields.iter().find(|field| field.tag == lengths_tag);
    let (offsets, lengths) = match (offsets, lengths) {
        (None, None) => return Ok(()),
        (Some(offsets), Some(lengths)) => (offsets, lengths),
        _ => {
            return Err(unsupported(
                "TIFF GPS validation requires paired image offsets and byte counts",
            ));
        }
    };
    if (offsets.kind != 4 && !(short_offsets && offsets.kind == 3))
        || (lengths.kind != 4 && !(short_lengths && lengths.kind == 3))
    {
        return Err(source("TIFF image offset/length has the wrong type"));
    }
    if offsets.count != lengths.count || (scalar && offsets.count != 1) {
        return Err(unsupported(
            "TIFF GPS validation requires matching image offset/length counts",
        ));
    }
    if offsets.count > MAX_IMAGE_RANGES.saturating_sub(ranges.len()) as u64 {
        return Err(budget("TIFF GPS image range budget exceeded"));
    }
    let offsets = numbers(input, endian, offsets)?;
    let lengths = numbers(input, endian, lengths)?;
    for (offset, length) in offsets.into_iter().zip(lengths) {
        if offset < 8 || length == 0 {
            return Err(source("invalid TIFF image extent during GPS validation"));
        }
        let end = input.extent(offset, length)?;
        ranges.push(offset..end);
    }
    Ok(())
}

fn validate_gps_field(field: &Field) -> Result<()> {
    if field.tag > 0x001f {
        return Err(unsupported(
            "TIFF GPS leaf contains an unknown tag, pointer, or opaque private field",
        ));
    }
    let count = usize::try_from(field.count).map_err(|_| source("TIFF GPS tag count overflow"))?;
    if !crate::exif::gps_field(field.tag, field.kind, count) {
        return Err(source("TIFF GPS tag has an invalid type/count"));
    }
    Ok(())
}

/// Validate the restricted source layout before its root GPS leaf is omitted.
/// This function never edits the source or reads strip/tile/JPEG pixel payloads.
pub(super) fn validate(input: &mut Input, root: u64) -> Result<()> {
    let (endian, header_root) = tiff_header(input)?;
    if root != header_root {
        return Err(source("TIFF GPS root disagrees with the TIFF header"));
    }
    let mut total_tags = 0;
    let root = directory(input, endian, root, &mut total_tags)?;
    if root.next != 0 {
        return Err(unsupported(
            "TIFF GPS removal does not accept multiple root images",
        ));
    }
    let mut retained = vec![root.range.clone()];
    let mut gps_offset = None;
    for field in &root.fields {
        match field.tag {
            34853 => {
                if !matches!(field.kind, 4 | 13) || field.count != 1 {
                    return Err(source("TIFF root GPS pointer must be one LONG or IFD"));
                }
                gps_offset = Some(u64::from(endian.u32(&field.inline)));
            }
            274 => {
                if field.kind != 3 || field.count != 1 {
                    return Err(source("invalid TIFF Orientation type/count"));
                }
                if !(1..=8).contains(&endian.u16(&field.inline[..2])) {
                    return Err(source("invalid TIFF Orientation value"));
                }
            }
            330 | 34665 | 40965 | 700 | 33723 | 34377 => {
                return Err(unsupported(
                    "TIFF GPS removal cannot preserve Exif/SubIFD/XMP/IPTC/Photoshop carriers",
                ));
            }
            288 | 289 | 516 | 519..=521 => {
                return Err(unsupported(
                    "TIFF GPS removal cannot prove free/legacy JPEG table pointer layouts",
                ));
            }
            tag if flat_tag(tag) => {
                if !matches!(field.kind, 1 | 2 | 7) {
                    return Err(unsupported(
                        "TIFF GPS removal requires byte/ASCII flat metadata values",
                    ));
                }
            }
            tag if pixel_tag(tag) && field.kind != 13 => {}
            _ => {
                return Err(unsupported(format!(
                    "TIFF GPS removal cannot prove safety of root tag {}",
                    field.tag
                )));
            }
        }
        if field.external {
            if overlaps(&field.range, &root.range) {
                return Err(source("TIFF root value aliases its directory"));
            }
            // Includes ICC and offset/length arrays, even when another reader
            // owns their contents or the selected color policy strips ICC.
            retained.push(field.range.clone());
        }
    }
    let mut image_ranges = Vec::new();
    for kind in [ImageKind::Strips, ImageKind::Tiles, ImageKind::Jpeg] {
        image_pair(input, endian, &root.fields, kind, &mut image_ranges)?;
    }
    retained.extend(image_ranges);

    // All root restrictions apply even when no EXIF GPS pointer is present.
    let Some(gps_offset) = gps_offset else {
        return Ok(());
    };
    if retained.iter().any(|range| range.contains(&gps_offset)) {
        return Err(source(
            "TIFF GPS directory starts inside a retained directory, value, ICC, or image extent",
        ));
    }
    let gps = directory(input, endian, gps_offset, &mut total_tags)?;
    if retained.iter().any(|other| overlaps(&gps.range, other)) {
        return Err(source(
            "TIFF GPS directory aliases a retained directory, value, ICC, or image extent",
        ));
    }
    if gps.next != 0 {
        return Err(unsupported("TIFF GPS directory must be a leaf with next=0"));
    }
    let mut discarded = vec![gps.range.clone()];
    for field in &gps.fields {
        validate_gps_field(field)?;
        if field.external {
            if retained.iter().any(|other| overlaps(&field.range, other)) {
                return Err(source(
                    "TIFF GPS value aliases a retained directory, value, ICC, or image extent",
                ));
            }
            if discarded.iter().any(|other| overlaps(&field.range, other)) {
                return Err(source("TIFF GPS directory/value extents overlap"));
            }
            // Discarded GPS metadata still consumes the bounded read budget.
            // Its contents need no interpretation, but its entire extent must
            // be present and cannot alias another semantic object.
            input.bytes(field.range.start, field.range.end - field.range.start)?;
            discarded.push(field.range.clone());
        }
    }
    Ok(())
}
