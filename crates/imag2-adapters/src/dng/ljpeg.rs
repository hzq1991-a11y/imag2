//! Single-scan, full-resolution Huffman lossless JPEG for DNG 1.1 and later.
//! A JPEG component need not be a TIFF channel. Preserve frame order and
//! validate the total sample count before flattening the decoded segment.
use super::*;
use imag2_core::CancellationToken;

const HEADER_LIMIT: usize = 64 * 1024;

fn unsupported(reason: &str) -> Error {
    Error::coded(
        ErrorKind::UnsupportedFormat,
        format!("DNG lossless JPEG: {reason}"),
    )
}

fn take<'a>(src: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (bytes, rest) = src
        .split_at_checked(n)
        .ok_or_else(|| invalid("truncated lossless JPEG header or header exceeds 64 KiB"))?;
    *src = rest;
    Ok(bytes)
}

fn marker(src: &mut &[u8]) -> Result<u8> {
    if src.first() != Some(&0xff) {
        return Err(invalid("expected JPEG marker"));
    }
    // Bound optional fill even for markers outside the header.
    let n = src
        .iter()
        .take(HEADER_LIMIT)
        .position(|&b| b != 0xff)
        .ok_or_else(|| invalid("unterminated JPEG marker"))?;
    let code = src[n];
    *src = &src[n + 1..];
    Ok(code)
}

#[derive(Clone, Copy)]
struct Huffman<'a> {
    counts: &'a [u8],
    symbols: &'a [u8],
    // For short codes, map the next byte directly to (length, category).
    fast: [(u8, u8); 256],
}

impl<'a> Huffman<'a> {
    fn parse(src: &mut &'a [u8]) -> Result<Self> {
        let counts = take(src, 16)?;
        let n = counts.iter().map(|&v| usize::from(v)).sum();
        if !(1..=17).contains(&n) {
            return Err(invalid("invalid lossless JPEG Huffman table size"));
        }
        let symbols = take(src, n)?;
        let mut seen = 0u32;
        let mut fast = [(0, 0); 256];
        let mut code = 0usize;
        let mut values = symbols.iter();
        for (i, &count) in counts.iter().enumerate() {
            let len = i + 1;
            code <<= 1;
            // JPEG reserves the all-ones code for entropy padding.
            if code + usize::from(count) >= 1 << len {
                return Err(invalid("oversubscribed JPEG Huffman table"));
            }
            for &symbol in values.by_ref().take(usize::from(count)) {
                if symbol > 16 || seen & (1 << symbol) != 0 {
                    return Err(invalid("invalid or duplicate JPEG difference category"));
                }
                seen |= 1 << symbol;
                if len <= 8 {
                    let size = 1 << (8 - len);
                    fast[code * size..(code + 1) * size].fill((len as u8, symbol));
                }
                code += 1;
            }
        }
        Ok(Self {
            counts,
            symbols,
            fast,
        })
    }

    #[inline]
    fn category(&self, stream: &mut Entropy<'_>) -> Result<u8> {
        stream.fill(8);
        if stream.left >= 8 {
            let prefix = (stream.bits >> (stream.left - 8)) as u8;
            let (len, category) = self.fast[usize::from(prefix)];
            if len != 0 {
                stream.left -= len;
                return Ok(category);
            }
        }
        // Long codes, or the last partial byte before a marker.
        let mut code = 0usize;
        let mut base = 0;
        for &count in self.counts {
            code = (code << 1) | stream.read(1)? as usize;
            let count = usize::from(count);
            if code < count {
                return Ok(self.symbols[base + code]);
            }
            code -= count;
            base += count;
        }
        Err(invalid("undefined lossless JPEG Huffman code"))
    }

    #[inline]
    fn difference(&self, stream: &mut Entropy<'_>) -> Result<i32> {
        let n = self.category(stream)?;
        match n {
            0 => Ok(0),
            // T.81 H.1.2.2 and DNG >= 1.1: no additional bits follow.
            16 => Ok(-32768),
            _ => {
                let value = stream.read(n)? as i32;
                Ok(if value < 1 << (n - 1) {
                    value + 1 - (1 << n)
                } else {
                    value
                })
            }
        }
    }
}

struct Entropy<'a> {
    src: &'a [u8],
    bits: u32,
    left: u8,
}

