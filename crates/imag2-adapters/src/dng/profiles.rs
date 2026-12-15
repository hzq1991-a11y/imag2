//! Preserve the Sigma sd Quattro camera profile group and Sigma/Apple MakerNotes at
//! their original absolute offsets. Only accept the audited profile structure.
use super::*;

pub(super) fn inspect(file: &mut File, doc: &DngInspection) -> Result<Vec<DngDataRange>> {
    let reject = || invalid("unsupported Sigma MakerNote / ExtraCameraProfiles layout");
    let mut read = |offset: u64, len: usize| -> Result<Vec<u8>> {
        checked_end(offset, len as u64, doc.file_size, "profile")?;
        let mut buf = vec![0; len];
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut buf)?;
        Ok(buf)
    };
    let root = &doc.ifds[0];
    let field = |id| root.tags.iter().find(|t| t.id == id).ok_or_else(reject);
    let notes: Vec<_> = doc
        .ifds
        .iter()
        .flat_map(|d| &d.tags)
        .filter(|t| t.id == 37500)
        .collect();
    if !doc.ifds.iter().flat_map(|d| &d.tags).any(|t| t.id == 50933) {
        let bad = || invalid("unsupported Apple MakerNote layout");
        let [note] = notes.as_slice() else {
            return Err(bad());
        };
        let make = field(271).map_err(|_| bad())?;
        if make.field_type != 2
            || make.count != 6
            || read(make.value_offset, 6)? != b"Apple\0"
            || note.field_type != 7
            || note.byte_length < 20
            || note.value_offset + note.byte_length > MAX_VALUE_BYTES
            || !doc
                .ifds
                .iter()
                .any(|d| d.role == "exif" && d.tags.iter().any(|t| t.id == 37500))
        {
            return Err(bad());
        }
        let data = read(note.value_offset, note.byte_length as usize)?;
        if !data.starts_with(b"Apple iOS\0\0\x01MM") {
            return Err(bad());
        }
        let be = ByteOrder::Big;
        let n = usize::from(be.u16(&data[14..]));
        let end = 20 + 12 * n;
        if n == 0 || n > 4096 || end > data.len() || data[end - 4..end] != [0; 4] {
            return Err(bad());
        }
        // Apple iOS offsets are relative to the note. Also pin the entire
        // payload at its old address, as for the Sigma group below.
        for item in data[16..end - 4].as_chunks::<12>().0 {
            let kind = be.u16(&item[2..]);
            if !matches!(kind, 2 | 7 | 9 | 10) {
                return Err(bad());
            }
            let len = field_type(kind)?.0 * u64::from(be.u32(&item[4..]));
            let offset = u64::from(be.u32(&item[8..]));
            if len == 0 || (len > 4 && (offset < end as u64 || offset + len > note.byte_length)) {
                return Err(bad());
            }
        }
        return Ok(vec![DngDataRange {
            offset: note.value_offset,
            byte_count: note.byte_length,
            end_exclusive: note.value_offset + note.byte_length,
        }]);
    }
    let profile = field(50933)?;
    if doc.byte_order != "little_endian"
        || profile.field_type != 4
        || profile.count != 6
        || notes.len() != 1
        || doc
            .ifds
            .iter()
            .skip(1)
            .any(|d| d.tags.iter().any(|t| t.id == 50933))
    {
        return Err(reject());
    }
    for (id, name) in [(271, b"SIGMA\0".as_slice()), (272, b"sd Quattro\0")] {
        let t = field(id)?;
        if t.field_type != 2
            || t.byte_length < name.len() as u64
            || read(t.value_offset, name.len())? != name
        {
            return Err(reject());
        }
    }
    let note = notes[0];
    if note.field_type != 7
        || note.byte_length < 10
        || note.value_offset + note.byte_length > MAX_VALUE_BYTES
        || read(note.value_offset, 8)? != b"SIGMA\0\0\0"
    {
        return Err(reject());
    }
    let mut ranges = vec![DngDataRange {
        offset: note.value_offset,
        byte_count: note.byte_length,
        end_exclusive: note.value_offset + note.byte_length,
    }];
    let order = ByteOrder::Little;
    for slot in read(profile.value_offset, 24)?.as_chunks::<4>().0 {
        let start = order.u32(slot) as u64;
        let table = read(start, 134)?;
        if &table[..10] != b"IIRC\x08\0\0\0\x0a\0" || table[130..] != [0; 4] {
            return Err(reject());
        }
        let mut size = 134u64;
        for (entry, (id, kind, count)) in table[10..130].as_chunks::<12>().0.iter().zip([
            (50721, 10, 9),
            (50722, 10, 9),
            (50778, 3, 1),
            (50779, 3, 1),
            (50936, 2, 64),
            (50940, 11, 258),
            (50964, 10, 9),
            (50965, 10, 9),
            (50981, 4, 3),
            (50982, 11, 240),
        ]) {
            if (
                order.u16(entry),
                order.u16(&entry[2..]),
                order.u32(&entry[4..]),
            ) != (id, kind, count)
            {
                return Err(reject());
            }
            let len = field_type(kind)?.0 * u64::from(count);
            if len > 4 {
                if u64::from(order.u32(&entry[8..])) != size {
                    return Err(reject());
                }
                size += len;
            }
        }
        let end = checked_end(
            start,
            size,
            doc.file_size.min(MAX_VALUE_BYTES),
            "embedded camera profile",
        )?;
        if start < 8
            || doc
                .ifds
                .iter()
                .flat_map(|i| [&i.strips, &i.tiles].into_iter().flatten())
                .flat_map(|s| &s.ranges)
                .any(|r| r.offset < end && r.end_exclusive > start)
        {
            return Err(reject());
        }
        ranges.push(DngDataRange {
            offset: start,
            byte_count: size,
            end_exclusive: end,
        });
    }
    Ok(ranges)
}
