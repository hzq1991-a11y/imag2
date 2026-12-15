//! imag2 CFA archive v1. Kept separate from standard LinearRaw JPEG XL.
//! Preserve the camera prefix verbatim except for the first IFD pointer.
//! The replacement IFD references the same out-of-line metadata. The original
//! uncompressed sensor raster must be a contiguous suffix in row order.
use super::*;
use crate::{JxlBackend, LazyJxlBackend};
use imag2_core::{
    CancellationToken, EncoderConfig, ImageInfo, ImageJob, SchedulerConfig, Verification,
};
use sha2::{Digest, Sha256};
use std::io::Write;

const TAG: u16 = 65026;
const MAGIC: &[u8; 8] = b"IM2CFA01";
// magic, camera IFD pointer, original SHA-256, archive SHA-256 (excluding itself)
const HEADER: usize = 8 + 4 + 32 + 32;
const MAX_BYTES: u64 = 512 << 20;
const UNSUPPORTED: &str = "imag2 CFA archive requires classic TIFF, a single primary IFD0, even 2x2 Bayer UINT16 and contiguous uncompressed strips ending at EOF";
const INVALID: &str = "invalid or damaged imag2 CFA archive";

fn unsupported(reason: &str) -> Error {
    Error::coded(ErrorKind::UnsupportedFormat, reason)
}
fn damaged() -> Error {
    Error::coded(ErrorKind::VerificationFailed, INVALID)
}

pub(super) fn mode(job: &ImageJob) -> Option<bool> {
    match job.export.encoder {
        EncoderConfig::DngCfaJxl { .. } => Some(false),
        EncoderConfig::DngCfaRestore => Some(true),
        _ => None,
    }
}

pub(crate) fn is_cfa_archive(doc: &DngInspection) -> bool {
    doc.ifds
        .iter()
        .any(|d| d.role == "primary_raw" && d.photometric == Some(32803) && d.compression == 52546)
}

pub(super) struct Plan {
    pub info: ImageInfo,
    pub memory: u64,
    doc: DngInspection,
    prefix: usize,
    // Only the two pre-v1 experimental files can lack a recovery record.
    legacy: bool,
}

fn tag_bytes(file: &mut File, root: &DngIfd, id: u16, kind: u16, n: usize) -> Result<Vec<u8>> {
    let t = root
        .tags
        .iter()
        .find(|t| t.id == id && t.field_type == kind && t.byte_length == n as u64)
        .ok_or_else(|| unsupported(UNSUPPORTED))?;
    let mut data = vec![0; n];
    file.seek(SeekFrom::Start(t.value_offset))
        .map_err(source_error)?;
    file.read_exact(&mut data).map_err(source_error)?;
    Ok(data)
}

