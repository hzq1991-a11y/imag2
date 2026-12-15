//! Bounded TIFF/DNG inspection and lossless LinearRaw strip/tile rewriting.
//! Inspection does not load native code. `can_recompress` is structural only.

mod backend;
mod camera;
mod cfa;
mod jpeg;
mod ljpeg;
mod preview;
mod profiles;
mod verify;
mod writer;
pub(crate) use backend::DngBackend;
pub use camera::{CameraInspection, CameraMetadata, inspect_dng_camera};
pub(crate) use cfa::{decode_archive, is_cfa_archive};
pub use preview::{EmbeddedPreview, SourcePreview, embedded_preview, source_preview};
pub(crate) use preview::{development_header, raw_info};
pub use verify::verify_dng;
pub use writer::rewrite_uncompressed;

use imag2_core::{Error, ErrorKind, Result};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_VALUE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_VALUE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_IFDS: usize = 256;
const MAX_TAGS_PER_IFD: u64 = 4096;
const MAX_TOTAL_TAGS: u64 = 65_536;
const MAX_DEPTH: usize = 32;
const MAX_SEGMENTS: usize = 65_536;
const MAX_PIXELS: u64 = 1_000_000_000;
const MAX_DECODED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const DNG_JXL_VERSION: [u8; 4] = [1, 7, 0, 0];

/// Structural preflight. Runtime availability is reported separately by doctor.
#[derive(Debug, Serialize)]
pub struct DngInspection {
    pub file_size: u64,
    pub tiff_variant: &'static str,
    pub byte_order: &'static str,
    pub dng_version: [u8; 4],
    pub dng_backward_version: Option<[u8; 4]>,
    pub required_jxl_backward_version: [u8; 4],
    pub ifds: Vec<DngIfd>,
    pub candidate_ifds: Vec<u64>,
    /// Auxiliary directories to preserve during a rewrite.
    pub preserve_ifds: Vec<u64>,
    pub eligible_layout: bool,
    pub can_recompress: bool,
    pub writer_implemented: bool,
    /// Validated fixed-location camera data outside the normal relocation map.
    pub pinned_ranges: Vec<DngDataRange>,
    pub metadata_preservation_verified: bool,
    pub rejection_reasons: Vec<String>,
    pub limitations: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct DngIfd {
    pub offset: u64,
    pub parent_offset: Option<u64>,
    pub reached_via: &'static str,
    pub depth: usize,
    pub role: &'static str,
    pub next_ifd: Option<u64>,
    pub references: Vec<DngIfdReference>,
    /// Complete tag inventory; values are only decoded for inspection fields.
    pub tags: Vec<DngTag>,
    pub new_subfile_type: u64,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub bits_per_sample: Vec<u64>,
    pub samples_per_pixel: u64,
    pub photometric: Option<u64>,
    pub photometric_name: Option<&'static str>,
    pub sample_format: Vec<u64>,
    pub compression: u64,
    pub compression_name: &'static str,
    pub planar_configuration: u64,
    pub predictor: u64,
    pub fill_order: u64,
    pub extra_samples: Vec<u64>,
    pub dng_version: Option<[u8; 4]>,
    pub dng_backward_version: Option<[u8; 4]>,
    pub strips: Option<DngStorage>,
    pub tiles: Option<DngStorage>,
    pub defaults_applied: Vec<&'static str>,
    /// Only the DNG 1.7 JPEG XL photometric/sample restrictions, not a codec test.
    pub jxl_parameters_allowed: bool,
    pub practical_strict_candidate: bool,
    pub rejection_reasons: Vec<String>,
    pub required_action: &'static str,
}

#[derive(Debug, Serialize)]
pub struct DngIfdReference {
    pub tag: Option<u16>,
    pub kind: &'static str,
    pub offset: u64,
}

#[derive(Debug, Serialize)]
pub struct DngTag {
    pub id: u16,
    pub name: Option<&'static str>,
    pub field_type: u16,
    pub field_type_name: &'static str,
    pub count: u64,
    pub byte_length: u64,
    pub inline: bool,
    /// Absolute position of the actual bytes, including inline values.
    pub value_offset: u64,
}

#[derive(Debug, Serialize)]
pub struct DngStorage {
    pub kind: &'static str,
    pub count: usize,
    pub offset_min: u64,
    pub offset_max: u64,
    pub end_max_exclusive: u64,
    pub total_bytes: u64,
    pub rows_per_strip: Option<u64>,
    pub tile_width: Option<u64>,
    pub tile_height: Option<u64>,
    pub ranges: Vec<DngDataRange>,
}

#[derive(Debug, Serialize)]
pub struct DngDataRange {
    pub offset: u64,
    pub byte_count: u64,
    pub end_exclusive: u64,
}

#[derive(Clone, Copy)]
enum ByteOrder {
    Little,
    Big,
}

impl ByteOrder {
    fn u16(self, bytes: &[u8]) -> u16 {
        let array = [bytes[0], bytes[1]];
        match self {
            Self::Little => u16::from_le_bytes(array),
            Self::Big => u16::from_be_bytes(array),
        }
    }

    fn u32(self, bytes: &[u8]) -> u32 {
        let array = [bytes[0], bytes[1], bytes[2], bytes[3]];
        match self {
            Self::Little => u32::from_le_bytes(array),
            Self::Big => u32::from_be_bytes(array),
        }
    }

    fn u64(self, bytes: &[u8]) -> u64 {
        let array = [
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ];
        match self {
            Self::Little => u64::from_le_bytes(array),
            Self::Big => u64::from_be_bytes(array),
        }
    }
}

#[derive(Clone, Copy)]
struct Layout {
    big: bool,
    header_size: u64,
    count_size: u64,
    entry_size: u64,
    offset_size: u64,
}

impl Layout {
    fn classic() -> Self {
        Self {
            big: false,
            header_size: 8,
            count_size: 2,
            entry_size: 12,
            offset_size: 4,
        }
    }

    fn big() -> Self {
        Self {
            big: true,
            header_size: 16,
            count_size: 8,
            entry_size: 20,
            offset_size: 8,
        }
    }
}

struct Entry {
    tag: u16,
    field_type: u16,
    count: u64,
    byte_length: u64,
    value_offset: u64,
    inline: bool,
}

#[derive(Clone, Copy)]
struct Span {
    start: u64,
    end: u64,
}

struct Reader {
    file: File,
    length: u64,
    order: ByteOrder,
    layout: Layout,
    total_tags: u64,
    total_value_bytes: u64,
    total_segments: usize,
    metadata_spans: Vec<Span>,
}

#[derive(Clone, Copy)]
struct Work {
    offset: u64,
    parent: Option<u64>,
    via: &'static str,
    domain: &'static str,
    depth: usize,
}

enum Visit {
    Enter(Work),
    Leave(u64),
}

fn invalid(message: impl Into<String>) -> Error {
    Error::coded(ErrorKind::SourceUnreadable, message)
}

fn budget(message: impl Into<String>) -> Error {
    Error::coded(ErrorKind::BudgetExceeded, message)
}

fn source_error(error: impl std::fmt::Display) -> Error {
    Error::coded(ErrorKind::SourceUnreadable, error.to_string())
}

fn checked_end(offset: u64, length: u64, file_length: u64, what: &str) -> Result<u64> {
    let end = offset
        .checked_add(length)
        .ok_or_else(|| invalid(format!("{what} range overflow")))?;
    if end > file_length {
        return Err(invalid(format!(
            "{what} range outside file (truncated TIFF): {offset}+{length}>{file_length}"
        )));
    }
    Ok(end)
}

fn field_type(field_type: u16) -> Result<(u64, &'static str)> {
    Ok(match field_type {
        1 => (1, "BYTE"),
        2 => (1, "ASCII"),
        3 => (2, "SHORT"),
        4 => (4, "LONG"),
        5 => (8, "RATIONAL"),
        6 => (1, "SBYTE"),
        7 => (1, "UNDEFINED"),
        8 => (2, "SSHORT"),
        9 => (4, "SLONG"),
        10 => (8, "SRATIONAL"),
        11 => (4, "FLOAT"),
        12 => (8, "DOUBLE"),
        13 => (4, "IFD"),
        16 => (8, "LONG8"),
        17 => (8, "SLONG8"),
        18 => (8, "IFD8"),
        other => {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                format!("unsupported TIFF field type {other}; cannot safely size its value"),
            ));
        }
    })
}