impl Entropy<'_> {
    #[inline]
    fn fill(&mut self, n: u8) {
        while self.left < n {
            let Some((&byte, mut rest)) = self.src.split_first() else {
                break;
            };
            if byte == 0xff {
                // Leave actual markers for the restart/EOI check.
                let Some(tail) = rest.strip_prefix(&[0]) else {
                    break;
                };
                rest = tail;
            }
            self.src = rest;
            self.bits = (self.bits << 8) | u32::from(byte);
            self.left += 8;
        }
    }

    #[inline]
    fn read(&mut self, n: u8) -> Result<u32> {
        self.fill(n);
        if self.left < n {
            return Err(invalid("truncated lossless JPEG entropy data"));
        }
        self.left -= n;
        Ok((self.bits >> self.left) & ((1 << n) - 1))
    }

    fn finish_interval(&mut self, expected: u8) -> Result<()> {
        let mask = (1 << self.left) - 1;
        if self.left > 7 || self.bits & mask != mask || marker(&mut self.src)? != expected {
            return Err(invalid(
                "invalid lossless JPEG padding, restart marker or EOI",
            ));
        }
        self.left = 0;
        Ok(())
    }
}

struct Scan<'a> {
    width: usize,
    height: usize,
    precision: u8,
    channels: usize,
    // (SOF position, DC table) in entropy scan order.
    components: [(usize, usize); 4],
    tables: [Option<Huffman<'a>>; 4],
    predictor: u8,
    restart_rows: usize,
    entropy: &'a [u8],
}

fn header(data: &[u8], samples: u64, bits: u8) -> Result<Scan<'_>> {
    if !(8..=16).contains(&bits) {
        return Err(unsupported("expected 8 to 16 bits per sample"));
    }
    if samples > MAX_DECODED_BYTES / if bits == 8 { 1 } else { 2 } {
        return Err(budget("lossless JPEG exceeds DNG decoded byte limit"));
    }
    let limit = data.len().min(HEADER_LIMIT);
    let mut src = &data[..limit];
    if take(&mut src, 2)? != [0xff, 0xd8] {
        return Err(invalid("missing JPEG SOI"));
    }
    let mut frame = None;
    let mut tables = [None; 4];
    let mut restart = 0;
    loop {
        let code = marker(&mut src)?;
        if !matches!(code, 0xc3 | 0xc4 | 0xda | 0xdd | 0xe0..=0xef | 0xfe) {
            return Err(unsupported(
                "expected SOF3 lossless JPEG with in-stream DC tables",
            ));
        }
        let length = take(&mut src, 2)?;
        let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
        if length < 2 {
            return Err(invalid("invalid JPEG marker length"));
        }
        let mut body = take(&mut src, length - 2)?;
        match code {
            0xc3 => {
                if frame.is_some() || body.len() < 6 {
                    return Err(invalid("duplicate or truncated JPEG SOF3"));
                }
                let height = usize::from(u16::from_be_bytes([body[1], body[2]]));
                let width = usize::from(u16::from_be_bytes([body[3], body[4]]));
                let channels = usize::from(body[5]);
                if !(8..=bits).contains(&body[0]) || !(1..=4).contains(&channels) {
                    return Err(unsupported("SOF3 precision or component count"));
                }
                if width == 0
                    || height == 0
                    || body.len() != 6 + 3 * channels
                    || width as u64 * height as u64 * channels as u64 != samples
                {
                    return Err(invalid(
                        "JPEG SOF3 dimensions do not match DNG sample count",
                    ));
                }
                let mut ids = [0; 4];
                for (i, component) in body[6..].as_chunks::<3>().0.iter().enumerate() {
                    if ids[..i].contains(&component[0]) {
                        return Err(invalid("duplicate JPEG frame component"));
                    }
                    if component[1..] != [0x11, 0] {
                        return Err(unsupported("subsampling or quantization in SOF3"));
                    }
                    ids[i] = component[0];
                }
                frame = Some((width, height, body[0], channels, ids));
            }
            0xc4 => {
                if body.is_empty() {
                    return Err(invalid("empty JPEG DHT"));
                }
                while !body.is_empty() {
                    let id = usize::from(take(&mut body, 1)?[0]);
                    let table = tables
                        .get_mut(id)
                        .ok_or_else(|| unsupported("expected DC Huffman table 0..3"))?;
                    *table = Some(Huffman::parse(&mut body)?);
                }
            }
            0xdd => {
                if body.len() != 2 {
                    return Err(invalid("invalid JPEG restart interval length"));
                }
                restart = usize::from(u16::from_be_bytes([body[0], body[1]]));
            }
            0xda => {
                let (width, height, precision, channels, ids) =
                    frame.ok_or_else(|| invalid("JPEG SOS before SOF3"))?;
                if body.len() != 4 + 2 * channels || usize::from(body[0]) != channels {
                    return Err(unsupported("expected a single complete JPEG scan"));
                }
                let mut components = [(0, 0); 4];
                let mut seen = [false; 4];
                let end = 1 + channels * 2;
                for (i, pair) in body[1..end].as_chunks::<2>().0.iter().enumerate() {
                    let slot = ids[..channels]
                        .iter()
                        .position(|&id| id == pair[0])
                        .ok_or_else(|| invalid("unknown JPEG scan component"))?;
                    let table = usize::from(pair[1] >> 4);
                    if seen[slot]
                        || pair[1] & 15 != 0
                        || !matches!(tables.get(table), Some(Some(_)))
                    {
                        return Err(invalid(
                            "duplicate JPEG scan component or invalid table selector",
                        ));
                    }
                    seen[slot] = true;
                    components[i] = (slot, table);
                }
                let predictor = body[end];
                if !(1..=7).contains(&predictor) || body[end + 1..] != [0, 0] {
                    return Err(unsupported(
                        "invalid predictor or nonzero point transform in SOF3",
                    ));
                }
                if !restart.is_multiple_of(width) {
                    return Err(unsupported("restart interval must span complete JPEG rows"));
                }
                return Ok(Scan {
                    width,
                    height,
                    precision,
                    channels,
                    components,
                    tables,
                    predictor,
                    restart_rows: restart / width,
                    entropy: &data[limit - src.len()..],
                });
            }
            _ => {} // APPn and COM
        }
    }
}

