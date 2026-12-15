//! Bounded ISO/IEC 23008-12 (HEIF) metadata reader for a single HEVC image.
//!
//! The private FFmpeg writer in `heic` emits one canonical box order. Real
//! libheif, `heif-enc` and phone files interleave boxes, use 64-bit extents and
//! reference derived images, so the strict byte-equality profile cannot read
//! them. This module parses the general `meta` structure without trusting any
//! length, offset or count. It is a pure function over the supplied header
//! bytes: every read stays inside that slice and every addition is checked.

use super::{Layout, heic};
use imag2_core::{Axis, Error, ErrorKind, ImageInfo, Operation, Result};

const MAX_TOP_BOXES: usize = 64;
const MAX_META_CHILDREN: usize = 128;
const MAX_ITEMS: usize = 512;
const MAX_EXTENTS: usize = 64;
const MAX_TOTAL_EXTENTS: usize = 4096;
const MAX_PROPERTIES: usize = 256;
const MAX_ASSOCIATIONS: usize = 64;
const MAX_REFERENCES: usize = 4096;
const MAX_ARRAYS: usize = 32;
const MAX_ARRAY_NALS: usize = 16;
const MAX_PARAMETER_SET: usize = 1024;

/// One accepted HEVC item together with the byte range of its single extent.
pub(super) struct Item<'a> {
    pub layout: Layout,
    /// hvcC payload borrowed from the header window.
    pub config: &'a [u8],
    /// Absolute `(offset, length)` of the single local extent.
    pub extent: (u64, u64),
}

fn malformed(reason: impl std::fmt::Display) -> Error {
    Error::coded(
        ErrorKind::SourceUnreadable,
        format!("malformed HEIF container: {reason}"),
    )
}
fn unsupported(reason: impl std::fmt::Display) -> Error {
    Error::coded(
        ErrorKind::UnsupportedFormat,
        format!("unsupported HEIF layout: {reason}"),
    )
}
fn budget(reason: impl std::fmt::Display) -> Error {
    Error::coded(
        ErrorKind::BudgetExceeded,
        format!("HEIF exceeds a parser limit: {reason}"),
    )
}

/// Bounds-checked big-endian cursor over a borrowed slice.
struct Bytes<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> Bytes<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| malformed("field length overflow"))?;
        let bytes = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| malformed("truncated field"))?;
        self.pos = end;
        Ok(bytes)
    }
    fn skip(&mut self, count: usize) -> Result<()> {
        self.take(count).map(|_| ())
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }
    fn u24(&mut self) -> Result<u32> {
        let bytes = self.take(3)?;
        Ok(u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]))
    }
    fn u32(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    fn u64(&mut self) -> Result<u64> {
        let bytes = self.take(8)?;
        Ok(u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }
    /// A width from an `iloc` header: 0, 32 or 64 bits.
    fn uint(&mut self, size: usize) -> Result<u64> {
        match size {
            0 => Ok(0),
            1 => Ok(u64::from(self.u8()?)),
            2 => Ok(u64::from(self.u16()?)),
            4 => Ok(u64::from(self.u32()?)),
            8 => self.u64(),
            _ => Err(unsupported("unsupported iloc field width")),
        }
    }
    fn finish(&self) -> Result<()> {
        if self.pos == self.data.len() {
            Ok(())
        } else {
            Err(malformed("trailing bytes in a full box"))
        }
    }
}

/// One ISOBMFF box: four-character type plus its payload.
struct BoxSlice<'a> {
    kind: [u8; 4],
    body: &'a [u8],
}
fn next_box(data: &[u8]) -> Result<(BoxSlice<'_>, &[u8])> {
    let header = data
        .get(..8)
        .ok_or_else(|| malformed("truncated box header"))?;
    let kind = [header[4], header[5], header[6], header[7]];
    let mut length = u64::from(u32::from_be_bytes([
        header[0], header[1], header[2], header[3],
    ]));
    let mut head = 8usize;
    if length == 1 {
        let large = data
            .get(8..16)
            .ok_or_else(|| malformed("truncated large box header"))?;
        length = u64::from_be_bytes([
            large[0], large[1], large[2], large[3], large[4], large[5], large[6], large[7],
        ]);
        head = 16;
    } else if length == 0 {
        length = data.len() as u64;
    }
    if length < head as u64 || length > data.len() as u64 {
        return Err(malformed("box length outside its parent"));
    }
    let end = usize::try_from(length).map_err(|_| budget("box length"))?;
    let body = data
        .get(head..end)
        .ok_or_else(|| malformed("box body outside its parent"))?;
    Ok((
        BoxSlice { kind, body },
        data.get(end..).ok_or_else(|| malformed("box tail"))?,
    ))
}
fn each_box<'a>(
    data: &'a [u8],
    limit: usize,
    mut visit: impl FnMut(BoxSlice<'a>) -> Result<()>,
) -> Result<()> {
    let mut rest = data;
    let mut count = 0;
    while !rest.is_empty() {
        count += 1;
        if count > limit {
            return Err(budget("box count"));
        }
        let (item, tail) = next_box(rest)?;
        visit(item)?;
        rest = tail;
    }
    Ok(())
}

/// Header of a top-level box, addressed in absolute file coordinates.
struct TopBox {
    kind: [u8; 4],
    body: (u64, u64),
}
fn top_boxes(header: &[u8], total: u64) -> Result<Vec<TopBox>> {
    let mut boxes = Vec::new();
    let mut pos = 0_u64;
    let mut truncated = false;
    while pos < total {
        if boxes.len() >= MAX_TOP_BOXES {
            return Err(budget("top-level box count"));
        }
        let at = usize::try_from(pos).map_err(|_| budget("top-level box offset"))?;
        let available = header
            .get(at..)
            .ok_or_else(|| budget("metadata beyond the 64 KiB header window"))?;
        if available.len() < 8 {
            return Err(budget("metadata beyond the 64 KiB header window"));
        }
        let mut length = u64::from(u32::from_be_bytes([
            available[0],
            available[1],
            available[2],
            available[3],
        ]));
        let kind = [available[4], available[5], available[6], available[7]];
        let mut head = 8_u64;
        if length == 1 {
            let large = available
                .get(8..16)
                .ok_or_else(|| malformed("truncated large box header"))?;
            length = u64::from_be_bytes([
                large[0], large[1], large[2], large[3], large[4], large[5], large[6], large[7],
            ]);
            head = 16;
        } else if length == 0 {
            length = total - pos;
        }
        let end = pos
            .checked_add(length)
            .ok_or_else(|| malformed("top-level box length overflow"))?;
        if length < head || end > total {
            return Err(malformed("top-level box length outside the file"));
        }
        boxes.push(TopBox {
            kind,
            body: (
                pos.checked_add(head)
                    .ok_or_else(|| malformed("top-level body offset overflow"))?,
                end,
            ),
        });
        pos = end;
        if pos >= header.len() as u64 && pos < total {
            // Remaining box headers are outside the inspected window. Metadata
            // is expected before the bulk data, so stop scanning.
            truncated = true;
            break;
        }
    }
    if truncated && boxes.is_empty() {
        return Err(budget("metadata beyond the 64 KiB header window"));
    }
    Ok(boxes)
}

fn body<'a>(header: &'a [u8], range: (u64, u64), what: &str) -> Result<&'a [u8]> {
    let start = usize::try_from(range.0).map_err(|_| budget(what))?;
    let end = usize::try_from(range.1).map_err(|_| budget(what))?;
    header
        .get(start..end)
        .ok_or_else(|| budget(format!("{what} beyond the 64 KiB header window")))
}
fn pick<'b>(boxes: &'b [TopBox], kind: &[u8; 4], what: &str) -> Result<&'b TopBox> {
    let mut found = None;
    for item in boxes {
        if &item.kind == kind && found.replace(item).is_some() {
            return Err(malformed(format!("duplicate {what} box")));
        }
    }
    found.ok_or_else(|| unsupported(format!("missing {what} box")))
}
fn set<'a>(slot: &mut Option<&'a [u8]>, value: &'a [u8], what: &str) -> Result<()> {
    if slot.replace(value).is_some() {
        return Err(malformed(format!("duplicate {what} box")));
    }
    Ok(())
}

