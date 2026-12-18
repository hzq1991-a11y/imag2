//! Read the completed file afresh. Compare the directory graph by traversal
//! index, never by physical offset or by trusting the writer's relocation map.
use super::{writer::read_at, *};
use crate::JxlBackend;
use imag2_core::{CancellationToken, SchedulerConfig};

/// Compare a 52546 output to its original source without modifying either.
pub fn verify_dng(source: &Path, output: &Path, jxl: &JxlBackend) -> Result<String> {
    let doc = inspect_dng(source)?;
    let limits = SchedulerConfig {
        memory_budget_mb: 4096,
        ..Default::default()
    };
    backend::check_limits(&doc, &limits)?;
    compare(
        source,
        output,
        &doc,
        Some(jxl),
        limits.backend_threads,
        &CancellationToken::default(),
    )
}

pub(super) fn compare(
    source: &Path,
    output: &Path,
    doc: &DngInspection,
    jxl: Option<&JxlBackend>,
    threads: usize,
    cancel: &CancellationToken,
) -> Result<String> {
    let result = (|| {
        cancel.check()?;
        let after = inspect_dng(output)?;
        let mut a = File::open(source)?;
        let mut b = File::open(output)?;
        if after.tiff_variant != doc.tiff_variant
            || after.byte_order != doc.byte_order
            || after.ifds.len() != doc.ifds.len()
        {
            return Err(invalid("DNG TIFF variant, byte order or IFD count changed"));
        }
        writer::check_layout(&after).map_err(invalid)?;
        if doc.pinned_ranges.len() != after.pinned_ranges.len() {
            return Err(invalid("camera profile group lost"));
        }
        for (x, y) in doc.pinned_ranges.iter().zip(&after.pinned_ranges) {
            if (x.offset, x.byte_count) != (y.offset, y.byte_count)
                || read_at(&mut a, x.offset, x.byte_count, cancel)?
                    != read_at(&mut b, y.offset, y.byte_count, cancel)?
            {
                return Err(invalid("camera data moved or changed"));
            }
        }
        let raw = doc.raw()?;
        let order = doc.order();
        let mut strips = 0;
        let mut encoded_bytes = 0;
        let reconstruct = raw.compression == 34892;
        let mut src_digest = jpeg::SegmentDigest::default();
        let mut dst_digest = (jxl.is_some()
            && doc.ifds[0].tags.iter().any(|t| jpeg::raw_digest(t.id)))
        .then(jpeg::SegmentDigest::default);
        for (index, (old, new)) in doc.ifds.iter().zip(&after.ifds).enumerate() {
            if new.tags.windows(2).any(|pair| pair[0].id >= pair[1].id) {
                return Err(invalid("unsorted output TIFF directory"));
            }
            let primary = old.offset == raw.offset;
            let compressed = primary && jxl.is_some();
            let split = if compressed {
                writer::split_rows(old)
            } else {
                None
            };
            if old.role != new.role
                || old.tiles.is_some() != new.tiles.is_some()
                || target(doc, old.next_ifd)? != target(&after, new.next_ifd)?
            {
                return Err(invalid("IFD role or next pointer differs"));
            }
            let mut expected: BTreeMap<_, _> = old.tags.iter().map(|t| (t.id, t)).collect();
            let mut required = Vec::new();
            if jxl.is_some() && index == 0 {
                if after.dng_version != DNG_JXL_VERSION
                    || after.dng_backward_version != Some(DNG_JXL_VERSION)
                {
                    return Err(invalid(
                        "output requires DNGVersion and DNGBackwardVersion 1.7.0.0",
                    ));
                }
                required.extend([50706, 50707]);
            }
            if compressed {
                if new.compression != 52546
                    || new.sample_format != [1, 1, 1]
                    || !new.jxl_parameters_allowed
                {
                    return Err(invalid("invalid 52546 sample layout or compression"));
                }
                required.extend([259, 339]);
                if let Some(rows) = split {
                    if new.strips.as_ref().and_then(|s| s.rows_per_strip) != Some(rows) {
                        return Err(invalid("unexpected output RowsPerStrip"));
                    }
                    required.push(278);
                }
            }
            for tag in &new.tags {
                let original = expected.remove(&tag.id);
                if required.contains(&tag.id) {
                    continue;
                }
                let orig =
                    original.ok_or_else(|| invalid(format!("unexpected output tag {}", tag.id)))?;
                if matches!(tag.id, 273 | 279 | 324 | 325) {
                    if split.is_none() && tag.count != orig.count {
                        return Err(invalid("strip table length changed"));
                    }
                    continue;
                }
                if (tag.field_type, tag.count) != (orig.field_type, orig.count) {
                    return Err(invalid(format!("tag {} type or count changed", tag.id)));
                }
                let left = read_at(&mut a, orig.value_offset, orig.byte_length, cancel)?;
                let right = read_at(&mut b, tag.value_offset, tag.byte_length, cancel)?;
                if dst_digest.is_some() && jpeg::raw_digest(tag.id) {
                    // A JXL digest covers the new compressed segments.
                    continue;
                }
                if writer::pointer(tag) {
                    for (x, y) in left.as_chunks::<4>().0.iter().zip(right.as_chunks::<4>().0) {
                        if target(doc, Some(order.u32(x) as u64))?
                            != target(&after, Some(order.u32(y) as u64))?
                        {
                            return Err(invalid(format!("IFD link changed in tag {}", tag.id)));
                        }
                    }
                } else if left != right {
                    return Err(invalid(format!(
                        "IFD {index} tag {} payload differs",
                        tag.id
                    )));
                }
            }
            if !expected.is_empty()
                || required
                    .iter()
                    .any(|id| !new.tags.iter().any(|t| t.id == *id))
            {
                return Err(invalid(format!("missing tags in output IFD {index}")));
            }
            let (before, written) = match (old.storage(), new.storage()) {
                (None, None) => continue,
                (Some(x), Some(y))
                    if split
                        .map_or(x.count, |rows| old.height.unwrap().div_ceil(rows) as usize)
                        == y.count =>
                {
                    (x, y)
                }
                _ => return Err(invalid("strip count differs")),
            };
            for (i, y) in written.ranges.iter().enumerate() {
                cancel.check()?;
                let x = &before.ranges[if split.is_some() { 0 } else { i }];
                if let Some(codec) = jxl.filter(|_| primary) {
                    let (width, height) = old.dimensions(i, split);
                    let row_bytes = (width * 3 * old.bits_per_sample[0]).div_ceil(8);
                    let start = x.offset + split.unwrap_or(0) * i as u64 * row_bytes;
                    let limit = if reconstruct {
                        jpeg::output_limit(x.byte_count as usize) as u64
                    } else {
                        4 * height * row_bytes + 1024 * 1024
                    };
                    if y.byte_count > limit.min(1024 * 1024 * 1024) {
                        return Err(invalid("encoded segment exceeds size bound"));
                    }
                    let data = read_at(&mut b, y.offset, y.byte_count, cancel)?;
                    let decoded = codec.decode_dng_segment(
                        &data,
                        width as u32,
                        height as u32,
                        old.bits_per_sample[0] as u8,
                        matches!(order, ByteOrder::Little),
                        threads,
                        cancel,
                        reconstruct,
                    )?;
                    let original = read_at(
                        &mut a,
                        start,
                        if raw.compression == 1 {
                            height * row_bytes
                        } else {
                            x.byte_count
                        },
                        cancel,
                    )?;
                    if let Some(digest) = &mut dst_digest {
                        digest.push(&data);
                        if reconstruct {
                            src_digest.push(&original);
                        }
                    }
                    let equal = if reconstruct {
                        let recovered =
                            codec.reconstruct_jpeg(&data, original.len() + 1, threads, cancel)?;
                        if recovered != original {
                            return Err(invalid(format!(
                                "JPEG reconstruction mismatch in segment {i}"
                            )));
                        }
                        true
                    } else if raw.compression == 7 {
                        decoded
                            == ljpeg::decode(
                                &original,
                                width * height * 3,
                                raw.bits_per_sample[0] as u8,
                                order,
                                cancel,
                            )?
                    } else if old.bits_per_sample[0] == 12 {
                        // Independent inverse: repack two right-aligned code values
                        // into a 24-bit MSB-first TIFF group before comparison.
                        decoded.len() / 4 == original.len() / 3
                            && decoded
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .zip(original.as_chunks::<3>().0)
                                .all(|(pair, packed)| {
                                    let a = order.u16(pair) as u32;
                                    let b = order.u16(&pair[2..]) as u32;
                                    a < 4096
                                        && b < 4096
                                        && ((a << 12) | b).to_be_bytes()[1..] == *packed
                                })
                    } else {
                        decoded == original
                    };
                    if !equal {
                        return Err(invalid(format!("RAW sample mismatch in segment {i}")));
                    }
                    strips += 1;
                    encoded_bytes += y.byte_count;
                } else {
                    if x.byte_count != y.byte_count {
                        return Err(invalid("copied strip size differs"));
                    }
                    for pos in (0..x.byte_count).step_by(1024 * 1024) {
                        let len = (x.byte_count - pos).min(1024 * 1024);
                        if read_at(&mut a, x.offset + pos, len, cancel)?
                            != read_at(&mut b, y.offset + pos, len, cancel)?
                        {
                            return Err(invalid("copied strip payload differs"));
                        }
                    }
                }
            }
        }
        cancel.check()?;
        if jxl.is_some() && strips == 0 {
            return Err(invalid("no RAW samples verified"));
        }
        if let Some(digest) = dst_digest {
            jpeg::verify_digest(&mut b, &after, digest, cancel)?;
        }
        let fidelity = if reconstruct {
            jpeg::verify_digest(&mut a, doc, src_digest, cancel)?;
            "original lossy JPEG segments recovered byte-for-byte (direct RGB decoding may differ)"
        } else {
            "all LinearRaw RGB samples equal"
        };
        let kind = raw.storage().unwrap().kind;
        Ok(format!(
            "{} IFDs, metadata and auxiliary payloads preserved, {strips} libjxl 52546 {kind} decoded, {fidelity} ({} source RAW bytes, {encoded_bytes} JXL bytes)",
            doc.ifds.len(),
            raw.storage().unwrap().total_bytes
        ))
    })();
    result.map_err(|e| match e.kind() {
        ErrorKind::Cancelled => e,
        _ => Error::coded(ErrorKind::VerificationFailed, e.to_string()),
    })
}

fn target(doc: &DngInspection, value: Option<u64>) -> Result<Option<usize>> {
    value
        .filter(|v| *v != 0)
        .map(|offset| {
            doc.ifds
                .iter()
                .position(|d| d.offset == offset)
                .ok_or_else(|| invalid("unresolved IFD pointer"))
        })
        .transpose()
}
