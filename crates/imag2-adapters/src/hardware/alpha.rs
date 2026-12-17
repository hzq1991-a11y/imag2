//! Private, canonical two-item HEIC with straight alpha in a full-range Y plane.
//! The primary and auxiliary have independent HEVC configurations and extents.
use super::{ImageCodec, Layout, bmff, heic, hevc, stream};
use heic::{atom, child, take_box};
use imag2_core::{CancellationToken, Error, ErrorKind, ImageInfo, Result, SchedulerConfig};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

const NAME: &[u8] = b"imag2 alpha\0";
const AUX_TYPE: &[u8] = b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0";
const LIMITED: &[u8] = b"nclx\0\x01\0\x0d\0\x01\0";
const FULL: &[u8] = b"nclx\0\x01\0\x0d\0\x01\x80";

fn bad() -> Error {
    Error::coded(
        ErrorKind::SourceUnreadable,
        "invalid canonical HEIC alpha layout or HEVC image",
    )
}
fn budget() -> Error {
    Error::coded(
        ErrorKind::BudgetExceeded,
        "HEIC alpha exceeds byte, prefix, pixel or memory budget",
    )
}
fn word(data: &[u8]) -> Result<u32> {
    Ok(u32::from_be_bytes(data.try_into().map_err(|_| bad())?))
}

pub(super) fn tagged(bytes: &[u8]) -> bool {
    // Conservatively recognize the private marker even if preceding box sizes
    // were damaged. A recognized private file must never reach a generic parser.
    bytes.windows(NAME.len()).any(|w| w == NAME)
}

fn payloads_valid(payloads: &bmff::Payloads) -> Result<()> {
    bmff::validate(
        payloads.exif.as_deref(),
        payloads.xmp.as_deref(),
        payloads.icc.as_deref(),
    )
}

/// Build the complete prefix through attachments, before either image extent.
fn header(
    configs: [&[u8]; 2],
    (w, h): (u32, u32),
    depth: u8,
    lengths: [u32; 2],
    payloads: &bmff::Payloads,
) -> Result<Vec<u8>> {
    payloads_valid(payloads)?;
    if configs.iter().any(|c| c.len() > heic::MAX_CONFIG) {
        return Err(budget());
    }
    let brand = if depth == 8 { b"heic" } else { b"heix" };
    let mut out = atom(b"ftyp", &[brand, &[0; 4], brand, b"mif1"]);
    let handler = atom(b"hdlr", &[&[0; 8], b"pict", &[0; 12], NAME]);
    let primary = atom(b"pitm", &[&[0, 0, 0, 0, 0, 1]]);
    let mut items = vec![0, 0, 0, 0, 0, 2];
    for id in [1, 2] {
        items.extend(atom(
            b"infe",
            &[&[2, 0, 0, u8::from(id == 2), 0, id, 0, 0], b"hvc1\0"],
        ));
    }
    let mut locations = vec![0, 0, 0, 0, 0x44, 0, 0, 2];
    for (id, length) in [1, 2].into_iter().zip(lengths) {
        locations.extend_from_slice(&[0, id, 0, 0, 0, 1]);
        locations.extend_from_slice(&[0; 4]);
        locations.extend_from_slice(&length.to_be_bytes());
    }
    let mut refs = vec![0; 4];
    refs.extend(atom(b"auxl", &[&[0, 2, 0, 1, 0, 1]]));
    let mut attachments = Vec::new();
    for (data, kind) in [
        (payloads.exif.as_deref(), b"Exif"),
        (payloads.xmp.as_deref(), b"mime"),
    ] {
        let Some(data) = data else { continue };
        items[5] += 1;
        let id = items[5];
        let mime: &[u8] = if kind == b"mime" {
            b"application/rdf+xml\0\0"
        } else {
            b""
        };
        items.extend(atom(
            b"infe",
            &[&[2, 0, 0, 0, 0, id, 0, 0], kind, &[0], mime],
        ));
        refs.extend(atom(b"cdsc", &[&[0, id, 0, 1, 0, 1]]));
        locations[7] += 1;
        locations.extend_from_slice(&[0, id, 0, 0, 0, 1]);
        locations.extend_from_slice(&(attachments.len() as u32).to_be_bytes());
        let start = attachments.len();
        if kind == b"Exif" {
            attachments.extend_from_slice(&[0; 4]);
        }
        attachments.extend_from_slice(data);
        locations.extend_from_slice(&((attachments.len() - start) as u32).to_be_bytes());
    }
    let spatial = atom(b"ispe", &[&[0; 4], &w.to_be_bytes(), &h.to_be_bytes()]);
    // The encoded auxiliary really is 4:2:0 with three components. Alpha is Y.
    let pixels = atom(b"pixi", &[&[0, 0, 0, 0, 3, depth, depth, depth]]);
    let mut props = Vec::new();
    for (index, config) in configs.into_iter().enumerate() {
        props.extend_from_slice(&spatial);
        props.extend_from_slice(&pixels);
        props.extend(atom(b"hvcC", &[config]));
        if index == 1 {
            props.extend(atom(b"auxC", &[&[0; 4], AUX_TYPE]));
        }
        props.extend(atom(b"colr", &[if index == 0 { LIMITED } else { FULL }]));
    }
    let mut map = vec![0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 4, 1, 2, 0x83, 4];
    if let Some(icc) = &payloads.icc {
        props.extend(atom(b"colr", &[b"prof", icc]));
        map[10] = 5;
        map.push(10); // ICC is associated with primary item 1 only.
    }
    map.extend_from_slice(&[0, 2, 5, 5, 6, 0x87, 0x88, 9]);
    let iprp = atom(
        b"iprp",
        &[&atom(b"ipco", &[&props]), &atom(b"ipma", &[&map])],
    );
    let patch = out.len() + 12 + handler.len() + primary.len() + 8 + 14;
    out.extend(atom(
        b"meta",
        &[
            &[0; 4],
            &handler,
            &primary,
            &atom(b"iloc", &[&locations]),
            &atom(b"iinf", &[&items]),
            &atom(b"iref", &[&refs]),
            &iprp,
        ],
    ));
    let mdat_len = 8u64 + attachments.len() as u64 + u64::from(lengths[0]) + u64::from(lengths[1]);
    if out.len() as u64 + mdat_len > heic::MAX_BYTES
        || out.len() + 8 + attachments.len() > bmff::MAX_PREFIX
    {
        return Err(budget());
    }
    out.extend_from_slice(&(mdat_len as u32).to_be_bytes());
    out.extend_from_slice(b"mdat");
    let base = out.len();
    for index in 0..usize::from(locations[7]) {
        let pos = patch + index * 14;
        let rel = match index {
            0 => attachments.len(),
            1 => attachments.len() + lengths[0] as usize,
            _ => word(&out[pos..pos + 4])? as usize,
        };
        out[pos..pos + 4].copy_from_slice(&((base + rel) as u32).to_be_bytes());
    }
    out.extend(attachments);
    Ok(out)
}

