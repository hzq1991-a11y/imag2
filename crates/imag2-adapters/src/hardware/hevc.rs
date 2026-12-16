//! Bounded HEVCDecoderConfigurationRecord for NVENC and oneVPL stills.
//! Only one temporal layer, one complete VPS/SPS/PPS chain (all IDs zero),
//! progressive Main or Main 10, and explicit SDR VUI are accepted.
use imag2_core::{Error, ErrorKind, Result};

fn invalid() -> Error {
    Error::coded(
        ErrorKind::SourceUnreadable,
        "invalid or truncated HEVC parameter sets",
    )
}
fn unsupported() -> Error {
    Error::coded(
        ErrorKind::UnsupportedFormat,
        "expected HEVC Main/Main 10, single layer 4:2:0, matching dimensions and 1/13/1 limited VUI",
    )
}

pub(super) fn validate(config: &[u8], size: (u32, u32), depth: u8) -> Result<()> {
    validate_range(config, size, depth, false)
}

pub(super) fn validate_alpha(config: &[u8], size: (u32, u32), depth: u8) -> Result<()> {
    validate_range(config, size, depth, true)
}

fn validate_range(config: &[u8], size: (u32, u32), depth: u8, full_range: bool) -> Result<()> {
    let (header, mut arrays) = config.split_at_checked(23).ok_or_else(invalid)?;
    // 8-bit NVENC also advertises Main 10 compatibility. oneVPL marks
    // only Main. Both must match the original VPS and SPS below.
    let (profile, bits) = match (depth, header[2]) {
        (8, 0x40 | 0x60) => (1, 0xf8),
        (10, 0x20) => (2, 0xfa),
        _ => return Err(unsupported()),
    };
    if header[0] != 1 || header[1] & !0x20 != profile
        || header[3..12] != [0, 0, 0, 0x90, 0, 0, 0, 0, 0]
        || !matches!(header[12], 30 | 60 | 63 | 90 | 93 | 120 | 123 | 150 | 153 | 156 | 180 | 183 | 186)
        // No spatial segmentation or parallelism declaration, 4:2:0,
        // matching luma/chroma depth, one nested layer, four-byte lengths.
        || header[13..] != [0xf0, 0, 0xfc, 0xfd, bits, bits, 0, 0, 0x0f, 3]
    {
        return Err(unsupported());
    }
    let ptl = &header[1..13];
    let vps = parameter_set(&mut arrays, 32)?;
    let sps = parameter_set(&mut arrays, 33)?;
    let pps = parameter_set(&mut arrays, 34)?;
    if !arrays.is_empty() {
        return Err(unsupported());
    }
    let mut v = Bits::new(&vps);
    v.expect(32, 0x0c01_ffff)?; // id 0, one layer, one sublayer, nested
    v.profile(ptl)?;
    v.ordering()?;
    v.expect(7, 1)?; // max_layer_id=0, no extra layer sets
    if v.flag()? {
        // oneVPL writes timing in both VPS and VUI, without VPS HRD.
        v.timing()?;
        v.ue(0)?;
    }
    v.expect(1, 0)?; // no extension
    v.finish()?;
    sequence(&sps, ptl, size, depth, full_range)?;
    picture(&pps)
}

fn parameter_set(input: &mut &[u8], kind: u8) -> Result<Vec<u8>> {
    rbsp(take_nal(input, kind)?)
}

pub(super) fn take_nal<'a>(input: &mut &'a [u8], kind: u8) -> Result<&'a [u8]> {
    let (array, rest) = input.split_at_checked(5).ok_or_else(invalid)?;
    if array[..3] != [0x80 | kind, 0, 1] {
        return Err(unsupported());
    }
    let len = usize::from(u16::from_be_bytes([array[3], array[4]]));
    if !(3..=1024).contains(&len) {
        return Err(invalid());
    }
    let (nal, rest) = rest.split_at_checked(len).ok_or_else(invalid)?;
    if nal[..2] != [kind << 1, 1] {
        return Err(unsupported());
    }
    *input = rest;
    Ok(nal)
}