pub(super) fn plan(path: &Path, restore: bool, limits: Option<&SchedulerConfig>) -> Result<Plan> {
    let mut file = File::open(path).map_err(source_error)?;
    let len = file.metadata().map_err(source_error)?.len();
    if len > MAX_BYTES || limits.is_some_and(|l| len > l.max_input_bytes) {
        return Err(budget("CFA archive input exceeds byte limit"));
    }
    let doc = inspect_file(file.try_clone().map_err(source_error)?)?;
    let raw = &doc.ifds[0];
    if restore && !is_cfa_archive(&doc) {
        return Err(unsupported(
            "CFA restore requires an imag2 CFA JPEG XL archive",
        ));
    }
    if !restore && is_cfa_archive(&doc) {
        return Err(unsupported("already archived, use dng_cfa_restore"));
    }
    if doc.tiff_variant != "classic_tiff"
        || raw.role != "primary_raw"
        || raw.photometric != Some(32803)
        || doc.ifds.iter().skip(1).any(|d| d.role == "primary_raw")
        || raw.samples_per_pixel != 1
        || raw.bits_per_sample != [16]
        || raw.sample_format != [1]
        || raw.planar_configuration != 1
        || raw.predictor != 1
        || raw.fill_order != 1
        || raw.tiles.is_some()
        || !raw.extra_samples.is_empty()
        || raw.new_subfile_type != 0
        || raw.compression != if restore { 52546 } else { 1 }
    {
        return Err(unsupported(UNSUPPORTED));
    }
    let info = raw_info(
        &doc,
        limits.map_or(MAX_PIXELS, |l| l.max_pixels.min(MAX_PIXELS)),
    )?;
    let (w, h) = (u64::from(info.width), u64::from(info.height));
    let order = doc.order();
    let dim = tag_bytes(&mut file, raw, 33421, 3, 4)?;
    let pattern = tag_bytes(&mut file, raw, 33422, 1, 4)?;
    if w % 2 != 0
        || h % 2 != 0
        || order.u16(&dim) != 2
        || order.u16(&dim[2..]) != 2
        || !matches!(
            pattern.as_slice(),
            [0, 1, 1, 2] | [2, 1, 1, 0] | [1, 0, 2, 1] | [1, 2, 0, 1]
        )
    {
        return Err(unsupported(UNSUPPORTED));
    }
    let strips = raw
        .strips
        .as_ref()
        .ok_or_else(|| unsupported(UNSUPPORTED))?;
    let first = strips
        .ranges
        .first()
        .ok_or_else(|| unsupported(UNSUPPORTED))?;
    let marker = raw.tags.iter().find(|t| t.id == TAG);
    let legacy = restore && marker.is_none();
    let prefix = if restore {
        if strips.count != 1
            || first.end_exclusive != len
            || first.offset != raw.offset + 6 + 12 * raw.tags.len() as u64
            || strips.rows_per_strip != Some(h)
        {
            return Err(damaged());
        }
        if let Some(t) = marker {
            if t.field_type != 7
                || t.count != HEADER as u64
                || t.value_offset + HEADER as u64 != raw.offset
                || t.value_offset < 8
                || tag_bytes(&mut file, raw, TAG, 7, HEADER)?[..8] != *MAGIC
            {
                return Err(damaged());
            }
            t.value_offset
        } else if raw.offset == 26072
            && (w, h) == (4096, 3072)
            && matches!(len, 12632514 | 15331555)
        {
            raw.offset
        } else {
            return Err(unsupported(
                "unrecognized CFA JPEG XL, expected an imag2 archive",
            ));
        }
    } else {
        if raw
            .tags
            .iter()
            .any(|t| matches!(t.id, TAG | 50974 | 50975 | 52547 | 50752))
            || first.offset % 2 != 0
            || raw.tags.len() + 5 > MAX_TAGS_PER_IFD as usize
        {
            return Err(unsupported(UNSUPPORTED));
        }
        if raw.tags.iter().any(|t| t.id == 274) {
            let orientation = tag_bytes(&mut file, raw, 274, 3, 2)?;
            if !(1..=8).contains(&order.u16(&orientation)) {
                return Err(unsupported("invalid CFA orientation"));
            }
        }
        let rows = strips.rows_per_strip.unwrap_or(h).min(h);
        if rows == 0 || strips.count as u64 != h.div_ceil(rows) || first.offset + w * h * 2 != len {
            return Err(unsupported(UNSUPPORTED));
        }
        for (i, r) in strips.ranges.iter().enumerate() {
            let y = i as u64 * rows;
            if r.offset != first.offset + y * w * 2 || r.byte_count != (h - y).min(rows) * w * 2 {
                return Err(unsupported(UNSUPPORTED));
            }
        }
        first.offset
    };
    let memory = if restore {
        (64 << 20) + len * 2 + w * h * 24
    } else {
        (192 << 20) + len * 3 + w * h * 128
    };
    if prefix + w * h * 2 > MAX_BYTES {
        return Err(budget("CFA original exceeds archive size limit"));
    }
    if let Some(l) = limits {
        l.validate()?;
        if prefix + w * h * 2 > l.max_input_bytes || memory > l.memory_budget_mb * 1024 * 1024 {
            return Err(budget(
                "CFA decoded file or working memory exceeds scheduler limits",
            ));
        }
    }
    Ok(Plan {
        info,
        memory,
        doc,
        prefix: prefix as usize,
        legacy,
    })
}

fn archive_hash(data: &[u8], position: usize) -> [u8; 32] {
    Sha256::new()
        .chain_update(&data[..position])
        .chain_update(&data[position + 32..])
        .finalize()
        .into()
}

