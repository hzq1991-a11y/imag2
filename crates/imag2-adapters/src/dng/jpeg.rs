//! JPEG-compressed LinearRaw input. Do not infer the codec from a preview.
use super::*;
use imag2_core::CancellationToken;
use md5::{Digest, Md5};

impl DngIfd {
    pub(super) fn storage(&self) -> Option<&DngStorage> {
        self.strips.as_ref().or(self.tiles.as_ref())
    }

    // Only for a validated primary IFD. Edge tiles include their padding.
    pub(super) fn dimensions(&self, index: usize, split: Option<u64>) -> (u64, u64) {
        if let Some(tile) = &self.tiles {
            return (tile.tile_width.unwrap(), tile.tile_height.unwrap());
        }
        let height = self.height.unwrap();
        let rows = split
            .or(self.strips.as_ref().unwrap().rows_per_strip)
            .unwrap_or(height);
        (self.width.unwrap(), rows.min(height - index as u64 * rows))
    }
}

pub(super) fn inspect(file: &mut File, doc: &DngInspection) -> Result<()> {
    let raw = doc
        .ifds
        .iter()
        .find(|d| d.role == "primary_raw")
        .ok_or_else(|| invalid("missing primary RAW"))?;
    if let Some(tag) = doc.ifds[0].tags.iter().find(|t| t.id == 50740) {
        // A single Adobe MakN record embeds the original byte order and
        // MakerNote offset. Other private wrappers may have live TIFF pointers.
        let mut prefix = [0; 20];
        file.seek(SeekFrom::Start(tag.value_offset))?;
        file.read_exact(&mut prefix)?;
        if !prefix.starts_with(b"Adobe\0MakN")
            || !matches!(&prefix[14..16], b"II" | b"MM")
            || u64::from(ByteOrder::Big.u32(&prefix[10..])) + 14 != tag.byte_length
        {
            return Err(invalid("unsupported DNGPrivateData wrapper"));
        }
    }
    if raw.tags.iter().any(|t| t.id == 347) {
        return Err(invalid("JPEGTables are unsupported for RAW conversion"));
    }
    if raw.compression == 1 {
        return Ok(());
    }
    if raw
        .tags
        .iter()
        .any(|t| matches!(t.id, 512 | 515 | 517 | 518))
    {
        return Err(invalid(
            "requires self-contained JPEG segments without external tables or fields",
        ));
    }
    if raw.compression == 7 && doc.dng_version < [1, 1, 0, 0] {
        return Err(invalid("SOF3 requires DNG 1.1 or later (category 16)"));
    }
    if raw.compression == 34892 && (doc.dng_version < [1, 4, 0, 0] || raw.bits_per_sample != [8; 3])
    {
        return Err(invalid(
            "lossy JPEG requires DNG 1.4 or later and LinearRaw RGB8",
        ));
    }
    let mut remaining = 64 * 1024 * 1024u64;
    let mut header = vec![0; 65536];
    for (i, r) in raw.storage().unwrap().ranges.iter().enumerate() {
        let (w, h) = raw.dimensions(i, None);
        if r.byte_count < 4
            || r.byte_count > 1024 * 1024 * 1024
            || r.byte_count > 24 * w * h + 1024 * 1024
        {
            return Err(invalid("invalid JPEG segment length"));
        }
        let len = r.byte_count.min(header.len() as u64);
        remaining = remaining
            .checked_sub(len)
            .ok_or_else(|| budget("JPEG header read budget exceeded"))?;
        let data = &mut header[..len as usize];
        file.seek(SeekFrom::Start(r.offset))?;
        file.read_exact(data)?;
        let mut end = [0; 2];
        file.seek(SeekFrom::Start(r.end_exclusive - 2))?;
        file.read_exact(&mut end)?;
        if end != [255, 217] {
            return Err(invalid(format!("JPEG segment {i} missing terminal EOI")));
        }
        if raw.compression == 7 {
            ljpeg::probe(data, w * h * 3, raw.bits_per_sample[0] as u8)?;
        } else {
            baseline(data, w, h)?;
        }
    }
    Ok(())
}

pub(super) fn output_limit(len: usize) -> usize {
    (len.saturating_mul(3) + 1024 * 1024).min(1024 * 1024 * 1024)
}

