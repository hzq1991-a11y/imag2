//! Integer RGB strips and single-channel CFA16 rasters in JPEG XL codestreams.
use super::super::{INITIAL_BUFFER, JXL_CONTAINER_SIGNATURE, JxlBackend, MAX_OUTPUT_BUFFER};
use super::*;

const CODESTREAM: &[u8] = b"\xff\x0a";

#[derive(Clone, Copy)]
enum Samples {
    Rgb { bits: u8, little: bool },
    Cfa16,
}

impl Samples {
    fn layout(self, width: u32, height: u32) -> Result<(PixelFormat, usize, u8)> {
        let (channels, bits, little) = match self {
            Self::Rgb { bits, little } => (3, bits, little),
            Self::Cfa16 => (1, 16, true),
        };
        if width == 0 || height == 0 || !matches!(bits, 8 | 12 | 16) {
            return Err(unsupported(match self {
                Self::Rgb { .. } => "JPEG XL strips require nonempty RGB8, RGB12 or RGB16",
                Self::Cfa16 => "JPEG XL CFA16 requires nonempty dimensions",
            }));
        }
        // RGB12 uses right-aligned UINT16 samples, unpacked by the TIFF caller.
        let len = raster_len(width, height, channels * u32::from(bits.div_ceil(8)))?;
        if len as u64 > MAX_OUTPUT_BUFFER {
            return Err(budget_error(
                "JPEG XL strip exceeds the raster buffer limit",
            ));
        }
        let format = PixelFormat {
            num_channels: channels,
            data_type: if bits == 8 { 2 } else { 3 }, // JXL_TYPE_UINT8 / UINT16
            endianness: if little { 1 } else { 2 },   // JXL_LITTLE_ENDIAN / BIG_ENDIAN
            align: 0,
        };
        Ok((format, len, bits))
    }
}

fn check_rgb12(bytes: &[u8], little: bool, cancel: &CancellationToken) -> Result<()> {
    let high = usize::from(little);
    for block in bytes.chunks(SCAN_PIXELS * 6) {
        cancel.check()?;
        if block
            .as_chunks::<2>()
            .0
            .iter()
            .any(|pair| pair[high] > 0x0f)
        {
            return Err(source_error("JPEG XL RGB12 strip sample exceeds 4095"));
        }
    }
    Ok(())
}

impl JxlBackend {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_strip(
        &self,
        pixels: &[u8],
        width: u32,
        height: u32,
        bits: u8,
        little: bool,
        effort: u8,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        self.encode_segment(
            pixels,
            (width, height),
            Samples::Rgb { bits, little },
            effort,
            threads,
            cancel,
        )
    }

    /// Single-plane sensor samples already in the caller's chosen order, UINT16 LE.
    pub(crate) fn encode_cfa(
        &self,
        bytes: &[u8],
        width: u32,
        height: u32,
        effort: u8,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        self.encode_segment(
            bytes,
            (width, height),
            Samples::Cfa16,
            effort,
            threads,
            cancel,
        )
    }