pub(super) fn parse<'a>(header: &'a [u8], total: u64, max_pixels: u64) -> Result<Item<'a>> {
    let boxes = top_boxes(header, total)?;
    let ftyp = body(header, pick(&boxes, b"ftyp", "ftyp")?.body, "ftyp")?;
    if ftyp.len() < 12 || !ftyp.len().is_multiple_of(4) {
        return Err(malformed("invalid ftyp box"));
    }
    let brand = ftyp.get(..4).ok_or_else(|| malformed("invalid ftyp box"))?;
    let compatible = ftyp.get(8..).unwrap_or(&[]);
    let heif_brand = |value: &[u8]| {
        value == b"heic"
            || value == b"heix"
            || value == b"heim"
            || value == b"heis"
            || value == b"hevc"
            || value == b"hevx"
            || value == b"mif1"
            || value == b"msf1"
    };
    if !heif_brand(brand)
        && !compatible
            .as_chunks::<4>()
            .0
            .iter()
            .any(|chunk| heif_brand(chunk))
    {
        return Err(unsupported("not a HEIF image brand"));
    }
    let meta = body(header, pick(&boxes, b"meta", "meta")?.body, "meta")?;
    if meta.len() < 4 || meta[0] != 0 {
        return Err(unsupported("unsupported meta box version"));
    }
    let mut hdlr = None;
    let mut pitm = None;
    let mut iinf = None;
    let mut iloc = None;
    let mut iprp = None;
    let mut iref = None;
    each_box(&meta[4..], MAX_META_CHILDREN, |item| match &item.kind {
        b"hdlr" => set(&mut hdlr, item.body, "hdlr"),
        b"pitm" => set(&mut pitm, item.body, "pitm"),
        b"iinf" => set(&mut iinf, item.body, "iinf"),
        b"iloc" => set(&mut iloc, item.body, "iloc"),
        b"iprp" => set(&mut iprp, item.body, "iprp"),
        b"iref" => set(&mut iref, item.body, "iref"),
        _ => Ok(()),
    })?;
    let handler = hdlr.ok_or_else(|| unsupported("missing hdlr box"))?;
    if handler.get(8..12) != Some(b"pict") {
        return Err(unsupported("HEIF handler is not a picture"));
    }
    let primary = primary_item(pitm.ok_or_else(|| unsupported("missing pitm box"))?)?;
    let items = items(iinf.ok_or_else(|| unsupported("missing iinf box"))?)?;
    let references = match iref {
        Some(data) => references(data, primary)?,
        None => References::default(),
    };
    let primary_kind = items
        .iter()
        .find(|(id, _)| *id == primary)
        .map(|(_, kind)| *kind)
        .ok_or_else(|| unsupported("primary item is not declared in iinf"))?;
    if &primary_kind == b"grid" || references.derived {
        let tiles = references.tiles.max(1);
        let suffix = if tiles == 1 { "tile" } else { "tiles" };
        return Err(unsupported(format!(
            "grid layout is not supported ({tiles} {suffix})"
        )));
    }
    if &primary_kind != b"hvc1" {
        return Err(unsupported(format!(
            "primary item type '{}' is not a single hvc1 image",
            String::from_utf8_lossy(&primary_kind)
        )));
    }
    if references.auxiliary_of_primary || references.primary_is_auxiliary {
        return Err(unsupported(
            "auxiliary image (alpha/depth) is not supported",
        ));
    }
    let top_level = items
        .iter()
        .filter(|(id, kind)| {
            image_item(kind)
                && !references.thumbnails.contains(id)
                && !references.auxiliaries.contains(id)
        })
        .count();
    if top_level > 1 {
        return Err(unsupported(format!(
            "multiple images are not supported ({top_level} top-level image items); grid layout is not supported"
        )));
    }
    let extent = location(
        iloc.ok_or_else(|| unsupported("missing iloc box"))?,
        primary,
    )?
    .ok_or_else(|| unsupported("primary item has no local extent"))?;
    let end = extent
        .0
        .checked_add(extent.1)
        .ok_or_else(|| malformed("item extent offset overflow"))?;
    if end > total {
        return Err(malformed("item extent lies outside the file"));
    }
    let mdats: Vec<(u64, u64)> = boxes
        .iter()
        .filter(|item| &item.kind == b"mdat")
        .map(|item| item.body)
        .collect();
    let inside_mdat = mdats
        .iter()
        .any(|&(start, stop)| extent.0 >= start && end <= stop);
    if mdats.is_empty() {
        if extent.0 < header.len() as u64 {
            return Err(malformed("item extent overlaps the parsed metadata"));
        }
    } else if !inside_mdat {
        return Err(malformed("item extent lies outside every mdat box"));
    }
    let properties = properties(
        iprp.ok_or_else(|| unsupported("missing iprp box"))?,
        primary,
    )?;
    let layout = layout(&properties, total, max_pixels)?;
    Ok(Item {
        layout,
        config: properties.config,
        extent,
    })
}

fn primary_item(data: &[u8]) -> Result<u32> {
    let mut reader = Bytes::new(data);
    let version = reader.u8()?;
    reader.skip(3)?;
    let id = match version {
        0 => u32::from(reader.u16()?),
        1 => reader.u32()?,
        _ => return Err(unsupported("unsupported pitm version")),
    };
    reader.finish()?;
    Ok(id)
}

fn items(data: &[u8]) -> Result<Vec<(u32, [u8; 4])>> {
    let mut reader = Bytes::new(data);
    let version = reader.u8()?;
    reader.skip(3)?;
    let count = match version {
        0 => usize::from(reader.u16()?),
        1 => usize::try_from(reader.u32()?).map_err(|_| budget("item count"))?,
        _ => return Err(unsupported("unsupported iinf version")),
    };
    if count > MAX_ITEMS {
        return Err(budget("item count"));
    }
    let rest = data
        .get(reader.pos..)
        .ok_or_else(|| malformed("truncated iinf box"))?;
    let mut items: Vec<(u32, [u8; 4])> = Vec::with_capacity(count.min(64));
    each_box(rest, MAX_ITEMS, |entry| {
        if &entry.kind != b"infe" {
            return Err(malformed("unexpected iinf child box"));
        }
        items.push(infe(entry.body)?);
        Ok(())
    })?;
    if items.len() != count {
        return Err(malformed("iinf item count does not match its entries"));
    }
    let mut seen: Vec<u32> = Vec::with_capacity(items.len());
    for &(id, _) in &items {
        if seen.contains(&id) {
            return Err(malformed("duplicate item ID"));
        }
        seen.push(id);
    }
    Ok(items)
}

fn infe(data: &[u8]) -> Result<(u32, [u8; 4])> {
    let mut reader = Bytes::new(data);
    let version = reader.u8()?;
    reader.skip(3)?;
    let id = match version {
        2 => u32::from(reader.u16()?),
        3 => reader.u32()?,
        0 | 1 => {
            // Legacy items carry no item_type; only their ID is usable.
            let id = u32::from(reader.u16()?);
            reader.skip(2)?;
            skip_c_string(&mut reader)?;
            return Ok((id, [0; 4]));
        }
        _ => return Err(unsupported("unsupported infe version")),
    };
    reader.skip(2)?; // item_protection_index
    let kind = reader
        .take(4)?
        .try_into()
        .map_err(|_| malformed("truncated infe item type"))?;
    Ok((id, kind))
}

fn skip_c_string(reader: &mut Bytes<'_>) -> Result<()> {
    while reader.remaining() > 0 {
        if reader.u8()? == 0 {
            return Ok(());
        }
    }
    Err(malformed("unterminated item name"))
}