pub(super) fn probe(data: &[u8], samples: u64, bits: u8) -> Result<()> {
    header(data, samples, bits).map(|_| ())
}

#[inline]
fn predict(selector: u8, a: u16, b: u16, c: u16) -> i32 {
    let (a, b, c) = (i32::from(a), i32::from(b), i32::from(c));
    match selector {
        1 => a,
        2 => b,
        3 => c,
        4 => a + b - c,
        5 => a + ((b - c) >> 1),
        6 => b + ((a - c) >> 1),
        _ => (a + b) >> 1,
    }
}

pub(super) fn decode(
    data: &[u8],
    samples: u64,
    bits: u8,
    order: ByteOrder,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    cancel.check()?;
    let scan = header(data, samples, bits)?;
    if (scan.entropy.len().saturating_sub(2) as u64) < samples.div_ceil(8) {
        return Err(invalid("too little JPEG entropy data for DNG segment"));
    }
    let mut stream = Entropy {
        src: scan.entropy,
        bits: 0,
        left: 0,
    };
    let mut out = Vec::new();
    let size = samples * if bits == 8 { 1 } else { 2 };
    out.try_reserve_exact(
        usize::try_from(size).map_err(|_| budget("JPEG output exceeds address space"))?,
    )
    .map_err(|_| budget("cannot allocate lossless JPEG output"))?;
    // One previous row is sufficient, at most 65535 * 8 bytes.
    let mut row = vec![[0u16; 4]; scan.width];
    let mut restart = 0xd0;
    for y in 0..scan.height {
        cancel.check()?;
        let first_row = y == 0 || (scan.restart_rows != 0 && y.is_multiple_of(scan.restart_rows));
        if first_row && y != 0 {
            stream.finish_interval(restart)?;
            restart = 0xd0 + ((restart + 1) & 7);
        }
        let mut left = [0; 4];
        let mut corner = [0; 4];
        for (x, above) in row.iter_mut().enumerate() {
            let mut current = [0; 4];
            for &(slot, id) in &scan.components[..scan.channels] {
                let prediction = match (first_row, x == 0) {
                    (true, true) => 1 << (scan.precision - 1),
                    (true, false) => i32::from(left[slot]),
                    (false, true) => i32::from(above[slot]),
                    _ => predict(scan.predictor, left[slot], above[slot], corner[slot]),
                };
                let table = scan.tables[id].as_ref().expect("validated SOS table");
                // T.81 lossless arithmetic wraps modulo 2^16, including for
                // predictors that overshoot the range of the source samples.
                let sample = (prediction + table.difference(&mut stream)?) as u16;
                if u32::from(sample) >= 1 << scan.precision {
                    return Err(invalid("lossless JPEG sample exceeds frame precision"));
                }
                current[slot] = sample;
            }
            for &sample in &current[..scan.channels] {
                if bits == 8 {
                    out.push(sample as u8);
                } else {
                    out.extend_from_slice(&match order {
                        ByteOrder::Little => sample.to_le_bytes(),
                        ByteOrder::Big => sample.to_be_bytes(),
                    });
                }
            }
            corner = *above;
            *above = current;
            left = current;
        }
    }
    stream.finish_interval(0xd9)?;
    if !stream.src.is_empty() {
        return Err(invalid("trailing data after lossless JPEG EOI"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The entropy bytes in each fixture are hand-coded, independent of the
    // decoder's predictor arithmetic, Huffman builder and marker handling.
    fn segment(dst: &mut Vec<u8>, marker: u8, payload: &[u8]) {
        dst.extend([0xff, marker]);
        dst.extend((payload.len() as u16 + 2).to_be_bytes());
        dst.extend(payload);
    }

    fn table(id: u8, length: usize, symbols: &[u8]) -> Vec<u8> {
        let mut body = vec![0; 17];
        body[0] = id;
        body[length] = symbols.len() as u8;
        body.extend(symbols);
        body
    }

    fn jpeg(frame: &[u8], tables: &[u8], scan: &[u8], entropy: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xd8];
        segment(&mut bytes, 0xc3, frame);
        segment(&mut bytes, 0xc4, tables);
        segment(&mut bytes, 0xda, scan);
        bytes.extend(entropy);
        bytes.extend([0xff, 0xd9]);
        bytes
    }

    const MONO: &[u8] = &[8, 0, 1, 0, 1, 1, 9, 0x11, 0];
    const SCAN: &[u8] = &[1, 9, 0, 1, 0, 0];

    fn unpack(data: &[u8], samples: u64, bits: u8) -> Result<Vec<u8>> {
        decode(
            data,
            samples,
            bits,
            ByteOrder::Big,
            &CancellationToken::default(),
        )
    }

    #[test]
    fn all_predictors_and_signed_differences() {
        let mut frame = MONO.to_vec();
        frame[2] = 2;
        frame[4] = 2;
        for (i, last) in [128, 127, 129, 126, 127, 126, 127].into_iter().enumerate() {
            let mut scan = SCAN.to_vec();
            scan[3] = i as u8 + 1;
            // 011 1001 010 00, differences +1, -2, -1, 0.
            let data = jpeg(&frame, &table(0, 2, &[0, 1, 2]), &scan, &[0x72, 0x8f]);
            assert_eq!(unpack(&data, 4, 8).unwrap(), [129, 127, 128, last]);
        }
    }

    #[test]
    fn reordered_scan_and_right_aligned_output() {
        let mut tables = table(0, 1, &[0]);
        tables.extend(table(1, 1, &[1]));
        let data = jpeg(
            &[12, 0, 1, 0, 2, 2, 9, 0x11, 0, 3, 0x11, 0],
            &tables,
            &[2, 3, 0x10, 9, 0, 1, 0, 0],
            &[0x43],
        );
        assert_eq!(unpack(&data, 4, 12).unwrap(), [8, 0, 8, 1, 8, 0, 8, 0]);
        assert_eq!(
            decode(
                &data,
                4,
                12,
                ByteOrder::Little,
                &CancellationToken::default()
            )
            .unwrap(),
            [0, 8, 1, 8, 0, 8, 0, 8]
        );
        assert!(probe(&data, 2, 12).is_err());
        assert!(probe(&data, 4, 8).is_err());
        assert_eq!(unpack(&data, 4, 16).unwrap(), [8, 0, 8, 1, 8, 0, 8, 0]);
    }

    #[test]
    fn precision_controls_prediction_and_range_inside_wider_containers() {
        for bits in [8, 12, 14, 16] {
            let mut frame = MONO.to_vec();
            frame[0] = bits;
            let data = jpeg(&frame, &table(0, 1, &[0]), SCAN, &[0x7f]);
            assert_eq!(
                unpack(&data, 1, 16).unwrap(),
                (1u16 << (bits - 1)).to_be_bytes()
            );
        }
        let data = jpeg(MONO, &table(0, 1, &[8]), SCAN, &[0x7f, 0xff, 0]);
        assert!(unpack(&data, 1, 16).is_err());
    }

    #[test]
    fn category_16_has_no_magnitude_bits_and_wraps() {
        let mut frame = MONO.to_vec();
        frame[0] = 16;
        frame[4] = 3;
        let data = jpeg(&frame, &table(0, 2, &[16, 0]), SCAN, &[0x13]);
        assert_eq!(unpack(&data, 3, 16).unwrap(), [0, 0, 0, 0, 128, 0]);
    }

    #[test]
    fn handles_long_codes_and_stuffed_bytes() {
        let data = jpeg(MONO, &table(0, 9, &[0]), SCAN, &[0, 0x7f]);
        assert_eq!(unpack(&data, 1, 8).unwrap(), [128]);
        let mut frame = MONO.to_vec();
        frame[0] = 12;
        let data = jpeg(&frame, &table(0, 1, &[8]), SCAN, &[0x7f, 0xff, 0]);
        assert_eq!(unpack(&data, 1, 12).unwrap(), [8, 0xff]);
    }

    #[test]
    fn restart_resets_prediction_and_checks_sequence() {
        let mut frame = MONO.to_vec();
        frame[2] = 3;
        frame[4] = 2;
        let mut data = jpeg(
            &frame,
            &table(0, 1, &[1]),
            SCAN,
            &[0x5f, 0xff, 0xd0, 0x0f, 0xff, 0xd1, 0x5f],
        );
        data.splice(2..2, [0xff, 0xdd, 0, 4, 0, 2]);
        assert_eq!(unpack(&data, 6, 8).unwrap(), [129, 130, 127, 126, 129, 130]);
        let i = data.len() - 4;
        data[i] = 0xd2;
        assert!(unpack(&data, 6, 8).is_err());
        data[7] = 1;
        assert!(probe(&data, 6, 8).is_err());
    }

    #[test]
    fn rejects_truncation_invalid_entropy_and_trailing_data() {
        let dc = table(0, 1, &[0]);
        let mut data = jpeg(MONO, &dc, SCAN, &[0x7f]);
        for n in 0..data.len() {
            assert!(unpack(&data[..n], 1, 8).is_err());
            assert_eq!(probe(&data[..n], 1, 8).is_ok(), n >= data.len() - 3);
        }
        for bad in [&[0x7e][..], &[0xff, 0], &[0x7f, 0], &[0xff, 0xd9]] {
            assert!(unpack(&jpeg(MONO, &dc, SCAN, bad), 1, 8).is_err());
        }
        assert!(
            unpack(
                &jpeg(MONO, &table(0, 1, &[8]), SCAN, &[0x7f, 0xff, 0]),
                1,
                8
            )
            .is_err()
        );
        data.push(0);
        assert!(unpack(&data, 1, 8).is_err());
    }

    #[test]
    fn rejects_lossy_or_malformed_headers_and_obeys_limits() {
        let dc = table(0, 1, &[0]);
        let data = jpeg(MONO, &dc, SCAN, &[0x7f]);
        let cancel = CancellationToken::default();
        cancel.cancel();
        assert!(matches!(
            decode(&data, 1, 8, ByteOrder::Big, &cancel),
            Err(Error::Cancelled)
        ));
        assert!(probe(&data, u64::MAX, 8).is_err());
        for (offset, byte) in [(3, 0xc0), (3, 0xc2), (5, 1), (13, 0x21), (14, 1)] {
            let mut bad = data.clone();
            bad[offset] = byte;
            assert!(probe(&bad, 1, 8).is_err());
        }
        for bad in [
            table(0, 1, &[0, 1]),
            table(0, 2, &[0, 0]),
            table(0, 1, &[17]),
            table(1, 1, &[0]),
        ] {
            assert!(probe(&jpeg(MONO, &bad, SCAN, &[]), 1, 8).is_err());
        }
        for (offset, value) in [(1, 8), (2, 1), (3, 0), (3, 8), (4, 1), (5, 1)] {
            let mut scan = SCAN.to_vec();
            scan[offset] = value;
            assert!(probe(&jpeg(MONO, &dc, &scan, &[]), 1, 8).is_err());
        }
        let mut huge = vec![0xff, 0xd8];
        segment(&mut huge, 0xfe, &vec![0; HEADER_LIMIT - 8]);
        huge.extend(&data[2..]);
        assert!(probe(&huge, 1, 8).is_err());
        assert!(unpack(&huge, 1, 8).is_err());
    }
}