    fn encode_segment(
        &self,
        pixels: &[u8],
        (width, height): (u32, u32),
        samples: Samples,
        effort: u8,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        cancel.check()?;
        let (format, expected, bits) = samples.layout(width, height)?;
        if pixels.len() != expected {
            return Err(source_error(match samples {
                Samples::Rgb { .. } => "JPEG XL strip length does not match RGB layout",
                Samples::Cfa16 => "JPEG XL CFA length does not match UINT16 layout",
            }));
        }
        if !(1..=9).contains(&effort) {
            return Err(Error::Invalid("JPEG XL effort must be 1..9".into()));
        }
        if let Samples::Rgb { bits: 12, little } = samples {
            check_rgb12(pixels, little, cancel)?;
        }
        let prepared = PreparedInput {
            bytes: Cow::Borrowed(pixels),
            format,
            bits: u32::from(bits),
            has_alpha: false,
        };
        let limit = expected
            .saturating_mul(3)
            .saturating_add(INITIAL_BUFFER)
            .min(MAX_OUTPUT_BUFFER as usize);
        // The structured gray or RGB label entails no conversion: lossless mode sets
        // uses_original_profile and passes these exact bytes to AddImageFrame.
        let encoded = self.pixels()?.encode_prepared(
            prepared,
            (width, height),
            None,
            100,
            true,
            effort,
            limit,
            threads,
            cancel,
        )?;
        bare_codestream(encoded)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn decode_strip(
        &self,
        encoded: &[u8],
        width: u32,
        height: u32,
        bits: u8,
        little: bool,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        self.decode_dng_segment(encoded, width, height, bits, little, threads, cancel, false)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn decode_dng_segment(
        &self,
        encoded: &[u8],
        width: u32,
        height: u32,
        bits: u8,
        little: bool,
        threads: usize,
        cancel: &CancellationToken,
        reconstruction: bool,
    ) -> Result<Vec<u8>> {
        self.decode_segment(
            encoded,
            (width, height),
            Samples::Rgb { bits, little },
            threads,
            cancel,
            reconstruction,
        )
    }

    pub(crate) fn decode_cfa(
        &self,
        encoded: &[u8],
        width: u32,
        height: u32,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let bare = if encoded.starts_with(JXL_CONTAINER_SIGNATURE) {
            bare_codestream(encoded.to_vec())?
        } else {
            encoded.to_vec()
        };
        self.decode_segment(
            &bare,
            (width, height),
            Samples::Cfa16,
            threads,
            cancel,
            false,
        )
    }

    fn decode_segment(
        &self,
        encoded: &[u8],
        (width, height): (u32, u32),
        samples: Samples,
        threads: usize,
        cancel: &CancellationToken,
        reconstruction: bool,
    ) -> Result<Vec<u8>> {
        cancel.check()?;
        let (format, expected, bits) = samples.layout(width, height)?;
        if matches!(samples, Samples::Cfa16) && encoded.len() as u64 > MAX_OUTPUT_BUFFER {
            return Err(budget_error("JPEG XL CFA input exceeds the buffer limit"));
        }
        if !encoded.starts_with(if reconstruction {
            JXL_CONTAINER_SIGNATURE
        } else {
            CODESTREAM
        }) {
            return Err(unsupported("incorrect JPEG XL segment wrapper"));
        }
        let api = self.pixels()?;
        let runner = Runner::new(&api.threads, threads)?;
        let decoder = Decoder::new(&api.base)?;
        let dec = decoder.pointer.as_ptr();
        api.start_decoder(dec, &runner, encoded, DecodeMode::Strip)?;
        // No orientation normalization, coalescing, profile conversion, or
        // implicit resizing. Validate both headers before allocating output.
        for event in [BASIC_INFO, FRAME] {
            cancel.check()?;
            // SAFETY: decoder, input and runner live through decode_raster.
            let status = unsafe { (api.base.decoder_process_input)(dec) };
            cancel.check()?;
            if status != event {
                return Err(source_error(format!(
                    "expected JPEG XL strip event {event:#x}, got {status:#x}"
                )));
            }
            if event == BASIC_INFO {
                let mut info = BasicInfo::default();
                decoder_status(
                    unsafe { (api.decoder_get_basic_info)(dec, &mut info) },
                    "GetBasicInfo(strip)",
                )?;
                if info.xsize != width
                    || info.ysize != height
                    || info.bits_per_sample != u32::from(bits)
                    || info.exponent_bits_per_sample != 0
                    || info.num_color_channels != format.num_channels
                    || info.num_extra_channels != 0
                    || info.alpha_bits != 0
                    || info.uses_original_profile != 1
                    || info.have_container != i32::from(reconstruction)
                    || info.have_animation != 0
                    || info.have_preview != 0
                    || info.orientation != 1
                {
                    let color = match samples {
                        Samples::Rgb { .. } => "RGB",
                        Samples::Cfa16 => "Gray",
                    };
                    return Err(unsupported(format!(
                        "JPEG XL strip must be a single untransformed {width}x{height} {color}{bits} raster"
                    )));
                }
            } else {
                let mut frame = FrameHeader::default();
                decoder_status(
                    unsafe { (api.decoder_get_frame_header)(dec, &mut frame) },
                    "GetFrameHeader(strip)",
                )?;
                validate_frame(&frame, width, height)?;
            }
        }
        api.decode_raster(decoder, format, bits, expected, false, cancel)
            .map(|(bytes, _)| bytes)
    }
}

// libjxl 0.13.0 forces a Level 10 container for lossless 16-bit data even with
// UseContainer(false). Accept only the exact single-frame wrapper produced
// here: signature, ftyp v0, jxll 10, one bounded jxlc covering the remainder.
pub(super) fn bare_codestream(mut output: Vec<u8>) -> Result<Vec<u8>> {
    if output.starts_with(CODESTREAM) {
        return Ok(output);
    }
    let invalid = || Error::Processing("unexpected libjxl strip container".into());
    let jxlc = output
        .strip_prefix(JXL_CONTAINER_SIGNATURE)
        .and_then(|b| b.strip_prefix(b"\0\0\0\x14ftypjxl \0\0\0\0jxl "))
        .and_then(|b| b.strip_prefix(b"\0\0\0\x09jxll\x0a"))
        .ok_or_else(invalid)?;
    let (size, payload) = jxlc.split_first_chunk::<4>().ok_or_else(invalid)?;
    if !payload.starts_with(b"jxlc\xff\x0a") || u32::from_be_bytes(*size) as usize != jxlc.len() {
        return Err(invalid());
    }
    let offset = output.len() - jxlc.len() + 8;
    output.drain(..offset);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_layout_rejects_empty_unsupported_and_overflowing_rasters() {
        let layout =
            |width, height, bits, little| Samples::Rgb { bits, little }.layout(width, height);
        assert!(layout(0, 1, 8, true).is_err());
        assert!(layout(1, 0, 16, false).is_err());
        assert!(layout(1, 1, 10, false).is_err());
        assert_eq!(layout(5, 1, 12, false).unwrap().1, 30);
        assert_eq!(
            layout(u32::MAX, u32::MAX, 16, true).unwrap_err().kind(),
            ErrorKind::BudgetExceeded
        );
        assert_eq!(layout(5, 1, 16, true).unwrap().1, 30);
        assert!(Samples::Cfa16.layout(0, 1).is_err());
        assert!(Samples::Cfa16.layout(1, 0).is_err());
        assert_eq!(
            Samples::Cfa16
                .layout(u32::MAX, u32::MAX)
                .unwrap_err()
                .kind(),
            ErrorKind::BudgetExceeded
        );
        let (format, len, bits) = Samples::Cfa16.layout(5, 3).unwrap();
        assert_eq!(
            (
                format.num_channels,
                format.data_type,
                format.endianness,
                len,
                bits
            ),
            (1, 3, 1, 30, 16)
        );
    }

    #[test]
    fn only_extract_one_complete_level_10_codestream() {
        let mut boxed = JXL_CONTAINER_SIGNATURE.to_vec();
        boxed.extend_from_slice(b"\0\0\0\x14ftypjxl \0\0\0\0jxl \0\0\0\x09jxll\x0a");
        boxed.extend_from_slice(b"\0\0\0\x0bjxlc\xff\x0a\x42");
        for end in 0..boxed.len() {
            assert!(bare_codestream(boxed[..end].to_vec()).is_err());
        }
        assert_eq!(bare_codestream(boxed.clone()).unwrap(), b"\xff\x0a\x42");
        boxed.push(0);
        assert!(bare_codestream(boxed).is_err());
    }
}
