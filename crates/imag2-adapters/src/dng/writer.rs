//! Classic TIFF relocation for LinearRaw strips and tiles.
//! Plan every directory and external value before encoding. Only strip offsets
//! and byte counts depend on codec output. Publish the header last.
use super::*;
use crate::JxlBackend;
use imag2_core::{CancellationToken, SchedulerConfig};
use std::io::Write;

pub(super) fn pointer(tag: &DngTag) -> bool {
    matches!(tag.id, 330 | 34665 | 34853 | 40965) || tag.field_type == 13
}

// Large single-strip RAWs are split on complete rows. Multi-strip sources
// retain their boundaries, including a shorter last strip.
pub(super) fn split_rows(raw: &DngIfd) -> Option<u64> {
    if raw.compression != 1 {
        return None;
    }
    let rows = (2_097_152 / raw.width?).max(1);
    (raw.strips.as_ref()?.count == 1 && raw.height? > rows).then_some(rows)
}

fn unpack12(bytes: &[u8], order: ByteOrder, cancel: &CancellationToken) -> Result<Vec<u8>> {
    let mut words = vec![0; bytes.len() / 3 * 4];
    for (i, ([a, b, c], dest)) in bytes
        .as_chunks::<3>()
        .0
        .iter()
        .zip(words.as_chunks_mut::<4>().0)
        .enumerate()
    {
        if i % 65536 == 0 {
            cancel.check()?;
        }
        dest[..2].copy_from_slice(&order.short((u16::from(*a) << 4) | u16::from(*b >> 4)));
        dest[2..].copy_from_slice(&order.short((u16::from(*b & 15) << 8) | u16::from(*c)));
    }
    Ok(words)
}

pub(super) fn check_layout(doc: &DngInspection) -> std::result::Result<(), String> {
    if doc.tiff_variant != "classic_tiff" || doc.file_size > u32::MAX as u64 {
        return Err("writer requires classic TIFF with 32-bit offsets".into());
    }
    let mut spans = vec![(0, 8)];
    for (index, ifd) in doc.ifds.iter().enumerate() {
        let raw = ifd.role == "primary_raw";
        if raw
            && (ifd.samples_per_pixel != 3
                || ifd.sample_format != [1; 3]
                || !matches!(
                    ifd.bits_per_sample.as_slice(),
                    [8, 8, 8] | [12, 12, 12] | [16, 16, 16]
                ))
        {
            return Err("writer requires unsigned 8/12/16-bit LinearRaw RGB".into());
        }
        if raw
            && ifd.compression == 1
            && ifd.bits_per_sample[0] == 12
            && !ifd.width.unwrap_or_default().is_multiple_of(2)
        {
            return Err("packed 12-bit LinearRaw currently requires even width".into());
        }
        if ifd.tiles.is_some() {
            if ifd.strips.is_some()
                || ifd.tags.iter().any(|t| t.id == 278)
                || (raw && ifd.compression == 1)
            {
                return Err("ambiguous strip/tile layout or uncompressed tiled RAW".into());
            }
        } else if ifd.tags.iter().any(|t| matches!(t.id, 322..=325)) {
            return Err("incomplete TIFF tile layout".into());
        }
        if index != 0 && (ifd.dng_version.is_some() || ifd.dng_backward_version.is_some()) {
            return Err("DNG version tags outside IFD0 are ambiguous".into());
        }
        spans.push((ifd.offset, ifd.offset + 6 + 12 * ifd.tags.len() as u64));
        for tag in &ifd.tags {
            if !tag.inline {
                spans.push((tag.value_offset, tag.value_offset + tag.byte_length));
            }
            // These tags can hide file-relative pointers or depend on the old
            // compressed representation. Never copy them across relocation.
            if matches!(
                tag.id,
                288 | 289 | 513 | 514 | 519..=521 | 50974 | 50975 | 52547
            ) || (tag.id == 50740 && (index != 0 || tag.field_type != 1 || tag.byte_length < 20))
                || (jpeg::raw_digest(tag.id)
                    && (index != 0 || tag.field_type != 1 || tag.count != 16))
                || (matches!(tag.id, 37500 | 50933) && doc.pinned_ranges.is_empty())
                || (tag.field_type == 4
                    && !matches!(
                        tag.id,
                        254 | 256
                            | 257
                            | 273
                            | 278
                            | 279
                            | 322
                            | 323
                            | 324
                            | 325
                            | 330
                            | 34866
                            | 37393
                            | 34665
                            | 34853
                            | 40965
                            | 40962
                            | 40963
                            | 50717
                            | 50719
                            | 50720
                            | 50829
                            | 50830
                            | 50933
                            | 50937
                            | 50941
                            | 50970
                            | 50981
                            | 51089
                            | 51090
                            | 51091
                            | 51107
                            | 51108
                            | 51110
                    ))
            {
                return Err(format!(
                    "cannot safely relocate tag {} in IFD {}",
                    tag.id, ifd.offset
                ));
            }
            let valid_type = match tag.id {
                254 => tag.field_type == 4,
                256 | 257 | 273 | 278 | 279 | 322..=325 => matches!(tag.field_type, 3 | 4),
                258 | 259 | 262 | 266 | 277 | 284 | 317 | 339 => tag.field_type == 3,
                _ => true,
            };
            if !valid_type || tag.count == 0 {
                return Err(format!(
                    "unsupported field type or count for TIFF tag {}",
                    tag.id
                ));
            }
        }
    }
    for profile in doc.pinned_ranges.iter().skip(1) {
        spans.push((profile.offset, profile.end_exclusive));
    }
    spans.sort_unstable();
    if spans.windows(2).any(|p| p[0].1 > p[1].0) {
        return Err("overlapping TIFF directories or external values cannot be relocated".into());
    }
    Ok(())
}