/// One local item location reduced to the primary item's single extent.
fn location(data: &[u8], primary: u32) -> Result<Option<(u64, u64)>> {
    let mut reader = Bytes::new(data);
    let version = reader.u8()?;
    reader.skip(3)?;
    if version > 2 {
        return Err(unsupported("unsupported iloc version"));
    }
    let sizes = reader.u8()?;
    let offset_size = usize::from(sizes >> 4);
    let length_size = usize::from(sizes & 0x0f);
    let sizes = reader.u8()?;
    let base_size = usize::from(sizes >> 4);
    let index_size = if version >= 1 {
        usize::from(sizes & 0x0f)
    } else {
        0
    };
    for width in [offset_size, length_size, base_size, index_size] {
        if !matches!(width, 0 | 4 | 8) {
            return Err(unsupported("unsupported iloc field width"));
        }
    }
    let count = if version < 2 {
        usize::from(reader.u16()?)
    } else {
        usize::try_from(reader.u32()?).map_err(|_| budget("iloc item count"))?
    };
    if count > MAX_ITEMS {
        return Err(budget("iloc item count"));
    }
    let mut total_extents = 0usize;
    let mut found = None;
    for _ in 0..count {
        let id = if version < 2 {
            u32::from(reader.u16()?)
        } else {
            reader.u32()?
        };
        let method = if version >= 1 {
            reader.u16()? & 0x0f
        } else {
            0
        };
        let reference = reader.u16()?;
        let base = reader.uint(base_size)?;
        let extents = usize::from(reader.u16()?);
        if extents > MAX_EXTENTS
            || total_extents
                .checked_add(extents)
                .is_none_or(|total| total > MAX_TOTAL_EXTENTS)
        {
            return Err(budget("iloc extent count"));
        }
        total_extents += extents;
        let mut single = None;
        for _ in 0..extents {
            if version >= 1 && index_size > 0 {
                reader.uint(index_size)?;
            }
            let offset = reader.uint(offset_size)?;
            let length = reader.uint(length_size)?;
            if extents == 1 {
                let absolute = base
                    .checked_add(offset)
                    .ok_or_else(|| malformed("item extent offset overflow"))?;
                single = Some((absolute, length));
            }
        }
        if id != primary {
            continue;
        }
        if method != 0 {
            return Err(unsupported(
                "item construction method is not a local file extent",
            ));
        }
        if reference != 0 {
            return Err(unsupported("external data references are not supported"));
        }
        let (offset, length) =
            single.ok_or_else(|| unsupported("primary item must have exactly one extent"))?;
        if length == 0 {
            return Err(malformed("primary item has an empty extent"));
        }
        if found.replace((offset, length)).is_some() {
            return Err(malformed("duplicate primary item location"));
        }
    }
    reader.finish()?;
    Ok(found)
}

#[derive(Default)]
struct References {
    thumbnails: Vec<u32>,
    auxiliaries: Vec<u32>,
    derived: bool,
    tiles: usize,
    auxiliary_of_primary: bool,
    primary_is_auxiliary: bool,
}

fn references(data: &[u8], primary: u32) -> Result<References> {
    let mut reader = Bytes::new(data);
    let version = reader.u8()?;
    reader.skip(3)?;
    if version > 1 {
        return Err(unsupported("unsupported iref version"));
    }
    let rest = data
        .get(reader.pos..)
        .ok_or_else(|| malformed("truncated iref box"))?;
    let mut references = References::default();
    each_box(rest, MAX_META_CHILDREN, |entry| {
        let mut cursor = Bytes::new(entry.body);
        let from = match version {
            0 => u32::from(cursor.u16()?),
            _ => cursor.u32()?,
        };
        let count = usize::from(cursor.u16()?);
        if count > MAX_REFERENCES {
            return Err(budget("iref target count"));
        }
        match &entry.kind {
            b"thmb" => references.thumbnails.push(from),
            b"auxl" => {
                references.auxiliaries.push(from);
                references.primary_is_auxiliary |= from == primary;
            }
            b"dimg" if from == primary => {
                references.derived = true;
                references.tiles = count;
            }
            _ => {}
        }
        for _ in 0..count {
            let to = match version {
                0 => u32::from(cursor.u16()?),
                _ => cursor.u32()?,
            };
            if &entry.kind == b"auxl" && to == primary {
                references.auxiliary_of_primary = true;
            }
        }
        Ok(())
    })?;
    Ok(references)
}

fn image_item(kind: &[u8; 4]) -> bool {
    matches!(
        kind,
        b"hvc1" | b"hev1" | b"av01" | b"grid" | b"iden" | b"iovl" | b"jpeg"
    )
}

/// Item transforms in `ipma` association order: `irot`, `imir` and `clap`.
///
/// Each one applies to the frame its predecessors produced, which is what
/// libheif's `box.cc` does: a `clap` associated after `irot` crops the rotated
/// picture and a `clap` associated before it crops the coded one. Both orders
/// are legal and mean different rectangles, so identity is an empty list rather
/// than a set of flags.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Transforms {
    ops: Vec<Operation>,
}

impl Transforms {
    pub fn is_identity(&self) -> bool {
        self.ops.is_empty()
    }

    pub fn operations(&self) -> impl Iterator<Item = Operation> + '_ {
        self.ops.iter().cloned()
    }

    /// Display size in coded coordinates, i.e. after every item transform.
    pub fn apply(&self, size: (u32, u32)) -> (u32, u32) {
        self.ops.iter().fold(size, |(width, height), op| match op {
            Operation::Crop { width, height, .. } => (*width, *height),
            Operation::Rotate { degrees } if degrees % 180 != 0 => (height, width),
            _ => (width, height),
        })
    }

    #[cfg(test)]
    pub(super) fn from_ops(ops: Vec<Operation>) -> Self {
        Self { ops }
    }
}

/// One transform as declared by the item, before the coded size is known.
enum Raw {
    Rotate(u8),
    Mirror(Axis),
    Clap {
        width: u32,
        height: u32,
        offset: (i64, i64),
    },
}

/// `clap` numerator/denominator pairs: no rounding, because libheif rounds a
/// fractional aperture to the nearest pixel and both readers would then
/// disagree about which pixels the file describes.
fn exact(numerator: i64, denominator: i64, what: &str) -> Result<i64> {
    if denominator <= 0 {
        return Err(malformed(format!("invalid {what} denominator")));
    }
    if numerator % denominator != 0 {
        return Err(unsupported(format!(
            "fractional {what} would need rounding"
        )));
    }
    Ok(numerator / denominator)
}

fn clean_aperture(value: &[u8]) -> Result<Raw> {
    if value.len() != 32 {
        return Err(malformed("invalid clap size"));
    }
    let word = |index: usize| {
        i64::from(i32::from_be_bytes(
            value[index * 4..index * 4 + 4].try_into().unwrap(),
        ))
    };
    let width = exact(word(0), word(1), "clean aperture width")?;
    let height = exact(word(2), word(3), "clean aperture height")?;
    let offset = (
        exact(word(4), word(5), "clean aperture horizontal offset")?,
        exact(word(6), word(7), "clean aperture vertical offset")?,
    );
    let size = |value: i64, what: &str| {
        u32::try_from(value)
            .ok()
            .filter(|n| (2..=8192).contains(n))
            .ok_or_else(|| unsupported(format!("clean aperture {what} {value} is out of range")))
    };
    Ok(Raw::Clap {
        width: size(width, "width")?,
        height: size(height, "height")?,
        offset,
    })
}

