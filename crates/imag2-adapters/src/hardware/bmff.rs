//! Restricted single-picture HEIF with optional Exif, XMP and RGB ICC.
//! Image item 1 is the last extent. Rebuild the bounded prefix to validate
//! associations, references, item identities, lengths and non-overlap together.
use super::{
    ImageCodec,
    heic::{self, atom, child, take_box},
};
use imag2_core::{Error, ErrorKind, Result, SchedulerConfig};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

const NAME: &[u8] = b"imag2 metadata\0";
const META_LIMIT: usize = crate::metadata::MAX_METADATA_BYTES as usize;
const ICC_LIMIT: usize = crate::icc::MAX_PROFILE_BYTES as usize;
pub(super) const MAX_PREFIX: usize = META_LIMIT + ICC_LIMIT + 2 * heic::MAX_HEADER;
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub(super) struct Payloads {
    pub exif: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
    pub icc: Option<Vec<u8>>,
}
pub(super) struct Extra {
    pub payloads: Payloads,
    pub offset: usize,
    pub plain: Vec<u8>,
}
fn bad() -> Error {
    Error::coded(ErrorKind::SourceUnreadable, "invalid HEIF metadata layout")
}
fn budget() -> Error {
    Error::coded(ErrorKind::BudgetExceeded, "HEIF attachment budget exceeded")
}
fn word(b: &[u8]) -> usize {
    u32::from_be_bytes(b.try_into().unwrap()) as usize
}
pub(super) fn tagged(bytes: &[u8]) -> bool {
    // ftyp + meta header + full-box flags + hdlr header and fixed fields.
    let Some(size) = bytes.get(..4) else {
        return false;
    };
    let name = word(size) + 12 + 8 + 24;
    bytes.get(name..name + NAME.len()) == Some(NAME)
}
pub(super) fn extend_header(
    file: &mut File,
    bytes: &mut Vec<u8>,
    len: u64,
    limits: &SchedulerConfig,
) -> Result<()> {
    if !tagged(bytes) {
        return Ok(());
    }
    let size = len.min(MAX_PREFIX as u64) as usize;
    if size > bytes.len() {
        let start = bytes.len();
        bytes.resize(size, 0);
        file.read_exact(&mut bytes[start..])?;
    }
    let (_, meta, _) = boxes(bytes)?;
    let loc = child(meta, b"iloc")?;
    let offset = word(loc.get(14..18).ok_or_else(bad)?);
    let n = offset
        .checked_sub(bytes.len() - boxes(bytes)?.2.len() + 8)
        .ok_or_else(bad)?;
    if n.saturating_sub(4) as u64 > limits.memory_budget_mb.saturating_mul(1 << 20) / 16 {
        return Err(budget());
    }
    Ok(())
}
fn boxes(mut data: &[u8]) -> Result<(&[u8], &[u8], &[u8])> {
    let brand = take_box(&mut data, b"ftyp")?;
    let meta = take_box(&mut data, b"meta")?
        .strip_prefix(&[0; 4])
        .ok_or_else(bad)?;
    Ok((brand, meta, data))
}
fn fields(meta: &[u8]) -> Result<&[u8]> {
    child(child(meta, b"iprp")?, b"ipco")
}
pub(super) fn validate(exif: Option<&[u8]>, xmp: Option<&[u8]>, icc: Option<&[u8]>) -> Result<()> {
    if exif.map_or(0, <[u8]>::len) + xmp.map_or(0, <[u8]>::len) > META_LIMIT
        || icc.is_some_and(|p| p.len() > ICC_LIMIT)
    {
        return Err(budget());
    }
    if let Some(p) = icc {
        crate::icc::validate_color_channels(p, 3)?;
    }
    if let Some(p) = xmp {
        crate::metadata::validate_xmp(p)?;
    }
    if let Some(p) = exif {
        let mut check = p.to_vec();
        if crate::exif::normalize(&mut check, false)?.is_some_and(|v| v != 1) {
            return Err(bad());
        }
    }
    Ok(())
}
fn build(
    plain: &[u8],
    image_len: usize,
    exif: Option<&[u8]>,
    xmp: Option<&[u8]>,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let (brand, meta, _) = boxes(plain)?;
    let mut out = atom(b"ftyp", &[brand]);
    let handler = atom(b"hdlr", &[&[0; 8], b"pict", &[0; 12], NAME]);
    let primary = atom(b"pitm", &[child(meta, b"pitm")?]);
    let mut items = child(meta, b"iinf")?.to_vec();
    let mut locations = child(meta, b"iloc")?.to_vec();
    let mut refs = vec![0; 4];
    let mut attachments = Vec::new();
    for (data, kind) in [(exif, b"Exif"), (xmp, b"mime")] {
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
        refs.extend(atom(b"cdsc", &[&[0, 1, 0, 1, 0, id]]));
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
    let refs = if refs.len() > 4 {
        atom(b"iref", &[&refs])
    } else {
        vec![]
    };
    let mut props = fields(meta)?.to_vec();
    let mut map = child(child(meta, b"iprp")?, b"ipma")?.to_vec();
    if let Some(profile) = icc {
        props.extend(atom(b"colr", &[b"prof", profile]));
        map[10] += 1;
        map.push(5);
    }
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
            &refs,
            &iprp,
        ],
    ));
    out.extend_from_slice(&((8 + attachments.len() + image_len) as u32).to_be_bytes());
    out.extend_from_slice(b"mdat");
    let base = out.len();
    for index in 0..locations[7] as usize {
        let pos = patch + index * 14;
        let rel = if index == 0 {
            attachments.len()
        } else {
            word(&out[pos..pos + 4])
        };
        out[pos..pos + 4].copy_from_slice(&((base + rel) as u32).to_be_bytes());
    }
    out.extend(attachments);
    if out.len() + image_len > heic::MAX_BYTES as usize {
        return Err(budget());
    }
    Ok(out)
}