impl Reader {
    fn read_at(&mut self, offset: u64, bytes: &mut [u8], what: &str) -> Result<()> {
        checked_end(offset, bytes.len() as u64, self.length, what)?;
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(source_error)?;
        self.file.read_exact(bytes).map_err(|error| {
            if error.kind() == std::io::ErrorKind::UnexpectedEof {
                invalid(format!(
                    "truncated TIFF while reading {what} at offset {offset}"
                ))
            } else {
                source_error(error)
            }
        })
    }

    fn unsigned(&mut self, entry: &Entry, maximum: usize) -> Result<Vec<u64>> {
        if !matches!(entry.field_type, 1 | 3 | 4 | 13 | 16 | 18) {
            return Err(invalid(format!(
                "tag {} requires unsigned integer values",
                entry.tag
            )));
        }
        if entry.count > maximum as u64 {
            return Err(budget(format!(
                "tag {} has too many values: {}>{maximum}",
                entry.tag, entry.count
            )));
        }
        let (size, _) = field_type(entry.field_type)?;
        let mut bytes = vec![0; entry.byte_length as usize];
        self.read_at(entry.value_offset, &mut bytes, "tag value")?;
        Ok(bytes
            .chunks_exact(size as usize)
            .map(|value| match size {
                1 => u64::from(value[0]),
                2 => u64::from(self.order.u16(value)),
                4 => u64::from(self.order.u32(value)),
                _ => self.order.u64(value),
            })
            .collect())
    }

    fn scalar(&mut self, entries: &BTreeMap<u16, Entry>, tag: u16) -> Result<Option<u64>> {
        let Some(entry) = entries.get(&tag) else {
            return Ok(None);
        };
        if entry.count != 1 {
            return Err(invalid(format!("tag {tag} must contain exactly one value")));
        }
        Ok(self.unsigned(entry, 1)?.first().copied())
    }

    fn values(
        &mut self,
        entries: &BTreeMap<u16, Entry>,
        tag: u16,
        maximum: usize,
    ) -> Result<Option<Vec<u64>>> {
        entries
            .get(&tag)
            .map(|entry| self.unsigned(entry, maximum))
            .transpose()
    }

    fn version(&mut self, entries: &BTreeMap<u16, Entry>, tag: u16) -> Result<Option<[u8; 4]>> {
        let Some(entry) = entries.get(&tag) else {
            return Ok(None);
        };
        if entry.field_type != 1 || entry.count != 4 {
            return Err(invalid(format!("DNG version tag {tag} must be BYTE[4]")));
        }
        let mut bytes = [0; 4];
        self.read_at(entry.value_offset, &mut bytes, "DNG version")?;
        Ok(Some(bytes))
    }

    fn storage(
        &mut self,
        entries: &BTreeMap<u16, Entry>,
        tiled: bool,
    ) -> Result<Option<DngStorage>> {
        let (offset_tag, count_tag, kind) = if tiled {
            (324, 325, "tiles")
        } else {
            (273, 279, "strips")
        };
        let (Some(offset_entry), Some(count_entry)) =
            (entries.get(&offset_tag), entries.get(&count_tag))
        else {
            if entries.contains_key(&offset_tag) || entries.contains_key(&count_tag) {
                return Err(invalid(format!(
                    "{kind} require both offsets and byte counts"
                )));
            }
            return Ok(None);
        };
        if offset_entry.count == 0 || offset_entry.count != count_entry.count {
            return Err(invalid(format!(
                "{kind} offsets/byte counts must have equal nonzero counts"
            )));
        }
        self.total_segments = self
            .total_segments
            .checked_add(
                usize::try_from(offset_entry.count)
                    .map_err(|_| budget("segment count overflow"))?,
            )
            .ok_or_else(|| budget("segment count overflow"))?;
        if self.total_segments > MAX_SEGMENTS {
            return Err(budget("TIFF total strip/tile count limit exceeded"));
        }
        let offsets = self.unsigned(offset_entry, MAX_SEGMENTS)?;
        let counts = self.unsigned(count_entry, MAX_SEGMENTS)?;
        let mut ranges = Vec::with_capacity(offsets.len());
        let mut total_bytes = 0_u64;
        for (offset, byte_count) in offsets.into_iter().zip(counts) {
            if offset < self.layout.header_size || byte_count == 0 {
                return Err(invalid(format!(
                    "{kind} contain an empty or invalid data range"
                )));
            }
            let end_exclusive = checked_end(offset, byte_count, self.length, kind)?;
            total_bytes = total_bytes
                .checked_add(byte_count)
                .ok_or_else(|| invalid("strip/tile byte total overflow"))?;
            ranges.push(DngDataRange {
                offset,
                byte_count,
                end_exclusive,
            });
        }
        Ok(Some(DngStorage {
            kind,
            count: ranges.len(),
            offset_min: ranges.iter().map(|range| range.offset).min().unwrap_or(0),
            offset_max: ranges.iter().map(|range| range.offset).max().unwrap_or(0),
            end_max_exclusive: ranges
                .iter()
                .map(|range| range.end_exclusive)
                .max()
                .unwrap_or(0),
            total_bytes,
            rows_per_strip: if tiled {
                None
            } else {
                self.scalar(entries, 278)?
            },
            tile_width: if tiled {
                self.scalar(entries, 322)?
            } else {
                None
            },
            tile_height: if tiled {
                self.scalar(entries, 323)?
            } else {
                None
            },
            ranges,
        }))
    }