// Only the 8-bit, single interleaved baseline scan used by DNG Lossy JPEG.
// Do not allow a SOF in an APP payload to masquerade as the frame header.
pub(super) fn baseline(data: &[u8], width: u64, height: u64) -> Result<()> {
    let bad = || invalid("expected self-contained SOF0 RGB8 JPEG matching DNG segment dimensions");
    let mut src = data.strip_prefix(&[255, 216]).ok_or_else(bad)?;
    let mut frame = None;
    let mut huffman = [[false; 4]; 2];
    let mut quant = [false; 4];
    loop {
        if src.first() != Some(&255) {
            return Err(bad());
        }
        while src.first() == Some(&255) {
            src = &src[1..];
        }
        let (&marker, rest) = src.split_first().ok_or_else(bad)?;
        let size = usize::from(u16::from_be_bytes(
            *rest.first_chunk::<2>().ok_or_else(bad)?,
        ));
        let mut payload = rest.get(2..size).ok_or_else(bad)?;
        src = &rest[size..];
        match marker {
            0xc0 if frame.is_none()
                && payload.len() == 15
                && payload[0] == 8
                && payload[5] == 3 =>
            {
                let dim = |i| u64::from(u16::from_be_bytes([payload[i], payload[i + 1]]));
                if dim(1) != height || dim(3) != width {
                    return Err(bad());
                }
                frame = Some(&payload[6..]);
            }
            0xc4 | 0xdb if !payload.is_empty() => {
                while let Some((&id, values)) = payload.split_first() {
                    let len = if marker == 0xdb {
                        *quant.get_mut(usize::from(id)).ok_or_else(bad)? = true;
                        64
                    } else {
                        let counts = values.get(..16).ok_or_else(bad)?;
                        let count: usize = counts.iter().map(|&x| usize::from(x)).sum();
                        if !(1..=256).contains(&count) {
                            return Err(bad());
                        }
                        *huffman
                            .get_mut(usize::from(id >> 4))
                            .and_then(|row| row.get_mut(usize::from(id & 15)))
                            .ok_or_else(bad)? = true;
                        16 + count
                    };
                    payload = values.get(len..).ok_or_else(bad)?;
                }
            }
            0xdd if payload.len() == 2 => (),
            0xe0 | 0xee | 0xfe => (),
            0xda if payload.len() == 10 && payload[0] == 3 && payload[7..] == [0, 63, 0] => {
                let mut ids = [0; 3];
                let frame = frame.ok_or_else(bad)?;
                for (i, component) in frame.as_chunks::<3>().0.iter().enumerate() {
                    let [id, sampling, q] = *component;
                    let selector = payload[2 + 2 * i];
                    if ids[..i].contains(&id)
                        || payload[1 + 2 * i] != id
                        || !(1..=4).contains(&(sampling >> 4))
                        || !(1..=4).contains(&(sampling & 15))
                        || quant.get(usize::from(q)) != Some(&true)
                        || huffman[0].get(usize::from(selector >> 4)) != Some(&true)
                        || huffman[1].get(usize::from(selector & 15)) != Some(&true)
                    {
                        return Err(bad());
                    }
                    ids[i] = id;
                }
                return Ok(());
            }
            _ => return Err(bad()),
        }
    }
}

// The SDK's compressed-image NewRawImageDigest hashes the segment digests
// in TIFF order. OriginalRawFileDigest (50973) covers a different payload.
pub(super) fn raw_digest(id: u16) -> bool {
    matches!(id, 50972 | 51111)
}

#[derive(Default)]
pub(super) struct SegmentDigest(Md5);
impl SegmentDigest {
    pub(super) fn push(&mut self, bytes: &[u8]) {
        self.0.update(Md5::digest(bytes));
    }
    pub(super) fn finish(self) -> [u8; 16] {
        self.0.finalize().into()
    }
}

pub(super) fn verify_digest(
    file: &mut File,
    doc: &DngInspection,
    digest: SegmentDigest,
    cancel: &CancellationToken,
) -> Result<()> {
    let expected = digest.finish();
    for tag in doc.ifds[0].tags.iter().filter(|t| raw_digest(t.id)) {
        if writer::read_at(file, tag.value_offset, tag.byte_length, cancel)? != expected {
            return Err(invalid(format!(
                "compressed RAW digest mismatch in tag {}",
                tag.id
            )));
        }
    }
    Ok(())
}