impl DngInspection {
    pub(super) fn raw(&self) -> Result<&DngIfd> {
        if !self.can_recompress {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                self.rejection_reasons.join("; "),
            ));
        }
        self.ifds
            .iter()
            .find(|i| i.role == "primary_raw")
            .ok_or_else(|| invalid("missing RAW IFD"))
    }
    pub(super) fn order(&self) -> ByteOrder {
        if self.byte_order == "little_endian" {
            ByteOrder::Little
        } else {
            ByteOrder::Big
        }
    }
}
impl ByteOrder {
    pub(super) fn short(self, x: u16) -> [u8; 2] {
        match self {
            Self::Little => x.to_le_bytes(),
            Self::Big => x.to_be_bytes(),
        }
    }
    pub(super) fn long(self, x: u32) -> [u8; 4] {
        match self {
            Self::Little => x.to_le_bytes(),
            Self::Big => x.to_be_bytes(),
        }
    }
}

pub(super) fn read_at(
    file: &mut File,
    offset: u64,
    len: u64,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    cancel.check()?;
    file.seek(SeekFrom::Start(offset))?;
    let mut buf =
        vec![0; usize::try_from(len).map_err(|_| budget("DNG buffer exceeds address space"))?];
    for chunk in buf.chunks_mut(1024 * 1024) {
        cancel.check()?;
        file.read_exact(chunk)?;
    }
    Ok(buf)
}

struct Field {
    kind: u16,
    count: u32,
    data: Vec<u8>,
}
type Directory = BTreeMap<u16, Field>;

fn checked_offset(offset: u64) -> Result<u32> {
    u32::try_from(offset).map_err(|_| budget("DNG output exceeds classic TIFF offset range"))
}
fn relocated(map: &BTreeMap<u64, u32>, offset: u64) -> Result<u32> {
    if offset == 0 {
        return Ok(0);
    }
    map.get(&offset)
        .copied()
        .ok_or_else(|| invalid("missing relocation target"))
}