    fn directory(&mut self, work: Work) -> Result<DngIfd> {
        if work.offset < self.layout.header_size {
            return Err(invalid(format!(
                "IFD offset {} points inside the TIFF header",
                work.offset
            )));
        }
        let mut count_bytes = [0; 8];
        self.read_at(
            work.offset,
            &mut count_bytes[..self.layout.count_size as usize],
            "IFD entry count",
        )?;
        let count = if self.layout.big {
            self.order.u64(&count_bytes)
        } else {
            u64::from(self.order.u16(&count_bytes))
        };
        if count > MAX_TAGS_PER_IFD {
            return Err(budget("TIFF tags per IFD limit exceeded"));
        }
        self.total_tags = self
            .total_tags
            .checked_add(count)
            .ok_or_else(|| budget("total tag count overflow"))?;
        if self.total_tags > MAX_TOTAL_TAGS {
            return Err(budget("TIFF total tag count limit exceeded"));
        }
        let table_length = count
            .checked_mul(self.layout.entry_size)
            .and_then(|length| length.checked_add(self.layout.count_size))
            .and_then(|length| length.checked_add(self.layout.offset_size))
            .ok_or_else(|| invalid("IFD table length overflow"))?;
        let table_end = checked_end(work.offset, table_length, self.length, "IFD table")?;
        self.metadata_spans.push(Span {
            start: work.offset,
            end: table_end,
        });
        let mut entries = BTreeMap::new();
        let mut tags = Vec::with_capacity(count as usize);
        for index in 0..count {
            // The entire table range was checked above, including this arithmetic.
            let entry_offset =
                work.offset + self.layout.count_size + index * self.layout.entry_size;
            let mut bytes = [0; 20];
            self.read_at(
                entry_offset,
                &mut bytes[..self.layout.entry_size as usize],
                "IFD entry",
            )?;
            let tag = self.order.u16(&bytes[..2]);
            let entry_type = self.order.u16(&bytes[2..4]);
            let (type_size, type_name) = field_type(entry_type)?;
            if !self.layout.big && matches!(entry_type, 16..=18) {
                return Err(invalid("BigTIFF 64-bit field type in a classic TIFF"));
            }
            let value_count = if self.layout.big {
                self.order.u64(&bytes[4..12])
            } else {
                u64::from(self.order.u32(&bytes[4..8]))
            };
            let byte_length = value_count
                .checked_mul(type_size)
                .ok_or_else(|| invalid(format!("tag {tag} value length overflow")))?;
            if byte_length > MAX_VALUE_BYTES {
                return Err(budget(format!(
                    "tag {tag} value length exceeds inspection limit"
                )));
            }
            self.total_value_bytes = self
                .total_value_bytes
                .checked_add(byte_length)
                .ok_or_else(|| budget("total value length overflow"))?;
            if self.total_value_bytes > MAX_TOTAL_VALUE_BYTES {
                return Err(budget("TIFF total tag value byte limit exceeded"));
            }
            let inline = byte_length <= self.layout.offset_size;
            let slot = if self.layout.big { 12 } else { 8 };
            let value_offset = if inline {
                entry_offset + slot as u64
            } else if self.layout.big {
                self.order.u64(&bytes[slot..slot + 8])
            } else {
                u64::from(self.order.u32(&bytes[slot..slot + 4]))
            };
            let value_end = checked_end(value_offset, byte_length, self.length, "tag value")?;
            if !inline && byte_length != 0 {
                if value_offset < self.layout.header_size {
                    return Err(invalid(format!(
                        "tag {tag} value points inside the TIFF header"
                    )));
                }
                self.metadata_spans.push(Span {
                    start: value_offset,
                    end: value_end,
                });
            }
            let entry = Entry {
                tag,
                field_type: entry_type,
                count: value_count,
                byte_length,
                value_offset,
                inline,
            };
            tags.push(DngTag {
                id: tag,
                name: tag_name(tag),
                field_type: entry_type,
                field_type_name: type_name,
                count: value_count,
                byte_length,
                inline: entry.inline,
                value_offset,
            });
            if entries.insert(tag, entry).is_some() {
                return Err(invalid(format!(
                    "duplicate TIFF tag {tag} in IFD {}",
                    work.offset
                )));
            }
        }
        let mut next_bytes = [0; 8];
        self.read_at(
            table_end - self.layout.offset_size,
            &mut next_bytes[..self.layout.offset_size as usize],
            "next IFD offset",
        )?;
        let next = if self.layout.big {
            self.order.u64(&next_bytes)
        } else {
            u64::from(self.order.u32(&next_bytes))
        };
        let mut references = Vec::new();
        if next != 0 {
            references.push(DngIfdReference {
                tag: None,
                kind: "next_ifd",
                offset: next,
            });
        }
        for entry in entries.values() {
            let kind = match entry.tag {
                330 => Some("sub_ifd"),
                34665 => Some("exif"),
                34853 => Some("gps"),
                40965 => Some("interoperability"),
                _ if matches!(entry.field_type, 13 | 18) => Some("ifd_pointer"),
                _ => None,
            };
            if let Some(kind) = kind {
                if !matches!(entry.field_type, 4 | 13 | 16 | 18) {
                    return Err(invalid(format!(
                        "IFD reference tag {} requires LONG/IFD/LONG8/IFD8",
                        entry.tag
                    )));
                }
                if entry.count == 0
                    || (matches!(entry.tag, 34665 | 34853 | 40965) && entry.count != 1)
                {
                    return Err(invalid(format!(
                        "invalid reference count for tag {}",
                        entry.tag
                    )));
                }
                for offset in self.unsigned(entry, MAX_IFDS)? {
                    if offset != 0 {
                        references.push(DngIfdReference {
                            tag: Some(entry.tag),
                            kind,
                            offset,
                        });
                    }
                }
            }
        }
        if references.len() > MAX_IFDS {
            return Err(budget("IFD reference count limit exceeded"));
        }
        let mut defaults_applied = Vec::new();
        let mut default_scalar = |reader: &mut Self, tag, default, name| -> Result<u64> {
            match reader.scalar(&entries, tag)? {
                Some(value) => Ok(value),
                None => {
                    defaults_applied.push(name);
                    Ok(default)
                }
            }
        };
        let samples_per_pixel = default_scalar(self, 277, 1, "SamplesPerPixel=1")?;
        let compression = default_scalar(self, 259, 1, "Compression=1")?;
        let planar_configuration = default_scalar(self, 284, 1, "PlanarConfiguration=1")?;
        let predictor = default_scalar(self, 317, 1, "Predictor=1")?;
        let fill_order = default_scalar(self, 266, 1, "FillOrder=1")?;
        let new_subfile_type = self.scalar(&entries, 254)?.unwrap_or(0);
        let bits_per_sample = match self.values(&entries, 258, 16)? {
            Some(values) => values,
            None => {
                defaults_applied.push("BitsPerSample=1 per sample");
                vec![1; samples_per_pixel.min(16) as usize]
            }
        };
        let sample_format = match self.values(&entries, 339, 16)? {
            Some(values) => values,
            None => {
                defaults_applied.push("SampleFormat=1 per sample");
                vec![1; samples_per_pixel.min(16) as usize]
            }
        };
        let width = self.scalar(&entries, 256)?;
        let height = self.scalar(&entries, 257)?;
        let photometric = self.scalar(&entries, 262)?;
        let strips = self.storage(&entries, false)?;
        let tiles = self.storage(&entries, true)?;
        let is_image = width.is_some()
            || height.is_some()
            || photometric.is_some()
            || strips.is_some()
            || tiles.is_some();
        let role = if work.domain != "image" {
            work.domain
        } else if new_subfile_type & 4 != 0 || matches!(photometric, Some(4 | 52527)) {
            "transparency_or_semantic_mask"
        } else if photometric == Some(51177) {
            "depth_map"
        } else if new_subfile_type & 1 != 0 {
            "reduced_resolution_preview"
        } else if matches!(photometric, Some(34892 | 32803)) {
            "primary_raw"
        } else if is_image {
            "auxiliary_image"
        } else {
            "metadata"
        };
        let mut report = DngIfd {
            offset: work.offset,
            parent_offset: work.parent,
            reached_via: work.via,
            depth: work.depth,
            role,
            next_ifd: (next != 0).then_some(next),
            references,
            tags,
            new_subfile_type,
            width,
            height,
            bits_per_sample,
            samples_per_pixel,
            photometric,
            photometric_name: photometric.and_then(photometric_name),
            sample_format,
            compression,
            compression_name: compression_name(compression),
            planar_configuration,
            predictor,
            fill_order,
            extra_samples: self.values(&entries, 338, 16)?.unwrap_or_default(),
            dng_version: self.version(&entries, 50706)?,
            dng_backward_version: self.version(&entries, 50707)?,
            strips,
            tiles,
            defaults_applied,
            jxl_parameters_allowed: false,
            practical_strict_candidate: false,
            rejection_reasons: Vec::new(),
            required_action: "preserve_unchanged_required",
        };
        assess_ifd(&mut report);
        Ok(report)
    }
}

fn photometric_name(value: u64) -> Option<&'static str> {
    Some(match value {
        0 => "WhiteIsZero",
        1 => "BlackIsZero",
        2 => "RGB",
        4 => "TransparencyMask",
        6 => "YCbCr",
        32803 => "CFA",
        34892 => "LinearRaw",
        51177 => "Depth",
        52527 => "PhotometricMask",
        _ => return None,
    })
}

fn compression_name(value: u64) -> &'static str {
    match value {
        1 => "uncompressed",
        5 => "LZW",
        6 => "old_JPEG",
        7 => "JPEG",
        8 => "Deflate",
        32773 => "PackBits",
        32946 => "Deflate_legacy",
        34892 => "lossy_JPEG",
        52546 => "JPEG_XL",
        _ => "unknown",
    }
}