pub(super) fn write(
    primary: &Path,
    alpha_raw: &[u8],
    size: (u32, u32),
    depth: u8,
    output: &Path,
    payloads: &bmff::Payloads,
    cancel: &CancellationToken,
) -> Result<()> {
    cancel.check()?;
    heic::dimensions(size, depth, u64::MAX)?;
    payloads_valid(payloads)?;
    if alpha_raw.len() as u64 > heic::MAX_BYTES {
        return Err(budget());
    }
    let mut src = File::open(primary).map_err(crate::source_error)?;
    let total = src.metadata()?.len();
    if total > heic::MAX_BYTES {
        return Err(budget());
    }
    let mut bytes = vec![0; (total as usize).min(heic::MAX_HEADER)];
    src.read_exact(&mut bytes).map_err(crate::source_error)?;
    let parsed = heic::parse(&bytes, total, u64::MAX, &mut src)?;
    let plain = heic::header(ImageCodec::Hevc, parsed.config, size, depth, parsed.idr.1);
    if parsed.layout.third_party
        || parsed.layout.info.has_alpha
        || (parsed.layout.info.width, parsed.layout.info.height) != size
        || parsed.layout.info.bits_per_channel != depth
        || parsed.layout.payloads != bmff::Payloads::default()
        || plain.len() != parsed.idr.0 as usize
        || !bytes.starts_with(&plain)
        || u64::from(parsed.idr.0) + u64::from(parsed.idr.1) != total
    {
        return Err(bad());
    }
    let (config, parts) = stream::annex_b_alpha(alpha_raw, size, depth)?;
    let alpha_len = parts.iter().try_fold(0u32, |sum, nal| {
        sum.checked_add(u32::try_from(nal.len()).map_err(|_| budget())?)
            .and_then(|n| n.checked_add(4))
            .ok_or_else(budget)
    })?;
    let prefix = header(
        [parsed.config, &config],
        size,
        depth,
        [parsed.idr.1, alpha_len],
        payloads,
    )?;
    cancel.check()?;
    let mut out = File::create_new(output)?;
    out.write_all(&prefix)?;
    heic::transfer_idr(&mut src, parsed.idr, &mut out, cancel)?;
    for nal in parts {
        cancel.check()?;
        out.write_all(&(nal.len() as u32).to_be_bytes())?;
        for block in nal.chunks(64 * 1024) {
            cancel.check()?;
            out.write_all(block)?;
        }
    }
    if src.metadata()?.len() != total {
        return Err(Error::coded(
            ErrorKind::SourceChanged,
            "primary HEIC changed during alpha mux",
        ));
    }
    out.flush()?;
    cancel.check()
}

