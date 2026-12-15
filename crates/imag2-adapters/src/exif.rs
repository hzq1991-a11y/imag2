//! Bounded validation, Orientation normalization and GPS removal for EXIF TIFF.
//!
//! Offsets are relative to this slice, which must not include `Exif\0\0`.
//! Preserve retains opaque values. RemoveGps accepts only known pointer-free
//! fields, erases GPS storage, and never relocates retained external payloads.
use imag2_core::{Error, ErrorKind, Result};
use std::{collections::BTreeSet, ops::Range};

const MAX_IFD_DEPTH: usize = 16;
const MAX_DIRECTORIES: usize = 64;
const MAX_TAGS: usize = 4096;
const MAX_IMAGE_RANGES: usize = 4096;

fn malformed(message: &str) -> Error {
    Error::coded(
        ErrorKind::SourceUnreadable,
        format!("invalid EXIF TIFF: {message}"),
    )
}

fn unsupported(message: &str) -> Error {
    Error::coded(ErrorKind::UnsupportedPolicy, message)
}

fn budget(message: &str) -> Error {
    Error::coded(ErrorKind::BudgetExceeded, message)
}

#[derive(Clone, Copy)]
enum Endian {
    Little,
    Big,
}

impl Endian {
    fn short(self, data: &[u8], offset: usize) -> Result<u16> {
        let bytes = data
            .get(offset..)
            .and_then(|rest| rest.get(..2))
            .ok_or_else(|| malformed("truncated SHORT"))?;
        let bytes = [bytes[0], bytes[1]];
        Ok(match self {
            Self::Little => u16::from_le_bytes(bytes),
            Self::Big => u16::from_be_bytes(bytes),
        })
    }

    fn long(self, data: &[u8], offset: usize) -> Result<u32> {
        let bytes = data
            .get(offset..)
            .and_then(|rest| rest.get(..4))
            .ok_or_else(|| malformed("truncated LONG"))?;
        let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
        Ok(match self {
            Self::Little => u32::from_le_bytes(bytes),
            Self::Big => u32::from_be_bytes(bytes),
        })
    }
}

fn extent(data: &[u8], offset: usize, length: usize) -> Result<Range<usize>> {
    let end = offset
        .checked_add(length)
        .filter(|&end| end <= data.len())
        .ok_or_else(|| malformed("directory or tag payload extends outside EXIF"))?;
    Ok(offset..end)
}

fn overlaps(left: &Range<usize>, right: &Range<usize>) -> bool {
    left.start < right.end && right.start < left.end
}

#[derive(Clone)]
struct Entry {
    tag: u16,
    at: usize,
    kind: u16,
    count: usize,
    value: Range<usize>,
}

impl Entry {
    fn read(data: &[u8], endian: Endian, at: usize) -> Result<Self> {
        let kind = endian.short(data, at + 2)?;
        let width = match kind {
            1 | 2 | 6 | 7 => 1_usize,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 => 8,
            _ => return Err(malformed("unknown TIFF field type")),
        };
        let count = usize::try_from(endian.long(data, at + 4)?)
            .map_err(|_| malformed("tag count overflow"))?;
        let length = count
            .checked_mul(width)
            .ok_or_else(|| malformed("tag type/count size overflow"))?;
        let offset = if length <= 4 {
            at + 8
        } else {
            let offset = usize::try_from(endian.long(data, at + 8)?)
                .map_err(|_| malformed("tag offset overflow"))?;
            if offset < 8 {
                return Err(malformed("tag payload overlaps the TIFF header"));
            }
            offset
        };
        Ok(Self {
            tag: endian.short(data, at)?,
            at,
            kind,
            count,
            value: extent(data, offset, length)?,
        })
    }

