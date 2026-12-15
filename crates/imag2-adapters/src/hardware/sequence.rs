//! AV1 sequence_header_obu() and color_config() for the single-image GPU path.
//! Read only fixed-size fields. The caller bounds the slice to the OBU payload.
use imag2_core::{Error, ErrorKind, Result};

fn invalid() -> Error {
    Error::coded(
        ErrorKind::SourceUnreadable,
        "invalid or truncated AV1 sequence header",
    )
}

fn unsupported() -> Error {
    Error::coded(
        ErrorKind::UnsupportedFormat,
        "expected AV1 Main 8/10-bit 4:2:0 with supported color and dimensions matching AVIF",
    )
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn read(&mut self, count: u32) -> Result<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = *self.data.get(self.pos / 8).ok_or_else(invalid)?;
            value = (value << 1) | u32::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Ok(value)
    }

    fn flag(&mut self) -> Result<bool> {
        Ok(self.read(1)? != 0)
    }
}

pub(super) fn validate(
    payload: &[u8],
    width: u32,
    height: u32,
    depth: u8,
    full_range: bool,
    matrix: u8,
) -> Result<[u8; 4]> {
    let mut bits = Bits {
        data: payload,
        pos: 0,
    };
    if bits.read(3)? != 0 {
        return Err(unsupported());
    }
    let still = bits.flag()?;
    let reduced = bits.flag()?;
    if reduced && !still {
        return Err(invalid());
    }
    // NVENC uses the general header, with no timing info, initial display
    // delay or additional operating points, and operating_point_idc[0] = 0.
    if !reduced && bits.read(1 + 1 + 5 + 12)? != 0 {
        return Err(unsupported());
    }
    let level = bits.read(5)?;
    let tier = !reduced && level > 7 && bits.flag()?;
    let width_bits = bits.read(4)? + 1;
    let height_bits = bits.read(4)? + 1;
    if bits.read(width_bits)? + 1 != width || bits.read(height_bits)? + 1 != height {
        return Err(unsupported());
    }
    if !reduced && bits.flag()? {
        return Err(unsupported()); // frame_id_numbers_present_flag
    }
    bits.read(3)?; // superblock size, filter intra, intra edge filter
    if !reduced {
        bits.read(4)?; // interintra, masked compound, warped motion, dual filter
        let order_hint = bits.flag()?;
        if order_hint {
            bits.read(2)?; // joint compound, reference frame MVs
        }
        let choose_screen_tools = bits.flag()?;
        let screen_tools = choose_screen_tools || bits.flag()?;
        if screen_tools && !bits.flag()? {
            bits.read(1)?; // seq_force_integer_mv
        }
        if order_hint {
            bits.read(3)?; // order_hint_bits_minus_1
        }
    }
    bits.read(3)?; // superres, CDEF, restoration

    // Main implies 4:2:0 once monochrome and the RGB identity matrix are excluded.
    let bit_depth = if bits.flag()? { 10 } else { 8 };
    let monochrome = bits.flag()?;
    if bit_depth != depth || monochrome {
        return Err(unsupported());
    }
    // AV1 infers all three CICP values as 2 when color_description_present_flag
    // is clear. Do not mix inferred and explicitly declared color components.
    let cicp = if bits.flag()? {
        [bits.read(8)?, bits.read(8)?, bits.read(8)?]
    } else {
        [2, 2, 2]
    };
    let expected = match matrix {
        1 | 6 => [1, 13, u32::from(matrix)],
        2 => [2, 2, 2],
        _ => return Err(unsupported()),
    };
    if cicp != expected || bits.flag()? != full_range {
        return Err(unsupported());
    }
    let position = bits.read(2)? as u8;
    if position == 3 {
        return Err(unsupported()); // reserved chroma_sample_position
    }
    bits.read(2)?; // separate_uv_delta_q, film_grain_params_present
    if !bits.flag()? {
        return Err(invalid()); // trailing_one_bit
    }
    let padding = (8 - bits.pos % 8) % 8;
    if bits.read(padding as u32)? != 0 || bits.pos / 8 != payload.len() {
        return Err(invalid());
    }
    // AV1CodecConfigurationRecord. Preserve the actual bitstream's level,
    // tier and chroma sample position, including on cropped output sizes.
    let flags = ((tier as u8) << 7) | (u8::from(depth == 10) << 6) | 0x0c | position;
    Ok([0x81, level as u8, flags, 0])
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real payloads without OBU header or size. NVENC level 31 has a tier bit,
    // NVENC level 1 does not, and Pillow uses reduced_still_picture_header.
    const NV8: &[u8] = &[
        0, 0, 0, 0xfa, 0x21, 0xfe, 0xff, 0, 0x86, 0x64, 4, 0x34, 4, 0x10,
    ];
    const NV10: &[u8] = &[
        0, 0, 0, 0x0c, 0xc4, 3, 0x3f, 0, 0x86, 0x74, 4, 0x34, 4, 0x10,
    ];
    const PILLOW: &[u8] = &[0x18, 0x1d, 0xff, 0xff, 0xda, 0x20, 0x21, 0xa0, 0xd0, 0x80];

    #[test]
    fn validates_general_and_reduced_headers_against_container() {
        for (data, w, h, depth, full, matrix) in [
            (NV8, 256, 256, 8, false, 1),
            (NV10, 514, 320, 10, false, 1),
            (PILLOW, 256, 256, 8, true, 6),
        ] {
            validate(data, w, h, depth, full, matrix).unwrap();
            assert!(validate(data, w + 1, h, depth, full, matrix).is_err());
            assert!(validate(data, w, h + 1, depth, full, matrix).is_err());
            assert!(validate(data, w, h, 18 - depth, full, matrix).is_err());
            assert!(validate(data, w, h, depth, !full, matrix).is_err());
            assert!(validate(data, w, h, depth, full, 7 - matrix).is_err());
            for end in 0..data.len() {
                assert!(validate(&data[..end], w, h, depth, full, matrix).is_err());
            }
            let mut extra = data.to_vec();
            extra.push(0);
            assert!(validate(&extra, w, h, depth, full, matrix).is_err());
        }
    }

    #[test]
    fn rejects_unsupported_color_profiles_and_bad_trailing_bits() {
        for (index, xor) in [
            (0, 0x20),            // High profile (4:4:4)
            (9, 8),               // monochrome
            (9, 4),               // absent color description
            (10, 4),              // primaries
            (11, (13 ^ 16) << 2), // PQ
            (11, (13 ^ 18) << 2), // HLG
            (12, 4),              // identity matrix
            (12, 1),              // reserved chroma position (first bit)
            (13, 0x10),           // missing trailing one
            (13, 1),              // nonzero padding
        ] {
            let mut bad = NV8.to_vec();
            bad[index] ^= xor;
            if index == 12 && xor == 1 {
                bad[13] |= 0x80;
            }
            assert!(
                validate(&bad, 256, 256, 8, false, 1).is_err(),
                "{index}/{xor}"
            );
        }
    }
}