fn rbsp(nal: &[u8]) -> Result<Vec<u8>> {
    // Remove only legal emulation-prevention bytes. Missing escapes and a
    // trailing 00 00 03 are malformed, even for length-prefixed NAL units.
    let mut rbsp = Vec::with_capacity(nal.len() - 2);
    let mut zeros = 0;
    for (i, &byte) in nal.iter().enumerate().skip(2) {
        if zeros == 2 {
            if byte < 3 {
                return Err(invalid());
            }
            if byte == 3 {
                if nal.get(i + 1).is_none_or(|next| *next > 3) {
                    return Err(invalid());
                }
                zeros = 0;
                continue;
            }
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        rbsp.push(byte);
    }
    Ok(rbsp)
}

/// Build a complete hvcC from the actual unescaped profile_tier_level,
/// retaining the escaped NAL payloads for decoding.
pub(super) fn config(sets: [&[u8]; 3], size: (u32, u32), depth: u8) -> Result<Vec<u8>> {
    config_range(sets, size, depth, false)
}

pub(super) fn config_alpha(sets: [&[u8]; 3], size: (u32, u32), depth: u8) -> Result<Vec<u8>> {
    config_range(sets, size, depth, true)
}

fn config_range(
    sets: [&[u8]; 3],
    size: (u32, u32),
    depth: u8,
    full_range: bool,
) -> Result<Vec<u8>> {
    if !matches!(depth, 8 | 10) || sets.iter().any(|nal| !(3..=1024).contains(&nal.len())) {
        return Err(unsupported());
    }
    let vps = rbsp(sets[0])?;
    let mut config = vec![1];
    config.extend_from_slice(vps.get(4..16).ok_or_else(invalid)?);
    let bits = 0xf8 | (depth - 8);
    config.extend_from_slice(&[0xf0, 0, 0xfc, 0xfd, bits, bits, 0, 0, 0x0f, 3]);
    for (kind, nal) in (32..=34).zip(sets) {
        config.extend_from_slice(&[0x80 | kind, 0, 1]);
        config.extend_from_slice(&(nal.len() as u16).to_be_bytes());
        config.extend_from_slice(nal);
    }
    validate_range(&config, size, depth, full_range)?;
    Ok(config)
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn read(&mut self, n: u32) -> Result<u32> {
        let mut value = 0;
        for _ in 0..n {
            let byte = self.data.get(self.pos / 8).ok_or_else(invalid)?;
            value = (value << 1) | u32::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Ok(value)
    }
    fn expect(&mut self, n: u32, value: u32) -> Result<()> {
        if self.read(n)? != value {
            return Err(unsupported());
        }
        Ok(())
    }
    fn flag(&mut self) -> Result<bool> {
        Ok(self.read(1)? != 0)
    }
    fn ue(&mut self, max: u32) -> Result<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return Err(invalid());
            }
        }
        let value = ((1u32 << zeros) - 1) + self.read(zeros)?;
        if value > max {
            return Err(unsupported());
        }
        Ok(value)
    }
    fn profile(&mut self, ptl: &[u8]) -> Result<()> {
        for &byte in ptl {
            self.expect(8, u32::from(byte))?;
        }
        Ok(())
    }
    fn ordering(&mut self) -> Result<()> {
        self.flag()?; // only one sublayer in either case
        self.ue(15)?;
        self.ue(0)?; // no reorder
        self.ue(0)?;
        Ok(())
    }
    fn timing(&mut self) -> Result<()> {
        if self.read(32)? == 0 || self.read(32)? == 0 {
            return Err(invalid());
        }
        self.expect(1, 0) // no proportional POC timing
    }
    fn finish(mut self) -> Result<()> {
        if !self.flag()?
            || self.read(((8 - self.pos % 8) % 8) as u32)? != 0
            || self.pos / 8 != self.data.len()
        {
            return Err(invalid());
        }
        Ok(())
    }
}