    fn unsigned(&self, data: &[u8], endian: Endian, index: usize) -> Result<usize> {
        if index >= self.count {
            return Err(malformed("pointer array index outside tag count"));
        }
        let width = match self.kind {
            3 => 2,
            4 | 13 => 4,
            _ => return Err(malformed("pointer has the wrong TIFF field type")),
        };
        let offset = index
            .checked_mul(width)
            .and_then(|delta| self.value.start.checked_add(delta))
            .ok_or_else(|| malformed("pointer array offset overflow"))?;
        if width == 2 {
            Ok(usize::from(endian.short(data, offset)?))
        } else {
            usize::try_from(endian.long(data, offset)?)
                .map_err(|_| malformed("pointer value overflow"))
        }
    }
}

#[derive(Clone, Copy)]
struct Orientation {
    value: u8,
    at: usize,
    entry: usize,
}

struct Payload {
    range: Range<usize>,
    entry: usize,
}

#[derive(Default)]
struct ImagePointers {
    strip_offsets: Option<Entry>,
    strip_lengths: Option<Entry>,
    tile_offsets: Option<Entry>,
    tile_lengths: Option<Entry>,
    jpeg_offset: Option<Entry>,
    jpeg_length: Option<Entry>,
    free_offsets: Option<Entry>,
    free_lengths: Option<Entry>,
}

impl ImagePointers {
    fn take(&mut self, tag: u16, entry: &Entry) -> Result<()> {
        let (slot, short_allowed, scalar) = match tag {
            0x0111 => (&mut self.strip_offsets, true, false),
            0x0117 => (&mut self.strip_lengths, true, false),
            0x0144 => (&mut self.tile_offsets, false, false),
            0x0145 => (&mut self.tile_lengths, true, false),
            0x0201 => (&mut self.jpeg_offset, false, true),
            0x0202 => (&mut self.jpeg_length, false, true),
            0x0120 => (&mut self.free_offsets, false, false),
            0x0121 => (&mut self.free_lengths, false, false),
            _ => return Ok(()),
        };
        if entry.kind != 4 && !(short_allowed && entry.kind == 3) {
            return Err(malformed(
                "image offset/length has the wrong TIFF field type",
            ));
        }
        if entry.count == 0 || (scalar && entry.count != 1) {
            return Err(malformed("image offset/length has an invalid count"));
        }
        if slot.replace(entry.clone()).is_some() {
            return Err(malformed("duplicate image offset/length tag"));
        }
        Ok(())
    }

    fn validate(self, data: &[u8], endian: Endian, ranges: &mut Vec<Range<usize>>) -> Result<()> {
        for (offsets, lengths) in [
            (self.strip_offsets, self.strip_lengths),
            (self.tile_offsets, self.tile_lengths),
            (self.jpeg_offset, self.jpeg_length),
            (self.free_offsets, self.free_lengths),
        ] {
            let (offsets, lengths) = match (offsets, lengths) {
                (None, None) => continue,
                (Some(offsets), Some(lengths)) => (offsets, lengths),
                _ => {
                    return Err(unsupported(
                        "EXIF image pointer has no matching offset/length tag",
                    ));
                }
            };
            if offsets.count != lengths.count {
                return Err(unsupported(
                    "EXIF image offset and length counts do not match",
                ));
            }
            if offsets.count > MAX_IMAGE_RANGES.saturating_sub(ranges.len()) {
                return Err(budget("EXIF image range budget exceeded"));
            }
            for index in 0..offsets.count {
                let offset = offsets.unsigned(data, endian, index)?;
                let length = lengths.unsigned(data, endian, index)?;
                let end = offset
                    .checked_add(length)
                    .filter(|&end| offset >= 8 && length > 0 && end <= data.len())
                    .ok_or_else(|| {
                        unsupported(
                            "EXIF image pointer cannot be validated inside the TIFF payload",
                        )
                    })?;
                ranges.push(offset..end);
            }
        }
        Ok(())
    }
}

struct Ifd {
    at: usize,
    depth: usize,
    main: bool,
}

enum Task {
    Enter(Ifd),
    Leave(usize),
}