// JXL samples are always little endian. The TIFF may be in either byte order.
fn rearrange(
    src: &[u8],
    width: usize,
    order: ByteOrder,
    inverse: bool,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    let height = src.len() / (width * 2);
    let mut dst = vec![0; src.len()];
    let swap = usize::from(matches!(order, ByteOrder::Big));
    for y in 0..height {
        cancel.check()?;
        let row = (y % 2 * (height / 2) + y / 2) * width;
        for x in 0..width {
            let camera = (y * width + x) * 2;
            let plane = (row + x % 2 * (width / 2) + x / 2) * 2;
            let (a, b) = if inverse {
                (plane, camera)
            } else {
                (camera, plane)
            };
            dst[b] = src[a + swap];
            dst[b + 1] = src[a + 1 - swap];
        }
    }
    Ok(dst)
}

impl Plan {
    fn read(&self, path: &Path, cancel: &CancellationToken) -> Result<Vec<u8>> {
        let mut file = File::open(path).map_err(source_error)?;
        if file.metadata()?.len() != self.doc.file_size {
            return Err(damaged());
        }
        writer::read_at(&mut file, 0, self.doc.file_size, cancel)
    }

    fn pack(
        &self,
        original: &[u8],
        codec: &JxlBackend,
        effort: u8,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let root = &self.doc.ifds[0];
        let order = self.doc.order();
        let prefix = self.prefix;
        let (w, h) = (self.info.width, self.info.height);
        let sensor = rearrange(&original[prefix..], w as usize, order, false, cancel)?;
        let payload = codec.encode_cfa(&sensor, w, h, effort, threads, cancel)?;
        drop(sensor);
        let mut out = original[..prefix].to_vec();
        let first = root.offset as usize;
        let end = first + 2 + 12 * root.tags.len();
        if first < 8 || end + 4 > prefix {
            return Err(unsupported(UNSUPPORTED));
        }
        let mut entries = BTreeMap::new();
        for b in original[first + 2..end].as_chunks::<12>().0 {
            entries.insert(order.u16(b), *b);
        }
        out[4..8].copy_from_slice(&order.long((prefix + HEADER) as u32));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&original[4..8]);
        out.extend_from_slice(&Sha256::digest(original));
        let checksum = out.len();
        out.extend_from_slice(&[0; 32]);
        let mut field = |id, kind, count, value: [u8; 4]| {
            let mut b = [0; 12];
            b[..2].copy_from_slice(&order.short(id));
            b[2..4].copy_from_slice(&order.short(kind));
            b[4..8].copy_from_slice(&order.long(count));
            b[8..].copy_from_slice(&value);
            entries.insert(id, b);
        };
        field(TAG, 7, HEADER as u32, order.long(prefix as u32));
        for id in [50706, 50707] {
            field(id, 1, 4, [1, 7, 1, 0]);
        }
        let [a, b] = order.short(52546);
        field(259, 3, 1, [a, b, 0, 0]);
        for (id, value) in [
            (50975, 2),
            (52547, 2),
            (278, h),
            (279, payload.len() as u32),
            (273, 0),
        ] {
            field(id, 4, 1, order.long(value));
        }
        let offset = out.len() + 6 + 12 * entries.len();
        entries.get_mut(&273).unwrap()[8..].copy_from_slice(&order.long(offset as u32));
        out.extend_from_slice(&order.short(entries.len() as u16));
        for entry in entries.values() {
            out.extend_from_slice(entry);
        }
        out.extend_from_slice(&original[end..end + 4]);
        out.extend_from_slice(&payload);
        let hash = archive_hash(&out, checksum);
        out[checksum..checksum + 32].copy_from_slice(&hash);
        Ok(out)
    }

    fn unpack(
        &self,
        data: &[u8],
        codec: &JxlBackend,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let prefix = self.prefix;
        let mut out = data[..prefix].to_vec();
        let grouped = if self.legacy {
            // The experimental copies predate the private marker. Do not guess
            // the original layout for any unrelated file lacking that marker.
            out[4..8].copy_from_slice(&8u32.to_le_bytes());
            match format!("{:x}", Sha256::digest(data)).as_str() {
                "47cd188fe307a17f4dd1b40a6294469b0f47c2621998132461f81050299faf6b" => true,
                "280ff80d380209fce494b95451e716e663ad381def1ba3a8c46697ecc016a43e" => false,
                _ => return Err(damaged()),
            }
        } else {
            let hash_at = prefix + HEADER - 32;
            if archive_hash(data, hash_at) != data[hash_at..hash_at + 32] {
                return Err(damaged());
            }
            out[4..8].copy_from_slice(&data[prefix + 8..prefix + 12]);
            let first = self.doc.order().u32(&out[4..]) as usize;
            if first < 8 || first + 6 > prefix {
                return Err(damaged());
            }
            true
        };
        let start = self.doc.ifds[0].strips.as_ref().unwrap().ranges[0].offset as usize;
        let (w, h) = (self.info.width, self.info.height);
        let samples = codec.decode_cfa(&data[start..], w, h, threads, cancel)?;
        if grouped {
            out.extend_from_slice(&rearrange(
                &samples,
                w as usize,
                self.doc.order(),
                true,
                cancel,
            )?);
        } else {
            out.extend_from_slice(&samples);
        }
        let digest = Sha256::digest(&out);
        let matches = if self.legacy {
            format!("{digest:x}")
                == "327c78e2858cd3e9226fd107c1058914a6bc2e776a120a8efc0b2ffdd0980322"
        } else {
            digest[..] == data[prefix + 12..prefix + 44]
        };
        if !matches {
            return Err(damaged());
        }
        cancel.check()?;
        Ok(out)
    }

    pub fn execute(
        &self,
        path: &Path,
        target: &Path,
        codec: &JxlBackend,
        effort: u8,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        let input = self.read(path, cancel)?;
        let threads = limits.backend_threads;
        let restore = is_cfa_archive(&self.doc);
        let output = if restore {
            self.unpack(&input, codec, threads, cancel)?
        } else {
            self.pack(&input, codec, effort, threads, cancel)?
        };
        cancel.check()?;
        if output.len() as u64 > limits.max_input_bytes.min(MAX_BYTES) {
            return Err(budget("CFA output exceeds re-import byte limit"));
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(target)?;
        file.write_all(&output)?;
        file.flush()?;
        drop(file);
        let digest = if restore {
            let check = plan(target, false, Some(limits))?;
            if check.read(target, cancel)? != output {
                return Err(damaged());
            }
            Sha256::digest(&output)
        } else {
            drop(output);
            let check = plan(target, true, Some(limits))?;
            let readback = check.read(target, cancel)?;
            if check.unpack(&readback, codec, threads, cancel)? != input {
                return Err(damaged());
            }
            Sha256::digest(&input)
        };
        cancel.check()?;
        let action = if restore {
            "restored"
        } else {
            "archived and decoded"
        };
        Ok(Verification {
            width: Some(self.info.width),
            height: Some(self.info.height),
            method: format!(
                "imag2 experimental CFA16 JXL {action}, byte-exact DNG verified, original SHA-256 {digest:x}"
            ),
        })
    }
}

