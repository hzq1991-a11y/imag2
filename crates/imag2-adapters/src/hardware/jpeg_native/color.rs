//! Full-range integer BT.601, deliberately separate from HEIF limited BT.709.
//! Each worker owns whole luma row pairs plus their single interleaved UV row.
use super::{buffer, lengths};
use imag2_core::{CancellationToken, Error, Result};
use image::RgbImage;

fn clamp(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

fn avx2_accelerated() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        // Benchmark-only switch: production builds do not contain this branch.
        #[cfg(test)]
        if std::env::var_os("IMAG2_JPEG_COLOR_FORCE_SCALAR").is_some() {
            return false;
        }
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

fn worker_count(pixels: usize, rows: usize, threads: usize) -> usize {
    threads
        .clamp(1, 64)
        .min(rows / 2)
        .min((pixels / (512 * 1024)).max(1))
}

/// Include the calling thread in the limit. Joining every worker explicitly
/// preserves ordinary Result errors even when cancellation or spawning fails.
fn bands(
    width: usize,
    rows: usize,
    threads: usize,
    mut output: &mut [u8],
    mut uv: &mut [u8],
    convert: impl Fn(usize, &mut [u8], &mut [u8]) -> Result<()> + Sync,
) -> Result<()> {
    let count = worker_count(width * rows, rows, threads);
    if count <= 1 {
        return convert(0, output, uv);
    }
    let height = rows.div_ceil(count).next_multiple_of(2);
    let y_step = output.len() / rows * height;
    let uv_step = uv.len() / (rows / 2) * (height / 2);
    let convert = &convert;
    std::thread::scope(move |scope| {
        let mut handles = Vec::with_capacity(count - 1);
        let mut offset = 0;
        let mut result = Ok(());
        while output.len() > y_step {
            let (y, rest) = output.split_at_mut(y_step);
            let (chroma, tail) = uv.split_at_mut(uv_step);
            output = rest;
            uv = tail;
            let band_offset = offset;
            offset += height;
            match std::thread::Builder::new()
                .spawn_scoped(scope, move || convert(band_offset, y, chroma))
            {
                Ok(handle) => handles.push(handle),
                Err(error) => {
                    result = Err(error.into());
                    break;
                }
            }
        }
        if result.is_ok() {
            result = convert(offset, output, uv);
        }
        for handle in handles {
            let joined = match handle.join() {
                Ok(result) => result,
                Err(_) => Err(Error::Processing(
                    "JPEG color conversion worker panicked".into(),
                )),
            };
            if result.is_ok() {
                result = joined;
            }
        }
        result
    })
}

pub(super) fn pack(
    image: &RgbImage,
    threads: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    cancel.check()?;
    let (width, height) = image.dimensions();
    let (rgb_len, raw_len) = lengths(width, height)?;
    if image.as_raw().len() != rgb_len {
        return Err(Error::Invalid("invalid JPEG RGB input length".into()));
    }
    let (w, h) = (width as usize, height as usize);
    let source = image.as_raw();
    let mut raw = buffer(raw_len)?;
    let (luma, chroma) = raw.split_at_mut(w * h);
    #[cfg(target_arch = "x86_64")]
    let avx2 = avx2_accelerated();
    bands(w, h, threads, luma, chroma, |offset, luma, chroma| {
        #[cfg(target_arch = "x86_64")]
        if avx2 {
            // SAFETY: runtime AVX2/OS support passed, and `lengths` checked
            // both output bands. `offset` and rows are even from `bands`.
            unsafe { pack_band_avx2(&source[offset * w * 3..], w, luma, chroma, cancel)? };
            return Ok(());
        }
        let source = &source[offset * w * 3..];
        for y in (0..luma.len() / w).step_by(2) {
            for row in y..y + 2 {
                cancel.check()?;
                for x in 0..w {
                    let index = (row * w + x) * 3;
                    let r = i32::from(source[index]);
                    let g = i32::from(source[index + 1]);
                    let b = i32::from(source[index + 2]);
                    luma[row * w + x] = clamp((19595 * r + 38470 * g + 7471 * b + 32768) >> 16);
                }
            }
            cancel.check()?;
            for x in (0..w).step_by(2) {
                let mut red = 0;
                let mut green = 0;
                let mut blue = 0;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let index = ((y + dy) * w + x + dx) * 3;
                        red += i32::from(source[index]);
                        green += i32::from(source[index + 1]);
                        blue += i32::from(source[index + 2]);
                    }
                }
                let index = y / 2 * w + x;
                chroma[index] =
                    clamp(128 + ((-11059 * red - 21709 * green + 32768 * blue + 131072) >> 18));
                chroma[index + 1] =
                    clamp(128 + ((32768 * red - 27439 * green - 5329 * blue + 131072) >> 18));
            }
        }
        Ok(())
    })?;
    cancel.check()?;
    Ok(raw)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn pack_band_avx2(
    source: &[u8],
    w: usize,
    luma: &mut [u8],
    chroma: &mut [u8],
    cancel: &CancellationToken,
) -> Result<()> {
    use std::arch::x86_64::*;

    let pixels = _mm256_setr_epi32(0, 3, 6, 9, 12, 15, 18, 21);
    let low8 = _mm256_set1_epi32(255);
    let even = _mm256_setr_epi32(0, 2, 4, 6, 0, 2, 4, 6);
    let odd = _mm256_setr_epi32(1, 3, 5, 7, 1, 3, 5, 7);
    let zero = _mm256_setzero_si256();
    let max = _mm256_set1_epi32(255);
    let rounding = _mm256_set1_epi32(32768);
    let u_rounding = _mm256_set1_epi32(131072);
    let midpoint = _mm256_set1_epi32(128);
    let u_r = _mm256_set1_epi32(-11059);
    let u_g = _mm256_set1_epi32(-21709);
    let v_g = _mm256_set1_epi32(-27439);
    let v_b = _mm256_set1_epi32(-5329);
    let u_b_v_r = _mm256_set1_epi32(32768);
    let bytes_zero = _mm_setzero_si128();
    let rows = luma.len() / w;

    for y in (0..rows).step_by(2) {
        cancel.check()?;
        for row in [y, y + 1] {
            let row_ptr = unsafe { source.as_ptr().add(row * w * 3) };
            let mut x = 0usize;
            // Leave at least one whole RGB pixel after the final 32-byte
            // gather's 4-byte load; the short tail uses the scalar formula.
            while x + 8 < w {
                let (r, g, b) = unsafe {
                    let words =
                        _mm256_i32gather_epi32::<1>(row_ptr.add(x * 3).cast::<i32>(), pixels);
                    (
                        _mm256_and_si256(words, low8),
                        _mm256_and_si256(_mm256_srli_epi32(words, 8), low8),
                        _mm256_and_si256(_mm256_srli_epi32(words, 16), low8),
                    )
                };
                let sum = _mm256_add_epi32(
                    _mm256_add_epi32(
                        _mm256_mullo_epi32(r, _mm256_set1_epi32(19595)),
                        _mm256_mullo_epi32(g, _mm256_set1_epi32(38470)),
                    ),
                    _mm256_add_epi32(_mm256_mullo_epi32(b, _mm256_set1_epi32(7471)), rounding),
                );
                let yv = _mm256_min_epi32(_mm256_max_epi32(_mm256_srai_epi32(sum, 16), zero), max);
                let y16 = _mm256_packus_epi32(yv, zero);
                let y8 = _mm256_packus_epi16(y16, zero);
                let combined =
                    _mm_unpacklo_epi32(_mm256_castsi256_si128(y8), _mm256_extracti128_si256(y8, 1));
                unsafe {
                    _mm_storel_epi64(
                        luma.as_mut_ptr().add(row * w + x).cast::<__m128i>(),
                        combined,
                    )
                };
                x += 8;
            }
            for x in x..w {
                let p = (row * w + x) * 3;
                let (r, g, b) = (
                    i32::from(source[p]),
                    i32::from(source[p + 1]),
                    i32::from(source[p + 2]),
                );
                luma[row * w + x] = clamp((19595 * r + 38470 * g + 7471 * b + 32768) >> 16);
            }
        }
        let chroma_row = &mut chroma[y / 2 * w..(y / 2 + 1) * w];
        let top = unsafe { source.as_ptr().add(y * w * 3) };
        let bottom = unsafe { source.as_ptr().add((y + 1) * w * 3) };
        let mut x = 0usize;
        while x + 8 < w {
            let channels = |ptr: *const u8| unsafe {
                let words = _mm256_i32gather_epi32::<1>(ptr.cast::<i32>(), pixels);
                (
                    _mm256_and_si256(words, low8),
                    _mm256_and_si256(_mm256_srli_epi32(words, 8), low8),
                    _mm256_and_si256(_mm256_srli_epi32(words, 16), low8),
                )
            };
            // SAFETY: x + 8 < w leaves a whole next pixel for each gather.
            let ((rt, gt, bt), (rb, gb, bb)) =
                unsafe { (channels(top.add(x * 3)), channels(bottom.add(x * 3))) };
            let pair_sum = |a: __m256i, b: __m256i| {
                let total = _mm256_add_epi32(a, b);
                _mm256_add_epi32(
                    _mm256_permutevar8x32_epi32(total, even),
                    _mm256_permutevar8x32_epi32(total, odd),
                )
            };
            // Lanes 0..3 hold the four 2x2 sums; lanes 4..7 repeat them.
            let red = pair_sum(rt, rb);
            let green = pair_sum(gt, gb);
            let blue = pair_sum(bt, bb);
            let u_base = _mm256_add_epi32(
                _mm256_add_epi32(_mm256_mullo_epi32(red, u_r), _mm256_mullo_epi32(green, u_g)),
                _mm256_mullo_epi32(blue, u_b_v_r),
            );
            let v_base = _mm256_add_epi32(
                _mm256_add_epi32(
                    _mm256_mullo_epi32(red, u_b_v_r),
                    _mm256_mullo_epi32(green, v_g),
                ),
                _mm256_mullo_epi32(blue, v_b),
            );
            let u = _mm256_min_epi32(
                _mm256_max_epi32(
                    _mm256_add_epi32(
                        midpoint,
                        _mm256_srai_epi32(_mm256_add_epi32(u_base, u_rounding), 18),
                    ),
                    zero,
                ),
                max,
            );
            let v = _mm256_min_epi32(
                _mm256_max_epi32(
                    _mm256_add_epi32(
                        midpoint,
                        _mm256_srai_epi32(_mm256_add_epi32(v_base, u_rounding), 18),
                    ),
                    zero,
                ),
                max,
            );
            let u8 = _mm_packus_epi16(
                _mm_packus_epi32(_mm256_castsi256_si128(u), _mm256_castsi256_si128(u)),
                bytes_zero,
            );
            let v8 = _mm_packus_epi16(
                _mm_packus_epi32(_mm256_castsi256_si128(v), _mm256_castsi256_si128(v)),
                bytes_zero,
            );
            let uv = _mm_unpacklo_epi8(u8, v8);
            // SAFETY: x is even and x + 8 <= w-1, so eight UV bytes fit.
            unsafe { _mm_storel_epi64(chroma_row.as_mut_ptr().add(x).cast::<__m128i>(), uv) };
            x += 8;
        }
        for x in (x..w).step_by(2) {
            let mut red = 0;
            let mut green = 0;
            let mut blue = 0;
            for dy in 0..2 {
                for dx in 0..2 {
                    let index = ((y + dy) * w + x + dx) * 3;
                    red += i32::from(source[index]);
                    green += i32::from(source[index + 1]);
                    blue += i32::from(source[index + 2]);
                }
            }
            chroma_row[x] =
                clamp(128 + ((-11059 * red - 21709 * green + 32768 * blue + 131072) >> 18));
            chroma_row[x + 1] =
                clamp(128 + ((32768 * red - 27439 * green - 5329 * blue + 131072) >> 18));
        }
    }
    Ok(())
}