struct Directory {
    at: usize,
    range: Range<usize>,
    entries: Vec<Entry>,
    next: usize,
}

struct Layout {
    endian: Endian,
    first: usize,
    directories: Vec<Directory>,
    payloads: Vec<Payload>,
    image_ranges: Vec<Range<usize>>,
    orientation: Option<Orientation>,
}

fn inspect(data: &[u8]) -> Result<Layout> {
    let endian = match data.get(..2) {
        Some(b"II") => Endian::Little,
        Some(b"MM") => Endian::Big,
        _ => return Err(malformed("missing or invalid byte order")),
    };
    if endian.short(data, 2)? != 42 {
        return Err(malformed("expected a classic TIFF header (magic 42)"));
    }
    let first = usize::try_from(endian.long(data, 4)?)
        .map_err(|_| malformed("first IFD offset overflow"))?;
    let mut tasks = vec![Task::Enter(Ifd {
        at: first,
        depth: 0,
        main: true,
    })];
    let mut visited = BTreeSet::new();
    let mut active = BTreeSet::new();
    let mut directories = Vec::new();
    let mut payloads = Vec::new();
    let mut image_ranges = Vec::new();
    let mut total_tags = 0_usize;
    let mut orientation = None;

    while let Some(task) = tasks.pop() {
        let ifd = match task {
            Task::Leave(at) => {
                active.remove(&at);
                continue;
            }
            Task::Enter(ifd) => ifd,
        };
        if active.contains(&ifd.at) {
            return Err(malformed("cyclic IFD pointer"));
        }
        if ifd.depth > MAX_IFD_DEPTH {
            return Err(budget("EXIF IFD depth budget exceeded"));
        }
        if visited.contains(&ifd.at) {
            continue;
        }
        if visited.len() >= MAX_DIRECTORIES {
            return Err(budget("EXIF directory budget exceeded"));
        }
        if ifd.at < 8 {
            return Err(malformed("IFD overlaps the TIFF header"));
        }
        let count = usize::from(endian.short(data, ifd.at)?);
        total_tags = total_tags
            .checked_add(count)
            .filter(|&count| count <= MAX_TAGS)
            .ok_or_else(|| budget("EXIF total tag budget exceeded"))?;
        let size = count
            .checked_mul(12)
            .and_then(|size| size.checked_add(6))
            .ok_or_else(|| malformed("IFD size overflow"))?;
        let directory = extent(data, ifd.at, size)?;
        let next_at = directory.end - 4;
        let mut entries = Vec::with_capacity(count);
        visited.insert(ifd.at);
        active.insert(ifd.at);
        let mut children = Vec::new();
        let mut pointers = ImagePointers::default();
        let mut has_orientation = false;

        for index in 0..count {
            // The full count*12+6 directory extent was checked above.
            let at = ifd.at + 2 + index * 12;
            let tag = endian.short(data, at)?;
            let entry = Entry::read(data, endian, at)?;
            if !entry.value.is_empty() {
                payloads.push(Payload {
                    range: entry.value.clone(),
                    entry: entry.at,
                });
            }
            if tag == 0x0112 {
                if has_orientation {
                    return Err(malformed("duplicate Orientation tag"));
                }
                has_orientation = true;
                if entry.kind != 3 || entry.count != 1 {
                    return Err(malformed("Orientation must have type SHORT and count 1"));
                }
                let value = endian.short(data, entry.value.start)?;
                if !(1..=8).contains(&value) {
                    return Err(malformed("Orientation is outside 1..=8"));
                }
                if ifd.main {
                    orientation = Some(Orientation {
                        value: value as u8,
                        at: entry.value.start,
                        entry: entry.at,
                    });
                }
            }
            match tag {
                0x8769 | 0x8825 | 0xa005 => {
                    if !matches!(entry.kind, 4 | 13) || entry.count != 1 {
                        return Err(malformed(
                            "Exif/GPS/Interop pointer must be one LONG or IFD",
                        ));
                    }
                    let at = entry.unsigned(data, endian, 0)?;
                    if at < 8 {
                        return Err(malformed("Exif/GPS/Interop IFD overlaps the TIFF header"));
                    }
                    children.push(at);
                }
                0x014a => {
                    return Err(unsupported(
                        "EXIF SubIFD pointers require a richer TIFF parser",
                    ));
                }
                0x0207..=0x0209 => {
                    return Err(unsupported(
                        "legacy EXIF JPEG table pointers cannot be validated",
                    ));
                }
                _ if entry.kind == 13 => {
                    return Err(unsupported("unknown explicit EXIF IFD pointer"));
                }
                _ => {}
            }
            pointers.take(tag, &entry)?;
            entries.push(entry);
        }
        pointers.validate(data, endian, &mut image_ranges)?;
        let next = usize::try_from(endian.long(data, next_at)?)
            .map_err(|_| malformed("next IFD offset overflow"))?;
        directories.push(Directory {
            at: ifd.at,
            range: directory,
            entries,
            next,
        });
        if next != 0 {
            children.push(next);
        }
        tasks.push(Task::Leave(ifd.at));
        for at in children.into_iter().rev() {
            tasks.push(Task::Enter(Ifd {
                at,
                depth: ifd.depth + 1,
                main: false,
            }));
        }
    }

    Ok(Layout {
        endian,
        first,
        directories,
        payloads,
        image_ranges,
        orientation,
    })
}

