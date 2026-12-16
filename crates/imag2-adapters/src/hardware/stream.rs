//! One still picture between a native SDK and the bounded HEIF profile.
//! Keep the original compressed frame in place, including for extraction.
use super::{ImageCodec, Layout, avif, heic, hevc, sequence};
use imag2_core::{Error, ErrorKind, Result};
use std::{
    fs::File,
    io::{Cursor, Read, Write},
    path::Path,
};

const TD: &[u8] = &[0x12, 0];
const START: &[u8] = &[0, 0, 0, 1];

fn unsupported() -> Error {
    Error::coded(
        ErrorKind::UnsupportedFormat,
        "expected a single SDK key frame with matching sequence headers",
    )
}
fn budget() -> Error {
    Error::coded(
        ErrorKind::BudgetExceeded,
        "native AVIF/HEIC stream exceeds memory or 512 MiB file limit",
    )
}
fn changed() -> Error {
    Error::coded(
        ErrorKind::SourceChanged,
        "image layout changed after hardware probe",
    )
}

pub(super) fn extract(format: ImageCodec, path: &Path, layout: &Layout) -> Result<Vec<u8>> {
    if layout.info.has_alpha {
        return Err(unsupported());
    }
    let mut file = File::open(path).map_err(crate::source_error)?;
    let len = file.metadata()?.len();
    if len != layout.file_len {
        return Err(changed());
    }
    if len > heic::MAX_BYTES {
        return Err(budget());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len as usize)
        .map_err(|_| budget())?;
    bytes.resize(len as usize, 0);
    file.read_exact(&mut bytes).map_err(crate::source_error)?;
    if file.read(&mut [0])? != 0 {
        return Err(changed());
    }
    // Parse the actual bytes being submitted to the driver. Never trust offsets
    // from an earlier open of the path. Both formats occupy one final extent.
    let header = if super::bmff::tagged(&bytes) {
        &bytes[..bytes.len().min(super::bmff::MAX_PREFIX)]
    } else {
        &bytes[..bytes.len().min(heic::MAX_HEADER)]
    };
    let mut prefix = Vec::new();
    let (current, start, end) = match format {
        ImageCodec::Av1 => {
            let (current, offset) = avif::parse(header, len, u64::MAX)?;
            if !bytes[offset..].starts_with(TD) {
                prefix.extend_from_slice(TD);
            }
            (current, offset, bytes.len())
        }
        ImageCodec::Hevc => {
            let parsed = heic::parse(header, len, u64::MAX, &mut Cursor::new(&bytes))?;
            prefix = heic::annex_b_prefix(parsed.config)?;
            let start = parsed.idr.0 as usize + 4; // skip the IDR length
            let end = (parsed.idr.0 + parsed.idr.1) as usize;
            (parsed.layout, start, end)
        }
    };
    let matches = |l: &Layout| {
        (
            l.info.width,
            l.info.height,
            l.info.bits_per_channel,
            l.full_range,
            l.matrix,
            l.chroma_position,
        )
    };
    if matches(&current) != matches(layout)
        || current.payloads != layout.payloads
        || current.transforms != layout.transforms
        || current.info.format != layout.info.format
    {
        return Err(changed());
    }
    if prefix.len() > start || start > end || end > bytes.len() {
        return Err(unsupported());
    }
    let length = end - start;
    bytes.copy_within(start..end, prefix.len());
    bytes[..prefix.len()].copy_from_slice(&prefix);
    bytes.truncate(prefix.len() + length);
    Ok(bytes)
}

pub(super) fn mux(
    format: ImageCodec,
    stream: &[u8],
    path: &Path,
    size: (u32, u32),
    depth: u8,
) -> Result<()> {
    if stream.len() as u64 > heic::MAX_BYTES {
        return Err(budget());
    }
    heic::dimensions(size, depth, u64::MAX)?;
    let (config, parts) = match format {
        ImageCodec::Av1 => av1(stream, size, depth)?,
        ImageCodec::Hevc => annex_b(stream, size, depth)?,
    };
    let length: usize = parts.iter().map(|p| p.len()).sum();
    let extent = length as u32 + if format == ImageCodec::Hevc { 4 } else { 0 };
    let mut head = heic::header(format, &config, size, depth, extent);
    if format == ImageCodec::Hevc {
        head.extend_from_slice(&(length as u32).to_be_bytes());
    }
    if head.len() as u64 + (length as u64) > heic::MAX_BYTES {
        return Err(budget());
    }
    let mut out = File::create_new(path)?;
    out.write_all(&head)?;
    for part in parts {
        out.write_all(part)?;
    }
    out.flush()?;
    Ok(())
}