/// Fold the declared transforms through the coded size. Every rectangle is
/// resolved and bounds-checked here, so the operators cannot address pixels
/// outside the decoded picture.
fn build(raw: &[Raw], size: (u32, u32)) -> Result<Transforms> {
    let mut ops = Vec::with_capacity(raw.len());
    let (mut width, mut height) = size;
    for item in raw {
        match *item {
            Raw::Rotate(turns) => {
                if turns != 0 {
                    ops.push(Operation::Rotate {
                        degrees: 360 - u16::from(turns) * 90,
                    });
                }
                if turns % 2 == 1 {
                    (width, height) = (height, width);
                }
            }
            Raw::Mirror(axis) => ops.push(Operation::Flip { axis }),
            Raw::Clap {
                width: ap_width,
                height: ap_height,
                offset,
            } => {
                let (dw, dh) = (
                    i64::from(width) - i64::from(ap_width),
                    i64::from(height) - i64::from(ap_height),
                );
                if dw < 0 || dh < 0 {
                    return Err(malformed("clean aperture is larger than the image"));
                }
                if dw % 2 != 0 || dh % 2 != 0 {
                    return Err(unsupported(
                        "clean aperture centre is not on a pixel boundary",
                    ));
                }
                let (left, top) = (dw / 2 + offset.0, dh / 2 + offset.1);
                if left < 0
                    || top < 0
                    || left + i64::from(ap_width) > i64::from(width)
                    || top + i64::from(ap_height) > i64::from(height)
                {
                    return Err(malformed("clean aperture lies outside the image"));
                }
                ops.push(Operation::Crop {
                    x: u32::try_from(left).map_err(|_| malformed("clean aperture offset"))?,
                    y: u32::try_from(top).map_err(|_| malformed("clean aperture offset"))?,
                    width: ap_width,
                    height: ap_height,
                });
                width = ap_width;
                height = ap_height;
            }
        }
    }
    Ok(Transforms { ops })
}

struct Properties<'a> {
    raw: Vec<Raw>,
    icc: Option<&'a [u8]>,
    config: &'a [u8],
    size: (u32, u32),
    pixi: Option<&'a [u8]>,
    matrix: u8,
    full_range: bool,
}

fn properties<'a>(data: &'a [u8], primary: u32) -> Result<Properties<'a>> {
    let mut ipco = None;
    let mut ipma = None;
    each_box(data, MAX_META_CHILDREN, |entry| match &entry.kind {
        b"ipco" => set(&mut ipco, entry.body, "ipco"),
        b"ipma" => set(&mut ipma, entry.body, "ipma"),
        _ => Ok(()),
    })?;
    let ipco = ipco.ok_or_else(|| unsupported("missing ipco box"))?;
    let mut list: Vec<([u8; 4], &'a [u8])> = Vec::new();
    each_box(ipco, MAX_PROPERTIES, |entry| {
        list.push((entry.kind, entry.body));
        Ok(())
    })?;
    let associated = associations(
        ipma.ok_or_else(|| unsupported("missing ipma box"))?,
        primary,
    )?;
    let (mut config, mut ispe, mut pixi, mut colours) = (None, None, None, Vec::new());
    let mut raw = Vec::new();
    let (mut rotation, mut mirror, mut aperture) = (false, false, false);
    for (index, essential) in associated {
        let index = usize::try_from(index).map_err(|_| malformed("ipma property index"))?;
        let (kind, value) = list
            .get(index.saturating_sub(1))
            .ok_or_else(|| malformed("ipma property index outside ipco"))?;
        match kind {
            b"hvcC" => set(&mut config, value, "hvcC property")?,
            b"ispe" => set(&mut ispe, value, "ispe property")?,
            b"pixi" => set(&mut pixi, value, "pixi property")?,
            b"colr" => colours.push(*value),
            b"irot" => {
                let [turns @ 0..=3] = **value else {
                    return Err(malformed("invalid irot size or reserved bits"));
                };
                if std::mem::replace(&mut rotation, true) {
                    return Err(malformed("duplicate irot property"));
                }
                raw.push(Raw::Rotate(turns));
            }
            b"imir" => {
                let axis = match *value {
                    [0] => Axis::Vertical,
                    [1] => Axis::Horizontal,
                    _ => return Err(malformed("invalid imir size or reserved bits")),
                };
                if std::mem::replace(&mut mirror, true) {
                    return Err(malformed("duplicate imir property"));
                }
                raw.push(Raw::Mirror(axis));
            }
            b"clap" => {
                if std::mem::replace(&mut aperture, true) {
                    return Err(malformed("duplicate clap property"));
                }
                raw.push(clean_aperture(value)?);
            }
            b"auxC" => return Err(unsupported("auxiliary images are not supported")),
            other if essential => {
                return Err(unsupported(format!(
                    "unknown essential item property '{}'",
                    String::from_utf8_lossy(other)
                )));
            }
            _ => {}
        }
    }
    let config = config.ok_or_else(|| unsupported("missing hvcC property"))?;
    if config.len() > heic::MAX_CONFIG {
        return Err(budget("hvcC payload"));
    }
    let ispe = ispe.ok_or_else(|| unsupported("missing ispe property"))?;
    if ispe.len() != 12 || ispe.get(..4) != Some(&[0, 0, 0, 0]) {
        return Err(malformed("invalid ispe property"));
    }
    let size = (
        u32::from_be_bytes([ispe[4], ispe[5], ispe[6], ispe[7]]),
        u32::from_be_bytes([ispe[8], ispe[9], ispe[10], ispe[11]]),
    );
    let mut nclx = None;
    let mut icc = None;
    for colour in colours {
        match colour.get(..4) {
            Some(b"nclx") => {
                let value = nclx_of(colour)?;
                if nclx.replace(value).is_some() {
                    return Err(unsupported("multiple nclx colour profiles"));
                }
            }
            Some(b"prof") | Some(b"rICC") => {
                if icc.replace(&colour[4..]).is_some() {
                    return Err(unsupported("multiple ICC profiles"));
                }
                crate::icc::validate_color_channels(&colour[4..], 3)?;
            }
            _ => return Err(unsupported("unknown colour_type in colr property")),
        }
    }
    let (matrix, full_range) = nclx.ok_or_else(|| {
        unsupported(if icc.is_some() {
            "ICC colour profile without an nclx profile"
        } else {
            "missing nclx colour profile"
        })
    })?;
    Ok(Properties {
        raw,
        icc,
        config,
        size,
        pixi,
        matrix,
        full_range,
    })
}

fn associations(data: &[u8], primary: u32) -> Result<Vec<(u32, bool)>> {
    let mut reader = Bytes::new(data);
    let version = reader.u8()?;
    let flags = reader.u24()?;
    if version > 1 {
        return Err(unsupported("unsupported ipma version"));
    }
    let count = reader.u32()?;
    if count > MAX_ITEMS as u32 {
        return Err(budget("ipma entry count"));
    }
    let wide = flags & 1 != 0;
    let mut found = Vec::new();
    let mut seen = false;
    for _ in 0..count {
        let id = if version == 0 {
            u32::from(reader.u16()?)
        } else {
            reader.u32()?
        };
        let associations = usize::from(reader.u8()?);
        if associations > MAX_ASSOCIATIONS {
            return Err(budget("ipma association count"));
        }
        let mut list = Vec::with_capacity(associations);
        for _ in 0..associations {
            let raw = if wide {
                u32::from(reader.u16()?)
            } else {
                u32::from(reader.u8()?)
            };
            let mask = if wide { 0x8000 } else { 0x80 };
            let index = if wide { raw & 0x7fff } else { raw & 0x7f };
            if index == 0 {
                return Err(malformed("ipma property index zero"));
            }
            list.push((index, raw & mask != 0));
        }
        if id == primary {
            if seen {
                return Err(malformed("duplicate ipma entry for the primary item"));
            }
            seen = true;
            found = list;
        }
    }
    reader.finish()?;
    Ok(found)
}

fn nclx_of(colour: &[u8]) -> Result<(u8, bool)> {
    if colour.len() != 11 {
        return Err(malformed("invalid nclx colour profile"));
    }
    let primaries = u16::from_be_bytes([colour[4], colour[5]]);
    let transfer = u16::from_be_bytes([colour[6], colour[7]]);
    let matrix = u16::from_be_bytes([colour[8], colour[9]]);
    let range = colour[10];
    if primaries != 1 {
        return Err(unsupported(format!(
            "colour primaries {primaries} are not BT.709 (1)"
        )));
    }
    if transfer != 13 {
        return Err(unsupported(format!(
            "transfer characteristics {transfer} are not sRGB (13)"
        )));
    }
    if !matches!(matrix, 1 | 6) {
        return Err(unsupported(format!(
            "matrix coefficients {matrix} are not BT.709 (1) or BT.601 (6)"
        )));
    }
    if range & 0x7f != 0 {
        return Err(malformed("reserved bits in the nclx full_range byte"));
    }
    Ok((matrix as u8, range & 0x80 != 0))
}