fn sequence(data: &[u8], ptl: &[u8], size: (u32, u32), depth: u8, full_range: bool) -> Result<()> {
    let mut s = Bits::new(data);
    s.expect(8, 1)?; // VPS 0, one nested sublayer
    s.profile(ptl)?;
    s.ue(0)?; // SPS id
    s.expect(3, 0b010)?; // chroma_format_idc = ue(1)
    let width = s.ue(8192)?;
    let height = s.ue(8192)?;
    let (mut x, mut y) = (0, 0);
    if s.flag()? {
        // Each conformance-window offset is in chroma samples for 4:2:0.
        x = 2 * (s.ue(4096)? + s.ue(4096)?);
        y = 2 * (s.ue(4096)? + s.ue(4096)?);
    }
    if x >= width
        || y >= height
        || (width - x, height - y) != size
        || s.ue(2)? != u32::from(depth - 8)
        || s.ue(2)? != u32::from(depth - 8)
    {
        return Err(unsupported());
    }
    s.ue(12)?; // log2_max_pic_order_cnt_lsb_minus4
    s.ordering()?;
    let min_cb = s.ue(3)? + 3;
    s.ue(6 - min_cb)?;
    if !width.is_multiple_of(1 << min_cb) || !height.is_multiple_of(1 << min_cb) {
        return Err(invalid());
    }
    let min_tb = s.ue(3)? + 2;
    s.ue(5 - min_tb)?;
    s.ue(4)?; // transform hierarchy depths
    s.ue(4)?;
    s.expect(1, 0)?; // scaling lists
    s.read(2)?; // AMP and SAO
    s.expect(1, 0)?; // PCM
    if s.ue(1)? == 1 {
        let negative = s.ue(15)?;
        s.ue(0)?; // no positive references
        for _ in 0..negative {
            s.ue(32767)?;
            s.flag()?;
        }
    }
    if s.flag()? {
        s.ue(0)?; // oneVPL signals an empty long-term reference list
    }
    s.read(2)?; // temporal MVP, strong intra smoothing
    s.expect(1, 1)?; // VUI present
    if s.flag()? {
        s.expect(8, 1)?;
    } // square pixels
    s.expect(2, 1)?; // no overscan, video signal type present
    // Require the exact range at the VUI bit, not just the container nclx.
    s.expect(5, if full_range { 0b10111 } else { 0b10101 })?;
    s.expect(24, 0x01_0d_01)?;
    s.expect(5, 0)?; // no chroma location, neutral chroma, fields or extra display crop
    if s.flag()? {
        s.timing()?;
        if s.flag()? {
            // NVENC uses one NAL HRD CPB, no VCL or sub-picture HRD.
            s.expect(3, 0b100)?;
            s.read(23)?; // scales and delay lengths
            s.expect(4, 1)?; // non-fixed rate, low_delay=0, cpb_cnt_minus1=0
            s.ue(u32::MAX)?;
            s.ue(u32::MAX)?;
            s.flag()?;
        }
    }
    s.expect(2, 0)?; // no bitstream restriction or SPS extension
    s.finish()
}