type Item<'a> = (Vec<u8>, Vec<&'a [u8]>);

fn av1(mut data: &[u8], (w, h): (u32, u32), depth: u8) -> Result<Item<'_>> {
    let mut config = None;
    let mut parts = Vec::new();
    let mut reduced = false;
    let mut split = false;
    let mut done = false;
    // Strip temporal delimiters and padding only. A frame is either one
    // OBU_FRAME or one OBU_FRAME_HEADER immediately followed by its tile group.
    for i in 0..16 {
        let Some(&kind) = data.first() else {
            break;
        };
        let (start, end) = avif::obu_range(data, 1, data.len() as u64)?;
        let (obu, rest) = data.split_at(end);
        data = rest;
        let payload = &obu[start..];
        match kind {
            0x12 if i == 0 && payload.is_empty() => continue,
            0x7a => continue,
            0x0a if config.is_none() => {
                config = Some(sequence::validate(payload, w, h, depth, false, 1)?.to_vec());
                reduced = payload[0] & 8 != 0;
            }
            0x1a | 0x32 if config.is_some() && !split && !done && !payload.is_empty() => {
                if kind == 0x1a && payload.len() > 4096 {
                    return Err(unsupported());
                }
                if !reduced && payload[0] & 0xf0 != 0x10 {
                    return Err(unsupported());
                }
                split = kind == 0x1a;
                done = !split;
            }
            0x22 if split && !done && !payload.is_empty() => done = true,
            _ => return Err(unsupported()),
        }
        parts.push(obu);
    }
    if !data.is_empty() || !done {
        return Err(unsupported());
    }
    Ok((config.ok_or_else(unsupported)?, parts))
}

fn annex_b(data: &[u8], size: (u32, u32), depth: u8) -> Result<Item<'_>> {
    annex_b_range(data, size, depth, false)
}

pub(super) fn annex_b_alpha(data: &[u8], size: (u32, u32), depth: u8) -> Result<Item<'_>> {
    annex_b_range(data, size, depth, true)
}