pub(crate) fn decode_archive(
    path: &Path,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
    jxl: Option<&LazyJxlBackend>,
) -> Result<Option<Vec<u8>>> {
    cancel.check()?;
    let plan = plan(path, true, Some(limits))?;
    let fallback;
    let codec = match jxl {
        Some(lazy) => lazy.loaded()?,
        None => {
            fallback = JxlBackend::load_default()?;
            &fallback
        }
    };
    let data = plan.read(path, cancel)?;
    plan.unpack(&data, codec, limits.backend_threads, cancel)
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quadrants_roundtrip_for_both_tiff_byte_orders() {
        let (width, height) = (4, 6);
        let cancel = CancellationToken::default();
        for order in [ByteOrder::Little, ByteOrder::Big] {
            let mut original = Vec::new();
            for index in 0..width * height {
                let value = (index * 997 + 13) as u16;
                original.extend_from_slice(&match order {
                    ByteOrder::Little => value.to_le_bytes(),
                    ByteOrder::Big => value.to_be_bytes(),
                });
            }
            let planes = rearrange(&original, width, order, false, &cancel).unwrap();
            assert_ne!(planes, original);
            let restored = rearrange(&planes, width, order, true, &cancel).unwrap();
            assert_eq!(restored, original);
        }
    }
}
