//! Bounded ICC extraction shared by the portable and native adapters.
use imag2_core::{Error, ErrorKind, Result, SchedulerConfig};
use image::ImageDecoder;
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
};

const MIB: u64 = 1024 * 1024;
pub(crate) const MAX_PROFILE_BYTES: u64 = 16 * MIB;
/// Compact ICC Profiles `sRGB-v4.icc`, commit
/// bdd84663061bc4ae95ca70decff54f581e27f702 (CC0-1.0).
pub(crate) const SRGB_PROFILE: &[u8] = include_bytes!("srgb.icc");

fn source(error: impl std::fmt::Display) -> Error {
    Error::coded(ErrorKind::SourceUnreadable, error.to_string())
}
fn malformed(message: &str) -> Error {
    source(format!("invalid embedded ICC profile: {message}"))
}
fn budget(message: &str) -> Error {
    Error::coded(ErrorKind::BudgetExceeded, message)
}
fn profile_limit(limits: &SchedulerConfig) -> u64 {
    MAX_PROFILE_BYTES
        .min(limits.max_input_bytes)
        .min(limits.memory_budget_mb.saturating_mul(MIB) / 8)
}

/// Validate the ICC header and tag extents before trusting or copying the profile.
/// This checks the container structure, not the color transform represented by tags.
pub(crate) fn validate_profile(profile: &[u8]) -> Result<()> {
    if profile.len() < 132 || &profile[36..40] != b"acsp" {
        return Err(malformed("truncated header or missing acsp signature"));
    }
    let size = u32::from_be_bytes(profile[..4].try_into().unwrap()) as usize;
    if size != profile.len() || !matches!(profile[8], 2 | 4) {
        return Err(malformed("declared size or profile version is invalid"));
    }
    let count = u32::from_be_bytes(profile[128..132].try_into().unwrap()) as usize;
    let table_end = count
        .checked_mul(12)
        .and_then(|size| size.checked_add(132))
        .filter(|&end| count > 0 && end <= profile.len())
        .ok_or_else(|| malformed("tag table extends outside the profile"))?;
    for tag in profile[132..table_end].as_chunks::<12>().0 {
        let offset = u32::from_be_bytes(tag[4..8].try_into().unwrap()) as usize;
        let length = u32::from_be_bytes(tag[8..12].try_into().unwrap()) as usize;
        if offset < table_end
            || !offset.is_multiple_of(4)
            || length < 8
            || offset.checked_add(length).is_none_or(|end| end > size)
        {
            return Err(malformed("tag payload extends outside the profile"));
        }
    }
    Ok(())
}

/// Alpha is excluded from `color_channels`. No implicit ICC color-space conversion.
pub(crate) fn validate_color_channels(profile: &[u8], color_channels: u8) -> Result<()> {
    validate_profile(profile)?;
    if matches!(
        (&profile[16..20], color_channels),
        (b"RGB ", 3) | (b"GRAY", 1)
    ) {
        return Ok(());
    }
    Err(Error::coded(
        ErrorKind::UnsupportedPolicy,
        format!(
            "ICC color space {:?} does not match {color_channels} color channels; conversion is required",
            String::from_utf8_lossy(&profile[16..20])
        ),
    ))
}

struct Input {
    file: BufReader<File>,
    length: u64,
    cap: u64,
}
impl Input {
    fn at<const N: usize>(&mut self, offset: u64) -> Result<[u8; N]> {
        self.extent(offset, N as u64)?;
        self.file.seek(SeekFrom::Start(offset)).map_err(source)?;
        let mut bytes = [0; N];
        self.file.read_exact(&mut bytes).map_err(source)?;
        Ok(bytes)
    }
    fn extent(&self, offset: u64, count: u64) -> Result<u64> {
        offset
            .checked_add(count)
            .filter(|&end| end <= self.length)
            .ok_or_else(|| malformed("container field extends outside the file"))
    }
    fn bytes(&mut self, offset: u64, count: u64) -> Result<Vec<u8>> {
        self.extent(offset, count)?;
        if count > self.cap {
            return Err(budget(
                "embedded ICC profile exceeds the profile byte budget",
            ));
        }
        let count = usize::try_from(count).map_err(|_| budget("ICC profile size overflow"))?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(count)
            .map_err(|_| budget("cannot allocate bounded ICC profile"))?;
        bytes.resize(count, 0);
        self.file.seek(SeekFrom::Start(offset)).map_err(source)?;
        self.file.read_exact(&mut bytes).map_err(source)?;
        Ok(bytes)
    }
}

// Check presence separately: png and TIFF decoders intentionally ignore some bad
// ICC metadata. Such metadata must never turn PreserveIcc into a no-profile success.
fn png_presence(input: &mut Input) -> Result<bool> {
    let mut offset = 8;
    let mut present = false;
    let mut image_data = false;
    loop {
        let header = input.at::<8>(offset)?;
        let length = u64::from(u32::from_be_bytes(header[..4].try_into().unwrap()));
        let next = input.extent(offset + 8, length + 4)?;
        match &header[4..] {
            b"iCCP" => {
                if present || image_data || length < 4 {
                    return Err(malformed(
                        "duplicate, misplaced or truncated PNG iCCP chunk",
                    ));
                }
                if length > input.cap {
                    return Err(budget("compressed PNG ICC exceeds the profile byte budget"));
                }
                present = true;
            }
            b"IDAT" => image_data = true,
            b"IEND" => return Ok(present),
            _ => {}
        }
        offset = next;
    }
}