fn picture(data: &[u8]) -> Result<()> {
    let mut p = Bits::new(data);
    p.expect(7, 0b1100000)?; // PPS 0 uses SPS 0, no dependent slices/output flag/extra bits
    p.read(2)?; // sign data hiding and CABAC init
    p.ue(14)?;
    p.ue(14)?;
    p.ue(76)?; // signed Exp-Golomb init_qp_minus26
    p.read(2)?;
    if p.flag()? {
        p.ue(3)?;
    }
    p.ue(24)?; // signed Cb and Cr offsets
    p.ue(24)?;
    p.read(4)?;
    p.expect(2, 0)?; // no tiles or entropy sync
    p.flag()?;
    if p.flag()? {
        p.flag()?;
        if !p.flag()? {
            p.ue(12)?;
            p.ue(12)?;
        }
    }
    p.expect(1, 0)?; // no scaling list
    p.flag()?;
    p.ue(4)?;
    p.expect(2, 0)?; // no slice header or PPS extensions
    p.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    // hvcC payloads captured with hevc_nvenc -bf 0 -tag:v hvc1 -f mp4.
    // Kept inline so tests need neither FFmpeg nor the local GPU output tree.
    const RB8: &str = "0101600000009000000000005af000fcfdf8f800000f03a00001001840010c01ffff01600000030090000003000003005a970240a10001003b42010101600000030090000003000003005aa008080405965d29084645fd0c05a8086808200000030020000003032c00bbca20007a1200007a1202a2000100074401c1adf03324";
    const RB10: &str = "0102200000009000000000005af000fcfdfafa00000f03a00001001840010c01ffff02200000030090000003000003005a970240a10001003c42010102200000030090000003000003005aa008080404d965d29084645fd0c05a8086808200000300020000030032c00bbca20007a1200007a12020a2000100074401c1acf03324";

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn onevpl_main_main10_cropping_and_high_tier() {
        // Raw parameter sets captured from oneVPL on Intel Graphics. Include
        // a cropped picture and a 24 MP picture with the high tier bit set.
        for (size, depth, vps, sps, pps) in [
            (
                (256, 256),
                8,
                "40010C01FFFF01400000030090000003000003003C3C0C0000030004000003007940",
                "42010101400000030090000003000003003CA008080405A3E491B64B7602D404340410000003001000000301E080",
                "4401C0240859303B64",
            ),
            (
                (302, 442),
                10,
                "40010C01FFFF02200000030090000003000003003F13030000030001000003001E50",
                "42010102200000030090000003000003003FA009880707523684E491B64B7602D404340410000003001000000301E080",
                "4401C0360859303B64",
            ),
            (
                (6000, 4000),
                8,
                "40010C01FFFF2140000003009000000300000300B73C0C0000030004000003007940",
                "4201012140000003009000000300000300B7A000BB8800FA168F9246D92DD80B5010D01040000003004000000782",
                "4401C0241964C0ED90",
            ),
        ] {
            let [v, s, p] = [vps, sps, pps].map(bytes);
            let record = config([&v, &s, &p], size, depth).unwrap();
            let mut rest = &record[23..];
            for (kind, expected) in (32..=34).zip([v, s, p]) {
                assert_eq!(take_nal(&mut rest, kind).unwrap(), expected);
            }
            assert!(rest.is_empty());
            assert!(validate(&record, size, 18 - depth).is_err());
            assert!(validate(&record, (size.0 + 2, size.1), depth).is_err());
        }
    }

    #[test]
    fn nvenc_main_and_main10_with_cropping_and_speed_presets() {
        for (size, depth, hex) in [
            ((256, 256), 8, RB8),
            ((256, 256), 10, RB10),
            // P1, coded 544 x 320 with 15 chroma samples cropped at right.
            (
                (514, 320),
                8,
                "0101600000009000000000005af000fcfdf8f800000f03a00001001840010c01ffff01600000030090000003000003005a970240a10001003c42010101600000030090000003000003005aa004420141c21e5974a4211917543016a021a02080000003008000000cb002ef288001e8480001e84808a2000100074401c1f7c0cc90",
            ),
            (
                (514, 320),
                10,
                "0102200000009000000000005af000fcfdfafa00000f03a00001001840010c01ffff02200000030090000003000003005a970240a10001003e42010102200000030090000003000003005aa004420141c21b65974a4211917543016a021a0208000003000800000300cb002ef288001e8480001e848080a2000100074401c1f3c0cc90",
            ),
            // P4, level 6.0.
            (
                (5120, 2880),
                8,
                "010160000000900000000000b4f000fcfdf8f800000f03a00001001840010c01ffff0160000003009000000300000300b4970240a10001003c4201010160000003009000000300000300b4a000a00800b4165974a4211917f43016a021a02080000003008000000cb002ef288001e8480001e84808a2000100074401c1adf03324",
            ),
            (
                (5120, 2880),
                10,
                "010220000000900000000000b4f000fcfdfafa00000f03a00001001840010c01ffff0220000003009000000300000300b4970240a10001003e4201010220000003009000000300000300b4a000a00800b41365974a4211917f43016a021a0208000003000800000300cb002ef288001e8480001e848080a2000100074401c1acf03324",
            ),
            // P7, coded 6016 x 4000.
            (
                (6000, 4000),
                8,
                "010160000000900000000000b4f000fcfdf8f800000f03a00001001840010c01ffff0160000003009000000300000300b4970240a10001003d4201010160000003009000000300000300b4a000bc0800fa1c4f965ee4211917fe3016a021a02080000003008000000cb002ef288001e8480001e84808a2000100074401c1937c0cc9",
            ),
            (
                (6000, 4000),
                10,
                "010220000000900000000000b4f000fcfdfafa00000f03a00001001840010c01ffff0220000003009000000300000300b4970240a10001003f4201010220000003009000000300000300b4a000bc0800fa1c4ed965ee4211917fe3016a021a0208000003000800000300cb002ef288001e8480001e848080a2000100074401c1933c0cc9",
            ),
        ] {
            let config = bytes(hex);
            validate(&config, size, depth).unwrap();
            assert!(validate(&config, size, 18 - depth).is_err());
            assert!(validate(&config, (size.0 + 2, size.1), depth).is_err());
            assert!(validate(&config, (size.0, size.1 + 2), depth).is_err());
            for n in 0..config.len() {
                assert!(validate(&config[..n], size, depth).is_err());
            }
        }
    }

    #[test]
    fn rejects_malformed_configuration_and_parameter_set_conflicts() {
        let valid = bytes(RB8);
        let check = |data: &[u8]| assert!(validate(data, (256, 256), 8).is_err());
        for i in [
            0,
            1,
            2,
            12,
            16,
            17,
            18,
            21,
            22,
            23,
            25,
            26,
            27,
            28,
            29,
            34,
            52,
            54,
            56,
            57,
            58,
            60,
            valid.len() - 7,
            valid.len() - 1,
        ] {
            let mut bad = valid.clone();
            bad[i] ^= 1;
            check(&bad);
        }
        let mut extra = valid.clone();
        extra.extend_from_slice(&valid[23..52]);
        check(&extra);
        for payload in [&[0, 0, 1][..], &[0, 0, 2], &[0, 0, 3], &[0, 0, 3, 4]] {
            let mut array = vec![0xa0, 0, 1, 0, 2 + payload.len() as u8, 64, 1];
            array.extend_from_slice(payload);
            assert!(parameter_set(&mut array.as_slice(), 32).is_err());
        }
    }

    #[test]
    fn rejects_hdr_full_range_and_wrong_matrix() {
        // VUI offsets from trace_headers, including two-byte NAL header and
        // accounting for three emulation-prevention bytes before the VUI.
        let valid = bytes(RB8);
        for (bit, xor) in [
            (235usize, 1u8),
            (237, 1 ^ 9),
            (245, 13 ^ 16),
            (245, 13 ^ 18),
            (253, 1 ^ 6),
            (265, 1),
        ] {
            let mut bad = valid.clone();
            let len = if bit == 235 || bit == 265 { 1 } else { 8 };
            for i in 0..len {
                let pos = bit + i;
                bad[57 + 3 + pos / 8] ^= ((xor >> (len - i - 1)) & 1) << (7 - pos % 8);
            }
            assert!(validate(&bad, (256, 256), 8).is_err(), "{bit}");
        }
    }
}