fn annex_b_range(
    mut data: &[u8],
    size: (u32, u32),
    depth: u8,
    full_range: bool,
) -> Result<Item<'_>> {
    let mut sets = [&[][..]; 3];
    let mut count = 0;
    let mut idr = None;
    for i in 0..16 {
        if data.is_empty() {
            break;
        }
        let body = data
            .strip_prefix(START)
            .or_else(|| data.strip_prefix(&START[1..]))
            .ok_or_else(unsupported)?;
        let end = body
            .windows(3)
            .position(|w| w == &START[1..])
            .unwrap_or(body.len());
        let (mut nal, rest) = body.split_at(end);
        data = rest;
        while let Some(n) = nal.strip_suffix(&[0]) {
            nal = n;
        }
        if nal.len() < 3 || nal[1] != 1 {
            return Err(unsupported());
        }
        match nal[0] {
            0x46 if i == 0 => (),        // AUD
            0x4e if idr.is_none() => (), // prefix SEI
            0x50 if idr.is_some() => (), // suffix SEI
            0x40 | 0x42 | 0x44 if nal[0] == 0x40 + 2 * count => {
                sets[count as usize] = nal;
                count += 1;
            }
            0x26 | 0x28
                if count == 3 && idr.is_none() && nal.len() >= 4 && nal[2] & 0xa0 == 0xa0 =>
            {
                idr = Some(nal)
            }
            _ => return Err(unsupported()),
        }
    }
    if !data.is_empty() {
        return Err(unsupported());
    }
    let idr = idr.ok_or_else(unsupported)?;
    let config = if full_range {
        hevc::config_alpha(sets, size, depth)?
    } else {
        hevc::config(sets, size, depth)?
    };
    heic::check_payload(&idr[2..])?;
    Ok((config, vec![idr]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ImageCodec::{Av1, Hevc};
    use std::fs;

    const SIZE: (u32, u32) = (256, 256);
    const HEIC: &[u8] = include_bytes!("red-blue.heic");
    const PILLOW: &[u8] = include_bytes!("pillow.avif");

    fn fixture(codec: ImageCodec, data: &[u8]) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("fixture");
        fs::write(&input, data).unwrap();
        let layout = codec.inspect(&input, &Default::default()).unwrap();
        extract(codec, &input, &layout).unwrap()
    }

    #[test]
    fn sdk_round_trip_preserves_compressed_frames_and_parameter_sets() {
        for (codec, depth, data) in [
            (Av1, 8, avif::SAMPLE),
            (Av1, 10, avif::SAMPLE_10),
            (Hevc, 8, HEIC),
            (Hevc, 10, include_bytes!("red-blue-10.heic")),
        ] {
            let stream = fixture(codec, data);
            let mut decorated = Vec::new();
            match codec {
                Av1 => {
                    assert!(stream.starts_with(&[0x12, 0, 0x0a]));
                    decorated.extend_from_slice(&stream);
                    decorated.extend_from_slice(&[0x7a, 2, 0, 0]);
                }
                Hevc => {
                    assert!(stream.starts_with(&[0, 0, 0, 1, 0x40, 1]));
                    decorated.extend_from_slice(&[0, 0, 1, 0x46, 1, 0x10, 0, 0, 1, 0x4e, 1, 0x80]);
                    decorated.extend_from_slice(&stream);
                    decorated.extend_from_slice(&[0, 0, 1, 0x50, 1, 0x80]);
                }
            }
            let dir = tempfile::tempdir().unwrap();
            let output = dir.path().join("staged");
            assert!(mux(codec, &decorated, &output, SIZE, 18 - depth).is_err());
            assert!(mux(codec, &decorated, &output, (258, 256), depth).is_err());
            assert!(!output.exists());
            mux(codec, &decorated, &output, SIZE, depth).unwrap();
            assert!(mux(codec, &decorated, &output, SIZE, depth).is_err());
            let result = fs::read(&output).unwrap();
            if codec == Hevc {
                assert_eq!(result, data);
            }
            assert_eq!(fixture(codec, &result), stream);
        }
    }

    #[test]
    fn extract_rechecks_bounds_and_color_even_when_length_is_unchanged() {
        assert!(fixture(Av1, PILLOW).starts_with(&[0x12, 0, 0x0a]));
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.avif");
        fs::write(&input, avif::SAMPLE).unwrap();
        let layout = Av1.inspect(&input, &Default::default()).unwrap();
        for changed in [PILLOW, avif::SAMPLE_10] {
            fs::write(&input, changed).unwrap();
            assert_eq!(
                extract(Av1, &input, &layout).unwrap_err().kind(),
                ErrorKind::SourceChanged
            );
        }
        let mut damaged = avif::SAMPLE.to_vec();
        let offset = damaged.windows(4).position(|w| w == b"av1C").unwrap();
        damaged[offset + 5] ^= 1;
        fs::write(&input, damaged).unwrap();
        assert!(extract(Av1, &input, &layout).is_err());
    }

    #[test]
    fn reject_bad_headers_truncated_obus_extra_pictures_and_illegal_escapes() {
        let obu = fixture(Av1, avif::SAMPLE);
        for end in 0..obu.len() {
            assert!(av1(&obu[..end], SIZE, 8).is_err());
        }
        assert!(av1(&obu[2..], SIZE, 8).is_ok());
        for extra in [
            TD,
            &[0x32, 1, 0x10],
            &[0x7a, 0x80],
            &[0x7a, 0xff, 0xff, 0xff, 0x7f],
        ] {
            assert!(av1(&[&obu[..], extra].concat(), SIZE, 8).is_err());
        }
        let nal = fixture(Hevc, HEIC);
        let idr = nal.windows(4).rposition(|w| w == START).unwrap();
        for end in 0..idr + 8 {
            assert!(annex_b(&nal[..end], SIZE, 8).is_err());
        }
        for extra in [
            &nal[idr..],
            &[0, 0, 1],
            &[0, 0, 2],
            &[0, 0, 3],
            &[0, 0, 3, 4],
        ] {
            assert!(annex_b(&[&nal[..], extra].concat(), SIZE, 8).is_err());
        }
    }
}