pub(super) fn write(
    format: ImageCodec,
    path: &Path,
    exif: Option<&[u8]>,
    xmp: Option<&[u8]>,
    icc: Option<&[u8]>,
) -> Result<()> {
    validate(exif, xmp, icc)?;
    let mut src = File::open(path)?;
    let len = src.metadata()?.len();
    if len > heic::MAX_BYTES {
        return Err(budget());
    }
    let mut head = vec![0; (len as usize).min(heic::MAX_HEADER)];
    src.read_exact(&mut head)?;
    let (_, meta, tail) = boxes(&head)?;
    let offset = head.len() - tail.len() + 8;
    let loc = child(meta, b"iloc")?;
    if loc.len() != 22
        || word(&loc[14..18]) != offset
        || offset + word(&loc[18..]) != len as usize
        || tagged(&head)
    {
        return Err(bad());
    }
    let length = len as usize - offset;
    let config = child(
        fields(meta)?,
        if format == ImageCodec::Av1 {
            b"av1C"
        } else {
            b"hvcC"
        },
    )?;
    let spatial = child(fields(meta)?, b"ispe")?;
    let size = (
        word(spatial.get(4..8).ok_or_else(bad)?) as u32,
        word(spatial.get(8..12).ok_or_else(bad)?) as u32,
    );
    let depth = *child(fields(meta)?, b"pixi")?.get(5).ok_or_else(bad)?;
    let plain = heic::header(format, config, size, depth, length as u32);
    let prefix = build(&plain, length, exif, xmp, icc)?;
    let mut tmp = tempfile::tempfile_in(path.parent().ok_or_else(bad)?)?;
    tmp.write_all(&prefix)?;
    src.seek(SeekFrom::Start(offset as u64))?;
    if std::io::copy(&mut src, &mut tmp)? != length as u64 {
        return Err(bad());
    }
    drop(src);
    tmp.rewind()?;
    let mut dst = OpenOptions::new().write(true).truncate(true).open(path)?;
    std::io::copy(&mut tmp, &mut dst)?;
    dst.flush()?;
    Ok(())
}

pub(super) fn parse(format: ImageCodec, bytes: &[u8], len: u64) -> Result<Option<Extra>> {
    if !tagged(bytes) {
        return Ok(None);
    }
    if len > heic::MAX_BYTES {
        return Err(budget());
    }
    let (_, meta, tail) = boxes(bytes)?;
    let mut properties = fields(meta)?;
    let spatial = take_box(&mut properties, b"ispe")?;
    let size = (
        word(spatial.get(4..8).ok_or_else(bad)?) as u32,
        word(spatial.get(8..12).ok_or_else(bad)?) as u32,
    );
    let depth = *take_box(&mut properties, b"pixi")?.get(5).ok_or_else(bad)?;
    let config = take_box(
        &mut properties,
        if format == ImageCodec::Av1 {
            b"av1C"
        } else {
            b"hvcC"
        },
    )?;
    if config.len() > heic::MAX_CONFIG {
        return Err(budget());
    }
    take_box(&mut properties, b"colr")?;
    let icc = if properties.is_empty() {
        None
    } else {
        Some(
            take_box(&mut properties, b"colr")?
                .strip_prefix(b"prof")
                .ok_or_else(bad)?,
        )
    };
    let loc = child(meta, b"iloc")?;
    if !matches!(loc.len(), 22 | 36 | 50) {
        return Err(bad());
    }
    let offset = word(&loc[14..18]);
    let length = word(&loc[18..22]);
    if offset + length != len as usize
        || offset > bytes.len()
        || offset < bytes.len() - tail.len() + 8
    {
        return Err(bad());
    }
    let mut items = child(meta, b"iinf")?.get(6..).ok_or_else(bad)?;
    take_box(&mut items, b"infe")?;
    let (mut exif, mut xmp) = (None, None);
    let entries = loc[22..].as_chunks::<14>();
    if !entries.1.is_empty() {
        return Err(bad());
    }
    for entry in entries.0 {
        let item = take_box(&mut items, b"infe")?;
        let pos = word(&entry[6..10]);
        let data = bytes.get(pos..pos + word(&entry[10..14])).ok_or_else(bad)?;
        match item.get(8..12) {
            Some(b"Exif") => exif = Some(data.strip_prefix(&[0; 4]).ok_or_else(bad)?),
            Some(b"mime") => xmp = Some(data),
            _ => return Err(bad()),
        }
    }
    validate(exif, xmp, icc)?;
    let plain = heic::header(format, config, size, depth, length as u32);
    if build(&plain, length, exif, xmp, icc)? != bytes[..offset] {
        return Err(bad());
    }
    let payloads = Payloads {
        exif: exif.map(<[u8]>::to_vec),
        xmp: xmp.map(<[u8]>::to_vec),
        icc: icc.map(<[u8]>::to_vec),
    };
    Ok(Some(Extra {
        payloads,
        offset,
        plain,
    }))
}