struct Plan {
    fields: Vec<Directory>,
    prefix: Vec<u8>,
    offsets: BTreeMap<u64, u32>,
    data_start: u64,
}
impl Plan {
    fn new(
        file: &mut File,
        doc: &DngInspection,
        compress: bool,
        cancel: &CancellationToken,
    ) -> Result<Self> {
        let order = doc.order();
        let mut offsets = BTreeMap::new();
        let mut fields = Vec::new();
        let mut cursor = doc
            .pinned_ranges
            .iter()
            .map(|r| r.end_exclusive)
            .max()
            .unwrap_or(8)
            .next_multiple_of(2);
        let mut prefix = vec![0; cursor as usize];
        for r in &doc.pinned_ranges {
            prefix[r.offset as usize..r.end_exclusive as usize].copy_from_slice(&read_at(
                file,
                r.offset,
                r.byte_count,
                cancel,
            )?);
        }
        let mut external = 0;
        for (index, ifd) in doc.ifds.iter().enumerate() {
            let mut dir = Directory::new();
            offsets.insert(ifd.offset, checked_offset(cursor)?);
            for tag in &ifd.tags {
                let value = if matches!(tag.id, 273 | 279 | 324 | 325) {
                    Field {
                        kind: 4,
                        count: tag.count as u32,
                        data: vec![0; tag.count as usize * 4],
                    }
                } else {
                    Field {
                        kind: tag.field_type,
                        count: tag.count as u32,
                        data: read_at(file, tag.value_offset, tag.byte_length, cancel)?,
                    }
                };
                dir.insert(tag.id, value);
            }
            if compress && index == 0 {
                for id in [50706, 50707] {
                    dir.insert(
                        id,
                        Field {
                            kind: 1,
                            count: 4,
                            data: DNG_JXL_VERSION.to_vec(),
                        },
                    );
                }
            }
            if compress && ifd.role == "primary_raw" {
                if let Some(rows) = split_rows(ifd) {
                    let count = ifd.height.unwrap().div_ceil(rows) as u32;
                    for tag in [273, 279] {
                        dir.insert(
                            tag,
                            Field {
                                kind: 4,
                                count,
                                data: vec![0; count as usize * 4],
                            },
                        );
                    }
                    dir.insert(
                        278,
                        Field {
                            kind: 4,
                            count: 1,
                            data: order.long(rows as u32).to_vec(),
                        },
                    );
                }
                dir.insert(
                    259,
                    Field {
                        kind: 3,
                        count: 1,
                        data: order.short(52546).to_vec(),
                    },
                );
                dir.entry(339).or_insert_with(|| Field {
                    kind: 3,
                    count: 3,
                    data: order.short(1).repeat(3),
                });
            }
            cursor += 6 + dir.len() as u64 * 12;
            for (_, field) in dir
                .iter()
                .filter(|(id, f)| **id != 37500 && f.data.len() > 4)
            {
                external += (field.data.len() as u64).next_multiple_of(2);
            }
            fields.push(dir);
        }
        for (ifd, dir) in doc.ifds.iter().zip(&mut fields) {
            for tag in ifd.tags.iter().filter(|t| pointer(t)) {
                let field = dir
                    .get_mut(&tag.id)
                    .ok_or_else(|| invalid("missing IFD pointer"))?;
                for slot in field.data.as_chunks_mut::<4>().0 {
                    let destination = relocated(&offsets, order.u32(slot) as u64)?;
                    slot.copy_from_slice(&order.long(destination));
                }
            }
        }
        Ok(Self {
            fields,
            prefix,
            offsets,
            data_start: cursor + external,
        })
    }

    fn header(&self, doc: &DngInspection) -> Result<Vec<u8>> {
        let order = doc.order();
        let mut bytes = Vec::with_capacity(self.data_start as usize);
        bytes.extend(match order {
            ByteOrder::Little => b"II",
            ByteOrder::Big => b"MM",
        });
        bytes.extend(order.short(42));
        bytes.extend(order.long(self.prefix.len() as u32));
        bytes.extend(&self.prefix[8..]);
        let mut external = self.prefix.len() as u64
            + self
                .fields
                .iter()
                .map(|dir| 6 + 12 * dir.len() as u64)
                .sum::<u64>();
        for (ifd, dir) in doc.ifds.iter().zip(&self.fields) {
            bytes.extend(order.short(dir.len() as u16));
            for (&id, field) in dir {
                bytes.extend(order.short(id));
                bytes.extend(order.short(field.kind));
                bytes.extend(order.long(field.count));
                if id == 37500 {
                    bytes.extend(order.long(checked_offset(doc.pinned_ranges[0].offset)?));
                } else if field.data.len() <= 4 {
                    bytes.extend(&field.data);
                    bytes.resize(bytes.len() + 4 - field.data.len(), 0);
                } else {
                    bytes.extend(order.long(checked_offset(external)?));
                    external += (field.data.len() as u64).next_multiple_of(2);
                }
            }
            bytes.extend(order.long(relocated(&self.offsets, ifd.next_ifd.unwrap_or(0))?));
        }
        for (_, field) in self
            .fields
            .iter()
            .flat_map(|dir| dir.iter())
            .filter(|(id, f)| **id != 37500 && f.data.len() > 4)
        {
            bytes.extend(&field.data);
            if bytes.len() % 2 != 0 {
                bytes.push(0);
            }
        }
        if bytes.len() as u64 != self.data_start {
            return Err(invalid("DNG header size changed after planning"));
        }
        Ok(bytes)
    }
}