fn layout(properties: &Properties<'_>, total: u64, max_pixels: u64) -> Result<Layout> {
    let config = properties.config;
    if config.len() < 23 || config[0] != 1 {
        return Err(unsupported("invalid HEVCDecoderConfigurationRecord"));
    }
    if config[16] & 3 != 1 {
        return Err(unsupported("HEVC chroma format is not 4:2:0"));
    }
    let luma = config[17] & 7;
    let chroma = config[18] & 7;
    if luma != chroma || !matches!(luma, 0 | 2) {
        return Err(unsupported("HEVC bit depth is not 8 or 10 bits"));
    }
    let depth = luma + 8;
    if config[21] & 3 != 3 {
        return Err(unsupported("hvcC lengthSizeMinusOne must be 3"));
    }
    let [_, sps, _] = parameter_sets(config)?;
    let (width, height, sps_depth) = sequence(sps)?;
    if sps_depth != depth {
        return Err(unsupported("SPS bit depth differs from hvcC"));
    }
    if (width, height) != properties.size {
        return Err(unsupported(format!(
            "SPS dimensions {width}x{height} differ from ispe {}x{}",
            properties.size.0, properties.size.1
        )));
    }
    if let Some(pixi) = properties.pixi {
        let bits = pixi
            .get(5..)
            .ok_or_else(|| malformed("invalid pixi property"))?;
        if pixi.get(4) != Some(&3) || bits.len() != 3 || bits.iter().any(|value| *value != depth) {
            return Err(unsupported(
                "pixi channel count or bit depth differs from hvcC",
            ));
        }
    }
    heic::dimensions((width, height), depth, max_pixels)?;
    let transforms = build(&properties.raw, (width, height))?;
    let display = transforms.apply((width, height));
    if !(2..=8192).contains(&display.0) || !(2..=8192).contains(&display.1) {
        return Err(unsupported("clean aperture display size is out of range"));
    }
    Ok(Layout {
        transforms,
        payloads: super::bmff::Payloads {
            icc: properties.icc.map(<[u8]>::to_vec),
            ..Default::default()
        },
        third_party: true,
        file_len: total,
        matrix: properties.matrix,
        full_range: properties.full_range,
        chroma_position: 0,
        info: ImageInfo {
            width,
            height,
            channels: 3,
            bits_per_channel: depth,
            frames: 1,
            format: "heic".into(),
            has_alpha: false,
        },
    })
}

/// Extract the single VPS/SPS/PPS chain from an hvcC record.
pub(super) fn parameter_sets(config: &[u8]) -> Result<[&[u8]; 3]> {
    if config.len() < 23 || config[0] != 1 {
        return Err(unsupported("invalid HEVCDecoderConfigurationRecord"));
    }
    let arrays = usize::from(config[22]);
    if arrays > MAX_ARRAYS {
        return Err(budget("hvcC array count"));
    }
    let mut reader = Bytes::new(
        config
            .get(23..)
            .ok_or_else(|| malformed("truncated hvcC record"))?,
    );
    let (mut vps, mut sps, mut pps) = (None, None, None);
    for _ in 0..arrays {
        let kind = reader.u8()? & 0x3f;
        let count = usize::from(reader.u16()?);
        if count > MAX_ARRAY_NALS {
            return Err(budget("hvcC array length"));
        }
        for _ in 0..count {
            let length = usize::from(reader.u16()?);
            if !(3..=MAX_PARAMETER_SET).contains(&length) || length > reader.remaining() {
                return Err(malformed("invalid hvcC parameter set length"));
            }
            let nal = reader.take(length)?;
            let slot = match kind {
                32 => &mut vps,
                33 => &mut sps,
                34 => &mut pps,
                _ => continue,
            };
            if nal[1] != 1 || (nal[0] >> 1) != kind || nal[0] & 1 != 0 {
                return Err(malformed("invalid hvcC parameter set NAL header"));
            }
            if slot.replace(nal).is_some() {
                return Err(unsupported("multiple parameter sets of one kind"));
            }
        }
    }
    reader.finish()?;
    let missing = || unsupported("hvcC is missing a VPS, SPS or PPS");
    Ok([
        vps.ok_or_else(missing)?,
        sps.ok_or_else(missing)?,
        pps.ok_or_else(missing)?,
    ])
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn read(&mut self, count: u32) -> Result<u64> {
        if count > 64 {
            return Err(malformed("bit field width"));
        }
        let mut value = 0_u64;
        for _ in 0..count {
            let byte = self
                .data
                .get(self.pos / 8)
                .ok_or_else(|| malformed("truncated SPS"))?;
            value = (value << 1) | u64::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Ok(value)
    }
    fn skip(&mut self, count: u32) -> Result<()> {
        let end = self
            .pos
            .checked_add(count as usize)
            .ok_or_else(|| malformed("SPS bit position overflow"))?;
        if end > self.data.len().saturating_mul(8) {
            return Err(malformed("truncated SPS"));
        }
        self.pos = end;
        Ok(())
    }
    fn flag(&mut self) -> Result<bool> {
        Ok(self.read(1)? != 0)
    }
    fn ue(&mut self, max: u64) -> Result<u64> {
        let mut zeros = 0_u32;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return Err(malformed("invalid Exp-Golomb code"));
            }
        }
        let value = ((1_u64 << zeros) - 1) + self.read(zeros)?;
        if value > max {
            return Err(unsupported("SPS field value is out of range"));
        }
        Ok(value)
    }
}