/// Validate EXIF before changing only the main Orientation's inline SHORT.
/// Opaque metadata and previews retain their original layout in Preserve mode.
/// All errors leave the input unchanged.
pub(crate) fn normalize(data: &mut [u8], _geometry_changed: bool) -> Result<Option<u8>> {
    let layout = inspect(data)?;
    if let Some(original) = layout.orientation {
        if original.value != 1 {
            let changed = original.at..original.at + 2;
            if layout.directories.iter().any(|directory| {
                directory.at != layout.first && overlaps(&changed, &directory.range)
            }) || layout.payloads.iter().any(|payload| {
                payload.entry != original.entry && overlaps(&changed, &payload.range)
            }) || layout
                .image_ranges
                .iter()
                .any(|range| overlaps(&changed, range))
            {
                return Err(malformed(
                    "Orientation edit overlaps another directory or payload",
                ));
            }
            let bytes = match layout.endian {
                Endian::Little => 1_u16.to_le_bytes(),
                Endian::Big => 1_u16.to_be_bytes(),
            };
            data[changed].copy_from_slice(&bytes);
        }
        Ok(Some(original.value))
    } else {
        Ok(None)
    }
}

mod gps;
pub(crate) use gps::{gps_field, remove_gps};

pub(crate) fn verify_gps_absent(data: &[u8]) -> Result<()> {
    let layout = inspect(data)?;
    if layout
        .directories
        .iter()
        .any(|directory| directory.entries.iter().any(|entry| entry.tag == 0x8825))
    {
        return Err(malformed("GPS pointer remains in encoded EXIF"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct Fixture {
        endian: Endian,
    }

    impl Fixture {
        fn short(self, data: &mut [u8], at: usize, value: u16) {
            let bytes = match self.endian {
                Endian::Little => value.to_le_bytes(),
                Endian::Big => value.to_be_bytes(),
            };
            data[at..at + 2].copy_from_slice(&bytes);
        }

        fn long(self, data: &mut [u8], at: usize, value: u32) {
            let bytes = match self.endian {
                Endian::Little => value.to_le_bytes(),
                Endian::Big => value.to_be_bytes(),
            };
            data[at..at + 4].copy_from_slice(&bytes);
        }

        fn tiff(self, length: usize, tags: u16) -> Vec<u8> {
            let mut data = vec![0xa5; length];
            data[..2].copy_from_slice(match self.endian {
                Endian::Little => b"II",
                Endian::Big => b"MM",
            });
            self.short(&mut data, 2, 42);
            self.long(&mut data, 4, 8);
            self.ifd(&mut data, 8, tags);
            data
        }

        fn ifd(self, data: &mut [u8], at: usize, tags: u16) {
            self.short(data, at, tags);
            self.long(data, at + 2 + usize::from(tags) * 12, 0);
        }

        fn tag(self, data: &mut [u8], at: usize, tag: u16, kind: u16, count: u32, value: u32) {
            self.short(data, at, tag);
            self.short(data, at + 2, kind);
            self.long(data, at + 4, count);
            self.long(data, at + 8, value);
        }

        fn orientation(self, data: &mut [u8], at: usize, value: u16) {
            self.tag(data, at, 0x0112, 3, 1, 0xa5a5a5a5);
            self.short(data, at + 8, value);
        }
    }

    fn fixtures() -> [Fixture; 2] {
        [
            Fixture {
                endian: Endian::Little,
            },
            Fixture {
                endian: Endian::Big,
            },
        ]
    }

    fn rejected_unchanged(mut data: Vec<u8>, kind: ErrorKind) {
        let before = data.clone();
        assert_eq!(normalize(&mut data, true).unwrap_err().kind(), kind);
        assert_eq!(data, before, "failed validation must never modify EXIF");
    }

    #[test]
    fn both_endians_change_only_the_main_orientation_short() {
        for f in fixtures() {
            for value in 1..=8 {
                for geometry_changed in [false, true] {
                    let mut data = f.tiff(192, 3);
                    f.orientation(&mut data, 10, value);
                    f.tag(&mut data, 22, 0x8769, 4, 1, 64);
                    f.tag(&mut data, 34, 0x8825, 4, 1, 112);
                    f.ifd(&mut data, 64, 2);
                    f.tag(&mut data, 66, 0x927c, 7, 9, 176);
                    f.tag(&mut data, 78, 0xa005, 4, 1, 144);
                    f.ifd(&mut data, 112, 1);
                    f.tag(&mut data, 114, 0, 1, 4, 0x00000302);
                    f.ifd(&mut data, 144, 0);
                    let before = data.clone();
                    let mut expected = before.clone();
                    f.short(&mut expected, 18, 1);
                    assert_eq!(
                        normalize(&mut data, geometry_changed).unwrap(),
                        Some(value as u8)
                    );
                    assert_eq!(data, expected);
                    assert_eq!(
                        &data[20..22],
                        &before[20..22],
                        "inline padding is preserved"
                    );
                    assert_eq!(normalize(&mut data, geometry_changed).unwrap(), Some(1));
                    assert_eq!(data, expected, "normalization is idempotent");
                }
            }
        }
    }

    #[test]
    fn absent_orientation_is_byte_identical_including_opaque_makernote() {
        for f in fixtures() {
            for geometry_changed in [false, true] {
                let mut data = f.tiff(80, 1);
                f.tag(&mut data, 10, 0x927c, 7, 13, 48);
                let before = data.clone();
                assert_eq!(normalize(&mut data, geometry_changed).unwrap(), None);
                assert_eq!(data, before);
            }
        }
    }

    #[test]
    fn thumbnail_orientation_and_embedded_jpeg_are_preserved() {
        for f in fixtures() {
            let mut data = f.tiff(144, 1);
            f.orientation(&mut data, 10, 6);
            f.long(&mut data, 22, 48);
            f.ifd(&mut data, 48, 3);
            f.orientation(&mut data, 50, 8);
            f.tag(&mut data, 62, 0x0201, 4, 1, 112);
            f.tag(&mut data, 74, 0x0202, 4, 1, 16);
            let mut expected = data.clone();
            f.short(&mut expected, 18, 1);
            assert_eq!(normalize(&mut data, true).unwrap(), Some(6));
            assert_eq!(data, expected);

            f.short(&mut data, 10, 0x1234);
            let before = data.clone();
            assert_eq!(normalize(&mut data, true).unwrap(), None);
            assert_eq!(
                data, before,
                "thumbnail Orientation is never the main result"
            );
        }
    }

    #[test]
    fn rejects_bad_header_and_truncated_ifd() {
        rejected_unchanged(vec![], ErrorKind::SourceUnreadable);
        for f in fixtures() {
            let data = f.tiff(26, 1);
            rejected_unchanged(data[..7].to_vec(), ErrorKind::SourceUnreadable);
            rejected_unchanged(data[..25].to_vec(), ErrorKind::SourceUnreadable);
            let mut data = f.tiff(26, 1);
            f.short(&mut data, 2, 43);
            rejected_unchanged(data, ErrorKind::SourceUnreadable);
            let mut data = f.tiff(26, 1);
            f.long(&mut data, 4, 0);
            rejected_unchanged(data, ErrorKind::SourceUnreadable);
        }
    }

    #[test]
    fn rejects_cycles_from_next_and_known_pointer_links() {
        for f in fixtures() {
            let mut data = f.tiff(26, 1);
            f.orientation(&mut data, 10, 6);
            f.long(&mut data, 22, 8);
            rejected_unchanged(data, ErrorKind::SourceUnreadable);
            let mut data = f.tiff(96, 2);
            f.orientation(&mut data, 10, 6);
            f.tag(&mut data, 22, 0x8769, 4, 1, 64);
            f.ifd(&mut data, 64, 1);
            f.tag(&mut data, 66, 0xa005, 4, 1, 8);
            rejected_unchanged(data, ErrorKind::SourceUnreadable);
        }
    }

    #[test]
    fn rejects_out_of_bounds_ifd_and_payload_and_huge_type_count() {
        for f in fixtures() {
            let mut data = f.tiff(48, 1);
            f.tag(&mut data, 10, 0x8769, 4, 1, u32::MAX);
            rejected_unchanged(data, ErrorKind::SourceUnreadable);
            for (kind, count, offset) in [(7, 5, 46), (12, u32::MAX, 32), (7, 5, 4)] {
                let mut data = f.tiff(48, 1);
                f.tag(&mut data, 10, 0x927c, kind, count, offset);
                rejected_unchanged(data, ErrorKind::SourceUnreadable);
            }
        }
    }

    #[test]
    fn rejects_wrong_types_counts_values_and_duplicate_orientations() {
        for f in fixtures() {
            for (kind, count, value) in [(4, 1, 6), (3, 2, 6), (3, 1, 0), (3, 1, 9)] {
                let mut data = f.tiff(48, 1);
                f.tag(&mut data, 10, 0x0112, kind, count, 0);
                f.short(&mut data, 18, value);
                rejected_unchanged(data, ErrorKind::SourceUnreadable);
            }
            let mut data = f.tiff(48, 2);
            f.orientation(&mut data, 10, 6);
            f.orientation(&mut data, 22, 1);
            rejected_unchanged(data, ErrorKind::SourceUnreadable);
            for (tag, kind, count) in [(0x1234, 14, 1), (0x8769, 3, 1), (0x8825, 4, 2)] {
                let mut data = f.tiff(48, 1);
                f.tag(&mut data, 10, tag, kind, count, 32);
                rejected_unchanged(data, ErrorKind::SourceUnreadable);
            }
        }
    }

    #[test]
    fn rejects_edit_aliasing_other_payloads_or_a_directory() {
        for f in fixtures() {
            let mut data = f.tiff(64, 2);
            f.orientation(&mut data, 10, 6);
            f.tag(&mut data, 22, 0x927c, 7, 8, 16);
            rejected_unchanged(data, ErrorKind::SourceUnreadable);

            // A second empty IFD shares the edited bytes with its next pointer.
            // Its link to a third, separate empty IFD is otherwise well formed.
            let target = 65_542;
            let mut data = f.tiff(target + 6, 1);
            f.orientation(&mut data, 10, 6);
            let alias = match f.endian {
                Endian::Little => {
                    f.short(&mut data, 20, 1);
                    16
                }
                Endian::Big => 14,
            };
            f.long(&mut data, 22, alias);
            f.ifd(&mut data, target, 0);
            rejected_unchanged(data, ErrorKind::SourceUnreadable);
        }
    }

    #[test]
    fn rejects_preview_aliasing_the_edit_and_external_or_unpaired_pointers() {
        for f in fixtures() {
            for (offset, length, expected) in [
                (18, 2, ErrorKind::SourceUnreadable),
                (120, 16, ErrorKind::UnsupportedPolicy),
            ] {
                let mut data = f.tiff(128, 3);
                f.orientation(&mut data, 10, 6);
                f.tag(&mut data, 22, 0x0201, 4, 1, offset);
                f.tag(&mut data, 34, 0x0202, 4, 1, length);
                rejected_unchanged(data, expected);
            }
            let mut data = f.tiff(64, 2);
            f.orientation(&mut data, 10, 6);
            f.tag(&mut data, 22, 0x0111, 4, 1, 48);
            rejected_unchanged(data, ErrorKind::UnsupportedPolicy);
            for (tag, kind) in [(0x014a, 4), (0x1234, 13), (0x0207, 4)] {
                let mut data = f.tiff(64, 1);
                f.tag(&mut data, 10, tag, kind, 1, 48);
                rejected_unchanged(data, ErrorKind::UnsupportedPolicy);
            }
        }
    }

    #[test]
    fn accepts_bounded_strip_arrays_and_rejects_mismatched_counts() {
        for f in fixtures() {
            let mut data = f.tiff(128, 2);
            f.tag(&mut data, 10, 0x0111, 4, 2, 48);
            f.tag(&mut data, 22, 0x0117, 3, 2, 0);
            f.long(&mut data, 48, 80);
            f.long(&mut data, 52, 96);
            f.short(&mut data, 30, 8);
            f.short(&mut data, 32, 12);
            let before = data.clone();
            assert_eq!(normalize(&mut data, false).unwrap(), None);
            assert_eq!(data, before);
            f.long(&mut data, 26, 1);
            rejected_unchanged(data, ErrorKind::UnsupportedPolicy);
        }
    }

    #[test]
    fn bounds_ifd_depth_directory_count_and_total_tags() {
        let f = fixtures()[0];
        let count = MAX_IFD_DEPTH + 3;
        let mut data = f.tiff(8 + count * 6, 0);
        for index in 0..count - 1 {
            f.ifd(&mut data, 8 + index * 6, 0);
            f.long(&mut data, 10 + index * 6, (14 + index * 6) as u32);
        }
        f.ifd(&mut data, 8 + (count - 1) * 6, 0);
        rejected_unchanged(data, ErrorKind::BudgetExceeded);

        // A broad three-way graph reaches the directory cap without reaching
        // the depth cap. All child offsets identify separate empty IFDs.
        let nodes = MAX_DIRECTORIES + 1;
        let mut data = f.tiff(8 + nodes * 42, 3);
        for index in 0..nodes {
            let at = 8 + index * 42;
            let children: Vec<_> = (1..=3)
                .map(|n| index * 3 + n)
                .filter(|&n| n < nodes)
                .collect();
            f.ifd(&mut data, at, children.len() as u16);
            for (slot, child) in children.into_iter().enumerate() {
                f.tag(
                    &mut data,
                    at + 2 + slot * 12,
                    [0x8769, 0x8825, 0xa005][slot],
                    4,
                    1,
                    (8 + child * 42) as u32,
                );
            }
        }
        rejected_unchanged(data, ErrorKind::BudgetExceeded);

        let mut data = f.tiff(14 + (MAX_TAGS + 1) * 12, (MAX_TAGS + 1) as u16);
        // No tag is read when the declared total exceeds the budget.
        f.short(&mut data, 10, 0x1234);
        rejected_unchanged(data, ErrorKind::BudgetExceeded);
    }
}