pub(super) fn write(
    source: &Path,
    output: &Path,
    doc: &DngInspection,
    codec: Option<(&JxlBackend, u8)>,
    threads: usize,
    cancel: &CancellationToken,
) -> Result<()> {
    let raw = doc.raw()?;
    let order = doc.order();
    let mut input = File::open(source)?;
    let mut plan = Plan::new(&mut input, doc, codec.is_some(), cancel)?;
    // The engine reserves an empty temporary file. Never truncate an existing
    // image, including a hard link to the source, on direct backend calls.
    let mut out = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(output)?;
    if out.metadata()?.len() != 0 {
        return Err(Error::coded(
            ErrorKind::OutputConflict,
            "DNG temporary output is not empty",
        ));
    }
    let mut cursor = plan.data_start;
    out.seek(SeekFrom::Start(cursor))?;
    let mut scratch = vec![0u8; 1024 * 1024];
    let mut digest = (codec.is_some() && plan.fields[0].keys().any(|&id| jpeg::raw_digest(id)))
        .then(jpeg::SegmentDigest::default);
    for (ifd, dir) in doc.ifds.iter().zip(&mut plan.fields) {
        let Some(storage) = ifd.storage() else {
            continue;
        };
        let split;
        let ranges = if codec.is_some()
            && ifd.offset == raw.offset
            && let Some(rows) = split_rows(raw)
        {
            let r = &storage.ranges[0];
            let step = rows * (raw.width.unwrap() * 3 * raw.bits_per_sample[0] / 8);
            split = (r.offset..r.end_exclusive)
                .step_by(step as usize)
                .map(|offset| {
                    let end_exclusive = (offset + step).min(r.end_exclusive);
                    DngDataRange {
                        offset,
                        end_exclusive,
                        byte_count: end_exclusive - offset,
                    }
                })
                .collect::<Vec<_>>();
            &split
        } else {
            &storage.ranges
        };
        for (i, range) in ranges.iter().enumerate() {
            cancel.check()?;
            if cursor % 2 != 0 {
                out.write_all(&[0])?;
                cursor += 1;
            }
            let start = checked_offset(cursor)?;
            let count = if let Some((jxl, effort)) = codec.filter(|_| ifd.offset == raw.offset) {
                let data = read_at(&mut input, range.offset, range.byte_count, cancel)?;
                let (width, rows) = raw.dimensions(i, split_rows(raw));
                let bits = raw.bits_per_sample[0];
                let encoded = if raw.compression == 34892 {
                    jpeg::baseline(&data, width, rows)?;
                    jxl.encode_jpeg(
                        &data,
                        effort,
                        jpeg::output_limit(data.len()),
                        threads,
                        cancel,
                    )?
                } else {
                    let pixels = match raw.compression {
                        7 => ljpeg::decode(&data, width * rows * 3, bits as u8, order, cancel)?,
                        1 if bits == 12 => unpack12(&data, order, cancel)?,
                        _ => data,
                    };
                    jxl.encode_strip(
                        &pixels,
                        width as u32,
                        rows as u32,
                        bits as u8,
                        matches!(order, ByteOrder::Little),
                        effort,
                        threads,
                        cancel,
                    )?
                };
                if let Some(digest) = &mut digest {
                    digest.push(&encoded);
                }
                checked_offset(cursor + encoded.len() as u64)?;
                for chunk in encoded.chunks(1024 * 1024) {
                    cancel.check()?;
                    out.write_all(chunk)?;
                }
                encoded.len() as u64
            } else {
                checked_offset(cursor + range.byte_count)?;
                input.seek(SeekFrom::Start(range.offset))?;
                let mut left = range.byte_count;
                while left > 0 {
                    cancel.check()?;
                    let n = left.min(scratch.len() as u64) as usize;
                    input.read_exact(&mut scratch[..n])?;
                    out.write_all(&scratch[..n])?;
                    left -= n as u64;
                }
                range.byte_count
            };
            cursor += count;
            let (offset_tag, count_tag) = if ifd.tiles.is_some() {
                (324, 325)
            } else {
                (273, 279)
            };
            for (id, value) in [(offset_tag, start), (count_tag, checked_offset(count)?)] {
                let field = dir
                    .get_mut(&id)
                    .ok_or_else(|| invalid("missing strip table"))?;
                field.data[i * 4..i * 4 + 4].copy_from_slice(&order.long(value));
            }
        }
    }
    if let Some(digest) = digest {
        let value = digest.finish();
        for (&id, tag) in &mut plan.fields[0] {
            if jpeg::raw_digest(id) {
                tag.data.copy_from_slice(&value);
            }
        }
    }
    cancel.check()?;
    out.rewind()?;
    out.write_all(&plan.header(doc)?)?;
    out.flush()?;
    cancel.check()
}

/// Diagnostic passthrough, never overwrites a path. No native codec is loaded.
pub fn rewrite_uncompressed(source: &Path, output: &Path) -> Result<()> {
    let doc = inspect_dng(source)?;
    if doc.raw()?.compression != 1 {
        return Err(invalid("passthrough requires uncompressed RAW"));
    }
    let cancel = CancellationToken::default();
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = tempfile::NamedTempFile::new_in(parent)?;
    write(source, temp.path(), &doc, None, 1, &cancel)?;
    verify::compare(
        source,
        temp.path(),
        &doc,
        None,
        SchedulerConfig::default().backend_threads,
        &cancel,
    )?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(output).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::coded(ErrorKind::OutputConflict, e.error.to_string())
        } else {
            Error::Io(e.error)
        }
    })?;
    Ok(())
}