/// Remove emulation-prevention bytes from a parameter-set NAL.
fn rbsp(nal: &[u8]) -> Result<Vec<u8>> {
    let payload = nal
        .get(2..)
        .ok_or_else(|| malformed("truncated parameter set"))?;
    let mut out = Vec::with_capacity(payload.len());
    let mut zeros = 0_u8;
    for (index, &byte) in payload.iter().enumerate() {
        if zeros >= 2 {
            if byte < 3 {
                return Err(malformed("invalid emulation-prevention byte"));
            }
            if byte == 3 {
                if payload.get(index + 1).is_none_or(|next| *next > 3) {
                    return Err(malformed("invalid emulation-prevention byte"));
                }
                zeros = 0;
                continue;
            }
        }
        out.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    Ok(out)
}

/// Tolerant SPS prefix: chroma format, dimensions, conformance crop and depth.
fn sequence(nal: &[u8]) -> Result<(u32, u32, u8)> {
    if nal.len() < 4 || (nal[0] >> 1) != 33 || nal[1] != 1 {
        return Err(malformed("invalid SPS NAL header"));
    }
    let rbsp = rbsp(nal)?;
    let mut bits = Bits::new(&rbsp);
    bits.skip(4)?; // sps_video_parameter_set_id
    let sublayers = bits.read(3)?;
    bits.skip(1)?; // sps_temporal_id_nesting_flag
    if sublayers > 6 {
        return Err(malformed("invalid SPS sub-layer count"));
    }
    bits.skip(96)?; // general profile_tier_level
    if sublayers > 0 {
        let mut profile = [false; 7];
        let mut level = [false; 7];
        for index in 0..sublayers as usize {
            profile[index] = bits.flag()?;
            level[index] = bits.flag()?;
        }
        bits.skip(2 * (8 - sublayers as u32))?;
        for index in 0..sublayers as usize {
            if profile[index] {
                bits.skip(88)?;
            }
            if level[index] {
                bits.skip(8)?;
            }
        }
    }
    bits.ue(15)?; // sps_seq_parameter_set_id
    let chroma = bits.ue(3)?;
    if chroma == 3 && bits.flag()? {
        return Err(unsupported("separate colour planes are not supported"));
    }
    if chroma != 1 {
        return Err(unsupported("HEVC chroma format is not 4:2:0"));
    }
    let width = bits.ue(8192)?;
    let height = bits.ue(8192)?;
    let (mut crop_x, mut crop_y) = (0_u64, 0_u64);
    if bits.flag()? {
        let left = bits.ue(8192)?;
        let right = bits.ue(8192)?;
        let top = bits.ue(8192)?;
        let bottom = bits.ue(8192)?;
        crop_x = left
            .checked_add(right)
            .and_then(|sum| sum.checked_mul(2))
            .ok_or_else(|| malformed("SPS conformance window overflow"))?;
        crop_y = top
            .checked_add(bottom)
            .and_then(|sum| sum.checked_mul(2))
            .ok_or_else(|| malformed("SPS conformance window overflow"))?;
    }
    if crop_x >= width || crop_y >= height {
        return Err(malformed("SPS conformance window exceeds the picture"));
    }
    let luma = bits.ue(6)?;
    let chroma = bits.ue(6)?;
    if luma != chroma || !matches!(luma, 0 | 2) {
        return Err(unsupported("SPS bit depth is not 8 or 10 bits"));
    }
    let width = u32::try_from(width - crop_x).map_err(|_| malformed("SPS width"))?;
    let height = u32::try_from(height - crop_y).map_err(|_| malformed("SPS height"))?;
    Ok((width, height, luma as u8 + 8))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &[u8] = include_bytes!("red-blue.heic");
    const MDAT: usize = 32;

    fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }
    fn full(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
        let mut body = Vec::with_capacity(4 + payload.len());
        body.push(version);
        body.extend_from_slice(&flags.to_be_bytes()[1..]);
        body.extend_from_slice(payload);
        atom(kind, &body)
    }
    fn own_hvcc() -> Vec<u8> {
        let at = OWN.windows(4).position(|w| w == b"hvcC").unwrap();
        let size = u32::from_be_bytes(OWN[at - 4..at].try_into().unwrap()) as usize;
        OWN[at + 4..at - 4 + size].to_vec()
    }

    struct Fixture {
        items: Vec<(u32, [u8; 4])>,
        primary: u32,
        dimg: Option<Vec<u32>>,
        thumbnails: Vec<(u32, u32)>,
        colr: Option<[u8; 11]>,
        pixi: Option<u8>,
        hvcc: Option<Vec<u8>>,
        transforms: Vec<([u8; 4], Vec<u8>)>,
        size: (u32, u32),
        iloc64: bool,
        duplicate_pitm: bool,
        extent_offset: Option<u64>,
        extent_length: Option<u64>,
    }
    impl Default for Fixture {
        fn default() -> Self {
            Self {
                items: vec![(1, *b"hvc1")],
                primary: 1,
                dimg: None,
                thumbnails: Vec::new(),
                colr: Some(*b"nclx\0\x01\0\x0d\0\x01\0"),
                pixi: Some(8),
                hvcc: Some(own_hvcc()),
                transforms: Vec::new(),
                size: (256, 256),
                iloc64: false,
                duplicate_pitm: false,
                extent_offset: None,
                extent_length: None,
            }
        }
    }

    fn meta(fixture: &Fixture, extent_offset: u64) -> Vec<u8> {
        let mut payload = vec![0, 0, 0, 0]; // pre_defined
        payload.extend_from_slice(b"pict");
        payload.extend_from_slice(&[0; 13]);
        let mut children = full(b"hdlr", 0, 0, &payload);
        children.extend_from_slice(&full(
            b"pitm",
            0,
            0,
            &(fixture.primary as u16).to_be_bytes(),
        ));
        if fixture.duplicate_pitm {
            children.extend_from_slice(&full(
                b"pitm",
                0,
                0,
                &(fixture.primary as u16).to_be_bytes(),
            ));
        }
        let mut entries = Vec::new();
        for (id, kind) in &fixture.items {
            let mut infe = Vec::new();
            infe.extend_from_slice(&(*id as u16).to_be_bytes());
            infe.extend_from_slice(&0_u16.to_be_bytes());
            infe.extend_from_slice(kind);
            infe.push(0);
            entries.extend_from_slice(&full(b"infe", 2, 0, &infe));
        }
        let mut iinf = (fixture.items.len() as u16).to_be_bytes().to_vec();
        iinf.extend_from_slice(&entries);
        children.extend_from_slice(&full(b"iinf", 0, 0, &iinf));
        let offset = fixture.extent_offset.unwrap_or(extent_offset);
        let length = fixture.extent_length.unwrap_or(MDAT as u64);
        let mut loc = Vec::new();
        if fixture.iloc64 {
            loc.push(1);
            loc.extend_from_slice(&[0, 0, 0]);
            loc.push(0x88);
            loc.push(0x80);
            loc.extend_from_slice(&(fixture.items.len() as u16).to_be_bytes());
            for (id, _) in &fixture.items {
                loc.extend_from_slice(&(*id as u16).to_be_bytes());
                loc.extend_from_slice(&0_u16.to_be_bytes());
                loc.extend_from_slice(&0_u16.to_be_bytes());
                loc.extend_from_slice(&0_u64.to_be_bytes());
                loc.extend_from_slice(&1_u16.to_be_bytes());
                loc.extend_from_slice(&offset.to_be_bytes());
                loc.extend_from_slice(&length.to_be_bytes());
            }
        } else {
            loc.push(0);
            loc.extend_from_slice(&[0, 0, 0]);
            loc.push(0x44);
            loc.push(0x40);
            loc.extend_from_slice(&(fixture.items.len() as u16).to_be_bytes());
            for (id, _) in &fixture.items {
                loc.extend_from_slice(&(*id as u16).to_be_bytes());
                loc.extend_from_slice(&0_u16.to_be_bytes());
                loc.extend_from_slice(&0_u32.to_be_bytes());
                loc.extend_from_slice(&1_u16.to_be_bytes());
                loc.extend_from_slice(&(offset as u32).to_be_bytes());
                loc.extend_from_slice(&(length as u32).to_be_bytes());
            }
        }
        children.extend_from_slice(&atom(b"iloc", &loc));
        let mut refs = Vec::new();
        if let Some(tiles) = &fixture.dimg {
            let mut body = (fixture.primary as u16).to_be_bytes().to_vec();
            body.extend_from_slice(&(tiles.len() as u16).to_be_bytes());
            for tile in tiles {
                body.extend_from_slice(&(*tile as u16).to_be_bytes());
            }
            refs.extend_from_slice(&atom(b"dimg", &body));
        }
        for (from, to) in &fixture.thumbnails {
            let mut body = (*from as u16).to_be_bytes().to_vec();
            body.extend_from_slice(&1_u16.to_be_bytes());
            body.extend_from_slice(&(*to as u16).to_be_bytes());
            refs.extend_from_slice(&atom(b"thmb", &body));
        }
        if !refs.is_empty() {
            children.extend_from_slice(&full(b"iref", 0, 0, &refs));
        }
        let mut properties = Vec::new();
        if let Some(config) = &fixture.hvcc {
            properties.extend_from_slice(&atom(b"hvcC", config));
        }
        if let Some(colour) = &fixture.colr {
            properties.extend_from_slice(&atom(b"colr", colour));
        }
        let mut ispe = vec![0, 0, 0, 0];
        ispe.extend_from_slice(&fixture.size.0.to_be_bytes());
        ispe.extend_from_slice(&fixture.size.1.to_be_bytes());
        properties.extend_from_slice(&atom(b"ispe", &ispe));
        if let Some(bits) = fixture.pixi {
            properties.extend_from_slice(&atom(b"pixi", &[0, 0, 0, 0, 3, bits, bits, bits]));
        }
        // Appended last so their association order is the transform order.
        for (kind, value) in &fixture.transforms {
            properties.extend_from_slice(&atom(kind, value));
        }
        let associations = 1
            + usize::from(fixture.hvcc.is_some())
            + usize::from(fixture.colr.is_some())
            + usize::from(fixture.pixi.is_some())
            + fixture.transforms.len();
        let ipco = atom(b"ipco", &properties);
        let mut map = 1_u32.to_be_bytes().to_vec();
        map.extend_from_slice(&(fixture.primary as u16).to_be_bytes());
        map.push(associations as u8);
        for index in 1..=associations {
            map.push(if index == 1 {
                0x80 | index as u8
            } else {
                index as u8
            });
        }
        let ipma = full(b"ipma", 0, 0, &map);
        let mut iprp = ipco;
        iprp.extend_from_slice(&ipma);
        children.extend_from_slice(&atom(b"iprp", &iprp));
        full(b"meta", 0, 0, &children)
    }

    fn build(fixture: &Fixture) -> Vec<u8> {
        let ftyp = atom(b"ftyp", b"heic\0\0\0\0mif1heic");
        let first = meta(fixture, 0);
        let offset = (ftyp.len() + first.len() + 8) as u64;
        let second = meta(fixture, offset);
        assert_eq!(first.len(), second.len());
        let mut out = ftyp;
        out.extend_from_slice(&second);
        out.extend_from_slice(&atom(b"mdat", &[0; MDAT]));
        out
    }

    fn parse_fixture(fixture: &Fixture) -> Result<Item<'_>> {
        let data = Box::leak(Box::new(build(fixture)));
        parse(data, data.len() as u64, 10_000_000)
    }

    #[test]
    fn reads_single_hvc1_item_with_32_and_64_bit_extents() {
        for iloc64 in [false, true] {
            let fixture = Fixture {
                iloc64,
                ..Fixture::default()
            };
            let data = build(&fixture);
            let item = parse(&data, data.len() as u64, 10_000_000).unwrap();
            assert_eq!(
                (
                    item.layout.info.width,
                    item.layout.info.height,
                    item.layout.info.bits_per_channel
                ),
                (256, 256, 8)
            );
            assert_eq!((item.layout.matrix, item.layout.full_range), (1, false));
            assert_eq!(item.layout.info.format, "heic");
            assert_eq!(item.extent.1, MDAT as u64);
            assert_eq!(item.config.len(), own_hvcc().len());
        }
    }

    #[test]
    fn every_truncation_is_rejected_without_panicking() {
        let fixture = Fixture::default();
        let data = build(&fixture);
        for end in 0..data.len() {
            assert!(
                parse(&data[..end], end as u64, 10_000_000).is_err(),
                "truncated at {end}"
            );
        }
    }

    #[test]
    fn rejects_grid_derived_images() {
        let fixture = Fixture {
            items: vec![(1, *b"grid"), (2, *b"hvc1"), (3, *b"hvc1")],
            dimg: Some(vec![2, 3]),
            ..Fixture::default()
        };
        let message = parse_fixture(&fixture)
            .err()
            .expect("expected rejection")
            .to_string();
        assert!(message.contains("grid layout"), "{message}");
    }

    #[test]
    fn rejects_multiple_top_level_images() {
        let fixture = Fixture {
            items: vec![(1, *b"hvc1"), (2, *b"hvc1"), (3, *b"hvc1")],
            thumbnails: vec![(3, 2)],
            ..Fixture::default()
        };
        let message = parse_fixture(&fixture)
            .err()
            .expect("expected rejection")
            .to_string();
        assert!(message.contains("multiple images"), "{message}");
        assert!(message.contains("grid layout"), "{message}");
    }

    #[test]
    fn rejects_bad_colour_depth_and_missing_configuration() {
        for colour in [
            *b"nclx\0\x02\0\x0d\0\x06\0",
            *b"nclx\0\x01\0\x10\0\x06\0",
            *b"nclx\0\x01\0\x0d\0\x02\0",
            *b"nclx\0\x01\0\x0d\0\x06\x81",
        ] {
            let fixture = Fixture {
                colr: Some(colour),
                ..Fixture::default()
            };
            assert!(parse_fixture(&fixture).is_err(), "{colour:?}");
        }
        let missing = Fixture {
            hvcc: None,
            ..Fixture::default()
        };
        assert!(
            parse_fixture(&missing)
                .err()
                .expect("expected rejection")
                .to_string()
                .contains("hvcC")
        );
        let pixi = Fixture {
            pixi: Some(10),
            ..Fixture::default()
        };
        assert!(parse_fixture(&pixi).is_err());
        let mismatched = Fixture {
            size: (512, 512),
            ..Fixture::default()
        };
        let message = parse_fixture(&mismatched)
            .err()
            .expect("expected rejection")
            .to_string();
        assert!(message.contains("differ"), "{message}");
    }

    #[test]
    fn reads_a_libheif_clean_aperture_and_keeps_coded_geometry() {
        let bytes = include_bytes!("aperture-512x384.heic");
        let item = parse(bytes, bytes.len() as u64, 10_000_000).expect("accepted aperture");
        assert_eq!(
            (item.layout.info.width, item.layout.info.height),
            (512, 384)
        );
        let display = item.layout.display_info();
        assert_eq!((display.width, display.height), (256, 192));
        let ops: Vec<Operation> = item.layout.transforms.operations().collect();
        assert!(
            matches!(
                ops.as_slice(),
                [Operation::Crop {
                    x: 192,
                    y: 64,
                    width: 256,
                    height: 192
                }]
            ),
            "{ops:?}"
        );

        // The same file below NVDEC's minimum frame size: the aperture is still
        // parsed, and only libheif can produce the pixels.
        let small = include_bytes!("small-aperture-96x64.heic");
        let item = parse(small, small.len() as u64, 10_000_000).expect("accepted small aperture");
        assert_eq!((item.layout.info.width, item.layout.info.height), (96, 64));
        let display = item.layout.display_info();
        assert_eq!((display.width, display.height), (64, 48));
    }

    #[test]
    fn reads_rotation_and_mirroring_in_association_order() {
        let operations = |transforms: Vec<([u8; 4], Vec<u8>)>| {
            let fixture = Fixture {
                transforms,
                ..Fixture::default()
            };
            let item = parse_fixture(&fixture).expect("accepted orientation");
            item.layout.transforms.operations().collect::<Vec<_>>()
        };
        let rotated = operations(vec![(*b"irot", vec![1])]);
        assert!(
            matches!(rotated.as_slice(), [Operation::Rotate { degrees: 270 }]),
            "{rotated:?}"
        );
        let vertical = operations(vec![(*b"imir", vec![0])]);
        assert!(
            matches!(
                vertical.as_slice(),
                [Operation::Flip {
                    axis: Axis::Vertical
                }]
            ),
            "{vertical:?}"
        );
        let horizontal = operations(vec![(*b"imir", vec![1])]);
        assert!(
            matches!(
                horizontal.as_slice(),
                [Operation::Flip {
                    axis: Axis::Horizontal
                }]
            ),
            "{horizontal:?}"
        );
        // The association order decides whether the mirror comes first.
        let rotation_then_mirror = operations(vec![(*b"irot", vec![1]), (*b"imir", vec![1])]);
        assert!(
            matches!(
                rotation_then_mirror.as_slice(),
                [
                    Operation::Rotate { degrees: 270 },
                    Operation::Flip {
                        axis: Axis::Horizontal
                    }
                ]
            ),
            "{rotation_then_mirror:?}"
        );
        let mirror_then_rotation = operations(vec![(*b"imir", vec![1]), (*b"irot", vec![1])]);
        assert!(
            matches!(
                mirror_then_rotation.as_slice(),
                [
                    Operation::Flip {
                        axis: Axis::Horizontal
                    },
                    Operation::Rotate { degrees: 270 }
                ]
            ),
            "{mirror_then_rotation:?}"
        );
        let zero = operations(vec![(*b"irot", vec![0])]);
        assert!(zero.is_empty(), "{zero:?}");
    }

    #[test]
    fn rejects_malformed_or_repeated_orientation_properties() {
        for transforms in [
            vec![(*b"irot", vec![4])],
            vec![(*b"irot", vec![1, 0])],
            vec![(*b"irot", vec![])],
            vec![(*b"imir", vec![2])],
            vec![(*b"imir", vec![])],
            vec![(*b"irot", vec![1]), (*b"irot", vec![2])],
            vec![(*b"imir", vec![0]), (*b"imir", vec![1])],
        ] {
            let fixture = Fixture {
                transforms: transforms.clone(),
                ..Fixture::default()
            };
            assert!(
                parse_fixture(&fixture).is_err(),
                "expected rejection for {transforms:?}"
            );
        }
        // An explicit zero turn still counts as the property being present.
        let fixture = Fixture {
            transforms: vec![(*b"irot", vec![0]), (*b"irot", vec![1])],
            ..Fixture::default()
        };
        assert!(parse_fixture(&fixture).is_err());
    }

    /// `clap` payload: widthN/D, heightN/D, horizOffN/D, vertOffN/D.
    fn clap(fields: [i32; 8]) -> Vec<u8> {
        fields
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect()
    }

    #[test]
    fn clean_aperture_crops_in_association_order() {
        // The fixture is 256x256, so a 128x64 aperture centred and then moved
        // 8 px right and 8 px down covers (72, 104).
        let aperture = clap([128, 1, 64, 1, 8, 1, 8, 1]);
        let geometry = |transforms: Vec<([u8; 4], Vec<u8>)>| {
            let fixture = Fixture {
                transforms,
                ..Fixture::default()
            };
            let item = parse_fixture(&fixture).expect("accepted clean aperture");
            let ops: Vec<Operation> = item.layout.transforms.operations().collect();
            (
                ops,
                item.layout.transforms.apply((256, 256)),
                item.layout.display_info(),
            )
        };
        let (ops, size, display) = geometry(vec![(*b"clap", aperture.clone())]);
        assert!(
            matches!(
                ops.as_slice(),
                [Operation::Crop {
                    x: 72,
                    y: 104,
                    width: 128,
                    height: 64
                }]
            ),
            "{ops:?}"
        );
        assert_eq!(size, (128, 64));
        assert_eq!((display.width, display.height), (128, 64));
        assert_eq!((display.channels, display.bits_per_channel), (3, 8));

        // Associated after the rotation, the same aperture addresses the frame
        // the rotation produced, so the crop follows it in the operation list.
        let (ops, _, display) = geometry(vec![(*b"irot", vec![1]), (*b"clap", aperture.clone())]);
        assert!(
            matches!(
                ops.as_slice(),
                [
                    Operation::Rotate { degrees: 270 },
                    Operation::Crop {
                        x: 72,
                        y: 104,
                        width: 128,
                        height: 64
                    }
                ]
            ),
            "{ops:?}"
        );
        // The rotation runs first and the square coded frame keeps its shape,
        // so the aperture is what decides the display size.
        assert_eq!((display.width, display.height), (128, 64));

        // Associated before it, the crop addresses the coded frame.
        let (ops, _, display) = geometry(vec![
            (*b"clap", aperture),
            (*b"irot", vec![1]),
            (*b"imir", vec![1]),
        ]);
        assert!(
            matches!(
                ops.as_slice(),
                [
                    Operation::Crop {
                        x: 72,
                        y: 104,
                        width: 128,
                        height: 64
                    },
                    Operation::Rotate { degrees: 270 },
                    Operation::Flip {
                        axis: Axis::Horizontal
                    }
                ]
            ),
            "{ops:?}"
        );
        // The crop lands first here, so the rotation swaps the cropped frame.
        assert_eq!((display.width, display.height), (64, 128));

        // A negative offset may still describe a rectangle inside the frame.
        let (ops, _, _) = geometry(vec![(*b"clap", clap([128, 1, 128, 1, -64, 1, -64, 1]))]);
        assert!(
            matches!(
                ops.as_slice(),
                [Operation::Crop {
                    x: 0,
                    y: 0,
                    width: 128,
                    height: 128
                }]
            ),
            "{ops:?}"
        );
    }

    #[test]
    fn rejects_fractional_out_of_bounds_or_repeated_clean_apertures() {
        let cases: [(&str, [i32; 8]); 6] = [
            ("fractional", [511, 2, 128, 1, 0, 1, 0, 1]),
            ("zero denominator", [128, 0, 128, 1, 0, 1, 0, 1]),
            ("outside", [128, 1, 128, 1, 200, 1, 0, 1]),
            ("half pixel centre", [127, 1, 64, 1, 0, 1, 0, 1]),
            ("too small", [1, 1, 1, 1, 0, 1, 0, 1]),
            ("negative size", [-128, 1, 64, 1, 0, 1, 0, 1]),
        ];
        for (what, fields) in cases {
            let fixture = Fixture {
                transforms: vec![(*b"clap", clap(fields))],
                ..Fixture::default()
            };
            assert!(
                parse_fixture(&fixture).is_err(),
                "expected rejection for {what}"
            );
        }
        let repeated = Fixture {
            transforms: vec![
                (*b"clap", clap([128, 1, 64, 1, 0, 1, 0, 1])),
                (*b"clap", clap([128, 1, 64, 1, 0, 1, 0, 1])),
            ],
            ..Fixture::default()
        };
        let message = parse_fixture(&repeated)
            .err()
            .expect("expected rejection")
            .to_string();
        assert!(message.contains("duplicate clap"), "{message}");
    }

    #[test]
    fn rejects_duplicate_primary_and_out_of_range_fields() {
        let duplicate = Fixture {
            duplicate_pitm: true,
            ..Fixture::default()
        };
        assert!(
            parse_fixture(&duplicate)
                .err()
                .expect("expected rejection")
                .to_string()
                .contains("pitm")
        );
        let too_long = Fixture {
            extent_length: Some(64 * 1024),
            ..Fixture::default()
        };
        assert!(parse_fixture(&too_long).is_err());
        let overlapping = Fixture {
            extent_offset: Some(0),
            ..Fixture::default()
        };
        assert!(parse_fixture(&overlapping).is_err());
        let small = Fixture::default();
        assert!(parse(&build(&small), 100, 10_000_000).is_err());
    }

    fn sample(name: &str) -> Option<Vec<u8>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../out/thirdparty-heic")
            .join(name);
        std::fs::read(path).ok()
    }

    #[test]
    fn reads_libheif_written_single_image() {
        let Some(data) = sample("libheif-single.heic") else {
            eprintln!("skipping: out/thirdparty-heic/libheif-single.heic is absent");
            return;
        };
        let item = parse(&data, data.len() as u64, 100_000_000).unwrap();
        assert_eq!(
            (
                item.layout.info.width,
                item.layout.info.height,
                item.layout.info.bits_per_channel
            ),
            (1024, 768, 8)
        );
        assert_eq!((item.layout.matrix, item.layout.full_range), (6, true));
        assert_eq!(item.layout.file_len, data.len() as u64);
        assert_eq!(item.layout.info.format, "heic");
        assert_eq!(item.layout.info.channels, 3);
        assert_eq!(item.layout.info.frames, 1);
        assert!(!item.layout.info.has_alpha);
        let prefix = heic::annex_b_prefix(item.config).unwrap();
        let mut at = 0;
        let mut kinds = Vec::new();
        while at + 5 <= prefix.len() {
            assert_eq!(&prefix[at..at + 4], &[0, 0, 0, 1]);
            kinds.push(prefix[at + 4] >> 1);
            at = prefix[at + 4..]
                .windows(4)
                .position(|window| window == [0, 0, 0, 1])
                .map_or(prefix.len(), |next| at + 4 + next);
        }
        assert_eq!(kinds, vec![32, 33, 34]);
        assert_eq!(at + 4, prefix.len());
    }

    #[test]
    fn reports_the_multiple_image_sample_as_unsupported() {
        let Some(data) = sample("example.heic") else {
            eprintln!("skipping: out/thirdparty-heic/example.heic is absent");
            return;
        };
        let message = parse(&data, data.len() as u64, 100_000_000)
            .err()
            .expect("expected rejection")
            .to_string();
        assert!(message.contains("multiple images"), "{message}");
        assert!(message.contains("grid layout"), "{message}");
    }
}