pub(crate) fn unpack(
    raw: &[u8],
    size: (u32, u32),
    threads: usize,
    cancel: &CancellationToken,
) -> Result<RgbImage> {
    cancel.check()?;
    let (width, height) = size;
    let (rgb_len, raw_len) = lengths(width, height)?;
    if raw.len() != raw_len {
        return Err(Error::Processing(
            "JPEG decoder returned an invalid NV12 extent".into(),
        ));
    }
    let (w, h) = (width as usize, height as usize);
    let mut rgb = buffer(rgb_len)?;
    #[cfg(target_arch = "x86_64")]
    let avx2 = avx2_accelerated();
    bands(w, h, threads, &mut rgb, &mut [], |offset, rgb, _| {
        #[cfg(target_arch = "x86_64")]
        if avx2 {
            // SAFETY: the architecture and runtime AVX2/OS feature checks
            // passed, and `lengths` validated the NV12 and RGB extents above.
            unsafe { unpack_band_avx2(raw, w, h, offset, rgb, cancel)? };
            return Ok(());
        }
        for row in 0..rgb.len() / (w * 3) {
            cancel.check()?;
            let y = offset + row;
            for x in 0..w {
                let luma = i32::from(raw[y * w + x]);
                let uv = w * h + y / 2 * w + (x & !1);
                let u = i32::from(raw[uv]) - 128;
                let v = i32::from(raw[uv + 1]) - 128;
                let index = (row * w + x) * 3;
                rgb[index] = clamp(luma + ((91881 * v + 32768) >> 16));
                rgb[index + 1] = clamp(luma - ((22554 * u + 46802 * v + 32768) >> 16));
                rgb[index + 2] = clamp(luma + ((116130 * u + 32768) >> 16));
            }
        }
        Ok(())
    })?;
    cancel.check()?;
    RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| Error::Processing("invalid JPEG RGB extent".into()))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn unpack_band_avx2(
    raw: &[u8],
    w: usize,
    h: usize,
    offset: usize,
    rgb: &mut [u8],
    cancel: &CancellationToken,
) -> Result<()> {
    use std::arch::x86_64::*;

    let zero = _mm256_setzero_si256();
    let max = _mm256_set1_epi32(255);
    let midpoint = _mm256_set1_epi32(128);
    let rounding = _mm256_set1_epi32(32768);
    let red_v = _mm256_set1_epi32(91881);
    let green_u = _mm256_set1_epi32(22554);
    let green_v = _mm256_set1_epi32(46802);
    let blue_u = _mm256_set1_epi32(116130);
    let u_lanes = _mm256_setr_epi32(0, 0, 2, 2, 4, 4, 6, 6);
    let v_lanes = _mm256_setr_epi32(1, 1, 3, 3, 5, 5, 7, 7);
    let r_mix = _mm_setr_epi8(0, 1, 8, 2, 3, 9, 4, 5, 10, 6, 7, 11, -1, -1, -1, -1);
    let bytes_zero = _mm_setzero_si128();

    for row in 0..rgb.len() / (w * 3) {
        cancel.check()?;
        let y = offset + row;
        let lumas = &raw[y * w..(y + 1) * w];
        let chromas = &raw[w * h + (y / 2) * w..w * h + (y / 2 + 1) * w];
        let target = &mut rgb[row * w * 3..(row + 1) * w * 3];
        let mut x = 0usize;
        while x + 8 <= w {
            // SAFETY: x + 8 <= w covers eight luma bytes and eight interleaved
            // chroma bytes for four UV pairs. All loads/stores are unaligned.
            let luma = unsafe {
                let bytes = _mm_loadl_epi64(lumas.as_ptr().add(x).cast::<__m128i>());
                _mm256_cvtepu8_epi32(bytes)
            };
            let (u, v) = unsafe {
                let bytes = _mm_loadl_epi64(chromas.as_ptr().add(x).cast::<__m128i>());
                let lanes = _mm256_cvtepu8_epi32(bytes);
                (
                    _mm256_sub_epi32(_mm256_permutevar8x32_epi32(lanes, u_lanes), midpoint),
                    _mm256_sub_epi32(_mm256_permutevar8x32_epi32(lanes, v_lanes), midpoint),
                )
            };
            // The scalar formulas are frozen here lane-for-lane. Products fit
            // signed i32; arithmetic right shift is the scalar `>>` rounding.
            let r_delta =
                _mm256_srai_epi32(_mm256_add_epi32(_mm256_mullo_epi32(v, red_v), rounding), 16);
            let r = _mm256_min_epi32(_mm256_max_epi32(_mm256_add_epi32(luma, r_delta), zero), max);
            let g_delta = _mm256_add_epi32(
                _mm256_mullo_epi32(u, green_u),
                _mm256_mullo_epi32(v, green_v),
            );
            let g_delta = _mm256_srai_epi32(_mm256_add_epi32(g_delta, rounding), 16);
            let g = _mm256_min_epi32(_mm256_max_epi32(_mm256_sub_epi32(luma, g_delta), zero), max);
            let b_delta = _mm256_srai_epi32(
                _mm256_add_epi32(_mm256_mullo_epi32(u, blue_u), rounding),
                16,
            );
            let b = _mm256_min_epi32(_mm256_max_epi32(_mm256_add_epi32(luma, b_delta), zero), max);

            // Pack eight RGB samples into 24 interleaved bytes. AVX2 packs
            // independently per 128-bit lane, so do four pixels in each half.
            let p = unsafe { target.as_mut_ptr().add(x * 3) };
            for half in 0..2 {
                let r4 = if half == 0 {
                    _mm256_castsi256_si128(r)
                } else {
                    _mm256_extracti128_si256(r, 1)
                };
                let g4 = if half == 0 {
                    _mm256_castsi256_si128(g)
                } else {
                    _mm256_extracti128_si256(g, 1)
                };
                let b4 = if half == 0 {
                    _mm256_castsi256_si128(b)
                } else {
                    _mm256_extracti128_si256(b, 1)
                };
                let r16 = _mm_packus_epi32(r4, r4);
                let g16 = _mm_packus_epi32(g4, g4);
                let b16 = _mm_packus_epi32(b4, b4);
                let rg16 = _mm_unpacklo_epi16(r16, g16);
                let rg8 = _mm_packus_epi16(rg16, bytes_zero);
                let b8 = _mm_packus_epi16(b16, bytes_zero);
                let combined = _mm_or_si128(rg8, _mm_slli_si128(b8, 8));
                let packed = _mm_shuffle_epi8(combined, r_mix);
                // SAFETY: each half writes exactly 12 bytes within target.
                unsafe {
                    std::ptr::write_unaligned(
                        p.add(half * 12).cast::<u64>(),
                        _mm_cvtsi128_si64(packed) as u64,
                    );
                    std::ptr::write_unaligned(
                        p.add(half * 12 + 8).cast::<u32>(),
                        _mm_extract_epi32(packed, 2) as u32,
                    );
                }
            }
            x += 8;
        }
        for (dx, &luma_byte) in lumas[x..].iter().enumerate() {
            let x = x + dx;
            let luma = i32::from(luma_byte);
            let uv = (x & !1) + (y / 2) * w + w * h;
            let u = i32::from(raw[uv]) - 128;
            let v = i32::from(raw[uv + 1]) - 128;
            let index = x * 3;
            target[index] = clamp(luma + ((91881 * v + 32768) >> 16));
            target[index + 1] = clamp(luma - ((22554 * u + 46802 * v + 32768) >> 16));
            target[index + 2] = clamp(luma + ((116130 * u + 32768) >> 16));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::ErrorKind;

    // Frozen v34 scalar layout and formulas, independent of band indexing.
    fn scalar_pack(image: &RgbImage) -> Vec<u8> {
        let (w, h) = (image.width() as usize, image.height() as usize);
        let src = image.as_raw();
        let mut raw = vec![0; w * h * 3 / 2];
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) * 3;
                let (r, g, b) = (
                    i32::from(src[p]),
                    i32::from(src[p + 1]),
                    i32::from(src[p + 2]),
                );
                raw[y * w + x] =
                    ((19595 * r + 38470 * g + 7471 * b + 32768) >> 16).clamp(0, 255) as u8;
            }
        }
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                let mut sums = [0i32; 3];
                for dy in 0..2 {
                    for dx in 0..2 {
                        for (c, sum) in sums.iter_mut().enumerate() {
                            *sum += i32::from(src[((y + dy) * w + x + dx) * 3 + c]);
                        }
                    }
                }
                let [r, g, b] = sums;
                let p = w * h + y / 2 * w + x;
                raw[p] = (128 + ((-11059 * r - 21709 * g + 32768 * b + 131072) >> 18)).clamp(0, 255)
                    as u8;
                raw[p + 1] =
                    (128 + ((32768 * r - 27439 * g - 5329 * b + 131072) >> 18)).clamp(0, 255) as u8;
            }
        }
        raw
    }

    fn scalar_unpack(raw: &[u8], w: usize, h: usize) -> Vec<u8> {
        let mut rgb = vec![0; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let luma = i32::from(raw[y * w + x]);
                let p = w * h + y / 2 * w + (x & !1);
                let (u, v) = (i32::from(raw[p]) - 128, i32::from(raw[p + 1]) - 128);
                let q = (y * w + x) * 3;
                rgb[q] = (luma + ((91881 * v + 32768) >> 16)).clamp(0, 255) as u8;
                rgb[q + 1] = (luma - ((22554 * u + 46802 * v + 32768) >> 16)).clamp(0, 255) as u8;
                rgb[q + 2] = (luma + ((116130 * u + 32768) >> 16)).clamp(0, 255) as u8;
            }
        }
        rgb
    }

    #[test]
    fn full601_bands_are_byte_identical_to_frozen_scalar_at_edges_and_random_values() {
        let cancel = CancellationToken::default();
        for (w, h) in [(16, 16), (18, 22), (1030, 1034), (2050, 1026)] {
            let mut state = 0x72f4_d9a5u32;
            let image = RgbImage::from_fn(w, h, |x, y| {
                let pixel = if x < 8 {
                    [
                        [0, 0, 0],
                        [255, 255, 255],
                        [255, 0, 0],
                        [0, 255, 0],
                        [0, 0, 255],
                        [255, 255, 0],
                        [255, 0, 255],
                        [0, 255, 255],
                    ][x as usize]
                } else {
                    std::array::from_fn(|_| {
                        state ^= state << 13;
                        state ^= state >> 17;
                        state ^= state << 5;
                        (state ^ y) as u8
                    })
                };
                image::Rgb(pixel)
            });
            let expected = scalar_pack(&image);
            // Also exercise decoder clamping with arbitrary full-range NV12,
            // including combinations no valid RGB encoder would generate.
            let arbitrary: Vec<u8> = (0..expected.len())
                .map(|i| (i.wrapping_mul(73) ^ (i / 7)) as u8)
                .collect();
            for raw in [&expected, &arbitrary] {
                let decoded = scalar_unpack(raw, w as usize, h as usize);
                for threads in [0, 1, 2, 7, usize::MAX] {
                    assert_eq!(
                        pack(&image, threads, &cancel).unwrap(),
                        expected,
                        "pack {w}x{h}, {threads}"
                    );
                    assert_eq!(
                        unpack(raw, (w, h), threads, &cancel).unwrap().as_raw(),
                        &decoded,
                        "unpack {w}x{h}, {threads}"
                    );
                }
            }
        }
    }

    #[test]
    fn conversion_worker_limit_includes_caller_and_keeps_small_images_serial() {
        assert_eq!(worker_count(512 * 320, 320, 64), 1);
        assert_eq!(worker_count(2048 * 1152, 1152, 2), 2);
        assert_eq!(worker_count(8192 * 16, 16, usize::MAX), 1);
        assert_eq!(worker_count(8192 * 8192, 8192, usize::MAX), 64);
        assert_eq!(worker_count(8192 * 8192, 8192, 0), 1);
        // Artificial tall-pixel count tests the independent row-pair bound.
        assert_eq!(worker_count(64 * 1024 * 1024, 4, 64), 2);
    }

    #[test]
    fn conversion_rejects_cancelled_and_invalid_inputs_without_driver_calls() {
        let cancel = CancellationToken::default();
        cancel.cancel();
        let image = RgbImage::new(16, 16);
        for threads in [1, 8] {
            assert_eq!(
                pack(&image, threads, &cancel).unwrap_err().kind(),
                ErrorKind::Cancelled
            );
            assert_eq!(
                unpack(&[0; 384], (16, 16), threads, &cancel)
                    .unwrap_err()
                    .kind(),
                ErrorKind::Cancelled
            );
        }
        let cancel = CancellationToken::default();
        assert_eq!(
            pack(&RgbImage::new(17, 16), 2, &cancel).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
        assert_eq!(
            unpack(&[0; 383], (16, 16), 2, &cancel).unwrap_err().kind(),
            ErrorKind::ProcessingFailed
        );
    }

    #[test]
    #[ignore = "pure CPU full601 conversion comparison; run release with --ignored --nocapture"]
    fn jpeg_full601_conversion_comparison() {
        use serde_json::json;
        use std::{hint::black_box, io::Write, time::Instant};

        let cancel = CancellationToken::default();
        let mut results = Vec::new();
        for (width, height) in [(512, 320), (2048, 1152), (5120, 2880)] {
            println!("JPEG full601 conversion: {width}x{height}");
            let image = RgbImage::from_fn(width, height, |x, y| {
                image::Rgb([
                    (x.wrapping_mul(73) ^ y) as u8,
                    (y.wrapping_mul(37) ^ x) as u8,
                    (x + y) as u8,
                ])
            });
            let expected_raw = pack(&image, 1, &cancel).unwrap();
            let expected_rgb = unpack(&expected_raw, (width, height), 1, &cancel).unwrap();
            for threads in [1, 2, 12] {
                assert_eq!(
                    pack(black_box(&image), threads, &cancel).unwrap(),
                    expected_raw
                );
                assert_eq!(
                    unpack(black_box(&expected_raw), (width, height), threads, &cancel).unwrap(),
                    expected_rgb
                );
            }
            // Alternate thread order and conversion direction to avoid always
            // favoring a particular mode through hot source/destination caches.
            let mut packed_ms: [Vec<f64>; 3] = std::array::from_fn(|_| Vec::new());
            let mut unpacked_ms: [Vec<f64>; 3] = std::array::from_fn(|_| Vec::new());
            for round in 0..5 {
                let order = if round % 2 == 0 { [0, 1, 2] } else { [2, 1, 0] };
                for index in order {
                    let threads = [1, 2, 12][index];
                    let encode = || {
                        let start = Instant::now();
                        let raw = pack(black_box(&image), black_box(threads), &cancel).unwrap();
                        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                        assert_eq!(black_box(raw), expected_raw);
                        elapsed
                    };
                    let decode = || {
                        let start = Instant::now();
                        let rgb = unpack(
                            black_box(&expected_raw),
                            (width, height),
                            black_box(threads),
                            &cancel,
                        )
                        .unwrap();
                        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                        assert_eq!(black_box(rgb), expected_rgb);
                        elapsed
                    };
                    let (pack_time, unpack_time) = if round % 2 == 0 {
                        (encode(), decode())
                    } else {
                        let unpack_time = decode();
                        (encode(), unpack_time)
                    };
                    packed_ms[index].push(pack_time);
                    unpacked_ms[index].push(unpack_time);
                }
            }
            for (index, threads) in [1, 2, 12].into_iter().enumerate() {
                let median = |times: &[f64]| {
                    let mut sorted = times.to_vec();
                    sorted.sort_by(f64::total_cmp);
                    sorted[sorted.len() / 2]
                };
                let pack_median = median(&packed_ms[index]);
                let unpack_median = median(&unpacked_ms[index]);
                println!(
                    "  requested {threads}, actual {}: RGB->NV12 {pack_median:.3} ms; NV12->RGB {unpack_median:.3} ms",
                    worker_count(width as usize * height as usize, height as usize, threads)
                );
                results.push(json!({
                    "width": width, "height": height, "threads_requested": threads,
                    "workers_including_caller": worker_count(width as usize * height as usize, height as usize, threads),
                    "pack_ms": packed_ms[index], "unpack_ms": unpacked_ms[index],
                    "pack_median_ms": pack_median, "unpack_median_ms": unpack_median,
                    "all_output_bytes_equal": true,
                }));
            }
        }
        let accelerated = avx2_accelerated();
        #[cfg(target_arch = "x86_64")]
        let hardware_avx2 = std::arch::is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let hardware_avx2 = false;
        let report = json!({
            "build_profile": if cfg!(debug_assertions) { "debug" } else { "release" },
            "scope": "pure CPU full-range integer BT.601 RGB8/NV12 conversion with runtime AVX2 dispatch where supported and frozen scalar fallback, including destination allocation/zeroing and scoped worker spawn/join; excludes native codec, probes, file IO and equality checks",
            "avx2_feature_detected": hardware_avx2,
            "pack_backend": if accelerated { "avx2" } else { "scalar" },
            "unpack_backend": if accelerated { "avx2" } else { "scalar" },
            "warmup_per_mode": 1, "measured_rounds": 5,
            "order": "requested thread counts 1/2/12 alternate forward/reverse; pack/unpack order alternates each round",
            "corpus": "deterministic high-frequency synthetic RGB8; decoder input is the scalar pack output",
            "results": results,
        });
        if let Some(path) = std::env::var_os("IMAG2_JPEG_CONVERT_REPORT") {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .unwrap();
            serde_json::to_writer_pretty(&mut file, &report).unwrap();
            file.write_all(b"\n").unwrap();
            file.sync_all().unwrap();
        }
    }
}