fn tag_name(tag: u16) -> Option<&'static str> {
    Some(match tag {
        254 => "NewSubfileType",
        256 => "ImageWidth",
        257 => "ImageLength",
        258 => "BitsPerSample",
        259 => "Compression",
        262 => "PhotometricInterpretation",
        266 => "FillOrder",
        273 => "StripOffsets",
        277 => "SamplesPerPixel",
        278 => "RowsPerStrip",
        279 => "StripByteCounts",
        284 => "PlanarConfiguration",
        317 => "Predictor",
        322 => "TileWidth",
        323 => "TileLength",
        324 => "TileOffsets",
        325 => "TileByteCounts",
        330 => "SubIFDs",
        338 => "ExtraSamples",
        339 => "SampleFormat",
        34665 => "ExifIFD",
        34853 => "GPSIFD",
        40965 => "InteroperabilityIFD",
        50706 => "DNGVersion",
        50707 => "DNGBackwardVersion",
        50708 => "UniqueCameraModel",
        50710 => "CFAPlaneColor",
        50711 => "CFALayout",
        50713 => "BlackLevelRepeatDim",
        50714 => "BlackLevel",
        50717 => "WhiteLevel",
        50719 => "DefaultCropOrigin",
        50720 => "DefaultCropSize",
        50721 => "ColorMatrix1",
        50722 => "ColorMatrix2",
        50740 => "DNGPrivateData",
        50829 => "ActiveArea",
        50931 => "CameraCalibrationSignature",
        50933 => "ExtraCameraProfiles",
        37500 => "MakerNote",
        51008 => "OpcodeList1",
        51009 => "OpcodeList2",
        51022 => "OpcodeList3",
        65026 => "Imag2CfaArchive",
        _ => return None,
    })
}

fn assess_ifd(ifd: &mut DngIfd) {
    let mut reasons = Vec::new();
    // Adobe DNG 1.7 p.20: all seven legal photometrics. Direct CFA is excluded.
    let photo_allowed = matches!(ifd.photometric, Some(0 | 1 | 2 | 4 | 34892 | 51177 | 52527));
    if !photo_allowed {
        reasons.push(if ifd.photometric == Some(32803) {
            "direct CFA (32803) is not permitted for DNG JPEG XL compression 52546".into()
        } else {
            "PhotometricInterpretation is absent or not permitted for DNG compression 52546".into()
        });
    }
    let samples_allowed = matches!(ifd.samples_per_pixel, 1 | 3);
    if !samples_allowed {
        reasons.push("DNG JPEG XL requires one or three samples per pixel".into());
    }
    let counts_match = ifd.bits_per_sample.len() as u64 == ifd.samples_per_pixel
        && ifd.sample_format.len() as u64 == ifd.samples_per_pixel;
    let uniform_bits = ifd
        .bits_per_sample
        .first()
        .copied()
        .filter(|first| ifd.bits_per_sample.iter().all(|value| value == first));
    let uniform_format = ifd
        .sample_format
        .first()
        .copied()
        .filter(|first| ifd.sample_format.iter().all(|value| value == first));
    let sample_type_allowed = matches!(
        (uniform_format, uniform_bits),
        (Some(1), Some(8..=16)) | (Some(3), Some(16))
    );
    if !counts_match || !sample_type_allowed {
        reasons.push("requires uniform unsigned 8..16-bit samples (SampleFormat=1) or float16 (SampleFormat=3), with per-sample tag counts".into());
    }
    ifd.jxl_parameters_allowed =
        photo_allowed && samples_allowed && counts_match && sample_type_allowed;
    if ifd.role != "primary_raw" || ifd.photometric != Some(34892) {
        reasons.push("practical strict confidence is limited to a primary LinearRaw IFD; auxiliary IFDs must be preserved unchanged".into());
    }
    if ifd.new_subfile_type != 0 {
        reasons.push("practical strict confidence requires NewSubfileType=0".into());
    }
    if !matches!(ifd.compression, 1 | 7 | 34892) {
        reasons.push(if ifd.compression == 52546 {
            "already JPEG XL compressed; this inspector does not decode or recompress its codestream".into()
        } else {
            "requires uncompressed, lossless JPEG (7) or lossy JPEG (34892) input".into()
        });
    }
    if ifd.planar_configuration != 1 || ifd.predictor != 1 || ifd.fill_order != 1 {
        reasons.push(
            "practical strict confidence requires chunky samples, Predictor=1 and FillOrder=1"
                .into(),
        );
    }
    if !ifd.extra_samples.is_empty() {
        reasons.push("extra samples are outside the practical strict confidence subset".into());
    }
    if let Err(reason) = check_layout(ifd, uniform_bits.unwrap_or(0)) {
        reasons.push(reason);
    }
    ifd.practical_strict_candidate = reasons.is_empty();
    if ifd.practical_strict_candidate {
        ifd.required_action = "check_writer_subset";
    }
    ifd.rejection_reasons = reasons;
}

fn check_layout(ifd: &DngIfd, bits: u64) -> std::result::Result<(), String> {
    let (Some(width), Some(height)) = (ifd.width, ifd.height) else {
        return Err("image width and height are required".into());
    };
    if width == 0 || height == 0 || width > 1_000_000 || height > 1_000_000 {
        return Err("image dimensions are outside the inspection candidate limits".into());
    }
    let pixels = width.checked_mul(height).ok_or("pixel count overflow")?;
    if pixels > MAX_PIXELS {
        return Err("image pixel count exceeds the inspection candidate limit".into());
    }
    let row_bytes = |columns: u64| -> Option<u64> {
        columns
            .checked_mul(ifd.samples_per_pixel)?
            .checked_mul(bits)?
            .checked_add(7)
            .map(|value| value / 8)
    };
    let decoded_bytes = row_bytes(width)
        .and_then(|row| row.checked_mul(height))
        .ok_or("decoded image size overflow")?;
    if bits == 0 || decoded_bytes == 0 || decoded_bytes > MAX_DECODED_BYTES {
        return Err("decoded image size exceeds the inspection candidate limit".into());
    }
    let (storage, tiled) = match (&ifd.strips, &ifd.tiles) {
        (Some(storage), None) => (storage, false),
        (None, Some(storage)) => (storage, true),
        (Some(_), Some(_)) => {
            return Err("both strips and tiles are present; ambiguous image layout".into());
        }
        _ => return Err("no strip or tile storage is present".into()),
    };
    // Compressed lengths are range checked here, then checked against JPEG headers.
    let check_bytes = ifd.compression == 1 && ifd.planar_configuration == 1;
    if tiled {
        let (Some(tile_width), Some(tile_height)) = (storage.tile_width, storage.tile_height)
        else {
            return Err("TileWidth and TileLength are required".into());
        };
        if tile_width == 0 || tile_height == 0 || tile_width > 1_000_000 || tile_height > 1_000_000
        {
            return Err("tile dimensions are outside the inspection candidate limits".into());
        }
        let across = width.div_ceil(tile_width);
        let down = height.div_ceil(tile_height);
        let expected = across.checked_mul(down).ok_or("tile count overflow")?;
        if storage.count as u64 != expected {
            return Err("tile count disagrees with image and tile dimensions".into());
        }
        let tile_bytes = row_bytes(tile_width)
            .and_then(|row| row.checked_mul(tile_height))
            .ok_or("tile byte size overflow")?;
        if tile_bytes > MAX_DECODED_BYTES {
            return Err("decoded tile size exceeds the inspection candidate limit".into());
        }
        if check_bytes
            && storage
                .ranges
                .iter()
                .any(|range| range.byte_count != tile_bytes)
        {
            return Err(
                "uncompressed tile byte counts disagree with the full padded tile dimensions"
                    .into(),
            );
        }
    } else {
        // TIFF's default RowsPerStrip is 2^32-1 (one strip for bounded images).
        let rows = storage.rows_per_strip.unwrap_or(u32::MAX as u64);
        if rows == 0 || storage.count as u64 != height.div_ceil(rows) {
            return Err("strip count disagrees with RowsPerStrip and image height".into());
        }
        if check_bytes {
            let row = row_bytes(width).ok_or("row byte size overflow")?;
            for (index, range) in storage.ranges.iter().enumerate() {
                let start = (index as u64)
                    .checked_mul(rows)
                    .ok_or("strip row offset overflow")?;
                let covered_rows = rows.min(
                    height
                        .checked_sub(start)
                        .ok_or("strip row offset outside image")?,
                );
                if row.checked_mul(covered_rows) != Some(range.byte_count) {
                    return Err(
                        "uncompressed strip byte counts disagree with row-aligned pixel dimensions"
                            .into(),
                    );
                }
            }
        }
    }
    Ok(())
}