fn jpeg_profile(input: &mut Input) -> Result<Option<Vec<u8>>> {
    let mut offset = 2;
    let mut total = None;
    let mut chunks: [Option<(u64, u64)>; 256] = [None; 256];
    let mut bytes = 0_u64;
    loop {
        if input.at::<1>(offset)? != [0xff] {
            return Err(malformed("invalid JPEG marker"));
        }
        offset += 1;
        let marker = loop {
            let marker = input.at::<1>(offset)?[0];
            offset += 1;
            if marker != 0xff {
                break marker;
            }
        };
        if matches!(marker, 0xda | 0xd9) {
            break;
        }
        if matches!(marker, 0x01 | 0xd0..=0xd7) {
            continue;
        }
        let length = u64::from(u16::from_be_bytes(input.at::<2>(offset)?));
        if length < 2 {
            return Err(malformed("invalid JPEG segment length"));
        }
        let data = offset + 2;
        let end = input.extent(offset, length)?;
        if marker == 0xe2 && length >= 14 && input.at::<12>(data)? == *b"ICC_PROFILE\0" {
            if length < 16 {
                return Err(malformed("truncated JPEG ICC segment"));
            }
            let [sequence, count] = input.at::<2>(data + 12)?;
            if sequence == 0
                || count == 0
                || sequence > count
                || total.is_some_and(|previous| previous != count)
                || chunks[usize::from(sequence)].is_some()
            {
                return Err(malformed("invalid JPEG ICC segment sequence"));
            }
            total = Some(count);
            bytes += length - 16;
            if bytes > input.cap {
                return Err(budget("JPEG ICC exceeds the profile byte budget"));
            }
            chunks[usize::from(sequence)] = Some((data + 14, length - 16));
        }
        offset = end;
    }
    let Some(total) = total else {
        return Ok(None);
    };
    let mut profile = Vec::new();
    profile
        .try_reserve_exact(bytes as usize)
        .map_err(|_| budget("cannot allocate bounded ICC profile"))?;
    for entry in &chunks[1..=usize::from(total)] {
        let (offset, length) = entry.ok_or_else(|| malformed("missing JPEG ICC segment"))?;
        let chunk = input.bytes(offset, length)?;
        profile.extend_from_slice(&chunk);
    }
    Ok(Some(profile))
}

fn webp_profile(input: &mut Input) -> Result<Option<Vec<u8>>> {
    let header = input.at::<12>(0)?;
    let end = u64::from(u32::from_le_bytes(header[4..8].try_into().unwrap())) + 8;
    if end != input.length {
        return Err(malformed("WebP RIFF size does not match file length"));
    }
    let mut offset = 12;
    let mut profile = None;
    let mut icc_flag = false;
    let mut extended = false;
    while offset < end {
        let header = input.at::<8>(offset)?;
        let length = u64::from(u32::from_le_bytes(header[4..].try_into().unwrap()));
        let data = offset + 8;
        let next = input.extent(data, length + (length & 1))?;
        match &header[..4] {
            b"VP8X" => {
                if offset != 12 || length != 10 {
                    return Err(malformed("invalid WebP extended header"));
                }
                extended = true;
                icc_flag = input.at::<1>(data)?[0] & 0x20 != 0;
            }
            b"ICCP" => {
                if profile.is_some() || !extended || !icc_flag {
                    return Err(malformed("duplicate or unadvertised WebP ICC chunk"));
                }
                profile = Some(input.bytes(data, length)?);
            }
            _ => {}
        }
        offset = next;
    }
    if icc_flag != profile.is_some() {
        return Err(malformed("WebP ICC flag has no matching profile chunk"));
    }
    Ok(profile)
}

