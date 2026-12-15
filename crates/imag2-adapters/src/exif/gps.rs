//! Strict subset of the EXIF editor: prove every retained field before erasure.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Tiff,
    Exif,
    Interop,
    Gps,
}

fn safe_field(role: Role, entry: &Entry) -> bool {
    let (tag, kind, count) = (entry.tag, entry.kind, entry.count);
    match role {
        Role::Tiff => match tag {
            256 | 257 => matches!(kind, 3 | 4) && count == 1,
            258 => kind == 3 && (1..=4).contains(&count),
            259 | 262 | 274 | 277 | 284 | 296 => kind == 3 && count == 1,
            269..=272 | 285 | 305 | 306 | 315 | 316 | 33432 => kind == 2 && count > 0,
            282 | 283 => kind == 5 && count == 1,
            40091..=40095 => kind == 1 && count > 0,
            _ => false,
        },
        Role::Exif => match tag {
            0x829a | 0x829d | 0x9102 | 0x9202 | 0x9205 | 0x9206 | 0x920a | 0x9401 | 0x9402
            | 0x9404 | 0xa20b | 0xa20e | 0xa20f | 0xa215 | 0xa404 => kind == 5 && count == 1,
            0x9201 | 0x9203 | 0x9204 | 0x9400 | 0x9403 | 0x9405 => kind == 10 && count == 1,
            0x8822
            | 0x8830
            | 0x9207..=0x9209
            | 0xa001
            | 0xa210
            | 0xa217
            | 0xa401..=0xa403
            | 0xa405..=0xa40a
            | 0xa40c => kind == 3 && count == 1,
            0x8827 => kind == 3 && count > 0,
            0x8831..=0x8835 => kind == 4 && count == 1,
            0x8824
            | 0x9003
            | 0x9004
            | 0x9010..=0x9012
            | 0x9290..=0x9292
            | 0xa004
            | 0xa420
            | 0xa430
            | 0xa431
            | 0xa433..=0xa435 => kind == 2 && count > 0,
            0x9000 | 0x9101 | 0xa000 => kind == 7 && count == 4,
            0x9214 => kind == 3 && (2..=4).contains(&count),
            0xa002 | 0xa003 => matches!(kind, 3 | 4) && count == 1,
            0xa214 => kind == 3 && count == 2,
            0xa300 | 0xa301 => kind == 7 && count == 1,
            0xa432 => kind == 5 && count == 4,
            _ => false,
        },
        Role::Interop => match tag {
            1 | 0x1000 => kind == 2 && count > 0,
            2 => kind == 7 && count == 4,
            0x1001 | 0x1002 => matches!(kind, 3 | 4) && count == 1,
            _ => false,
        },
        Role::Gps => gps_field(tag, kind, count),
    }
}

/// GPS 2.x scalar fields only; there is no opaque pointer escape hatch.
pub(crate) fn gps_field(tag: u16, kind: u16, count: usize) -> bool {
    match tag {
        0 => kind == 1 && count == 4,
        1 | 3 | 9 | 10 | 12 | 14 | 16 | 19 | 21 | 23 | 25 => kind == 2 && count == 2,
        2 | 4 | 7 | 20 | 22 => kind == 5 && count == 3,
        5 => kind == 1 && count == 1,
        6 | 11 | 13 | 15 | 17 | 24 | 26 | 31 => kind == 5 && count == 1,
        8 | 18 => kind == 2 && count > 0,
        27 | 28 => kind == 7 && count >= 8,
        29 => kind == 2 && count == 11,
        30 => kind == 3 && count == 1,
        _ => false,
    }
}

