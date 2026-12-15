//! Opt-in diagnostics only. No effect on archival eligibility or development.
use super::*;
use serde_json::Value;

#[derive(Debug, Serialize)]
pub struct CameraInspection {
    #[serde(flatten)]
    pub inspection: DngInspection,
    pub camera: CameraMetadata,
}

/// Exact TIFF tag values. Numeric fields are arrays, rationals are pairs.
#[derive(Debug, Default, Serialize)]
pub struct CameraMetadata {
    pub ifd0: BTreeMap<&'static str, Value>,
    pub exif: BTreeMap<&'static str, Value>,
    pub raw: BTreeMap<&'static str, Value>,
    pub issues: Vec<String>,
}

// Keep the directory, name, wire types and count bounds together. Never
// enumerate arbitrary ASCII tags or copy trailing bytes from padded strings.
type Field = (u16, &'static str, &'static [u16], u64, u64);
const ROOT: &[Field] = &[
    (271, "Make", &[2], 2, 256),
    (272, "Model", &[2], 2, 256),
    (274, "Orientation", &[3], 1, 1),
    (50708, "UniqueCameraModel", &[2], 2, 256),
    (50728, "AsShotNeutral", &[3, 5], 1, 16),
    (50729, "AsShotWhiteXY", &[5], 2, 2),
];
const EXIF: &[Field] = &[
    (33434, "ExposureTime", &[5], 1, 1),
    (33437, "FNumber", &[5], 1, 1),
    (34855, "PhotographicSensitivity", &[3], 1, 1),
    (37386, "FocalLength", &[5], 1, 1),
];
const RAW: &[Field] = &[
    (33421, "CFARepeatPatternDim", &[3], 2, 2),
    (33422, "CFAPattern", &[1], 1, 64),
    (50713, "BlackLevelRepeatDim", &[3], 2, 2),
    (50714, "BlackLevel", &[3, 4, 5], 1, 64),
    (50717, "WhiteLevel", &[3, 4], 1, 16),
    (50718, "DefaultScale", &[5], 2, 2),
    (50719, "DefaultCropOrigin", &[3, 4, 5], 2, 2),
    (50720, "DefaultCropSize", &[3, 4, 5], 2, 2),
    (50829, "ActiveArea", &[3, 4], 4, 4),
];

fn decode(order: ByteOrder, kind: u16, bytes: &[u8]) -> Option<Value> {
    Some(match kind {
        1 => Value::from(bytes),
        2 => {
            let end = bytes.iter().position(|&b| b == 0)?;
            if end == 0
                || !bytes[..end].iter().all(|b| matches!(b, 32..=126))
                || bytes[end..].iter().any(|&b| b != 0)
            {
                return None;
            }
            Value::from(std::str::from_utf8(&bytes[..end]).ok()?)
        }
        3 => bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| order.u16(b))
            .collect(),
        4 => bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| order.u32(b))
            .collect(),
        5 => bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| {
                let denominator = order.u32(&b[4..]);
                (denominator != 0).then(|| Value::from([order.u32(b), denominator]))
            })
            .collect::<Option<Value>>()?,
        _ => return None,
    })
}

fn extract(
    file: &mut File,
    order: ByteOrder,
    ifd: &DngIfd,
    fields: &[Field],
    issues: &mut Vec<String>,
) -> Result<BTreeMap<&'static str, Value>> {
    let mut values = BTreeMap::new();
    for &(id, name, types, min, max) in fields {
        let Some(tag) = ifd.tags.iter().find(|t| t.id == id) else {
            continue;
        };
        if !types.contains(&tag.field_type)
            || !(min..=max).contains(&tag.count)
            || tag.byte_length > 512
        {
            issues.push(format!("{name} ({id}): unsupported type or count"));
            continue;
        }
        let mut buf = [0; 512];
        let bytes = &mut buf[..tag.byte_length as usize];
        file.seek(SeekFrom::Start(tag.value_offset))
            .map_err(source_error)?;
        file.read_exact(bytes).map_err(source_error)?;
        if let Some(value) = decode(order, tag.field_type, bytes) {
            values.insert(name, value);
        } else {
            issues.push(format!("{name} ({id}): invalid ASCII or zero denominator"));
        }
    }
    Ok(values)
}

/// Inspect through a single open file. No profile or native library is required.
pub fn inspect_dng_camera(path: &Path) -> Result<CameraInspection> {
    let mut file = File::open(path).map_err(source_error)?;
    let inspection = inspect_file(file.try_clone().map_err(source_error)?)?;
    let order = if inspection.byte_order == "little_endian" {
        ByteOrder::Little
    } else {
        ByteOrder::Big
    };
    let mut issues = Vec::new();
    let root = &inspection.ifds[0];
    let ifd0 = extract(&mut file, order, root, ROOT, &mut issues)?;
    let mut exif = BTreeMap::new();
    if let Some(link) = root.references.iter().find(|r| r.tag == Some(34665)) {
        if let Some(dir) = inspection
            .ifds
            .iter()
            .find(|d| d.offset == link.offset && d.role == "exif")
        {
            exif = extract(&mut file, order, dir, EXIF, &mut issues)?;
        } else {
            issues.push("ambiguous IFD0 Exif directory".into());
        }
    }
    let mut primary = inspection.ifds.iter().filter(|d| d.role == "primary_raw");
    let raw = match (primary.next(), primary.next()) {
        (Some(dir), None) => extract(&mut file, order, dir, RAW, &mut issues)?,
        _ => {
            issues.push("expected exactly one primary RAW directory".into());
            BTreeMap::new()
        }
    };
    Ok(CameraInspection {
        inspection,
        camera: CameraMetadata {
            ifd0,
            exif,
            raw,
            issues,
        },
    })
}