fn memory_check(limits: &SchedulerConfig, prefix: usize, size: (u32, u32)) -> Result<()> {
    // Account for live prefix, canonical reconstruction, copied attachments,
    // validation scratch and both decoded images, independent of compressed size.
    let required = (prefix as u64)
        .saturating_mul(8)
        .saturating_add(u64::from(size.0) * u64::from(size.1) * 16)
        .saturating_add(256 * 1024);
    if required > limits.memory_budget_mb.saturating_mul(1 << 20) {
        return Err(budget());
    }
    Ok(())
}

pub(super) fn inspect(path: &Path, limits: &SchedulerConfig) -> Result<Option<Layout>> {
    limits.validate()?;
    let mut file = File::open(path).map_err(crate::source_error)?;
    let total = file.metadata()?.len();
    // The writer's marker occurs before byte 128, regardless of attachments.
    let mut bytes = vec![0; total.min(128) as usize];
    file.read_exact(&mut bytes).map_err(crate::source_error)?;
    if !tagged(&bytes) {
        return Ok(None);
    }
    if total > heic::MAX_BYTES.min(limits.max_input_bytes) {
        return Err(budget());
    }
    let ftyp = word(bytes.get(..4).ok_or_else(bad)?)? as usize;
    let meta_len = word(
        bytes
            .get(ftyp..ftyp.checked_add(4).ok_or_else(bad)?)
            .ok_or_else(bad)?,
    )? as usize;
    let header_end = ftyp
        .checked_add(meta_len)
        .and_then(|n| n.checked_add(8))
        .ok_or_else(bad)?;
    if header_end > bmff::MAX_PREFIX || header_end as u64 > total {
        return Err(budget());
    }
    memory_check(limits, header_end, (0, 0))?;
    if header_end > bytes.len() {
        let start = bytes.len();
        bytes.resize(header_end, 0);
        file.read_exact(&mut bytes[start..])
            .map_err(crate::source_error)?;
    }
    let mut top = bytes.as_slice();
    take_box(&mut top, b"ftyp")?;
    let meta = take_box(&mut top, b"meta")?
        .strip_prefix(&[0; 4])
        .ok_or_else(bad)?;
    let loc = child(meta, b"iloc")?;
    if !matches!(loc.len(), 36 | 50 | 64) {
        return Err(bad());
    }
    let offset = word(&loc[14..18])? as usize;
    if offset < header_end || offset > bmff::MAX_PREFIX || offset as u64 > total {
        return Err(budget());
    }
    memory_check(limits, offset, (0, 0))?;
    if offset > bytes.len() {
        let start = bytes.len();
        bytes.resize(offset, 0);
        file.read_exact(&mut bytes[start..])
            .map_err(crate::source_error)?;
    }
    let layout = parse(&bytes, total, limits, &mut file)?;
    if file.metadata()?.len() != total {
        return Err(Error::coded(
            ErrorKind::SourceChanged,
            "HEIC alpha changed during probe",
        ));
    }
    Ok(Some(layout))
}

/// Validate the exact bytes that will be handed to the decoder. Inspecting the
/// path again would leave a second replacement window between open and decode.
pub(super) fn inspect_bytes(bytes: &[u8], limits: &SchedulerConfig) -> Result<Option<Layout>> {
    limits.validate()?;
    if !tagged(bytes) {
        return Ok(None);
    }
    let total = bytes.len() as u64;
    if total > heic::MAX_BYTES.min(limits.max_input_bytes) {
        return Err(budget());
    }
    let mut file = std::io::Cursor::new(bytes);
    parse(bytes, total, limits, &mut file).map(Some)
}