fn tiff_profile(input: &mut Input) -> Result<Option<Vec<u8>>> {
    let header = input.at::<8>(0)?;
    let little = &header[..2] == b"II";
    let u16_at = |bytes: &[u8]| {
        let bytes = bytes.try_into().unwrap();
        if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        }
    };
    let u32_at = |bytes: &[u8]| {
        let bytes = bytes.try_into().unwrap();
        if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    };
    let u64_at = |bytes: &[u8]| {
        let bytes = bytes.try_into().unwrap();
        if little {
            u64::from_le_bytes(bytes)
        } else {
            u64::from_be_bytes(bytes)
        }
    };
    let (offset, count_size, entry_size, inline_size) = match u16_at(&header[2..4]) {
        42 => (u64::from(u32_at(&header[4..8])), 2_u64, 12_u64, 4_u64),
        43 if u16_at(&header[4..6]) == 8 && u16_at(&header[6..8]) == 0 => {
            (u64_at(&input.at::<8>(8)?), 8, 20, 8)
        }
        _ => return Err(malformed("unsupported TIFF header")),
    };
    if offset < if inline_size == 4 { 8 } else { 16 } {
        return Err(malformed("invalid TIFF directory offset"));
    }
    let count = if count_size == 2 {
        u64::from(u16_at(&input.at::<2>(offset)?))
    } else {
        u64_at(&input.at::<8>(offset)?)
    };
    let table_size = count
        .checked_mul(entry_size)
        .ok_or_else(|| malformed("TIFF directory size overflow"))?;
    let start = offset + count_size;
    // Bound work as well as memory: a metadata-only call need not inspect an
    // arbitrarily large TIFF directory, even if the source byte budget permits it.
    if table_size > input.cap {
        return Err(budget(
            "TIFF directory exceeds the ICC metadata byte budget",
        ));
    }
    input.extent(start, table_size + inline_size)?;
    let mut profile = None;
    for index in 0..count {
        let position = start + index * entry_size;
        let entry = input.at::<12>(position)?;
        if u16_at(&entry[..2]) != 34675 {
            continue;
        }
        if profile.is_some() || !matches!(u16_at(&entry[2..4]), 1 | 7) {
            return Err(malformed(
                "duplicate ICC tag or invalid TIFF ICC field type",
            ));
        }
        let (length, field) = if inline_size == 4 {
            (u64::from(u32_at(&entry[4..8])), position + 8)
        } else {
            (u64_at(&input.at::<8>(position + 4)?), position + 12)
        };
        let data = if length <= inline_size {
            field
        } else if inline_size == 4 {
            u64::from(u32_at(&input.at::<4>(field)?))
        } else {
            u64_at(&input.at::<8>(field)?)
        };
        profile = Some(input.bytes(data, length)?);
    }
    Ok(profile)
}

/// Read the actual embedded bytes without color conversion or synthesized profiles.
/// PNG decompression goes through image's bounded decoder constructor. Other
/// containers store uncompressed ICC bytes, so validate extents before allocation.
pub fn read_profile(path: &Path, limits: &SchedulerConfig) -> Result<Option<Vec<u8>>> {
    limits.validate()?;
    let file = File::open(path).map_err(source)?;
    let length = file.metadata().map_err(source)?.len();
    if length > limits.max_input_bytes {
        return Err(budget("ICC source exceeds max_input_bytes"));
    }
    let cap = profile_limit(limits);
    let mut input = Input {
        file: BufReader::new(file),
        length,
        cap,
    };
    let signature = input.at::<2>(0)?;
    let profile = match &signature {
        b"\xff\xd8" => jpeg_profile(&mut input)?,
        b"II" | b"MM" => tiff_profile(&mut input)?,
        _ => {
            let signature = input.at::<12>(0)?;
            if &signature[..8] == b"\x89PNG\r\n\x1a\n" {
                let present = png_presence(&mut input)?;
                if !present {
                    return Ok(None);
                }
                input.file.seek(SeekFrom::Start(0)).map_err(source)?;
                let mut image_limits = image::Limits::default();
                image_limits.max_image_width =
                    Some(limits.max_pixels.min(u64::from(u32::MAX)) as u32);
                image_limits.max_image_height = image_limits.max_image_width;
                image_limits.max_alloc = Some(cap);
                let mut decoder =
                    image::codecs::png::PngDecoder::with_limits(input.file, image_limits).map_err(
                        |error| match error {
                            image::ImageError::Limits(_) => {
                                budget("PNG ICC metadata exceeds the byte budget")
                            }
                            _ => source(error),
                        },
                    )?;
                Some(decoder.icc_profile().map_err(source)?.ok_or_else(|| {
                    malformed("PNG iCCP is corrupt or exceeds the bounded decompression budget")
                })?)
            } else if &signature[..4] == b"RIFF" && &signature[8..] == b"WEBP" {
                webp_profile(&mut input)?
            } else {
                return Err(Error::coded(
                    ErrorKind::UnsupportedFormat,
                    "ICC extraction supports JPEG, PNG, WebP and TIFF",
                ));
            }
        }
    };
    if let Some(profile) = &profile {
        if profile.len() as u64 > cap {
            return Err(budget(
                "decoded ICC profile exceeds the profile byte budget",
            ));
        }
        validate_profile(profile)?;
    }
    Ok(profile)
}

/// Independently reopen the encoded file and compare the complete embedded profile.
pub(crate) fn verify_profile(
    path: &Path,
    expected: Option<&[u8]>,
    limits: &SchedulerConfig,
) -> Result<()> {
    // Encoded output can be larger than the source (e.g. JPEG -> TIFF).
    // It has its own finite byte cap rather than the input admission limit.
    let mut output_limits = limits.clone();
    output_limits.max_input_bytes = limits.memory_budget_mb.saturating_mul(MIB);
    let actual = read_profile(path, &output_limits).map_err(|error| match error.kind() {
        ErrorKind::BudgetExceeded => error,
        _ => Error::coded(ErrorKind::VerificationFailed, error.to_string()),
    })?;
    if actual.as_deref() != expected {
        return Err(Error::coded(
            ErrorKind::VerificationFailed,
            "independent ICC readback differs from the expected profile bytes or absence",
        ));
    }
    Ok(())
}