/// Inspect TIFF structure and bounded JPEG headers, without decoding pixels.
///
/// The caller owns path policy, including rejecting symbolic links if needed.
/// Malformed offsets, truncated values, graph cycles and resource-limit excesses
/// are errors; unsupported but bounded DNG layouts produce rejection reasons.
/// This is neither a complete DNG validator nor a metadata-preserving writer.
pub fn inspect_dng(path: &Path) -> Result<DngInspection> {
    inspect_file(File::open(path).map_err(source_error)?)
}

fn inspect_file(mut file: File) -> Result<DngInspection> {
    let metadata = file.metadata().map_err(source_error)?;
    if !metadata.is_file() {
        return Err(invalid("DNG inspection requires a regular file"));
    }
    let length = metadata.len();
    if length > MAX_FILE_BYTES {
        return Err(budget("TIFF file size exceeds the 16 GiB inspection limit"));
    }
    if length < 8 {
        return Err(invalid("truncated TIFF header"));
    }
    let mut header = [0; 16];
    file.read_exact(&mut header[..8]).map_err(source_error)?;
    let order = match &header[..2] {
        b"II" => ByteOrder::Little,
        b"MM" => ByteOrder::Big,
        _ => return Err(invalid("invalid TIFF byte order marker")),
    };
    let (layout, first) = match order.u16(&header[2..4]) {
        42 => (Layout::classic(), u64::from(order.u32(&header[4..8]))),
        43 => {
            if length < 16 {
                return Err(invalid("truncated BigTIFF header"));
            }
            file.read_exact(&mut header[8..16]).map_err(source_error)?;
            if order.u16(&header[4..6]) != 8 || order.u16(&header[6..8]) != 0 {
                return Err(invalid(
                    "BigTIFF requires eight-byte offsets and a zero reserved field",
                ));
            }
            (Layout::big(), order.u64(&header[8..16]))
        }
        _ => {
            return Err(invalid(
                "unsupported TIFF magic (expected classic TIFF 42 or BigTIFF 43)",
            ));
        }
    };
    if first == 0 {
        return Err(invalid("not a DNG: no first IFD or DNGVersion tag (50706)"));
    }
    let mut reader = Reader {
        file,
        length,
        order,
        layout,
        total_tags: 0,
        total_value_bytes: 0,
        total_segments: 0,
        metadata_spans: vec![Span {
            start: 0,
            end: layout.header_size,
        }],
    };
    let mut stack = vec![Visit::Enter(Work {
        offset: first,
        parent: None,
        via: "first_ifd",
        domain: "image",
        depth: 0,
    })];
    // true = active DFS ancestor; false = fully visited. Shared references are
    // allowed, while a back edge is an error rather than a silently skipped IFD.
    let mut visited = BTreeMap::<u64, bool>::new();
    let mut ifds = Vec::new();
    while let Some(visit) = stack.pop() {
        let work = match visit {
            Visit::Leave(offset) => {
                visited.insert(offset, false);
                continue;
            }
            Visit::Enter(work) => work,
        };
        match visited.get(&work.offset) {
            Some(true) => {
                return Err(invalid(format!(
                    "cycle in TIFF IFD references at offset {}",
                    work.offset
                )));
            }
            Some(false) => continue,
            None => {}
        }
        if work.depth > MAX_DEPTH {
            return Err(budget("TIFF IFD reference depth limit exceeded"));
        }
        if visited.len() >= MAX_IFDS {
            return Err(budget("TIFF total IFD count limit exceeded"));
        }
        visited.insert(work.offset, true);
        let ifd = reader.directory(work)?;
        if work.parent.is_none() && ifd.dng_version.is_none() {
            return Err(invalid("not a DNG: first IFD lacks DNGVersion tag (50706)"));
        }
        stack.push(Visit::Leave(work.offset));
        for reference in ifd.references.iter().rev() {
            let domain = match reference.kind {
                "exif" | "gps" | "interoperability" => reference.kind,
                "next_ifd" => work.domain,
                _ => "image",
            };
            stack.push(Visit::Enter(Work {
                offset: reference.offset,
                parent: Some(work.offset),
                via: reference.kind,
                domain,
                depth: work.depth + 1,
            }));
        }
        ifds.push(ifd);
    }
    // Inventory ranges are also compared against every discovered directory and
    // out-of-line tag, including metadata in auxiliary IFDs.
    reader
        .metadata_spans
        .sort_unstable_by_key(|span| span.start);
    let mut metadata_ranges: Vec<Span> = Vec::new();
    for span in reader.metadata_spans {
        if let Some(last) = metadata_ranges
            .last_mut()
            .filter(|last| span.start <= last.end)
        {
            last.end = last.end.max(span.end);
        } else {
            metadata_ranges.push(span);
        }
    }
    let mut data_ranges = Vec::new();
    for (owner, ifd) in ifds.iter().enumerate() {
        for storage in [&ifd.strips, &ifd.tiles].into_iter().flatten() {
            for range in &storage.ranges {
                let index = metadata_ranges.partition_point(|span| span.end <= range.offset);
                if metadata_ranges
                    .get(index)
                    .is_some_and(|span| span.start < range.end_exclusive)
                {
                    return Err(invalid(format!(
                        "strip/tile data overlaps TIFF metadata in IFD {}",
                        ifd.offset
                    )));
                }
                data_ranges.push((range.offset, range.end_exclusive, owner));
            }
        }
    }
    data_ranges.sort_unstable();
    if data_ranges.windows(2).any(|pair| pair[1].0 < pair[0].1) {
        return Err(invalid(
            "overlapping TIFF strip/tile data ranges (including auxiliary IFDs)",
        ));
    }
    // First IFD was checked above and the root is necessarily first in preorder.
    let dng_version = ifds[0]
        .dng_version
        .ok_or_else(|| invalid("missing DNGVersion"))?;
    let dng_backward_version = ifds[0].dng_backward_version;
    let mut rejection_reasons = Vec::new();
    if dng_version[0] != 1 || dng_version > DNG_JXL_VERSION || dng_version < [1, 0, 0, 0] {
        rejection_reasons.push("DNGVersion lies outside the audited DNG 1.0..1.7 range".into());
    }
    if dng_backward_version.is_some_and(|version| version > dng_version || version < [1, 0, 0, 0]) {
        rejection_reasons.push("DNGBackwardVersion is inconsistent with DNGVersion".into());
    }
    let primary_count = ifds.iter().filter(|ifd| ifd.role == "primary_raw").count();
    if primary_count != 1 {
        rejection_reasons.push(format!(
            "requires exactly one primary RAW IFD; found {primary_count}"
        ));
    }
    for ifd in &ifds {
        if ifd.role == "primary_raw"
            && ifd.compression == 52546
            && (dng_version < DNG_JXL_VERSION
                || dng_backward_version.unwrap_or([1, 0, 0, 0]) < DNG_JXL_VERSION)
        {
            rejection_reasons.push(format!(
                "primary RAW IFD {} uses 52546 but DNGVersion/DNGBackwardVersion is below 1.7.0.0",
                ifd.offset
            ));
        }
    }
    let candidate_ifds: Vec<_> = ifds
        .iter()
        .filter(|ifd| ifd.practical_strict_candidate)
        .map(|ifd| ifd.offset)
        .collect();
    let preserve_ifds = ifds
        .iter()
        .filter(|ifd| !ifd.practical_strict_candidate)
        .map(|ifd| ifd.offset)
        .collect();
    if candidate_ifds.len() != 1 {
        rejection_reasons.push(format!(
            "requires exactly one practical strict LinearRaw inspection candidate; found {}",
            candidate_ifds.len()
        ));
    }
    if candidate_ifds.is_empty() {
        for ifd in ifds.iter().filter(|ifd| ifd.role == "primary_raw") {
            rejection_reasons.extend(
                ifd.rejection_reasons
                    .iter()
                    .map(|reason| format!("IFD {}: {reason}", ifd.offset)),
            );
        }
    }
    let eligible_layout = rejection_reasons.is_empty();
    let mut report = DngInspection {
        file_size: length,
        tiff_variant: if layout.big {
            "bigtiff"
        } else {
            "classic_tiff"
        },
        byte_order: match order {
            ByteOrder::Little => "little_endian",
            ByteOrder::Big => "big_endian",
        },
        dng_version,
        dng_backward_version,
        required_jxl_backward_version: DNG_JXL_VERSION,
        ifds,
        candidate_ifds,
        preserve_ifds,
        eligible_layout,
        can_recompress: false,
        writer_implemented: true,
        pinned_ranges: Vec::new(),
        metadata_preservation_verified: false,
        rejection_reasons,
        limitations: vec![
            "Bounded TIFF/DNG container preflight only; this is not complete DNG validation.",
            "Pixel payloads and JPEG XL codestreams are not decoded or validated; no RAW sample equality is established.",
            "LinearRaw RGB: uncompressed strips, lossless JPEG strips/tiles, or 8-bit lossy JPEG strips/tiles. Lossy JPEG uses exact JPEG reconstruction without a decoded RGB equality guarantee.",
            "can_recompress checks layout, JPEG headers and relocation rules. Entropy integrity, runtime libjxl and scheduler limits are checked separately.",
            "Use verify-dng with the original file to check RAW samples, linked metadata and auxiliary images after writing.",
            "The caller is responsible for path and symbolic-link policy.",
        ],
    };
    if !layout.big
        && report
            .ifds
            .iter()
            .flat_map(|i| &i.tags)
            .any(|t| matches!(t.id, 50933 | 37500))
    {
        match profiles::inspect(&mut reader.file, &report) {
            Ok(ranges) => report.pinned_ranges = ranges,
            Err(reason) => report.rejection_reasons.push(reason.to_string()),
        }
    }
    if report.rejection_reasons.is_empty() {
        match writer::check_layout(&report)
            .and_then(|()| jpeg::inspect(&mut reader.file, &report).map_err(|e| e.to_string()))
        {
            Ok(()) => report.can_recompress = true,
            Err(reason) => report.rejection_reasons.push(reason),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[derive(Clone)]
    struct TestEntry {
        tag: u16,
        field_type: u16,
        values: Vec<u64>,
    }

    fn e(tag: u16, field_type: u16, values: &[u64]) -> TestEntry {
        TestEntry {
            tag,
            field_type,
            values: values.to_vec(),
        }
    }

    fn number(value: u64, size: usize, little: bool) -> Vec<u8> {
        let bytes = if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        };
        if little {
            bytes[..size].to_vec()
        } else {
            bytes[8 - size..].to_vec()
        }
    }

    fn patch(bytes: &mut [u8], position: usize, value: u64, size: usize, little: bool) {
        bytes[position..position + size].copy_from_slice(&number(value, size, little));
    }

    // Fixture construction is test-only; no production TIFF writer is exposed.
    fn append_ifd(
        bytes: &mut Vec<u8>,
        big: bool,
        little: bool,
        entries: &[TestEntry],
    ) -> (usize, BTreeMap<u16, usize>) {
        let layout = if big {
            Layout::big()
        } else {
            Layout::classic()
        };
        let start = bytes.len();
        bytes.resize(
            start
                + layout.count_size as usize
                + entries.len() * layout.entry_size as usize
                + layout.offset_size as usize,
            0,
        );
        patch(
            bytes,
            start,
            entries.len() as u64,
            layout.count_size as usize,
            little,
        );
        let mut positions = BTreeMap::new();
        for (index, entry) in entries.iter().enumerate() {
            let position = start + layout.count_size as usize + index * layout.entry_size as usize;
            positions.insert(entry.tag, position);
            patch(bytes, position, u64::from(entry.tag), 2, little);
            patch(bytes, position + 2, u64::from(entry.field_type), 2, little);
            patch(
                bytes,
                position + 4,
                entry.values.len() as u64,
                if big { 8 } else { 4 },
                little,
            );
            let size = field_type(entry.field_type).unwrap().0 as usize;
            let value: Vec<_> = entry
                .values
                .iter()
                .flat_map(|value| number(*value, size, little))
                .collect();
            let slot = position + if big { 12 } else { 8 };
            if value.len() <= layout.offset_size as usize {
                bytes[slot..slot + value.len()].copy_from_slice(&value);
            } else {
                let offset = bytes.len();
                patch(
                    bytes,
                    slot,
                    offset as u64,
                    layout.offset_size as usize,
                    little,
                );
                bytes.extend(value);
            }
        }
        (start, positions)
    }

    struct Fixture {
        bytes: Vec<u8>,
        entries: BTreeMap<u16, usize>,
        big: bool,
        little: bool,
        root: usize,
    }

    impl Fixture {
        fn scalar(&mut self, tag: u16, value: u64) {
            let slot = self.entries[&tag] + if self.big { 12 } else { 8 };
            let entry_type = if self.little {
                u16::from_le_bytes(
                    self.bytes[self.entries[&tag] + 2..self.entries[&tag] + 4]
                        .try_into()
                        .unwrap(),
                )
            } else {
                u16::from_be_bytes(
                    self.bytes[self.entries[&tag] + 2..self.entries[&tag] + 4]
                        .try_into()
                        .unwrap(),
                )
            };
            patch(
                &mut self.bytes,
                slot,
                value,
                field_type(entry_type).unwrap().0 as usize,
                self.little,
            );
        }

        fn replace_values(&mut self, tag: u16, values: &[u64]) {
            let position = self.entries[&tag];
            let order = if self.little {
                ByteOrder::Little
            } else {
                ByteOrder::Big
            };
            let size = field_type(order.u16(&self.bytes[position + 2..position + 4]))
                .unwrap()
                .0 as usize;
            let raw: Vec<_> = values
                .iter()
                .flat_map(|value| number(*value, size, self.little))
                .collect();
            patch(
                &mut self.bytes,
                position + 4,
                values.len() as u64,
                if self.big { 8 } else { 4 },
                self.little,
            );
            let slot = position + if self.big { 12 } else { 8 };
            let offset_size = if self.big { 8 } else { 4 };
            self.bytes[slot..slot + offset_size].fill(0);
            if raw.len() <= offset_size {
                self.bytes[slot..slot + raw.len()].copy_from_slice(&raw);
            } else {
                let offset = self.bytes.len();
                patch(
                    &mut self.bytes,
                    slot,
                    offset as u64,
                    offset_size,
                    self.little,
                );
                self.bytes.extend(raw);
            }
        }

        fn inspect(&self) -> Result<DngInspection> {
            let mut file = NamedTempFile::new().unwrap();
            file.write_all(&self.bytes).unwrap();
            file.flush().unwrap();
            inspect_dng(file.path())
        }
    }

    fn fixture(big: bool, little: bool, photometric: u64, extra: &[TestEntry]) -> Fixture {
        let root = if big { 16 } else { 8 };
        let mut bytes = vec![0; root];
        bytes[..2].copy_from_slice(if little { b"II" } else { b"MM" });
        patch(&mut bytes, 2, if big { 43 } else { 42 }, 2, little);
        if big {
            patch(&mut bytes, 4, 8, 2, little);
            patch(&mut bytes, 8, root as u64, 8, little);
        } else {
            patch(&mut bytes, 4, root as u64, 4, little);
        }
        let mut entries = vec![
            e(254, 4, &[0]),
            e(256, 4, &[2]),
            e(257, 4, &[2]),
            e(258, 3, &[16]),
            e(259, 3, &[1]),
            e(262, 3, &[photometric]),
            e(273, if big { 16 } else { 4 }, &[0]),
            e(277, 3, &[1]),
            e(278, 4, &[2]),
            e(279, 4, &[8]),
            e(284, 3, &[1]),
            e(339, 3, &[1]),
            e(50706, 1, &[1, 4, 0, 0]),
            e(50707, 1, &[1, 4, 0, 0]),
        ];
        entries.extend_from_slice(extra);
        entries.sort_by_key(|entry| entry.tag);
        let (_, positions) = append_ifd(&mut bytes, big, little, &entries);
        let offset = bytes.len();
        bytes.extend_from_slice(&[0, 1, 0, 2, 0, 3, 0, 4]);
        let mut fixture = Fixture {
            bytes,
            entries: positions,
            big,
            little,
            root,
        };
        fixture.scalar(273, offset as u64);
        fixture
    }

    fn camera(input: &Fixture) -> CameraMetadata {
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(&input.bytes).unwrap();
        let report = inspect_dng_camera(file.path()).unwrap();
        let mut expanded = serde_json::to_value(&report).unwrap();
        expanded.as_object_mut().unwrap().remove("camera").unwrap();
        assert_eq!(
            expanded,
            serde_json::to_value(input.inspect().unwrap()).unwrap()
        );
        assert_eq!(std::fs::read(file.path()).unwrap(), input.bytes);
        report.camera
    }

    #[test]
    fn camera_keeps_exact_rationals_and_directory_roles_in_both_orders_and_layouts() {
        for big in [false, true] {
            for little in [false, true] {
                let pair = if little {
                    (125 << 32) | 1
                } else {
                    (1 << 32) | 125
                };
                let mut input = fixture(
                    big,
                    little,
                    2,
                    &[
                        e(271, 2, &[65, 66, 0, 0]),
                        e(274, 3, &[6]),
                        e(330, 4, &[0]),
                        e(34665, 4, &[0]),
                        e(34853, 4, &[0]),
                        e(50720, 3, &[9, 9]),
                        e(50728, 5, &[pair, pair, pair]),
                    ],
                );
                let (raw, _) = append_ifd(
                    &mut input.bytes,
                    big,
                    little,
                    &[
                        e(262, 3, &[32803]),
                        e(271, 2, &[88, 0]),
                        e(33422, 1, &[2, 1, 1, 0]),
                        e(50720, 4, &[500, 300]),
                        e(50829, 3, &[0, 1, 310, 520]),
                    ],
                );
                let (exif, _) = append_ifd(
                    &mut input.bytes,
                    big,
                    little,
                    &[e(33434, 5, &[pair]), e(42033, 2, &[83, 78, 0])],
                );
                let (gps, _) = append_ifd(&mut input.bytes, big, little, &[e(33437, 5, &[pair])]);
                input.scalar(330, raw as u64);
                input.scalar(34665, exif as u64);
                input.scalar(34853, gps as u64);
                let data = camera(&input);
                assert!(data.issues.is_empty());
                assert_eq!(data.ifd0["Make"], "AB");
                assert_eq!(data.ifd0["Orientation"], serde_json::json!([6]));
                assert_eq!(
                    data.ifd0["AsShotNeutral"],
                    serde_json::Value::from([[1, 125]; 3])
                );
                assert_eq!(data.exif.len(), 1);
                assert_eq!(data.exif["ExposureTime"], serde_json::json!([[1, 125]]));
                assert_eq!(data.raw["DefaultCropSize"], serde_json::json!([500, 300]));
                assert_eq!(data.raw["ActiveArea"], serde_json::json!([0, 1, 310, 520]));
                assert_eq!(data.raw["CFAPattern"], serde_json::json!([2, 1, 1, 0]));
            }
        }
    }

    #[test]
    fn camera_skips_malformed_fields_without_changing_archival_inspection() {
        let input = fixture(
            false,
            true,
            32803,
            &[
                e(271, 2, &[65, 0, 66, 0]),
                e(272, 2, &[255, 0]),
                e(50708, 2, &[65; 257]),
                e(50728, 5, &[1, 2, 3]),
                e(50719, 7, &[1, 2]),
                e(50720, 3, &[1, 2]),
                e(50829, 4, &[1, 2, 3]),
            ],
        );
        let data = camera(&input);
        assert!(data.ifd0.is_empty() && data.exif.is_empty());
        assert_eq!(data.issues.len(), 6);
        assert_eq!(data.raw.len(), 1);
        assert_eq!(data.raw["DefaultCropSize"], serde_json::json!([1, 2]));
    }

    #[test]
    fn camera_does_not_guess_between_primary_images() {
        let mut input = fixture(false, true, 32803, &[e(330, 4, &[0]), e(50720, 3, &[2, 2])]);
        let (second, _) = append_ifd(&mut input.bytes, false, true, &[e(262, 3, &[32803])]);
        input.scalar(330, second as u64);
        let data = camera(&input);
        assert!(data.raw.is_empty());
        assert_eq!(data.issues.len(), 1);
    }

    #[test]
    fn classic_and_bigtiff_both_byte_orders_are_inspection_candidates() {
        for big in [false, true] {
            for little in [false, true] {
                let report = fixture(big, little, 34892, &[]).inspect().unwrap();
                assert!(report.eligible_layout);
                assert!(!report.can_recompress);
                assert!(report.writer_implemented);
                assert!(!report.metadata_preservation_verified);
                assert_eq!(report.dng_version, [1, 4, 0, 0]);
                assert_eq!(report.required_jxl_backward_version, [1, 7, 0, 0]);
                assert_eq!(report.ifds.len(), 1);
                assert_eq!(report.ifds[0].role, "primary_raw");
                assert_eq!(report.ifds[0].width, Some(2));
                assert_eq!(report.ifds[0].strips.as_ref().unwrap().total_bytes, 8);
                assert_eq!(report.ifds[0].tags.len(), 14);
                assert!(
                    serde_json::to_string(&report)
                        .unwrap()
                        .contains("metadata_preservation_verified")
                );
            }
        }
    }

    #[test]
    fn reads_three_sample_arrays_and_multi_strip_offsets_in_both_formats_and_orders() {
        for big in [false, true] {
            for little in [false, true] {
                let mut input = fixture(big, little, 34892, &[]);
                input.scalar(277, 3);
                input.replace_values(258, &[12, 12, 12]);
                input.replace_values(339, &[1, 1, 1]);
                input.scalar(278, 1);
                let pixels = input.bytes.len() as u64;
                // Two row-aligned rows of 2 * 3 * 12 = 72 bits each.
                input.bytes.extend_from_slice(&[0; 18]);
                input.replace_values(273, &[pixels, pixels + 9]);
                input.replace_values(279, &[9, 9]);
                let report = input.inspect().unwrap();
                assert!(report.eligible_layout);
                let ifd = &report.ifds[0];
                assert_eq!(ifd.bits_per_sample, [12, 12, 12]);
                assert_eq!(ifd.sample_format, [1, 1, 1]);
                assert_eq!(ifd.strips.as_ref().unwrap().count, 2);
                assert_eq!(ifd.strips.as_ref().unwrap().offset_min, pixels);
                assert_eq!(ifd.strips.as_ref().unwrap().end_max_exclusive, pixels + 18);
            }
        }
    }

    #[test]
    fn cfa_is_explicitly_unsupported_without_rejecting_the_container() {
        let report = fixture(false, true, 32803, &[]).inspect().unwrap();
        assert!(!report.eligible_layout);
        assert!(!report.ifds[0].jxl_parameters_allowed);
        assert!(
            report.ifds[0]
                .rejection_reasons
                .iter()
                .any(|reason| reason.contains("direct CFA"))
        );
        assert_eq!(report.preserve_ifds, vec![8]);
    }

    #[test]
    fn all_seven_normative_photometrics_are_distinguished_from_strict_confidence() {
        for photometric in [0, 1, 2, 4, 34892, 51177, 52527] {
            let report = fixture(true, false, photometric, &[]).inspect().unwrap();
            assert!(report.ifds[0].jxl_parameters_allowed, "{photometric}");
            assert_eq!(report.eligible_layout, photometric == 34892);
        }
        assert!(!fixture(false, true, 6, &[]).inspect().unwrap().ifds[0].jxl_parameters_allowed);
    }

    #[test]
    fn float16_is_allowed_but_signed_and_wide_integer_samples_are_not() {
        let mut input = fixture(false, true, 34892, &[]);
        input.scalar(339, 3);
        assert!(input.inspect().unwrap().eligible_layout);
        input.scalar(339, 2);
        assert!(!input.inspect().unwrap().ifds[0].jxl_parameters_allowed);
        input.scalar(339, 1);
        input.scalar(258, 17);
        assert!(!input.inspect().unwrap().eligible_layout);
    }

    #[test]
    fn follows_next_subifd_exif_gps_and_interoperability_without_losing_auxiliary_tags() {
        let mut input = fixture(
            false,
            true,
            34892,
            &[e(330, 4, &[0]), e(34665, 4, &[0]), e(34853, 4, &[0])],
        );
        let (interop, _) = append_ifd(&mut input.bytes, false, true, &[e(1, 2, &[82, 57, 56, 0])]);
        let (exif, _) = append_ifd(
            &mut input.bytes,
            false,
            true,
            &[e(40965, 4, &[interop as u64])],
        );
        let (gps, _) = append_ifd(&mut input.bytes, false, true, &[e(0, 1, &[2, 3, 0, 0])]);
        let (sub, _) = append_ifd(
            &mut input.bytes,
            false,
            true,
            &[e(254, 4, &[1]), e(65000, 7, &[1, 2, 3, 4, 5])],
        );
        let (next, _) = append_ifd(&mut input.bytes, false, true, &[e(65001, 1, &[42])]);
        input.scalar(330, sub as u64);
        input.scalar(34665, exif as u64);
        input.scalar(34853, gps as u64);
        let next_slot = input.root + 2 + input.entries.len() * 12;
        patch(&mut input.bytes, next_slot, next as u64, 4, true);
        let report = input.inspect().unwrap();
        assert!(report.eligible_layout);
        assert_eq!(report.ifds.len(), 6);
        assert_eq!(report.preserve_ifds.len(), 5);
        assert!(report.ifds.iter().any(|ifd| ifd.role == "gps"));
        assert!(report.ifds.iter().any(|ifd| ifd.role == "exif"));
        assert!(report.ifds.iter().any(|ifd| ifd.role == "interoperability"));
        assert!(report.ifds.iter().any(|ifd| {
            ifd.tags
                .iter()
                .any(|tag| tag.id == 65000 && tag.byte_length == 5 && !tag.inline)
        }));
    }

    #[test]
    fn detects_next_ifd_and_subifd_cycles() {
        for big in [false, true] {
            let mut input = fixture(big, true, 34892, &[]);
            let next_slot = input.root
                + if big {
                    8 + input.entries.len() * 20
                } else {
                    2 + input.entries.len() * 12
                };
            patch(
                &mut input.bytes,
                next_slot,
                input.root as u64,
                if big { 8 } else { 4 },
                true,
            );
            assert!(input.inspect().unwrap_err().to_string().contains("cycle"));
        }
        let mut input = fixture(false, true, 34892, &[e(330, 4, &[8])]);
        assert!(input.inspect().unwrap_err().to_string().contains("cycle"));
        input.scalar(330, 0);
        assert!(input.inspect().unwrap().eligible_layout);
    }

    #[test]
    fn rejects_truncated_headers_ifd_tables_and_pixel_ranges() {
        let input = fixture(false, true, 34892, &[]);
        for length in [0, 7, 9, input.bytes.len() - 1] {
            let mut damaged = fixture(false, true, 34892, &[]);
            damaged.bytes.truncate(length);
            assert_eq!(
                damaged.inspect().unwrap_err().kind(),
                ErrorKind::SourceUnreadable,
                "truncation at {length}"
            );
        }
        let mut big = fixture(true, true, 34892, &[]);
        big.bytes.truncate(12);
        assert!(
            big.inspect()
                .unwrap_err()
                .to_string()
                .contains("truncated BigTIFF")
        );
    }

    #[test]
    fn rejects_non_dng_duplicate_tags_oversized_values_and_offset_overflow() {
        let mut input = fixture(false, true, 34892, &[]);
        patch(&mut input.bytes, input.entries[&50706], 50708, 2, true);
        assert!(
            input
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("not a DNG")
        );
        let duplicate = fixture(false, true, 34892, &[e(256, 4, &[2])]);
        assert!(
            duplicate
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );
        let mut huge = fixture(true, true, 34892, &[]);
        patch(&mut huge.bytes, huge.entries[&273] + 4, u64::MAX, 8, true);
        assert!(huge.inspect().unwrap_err().to_string().contains("overflow"));
        let mut offset = fixture(true, true, 34892, &[]);
        offset.scalar(273, u64::MAX - 1);
        assert!(
            offset
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("overflow")
        );
        let mut value = fixture(false, true, 34892, &[e(65000, 7, &[1])]);
        patch(
            &mut value.bytes,
            value.entries[&65000] + 4,
            MAX_VALUE_BYTES + 1,
            4,
            true,
        );
        assert!(
            value
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("value length exceeds")
        );
    }

    #[test]
    fn validates_uncompressed_byte_counts_and_rejects_metadata_overlap() {
        let mut input = fixture(false, true, 34892, &[]);
        input.scalar(279, 7);
        assert!(!input.inspect().unwrap().eligible_layout);
        input.scalar(279, 8);
        input.scalar(273, 10);
        assert!(
            input
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("overlaps TIFF metadata")
        );
    }

    #[test]
    fn reports_tiled_storage_and_does_not_require_it_for_jxl() {
        let mut input = fixture(true, false, 34892, &[e(323, 4, &[2])]);
        for (old, new) in [(273, 324), (279, 325), (278, 322)] {
            patch(&mut input.bytes, input.entries[&old], new, 2, false);
        }
        let report = input.inspect().unwrap();
        assert!(report.eligible_layout);
        let tiles = report.ifds[0].tiles.as_ref().unwrap();
        assert_eq!(
            (tiles.count, tiles.tile_width, tiles.tile_height),
            (1, Some(2), Some(2))
        );
    }

    #[test]
    fn requires_17_backward_version_for_existing_primary_jxl() {
        let mut input = fixture(false, true, 34892, &[]);
        input.scalar(259, 52546);
        let report = input.inspect().unwrap();
        assert!(!report.eligible_layout);
        assert!(
            report
                .rejection_reasons
                .iter()
                .any(|reason| reason.contains("below 1.7.0.0"))
        );
    }

    #[test]
    fn bounds_ifd_entry_counts_and_reference_depth() {
        let mut input = fixture(true, true, 34892, &[]);
        patch(&mut input.bytes, input.root, MAX_TAGS_PER_IFD + 1, 8, true);
        let error = input.inspect().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BudgetExceeded);
        assert!(error.to_string().contains("tags per IFD limit"));
        let mut chain = fixture(false, true, 34892, &[]);
        let mut next_slot = chain.root + 2 + chain.entries.len() * 12;
        for _ in 0..=MAX_DEPTH {
            let (offset, _) = append_ifd(&mut chain.bytes, false, true, &[]);
            patch(&mut chain.bytes, next_slot, offset as u64, 4, true);
            next_slot = offset + 2;
        }
        assert!(
            chain
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("depth limit")
        );
    }
}