/// Extract both key frames from one retained, revalidated file view. Never use
/// offsets from the preflight open to submit bytes from a later open.
pub(super) fn extract(
    path: &Path,
    expected: &Layout,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<[Vec<u8>; 2]> {
    cancel.check()?;
    limits.validate()?;
    let mut file = File::open(path).map_err(crate::source_error)?;
    let total = file.metadata()?.len();
    if total != expected.file_len {
        return Err(Error::coded(
            ErrorKind::SourceChanged,
            "HEIC alpha length changed",
        ));
    }
    if total > heic::MAX_BYTES.min(limits.max_input_bytes) {
        return Err(budget());
    }
    // The container, extracted frames, oneVPL's writable bitstream, decoder
    // surfaces, RGB and RGBA buffers may coexist. Reject before allocating.
    let required = total
        .saturating_mul(4)
        .saturating_add(u64::from(expected.info.width) * u64::from(expected.info.height) * 40)
        .saturating_add(160 * (1 << 20));
    if required > limits.memory_budget_mb.saturating_mul(1 << 20) {
        return Err(budget());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(total as usize)
        .map_err(|_| budget())?;
    bytes.resize(total as usize, 0);
    file.read_exact(&mut bytes).map_err(crate::source_error)?;
    if file.read(&mut [0])? != 0 {
        return Err(Error::coded(
            ErrorKind::SourceChanged,
            "HEIC alpha length changed",
        ));
    }
    cancel.check()?;
    let actual = inspect_bytes(&bytes, limits)?.ok_or_else(bad)?;
    if !actual.info.has_alpha || !same_layout(&actual, expected) {
        return Err(Error::coded(
            ErrorKind::SourceChanged,
            "HEIC alpha layout changed after preflight",
        ));
    }
    let mut top = bytes.as_slice();
    take_box(&mut top, b"ftyp")?;
    let meta = take_box(&mut top, b"meta")?
        .strip_prefix(&[0; 4])
        .ok_or_else(bad)?;
    let loc = child(meta, b"iloc")?;
    let mut props = child(child(meta, b"iprp")?, b"ipco")?;
    let mut frames = [Vec::new(), Vec::new()];
    for (i, frame) in frames.iter_mut().enumerate() {
        cancel.check()?;
        take_box(&mut props, b"ispe")?;
        take_box(&mut props, b"pixi")?;
        let config = take_box(&mut props, b"hvcC")?;
        if i == 1 {
            take_box(&mut props, b"auxC")?;
        }
        take_box(&mut props, b"colr")?;
        let start = word(&loc[14 + i * 14..18 + i * 14])? as usize;
        let length = word(&loc[18 + i * 14..22 + i * 14])? as usize;
        let nal = bytes
            .get(start + 4..start.checked_add(length).ok_or_else(bad)?)
            .ok_or_else(bad)?;
        *frame = heic::annex_b_prefix(config)?;
        // annex_b_prefix includes the start code for the following IDR.
        frame.try_reserve_exact(nal.len()).map_err(|_| budget())?;
        frame.extend_from_slice(nal);
    }
    cancel.check()?;
    Ok(frames)
}

/// Compare the retained file view with the layout parsed for preflight.
pub(super) fn same_layout(actual: &Layout, expected: &Layout) -> bool {
    actual.file_len == expected.file_len
        && actual.third_party == expected.third_party
        && actual.matrix == expected.matrix
        && actual.full_range == expected.full_range
        && actual.chroma_position == expected.chroma_position
        && actual.info.width == expected.info.width
        && actual.info.height == expected.info.height
        && actual.info.channels == expected.info.channels
        && actual.info.bits_per_channel == expected.info.bits_per_channel
        && actual.info.frames == expected.info.frames
        && actual.info.format == expected.info.format
        && actual.info.has_alpha == expected.info.has_alpha
        && actual.payloads == expected.payloads
        && actual.transforms == expected.transforms
}

fn parse(
    bytes: &[u8],
    total: u64,
    limits: &SchedulerConfig,
    file: &mut (impl Read + Seek),
) -> Result<Layout> {
    let mut top = bytes;
    let brand = take_box(&mut top, b"ftyp")?;
    let depth = match brand.get(..4) {
        Some(b"heic") => 8,
        Some(b"heix") => 10,
        _ => return Err(bad()),
    };
    let meta = take_box(&mut top, b"meta")?
        .strip_prefix(&[0; 4])
        .ok_or_else(bad)?;
    let mut props = child(child(meta, b"iprp")?, b"ipco")?;
    let spatial = take_box(&mut props, b"ispe")?;
    let size = (
        word(spatial.get(4..8).ok_or_else(bad)?)?,
        word(spatial.get(8..12).ok_or_else(bad)?)?,
    );
    heic::dimensions(size, depth, limits.max_pixels)?;
    take_box(&mut props, b"pixi")?;
    let primary_config = take_box(&mut props, b"hvcC")?;
    take_box(&mut props, b"colr")?;
    take_box(&mut props, b"ispe")?;
    take_box(&mut props, b"pixi")?;
    let alpha_config = take_box(&mut props, b"hvcC")?;
    take_box(&mut props, b"auxC")?;
    take_box(&mut props, b"colr")?;
    if primary_config.len().max(alpha_config.len()) > heic::MAX_CONFIG {
        return Err(budget());
    }
    hevc::validate(primary_config, size, depth)?;
    hevc::validate_alpha(alpha_config, size, depth)?;
    let icc = if props.is_empty() {
        None
    } else {
        Some(
            take_box(&mut props, b"colr")?
                .strip_prefix(b"prof")
                .ok_or_else(bad)?,
        )
    };
    let loc = child(meta, b"iloc")?;
    if !matches!(loc.len(), 36 | 50 | 64) {
        return Err(bad());
    }
    let extents = [
        (word(&loc[14..18])?, word(&loc[18..22])?),
        (word(&loc[28..32])?, word(&loc[32..36])?),
    ];
    let prefix_len = extents[0].0 as usize;
    if prefix_len > bytes.len()
        || prefix_len > bmff::MAX_PREFIX
        || u64::from(extents[0].0) + u64::from(extents[0].1) != u64::from(extents[1].0)
        || u64::from(extents[1].0) + u64::from(extents[1].1) != total
    {
        return Err(bad());
    }
    memory_check(limits, prefix_len, size)?;
    let mut items = child(meta, b"iinf")?.get(6..).ok_or_else(bad)?;
    take_box(&mut items, b"infe")?;
    take_box(&mut items, b"infe")?;
    let (mut exif, mut xmp) = (None, None);
    for entry in loc[36..].as_chunks::<14>().0 {
        let item = take_box(&mut items, b"infe")?;
        let start = word(&entry[6..10])? as usize;
        let end = start
            .checked_add(word(&entry[10..14])? as usize)
            .ok_or_else(bad)?;
        let data = bytes.get(start..end).ok_or_else(bad)?;
        match item.get(8..12) {
            Some(b"Exif") if exif.is_none() => {
                exif = Some(data.strip_prefix(&[0; 4]).ok_or_else(bad)?)
            }
            Some(b"mime") if xmp.is_none() => xmp = Some(data),
            _ => return Err(bad()),
        }
    }
    bmff::validate(exif, xmp, icc)?;
    let payloads = bmff::Payloads {
        exif: exif.map(<[u8]>::to_vec),
        xmp: xmp.map(<[u8]>::to_vec),
        icc: icc.map(<[u8]>::to_vec),
    };
    let expected = header(
        [primary_config, alpha_config],
        size,
        depth,
        [extents[0].1, extents[1].1],
        &payloads,
    )?;
    if expected.as_slice() != &bytes[..prefix_len] {
        return Err(bad());
    }
    // Validate both actual NAL payloads, not just their declarations or hvcC.
    for (start, length) in extents {
        let idr = heic::find_idr(file, start, length, false)?;
        if idr != (start, length) {
            return Err(bad());
        }
        heic::transfer_idr(file, idr, std::io::sink(), &CancellationToken::default())?;
    }
    file.seek(SeekFrom::Start(total))?;
    if file.read(&mut [0])? != 0 {
        return Err(bad());
    }
    Ok(Layout {
        payloads,
        transforms: Default::default(),
        third_party: false,
        file_len: total,
        info: ImageInfo {
            width: size.0,
            height: size.1,
            channels: 4,
            bits_per_channel: depth,
            frames: 1,
            format: "heic".into(),
            has_alpha: true,
        },
        matrix: 1,
        full_range: false,
        chroma_position: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Cursor};

    const SIZE: (u32, u32) = (512, 320);
    const ICC: &[u8] = include_bytes!("../../tests/fixtures/icc/sRGB.icc");
    const XMP: &[u8] = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about=""/></rdf:RDF></x:xmpmeta>"#;

    fn fixtures(depth: u8) -> (&'static [u8], &'static [u8]) {
        match depth {
            8 => (
                include_bytes!("alpha-primary-8.heic"),
                include_bytes!("alpha-plane-8.hevc"),
            ),
            10 => (
                include_bytes!("alpha-primary-10.heic"),
                include_bytes!("alpha-plane-10.hevc"),
            ),
            _ => unreachable!(),
        }
    }

    fn exif() -> Vec<u8> {
        // TIFF with a single, normalized Orientation=1 entry.
        let mut bytes =
            b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x01\0\0\0\0\0\0\0".to_vec();
        bytes.shrink_to_fit();
        bytes
    }

    fn all_payloads() -> bmff::Payloads {
        bmff::Payloads {
            exif: Some(exif()),
            xmp: Some(XMP.to_vec()),
            icc: Some(ICC.to_vec()),
        }
    }

    fn sample(depth: u8, payloads: &bmff::Payloads) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("primary.heic");
        let output = dir.path().join("alpha.heic");
        let (primary, raw) = fixtures(depth);
        fs::write(&input, primary).unwrap();
        write(
            &input,
            raw,
            SIZE,
            depth,
            &output,
            payloads,
            &CancellationToken::default(),
        )
        .unwrap();
        fs::read(output).unwrap()
    }

    fn read_sample(bytes: &[u8], limits: &SchedulerConfig) -> Result<Option<Layout>> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alpha.heic");
        fs::write(&path, bytes).unwrap();
        inspect(&path, limits)
    }

    fn at(bytes: &[u8], tag: &[u8]) -> usize {
        bytes.windows(tag.len()).position(|w| w == tag).unwrap()
    }

    #[test]
    fn extracted_frames_keep_independent_configs_and_reject_changed_or_overbudget_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alpha.heic");
        let limits = SchedulerConfig::default();
        let cancel = CancellationToken::default();
        for depth in [8, 10] {
            let bytes = sample(depth, &all_payloads());
            fs::write(&path, &bytes).unwrap();
            let layout = inspect(&path, &limits).unwrap().unwrap();
            let [primary, auxiliary] = extract(&path, &layout, &limits, &cancel).unwrap();
            stream::annex_b_alpha(&auxiliary, SIZE, depth).unwrap();
            assert!(stream::annex_b_alpha(&primary, SIZE, depth).is_err());
            let low = SchedulerConfig {
                memory_budget_mb: 1,
                ..limits.clone()
            };
            assert_eq!(
                extract(&path, &layout, &low, &cancel).unwrap_err().kind(),
                ErrorKind::BudgetExceeded
            );
            let cancelled = CancellationToken::default();
            cancelled.cancel();
            assert_eq!(
                extract(&path, &layout, &limits, &cancelled)
                    .unwrap_err()
                    .kind(),
                ErrorKind::Cancelled
            );
            let mut changed = bytes.clone();
            let icc = at(&changed, b"prof") + 4;
            changed[icc + 80] ^= 1; // valid ICC byte, different retained metadata, same file length
            fs::write(&path, changed).unwrap();
            assert_eq!(
                extract(&path, &layout, &limits, &cancel)
                    .unwrap_err()
                    .kind(),
                ErrorKind::SourceChanged
            );
            let mut broken = bytes.clone();
            let aux = at(&broken, b"auxl") + 4;
            broken[aux..aux + 6].copy_from_slice(&[0, 1, 0, 1, 0, 2]);
            fs::write(&path, broken).unwrap();
            assert!(extract(&path, &layout, &limits, &cancel).is_err());
        }
    }

    #[test]
    fn direct_buffer_validation_matches_preflight_and_detects_replacement() {
        let limits = SchedulerConfig::default();
        let first = sample(8, &all_payloads());
        let second = sample(8, &bmff::Payloads::default());
        let a = inspect_bytes(&first, &limits).unwrap().unwrap();
        let b = inspect_bytes(&second, &limits).unwrap().unwrap();
        assert!(same_layout(&a, &a));
        assert!(!same_layout(&a, &b));
        let aux = at(&first, b"auxl") + 4;
        let mut damaged = first.clone();
        damaged[aux..aux + 6].copy_from_slice(&[0, 1, 0, 1, 0, 2]);
        assert!(inspect_bytes(&damaged, &limits).is_err());
    }

    #[test]
    fn real_main_and_main10_roundtrip_all_attachment_combinations() {
        for depth in [8, 10] {
            for mask in 0..8 {
                let payloads = bmff::Payloads {
                    exif: (mask & 1 != 0).then(exif),
                    xmp: (mask & 2 != 0).then(|| XMP.to_vec()),
                    icc: (mask & 4 != 0).then(|| ICC.to_vec()),
                };
                let bytes = sample(depth, &payloads);
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("roundtrip.heic");
                fs::write(&path, &bytes).unwrap();
                let limits = SchedulerConfig::default();
                let layout = heic::inspect(&path, &limits).unwrap();
                assert_eq!(layout.payloads, payloads);
                assert_eq!(
                    bmff::read(ImageCodec::Hevc, &path, &limits).unwrap(),
                    payloads
                );
                assert_eq!((layout.info.width, layout.info.height), SIZE);
                assert_eq!(
                    (layout.info.bits_per_channel, layout.info.channels),
                    (depth, 4)
                );
                assert!(layout.info.has_alpha);
                assert!(!layout.third_party && !layout.full_range);
                assert_eq!(layout.matrix, 1);
                assert!(stream::extract(ImageCodec::Hevc, &path, &layout).is_err());
                assert!(
                    heic::parse(
                        &bytes,
                        bytes.len() as u64,
                        u64::MAX,
                        &mut Cursor::new(&bytes)
                    )
                    .is_err()
                );
                // The writer keeps each encoded IDR byte-for-byte.
                let loc = at(&bytes, b"iloc") + 4;
                let primary_start = word(&bytes[loc + 14..loc + 18]).unwrap() as usize;
                let alpha_start = word(&bytes[loc + 28..loc + 32]).unwrap() as usize;
                let primary = fixtures(depth).0;
                let mut primary_top = primary;
                take_box(&mut primary_top, b"ftyp").unwrap();
                take_box(&mut primary_top, b"meta").unwrap();
                assert_eq!(
                    &bytes[primary_start..alpha_start],
                    take_box(&mut primary_top, b"mdat").unwrap()
                );
                let (_, nals) = stream::annex_b_alpha(fixtures(depth).1, SIZE, depth).unwrap();
                assert_eq!(&bytes[alpha_start + 4..], nals[0]);
            }
        }
    }

    #[test]
    fn mutations_reject_references_properties_extents_ranges_and_both_idrs() {
        for depth in [8, 10] {
            let good = sample(depth, &all_payloads());
            let loc = at(&good, b"iloc") + 4;
            let map = at(&good, b"ipma") + 4;
            let aux = at(&good, b"auxl") + 4;
            let aux_type = at(&good, AUX_TYPE);
            let colors: Vec<_> = good
                .windows(4)
                .enumerate()
                .filter_map(|(i, w)| (w == b"nclx").then_some(i))
                .collect();
            let spatial: Vec<_> = good
                .windows(4)
                .enumerate()
                .filter_map(|(i, w)| (w == b"ispe").then_some(i))
                .collect();
            let pixels: Vec<_> = good
                .windows(4)
                .enumerate()
                .filter_map(|(i, w)| (w == b"pixi").then_some(i))
                .collect();
            let primary = word(&good[loc + 14..loc + 18]).unwrap() as usize;
            let alpha = word(&good[loc + 28..loc + 32]).unwrap() as usize;
            let reject = |bytes: &[u8]| {
                assert!(tagged(bytes));
                assert!(read_sample(bytes, &SchedulerConfig::default()).is_err());
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("bad.heic");
                fs::write(&path, bytes).unwrap();
                assert!(heic::inspect(&path, &SchedulerConfig::default()).is_err());
            };
            // Reference reversal, self-reference, unknown type/prem, wrong URN,
            // full-range conflicts, mismatched auxiliary size/depth, ICC on alpha.
            for (pos, value) in [
                (aux + 1, 1),
                (aux + 5, 2),
                (aux - 4, b'p'),
                (aux_type, b'x'),
                (colors[0] + 10, 128),
                (colors[1] + 10, 0),
                (spatial[1] + 15, 2),
                (pixels[1] + 9, 18 - depth),
                (map + 23, 10),
                (map + 15, 9),
                (primary + 5, 2),
                (alpha + 5, 2),
                (primary + 6, 0),
                (alpha + 6, 0),
            ] {
                let mut bad = good.clone();
                assert_ne!(bad[pos], value, "mutation at {pos}");
                bad[pos] = value;
                reject(&bad);
            }
            let mut reversed = good.clone();
            reversed[aux..aux + 6].copy_from_slice(&[0, 1, 0, 1, 0, 2]);
            reject(&reversed);
            let mut prem = good.clone();
            prem[aux - 4..aux].copy_from_slice(b"prem");
            reject(&prem);
            let mut multiple_aux = good.clone();
            let cdsc = at(&good, b"cdsc");
            multiple_aux[cdsc..cdsc + 4].copy_from_slice(b"auxl");
            reject(&multiple_aux);
            let mut cycle = multiple_aux;
            cycle[cdsc + 4..cdsc + 10].copy_from_slice(&[0, 1, 0, 1, 0, 2]);
            reject(&cycle);
            let mut overlap = good.clone();
            overlap[loc + 28..loc + 32].copy_from_slice(&(primary as u32).to_be_bytes());
            reject(&overlap);
            let mut attachment_overlap = good.clone();
            attachment_overlap[loc + 42..loc + 46].copy_from_slice(&(primary as u32).to_be_bytes());
            reject(&attachment_overlap);
            let mut truncated = good.clone();
            truncated.pop();
            reject(&truncated);
            let mut trailing = good.clone();
            trailing.push(0);
            reject(&trailing);
            // Both IDRs undergo emulation-prevention validation to their end.
            for pos in [alpha - 1, good.len() - 1] {
                let mut damaged = good.clone();
                damaged[pos] = 0;
                reject(&damaged);
            }
        }
    }

    #[test]
    fn full_range_vui_is_required_without_relaxing_primary_validation() {
        for depth in [8, 10] {
            let (primary, raw) = fixtures(depth);
            let (alpha_config, _) = stream::annex_b_alpha(raw, SIZE, depth).unwrap();
            assert!(hevc::validate(&alpha_config, SIZE, depth).is_err());
            let mut cursor = Cursor::new(primary);
            let parsed = heic::parse(primary, primary.len() as u64, u64::MAX, &mut cursor).unwrap();
            assert!(hevc::validate_alpha(parsed.config, SIZE, depth).is_err());
            assert!(hevc::validate_alpha(&alpha_config, (514, 320), depth).is_err());
            assert!(hevc::validate_alpha(&alpha_config, SIZE, 18 - depth).is_err());
            let mut bytes = sample(depth, &Default::default());
            let tags: Vec<_> = bytes
                .windows(4)
                .enumerate()
                .filter_map(|(i, w)| (w == b"hvcC").then_some(i))
                .collect();
            // Rebuild a fully canonical prefix with a limited-range auxiliary:
            // container range remains full, so only actual SPS validation catches it.
            let loc = at(&bytes, b"iloc") + 4;
            let first = word(&bytes[loc + 14..loc + 18]).unwrap() as usize;
            let lengths = [
                word(&bytes[loc + 18..loc + 22]).unwrap(),
                word(&bytes[loc + 32..loc + 36]).unwrap(),
            ];
            let config_len = word(&bytes[tags[0] - 4..tags[0]]).unwrap() as usize - 8;
            let config = &bytes[tags[0] + 4..tags[0] + 4 + config_len];
            let mut wrong =
                header([config, config], SIZE, depth, lengths, &Default::default()).unwrap();
            wrong.extend_from_slice(&bytes[first..]);
            assert!(read_sample(&wrong, &Default::default()).is_err());
            bytes.clear();
        }
    }

    #[test]
    fn budgets_untagged_detection_and_no_overwrite() {
        assert!(
            read_sample(fixtures(8).0, &Default::default())
                .unwrap()
                .is_none()
        );
        let good = sample(8, &all_payloads());
        let mut limits = SchedulerConfig {
            max_pixels: 1,
            ..Default::default()
        };
        assert_eq!(
            read_sample(&good, &limits).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
        limits = SchedulerConfig {
            max_input_bytes: 1,
            ..Default::default()
        };
        assert_eq!(
            read_sample(&good, &limits).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
        limits = SchedulerConfig {
            memory_budget_mb: 1,
            ..Default::default()
        };
        assert_eq!(
            read_sample(&good, &limits).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
        let mut huge_prefix = good.clone();
        let meta = at(&good, b"meta") - 4;
        huge_prefix[meta..meta + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(
            read_sample(&huge_prefix, &Default::default())
                .unwrap_err()
                .kind(),
            ErrorKind::BudgetExceeded
        );
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("primary.heic");
        let output = dir.path().join("existing.heic");
        fs::write(&input, fixtures(8).0).unwrap();
        fs::write(&output, b"preserve this file").unwrap();
        assert!(
            write(
                &input,
                fixtures(8).1,
                SIZE,
                8,
                &output,
                &Default::default(),
                &CancellationToken::default()
            )
            .is_err()
        );
        assert_eq!(fs::read(&output).unwrap(), b"preserve this file");
        let limits = SchedulerConfig::default();
        let plain_layout = heic::inspect(&input, &limits).unwrap();
        let limited_raw = stream::extract(ImageCodec::Hevc, &input, &plain_layout).unwrap();
        let invalid_output = dir.path().join("invalid.heic");
        assert!(
            write(
                &input,
                &limited_raw,
                SIZE,
                8,
                &invalid_output,
                &Default::default(),
                &CancellationToken::default()
            )
            .is_err()
        );
        assert!(!invalid_output.exists());
        let canceled = CancellationToken::default();
        canceled.cancel();
        assert!(
            write(
                &input,
                fixtures(8).1,
                SIZE,
                8,
                &invalid_output,
                &Default::default(),
                &canceled
            )
            .is_err()
        );
        assert!(!invalid_output.exists());
    }
}