/// Delete GPS pointer entries and their complete storage. Only known TIFF,
/// Exif and Interop fields are retained; previews, MakerNote, unknown tags and
/// ambiguous shared storage are rejected before the first write. The external
/// payload offsets and directory starts of retained fields remain unchanged.
pub(crate) fn remove_gps(data: &mut [u8], _geometry_changed: bool) -> Result<Option<u8>> {
    let layout = inspect(data)?;
    let by_offset: BTreeMap<_, _> = layout.directories.iter().map(|d| (d.at, d)).collect();
    let mut roles = BTreeMap::new();
    let mut tasks = vec![(layout.first, Role::Tiff)];
    while let Some((at, role)) = tasks.pop() {
        if roles.insert(at, role).is_some() {
            return Err(unsupported(
                "remove_gps cannot edit shared EXIF/GPS directories",
            ));
        }
        let directory = by_offset[&at];
        if directory.next != 0 {
            return Err(unsupported(
                "remove_gps does not accept thumbnail/next-IFD metadata",
            ));
        }
        let mut seen = BTreeSet::new();
        for entry in &directory.entries {
            if !seen.insert(entry.tag) {
                return Err(malformed("duplicate tag in remove_gps directory"));
            }
            let child = match (role, entry.tag) {
                (Role::Tiff, 0x8769) => Some(Role::Exif),
                (Role::Exif, 0xa005) => Some(Role::Interop),
                (Role::Tiff | Role::Exif | Role::Interop, 0x8825) => Some(Role::Gps),
                _ => None,
            };
            if let Some(child) = child {
                tasks.push((entry.unsigned(data, layout.endian, 0)?, child));
            } else if !safe_field(role, entry) {
                if role == Role::Gps && entry.tag <= 31 {
                    return Err(malformed("GPS tag has an invalid type/count"));
                }
                return Err(unsupported(
                    "remove_gps requires known pointer-free EXIF fields; MakerNote, embedded metadata, image pointers and unknown tags are not accepted",
                ));
            }
        }
    }
    // inspect() rejects cycles and unknown explicit IFD pointers. The stricter
    // walk above also rejects all unknown LONGs and every incoming shared link.
    if roles.len() != layout.directories.len() || !layout.image_ranges.is_empty() {
        return Err(unsupported(
            "remove_gps cannot prove the complete EXIF layout",
        ));
    }
    for (index, directory) in layout.directories.iter().enumerate() {
        if layout.directories[index + 1..]
            .iter()
            .any(|other| overlaps(&directory.range, &other.range))
        {
            return Err(malformed("overlapping EXIF directories"));
        }
        for entry in &directory.entries {
            if entry.value.len() > 4
                && layout
                    .directories
                    .iter()
                    .any(|other| overlaps(&entry.value, &other.range))
            {
                return Err(malformed("external EXIF value overlaps a directory"));
            }
        }
    }
    let mut erased = Vec::new();
    let mut retained = Vec::new();
    for directory in &layout.directories {
        if roles[&directory.at] == Role::Gps {
            erased.push(directory.range.clone());
            for entry in &directory.entries {
                if entry.value.len() > 4 {
                    erased.push(entry.value.clone());
                }
            }
        } else {
            retained.push(directory.range.clone());
            for entry in &directory.entries {
                if entry.value.len() > 4 {
                    retained.push(entry.value.clone());
                }
            }
        }
    }
    if erased
        .iter()
        .any(|range| retained.iter().any(|other| overlaps(range, other)))
    {
        return Err(unsupported("GPS storage aliases retained EXIF bytes"));
    }
    // No fallible operations after this point. Normalize before entry compaction
    // so a moved inline Orientation keeps its corrected value and padding.
    if let Some(orientation) = layout.orientation {
        let bytes = match layout.endian {
            Endian::Little => 1_u16.to_le_bytes(),
            Endian::Big => 1_u16.to_be_bytes(),
        };
        data[orientation.at..orientation.at + 2].copy_from_slice(&bytes);
    }
    for range in erased {
        data[range].fill(0);
    }
    for directory in &layout.directories {
        if roles[&directory.at] == Role::Gps {
            continue;
        }
        let mut kept = 0;
        for entry in &directory.entries {
            if entry.tag != 0x8825 {
                data.copy_within(entry.at..entry.at + 12, directory.at + 2 + kept * 12);
                kept += 1;
            }
        }
        if kept != directory.entries.len() {
            let count = kept as u16; // inspect() limits the aggregate to MAX_TAGS.
            let bytes = match layout.endian {
                Endian::Little => count.to_le_bytes(),
                Endian::Big => count.to_be_bytes(),
            };
            data[directory.at..directory.at + 2].copy_from_slice(&bytes);
            let next = directory.at + 2 + kept * 12;
            // The accepted next link is zero; clear it and every stale entry byte.
            data[next..directory.range.end].fill(0);
        }
    }
    Ok(layout.orientation.map(|value| value.value))
}