pub(super) fn read(format: ImageCodec, path: &Path, limits: &SchedulerConfig) -> Result<Payloads> {
    let layout = format.inspect(path, limits)?;
    if layout.third_party {
        return Err(bad());
    }
    Ok(layout.payloads)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const XMP: &[u8] = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""/>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;
    const ICC: &[u8] = include_bytes!("../../tests/fixtures/icc/sRGB.icc");

    fn exif() -> Vec<u8> {
        let mut b = vec![0u8; 51];
        b[..2].copy_from_slice(b"II");
        b[2..4].copy_from_slice(&42u16.to_le_bytes());
        b[4..8].copy_from_slice(&8u32.to_le_bytes());
        b[8..10].copy_from_slice(&2u16.to_le_bytes());
        b[10..12].copy_from_slice(&0x010eu16.to_le_bytes());
        b[12..14].copy_from_slice(&2u16.to_le_bytes());
        b[14..18].copy_from_slice(&13u32.to_le_bytes());
        b[18..22].copy_from_slice(&38u32.to_le_bytes());
        b[22..24].copy_from_slice(&0x0112u16.to_le_bytes());
        b[24..26].copy_from_slice(&3u16.to_le_bytes());
        b[26..30].copy_from_slice(&1u32.to_le_bytes());
        b[30..32].copy_from_slice(&1u16.to_le_bytes());
        b[38..51].copy_from_slice(b"v18 hardware\0");
        b
    }

    #[test]
    fn optional_payloads_round_trip_canonically_for_both_containers() {
        let dir = tempfile::tempdir().unwrap();
        let valid_exif = exif();
        for (i, format) in [ImageCodec::Av1, ImageCodec::Hevc].into_iter().enumerate() {
            let sample: &[u8] = match format {
                ImageCodec::Av1 => super::super::avif::SAMPLE,
                ImageCodec::Hevc => include_bytes!("red-blue.heic"),
            };
            for mask in 0u8..8 {
                let (has_exif, has_xmp, has_icc) = (mask & 1 != 0, mask & 2 != 0, mask & 4 != 0);
                let extension = match format {
                    ImageCodec::Av1 => "avif",
                    ImageCodec::Hevc => "heic",
                };
                let path = dir.path().join(format!("{i}-{mask}.{extension}"));
                fs::write(&path, sample).unwrap();
                write(
                    format,
                    &path,
                    has_exif.then_some(valid_exif.as_slice()),
                    has_xmp.then_some(XMP),
                    has_icc.then_some(ICC),
                )
                .unwrap();
                let payloads = read(format, &path, &SchedulerConfig::default()).unwrap();
                assert_eq!(
                    payloads.exif.as_deref(),
                    has_exif.then_some(valid_exif.as_slice())
                );
                assert_eq!(payloads.xmp.as_deref(), has_xmp.then_some(XMP));
                assert_eq!(payloads.icc.as_deref(), has_icc.then_some(ICC));
                // A tagged container is never accepted as a plain input again.
                assert_eq!(
                    write(format, &path, None, None, None).unwrap_err().kind(),
                    ErrorKind::SourceUnreadable
                );
            }
        }
    }

    #[test]
    fn profile_corruption_breaks_canonical_validation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("corrupt.avif");
        fs::write(&path, super::super::avif::SAMPLE).unwrap();
        write(ImageCodec::Av1, &path, None, Some(XMP), Some(ICC)).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let at = bytes
            .windows(ICC.len())
            .position(|window| window == ICC)
            .unwrap();
        bytes[at] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(read(ImageCodec::Av1, &path, &SchedulerConfig::default()).is_err());
    }
}
