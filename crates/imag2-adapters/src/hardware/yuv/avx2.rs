//! Process complete groups of eight pixels. Preserve the scalar f32 operation
//! order, including the chroma reduction, without fused multiply-adds.
use super::{CB_SCALE, CR_SCALE, Decoder, Y_SCALE};
use std::arch::x86_64::*;

#[target_feature(enable = "avx2")]
fn store<const N: usize>(dst: &mut [u8; N], values: __m256) {
    // Limited-range samples are >= 16, so adding exactly 0.5 then truncating
    // agrees with round() (even the predecessor of a tie stays below it).
    let scale = if N == 8 { 1.0 } else { 4.0 };
    let scaled = _mm256_mul_ps(values, _mm256_set1_ps(scale));
    let x = _mm256_cvttps_epi32(_mm256_add_ps(scaled, _mm256_set1_ps(0.5)));
    let words = _mm_packus_epi32(_mm256_castsi256_si128(x), _mm256_extracti128_si256::<1>(x));
    // SAFETY: each arm writes exactly N bytes to the fixed-size output.
    unsafe {
        match N {
            8 => _mm_storel_epi64(dst.as_mut_ptr().cast(), _mm_packus_epi16(words, words)),
            16 => _mm_storeu_si128(dst.as_mut_ptr().cast(), _mm_slli_epi16::<6>(words)),
            _ => unreachable!(),
        }
    }
}

#[target_feature(enable = "avx2")]
fn channels(src: &[u8; 24]) -> [__m256; 3] {
    // Two overlapping 16-byte reads stay within the 24-byte RGB group.
    // SAFETY: the second read starts at byte 8 and ends at byte 23.
    let rgb = unsafe {
        _mm256_set_m128i(
            _mm_loadu_si128(src.as_ptr().add(8).cast()),
            _mm_loadu_si128(src.as_ptr().cast()),
        )
    };
    let mask = _mm256_setr_epi8(
        0, 1, 2, -1, 3, 4, 5, -1, 6, 7, 8, -1, 9, 10, 11, -1, 4, 5, 6, -1, 7, 8, 9, -1, 10, 11, 12,
        -1, 13, 14, 15, -1,
    );
    let rgb = _mm256_shuffle_epi8(rgb, mask);
    let byte = _mm256_set1_epi32(255);
    let r = _mm256_cvtepi32_ps(_mm256_and_si256(rgb, byte));
    let g = _mm256_cvtepi32_ps(_mm256_and_si256(_mm256_srli_epi32::<8>(rgb), byte));
    let b = _mm256_cvtepi32_ps(_mm256_srli_epi32::<16>(rgb));
    [r, g, b]
}

#[target_feature(enable = "avx2")]
fn weighted([r, g, b]: [__m256; 3]) -> __m256 {
    let rg = _mm256_add_ps(
        _mm256_mul_ps(r, _mm256_set1_ps(0.2126)),
        _mm256_mul_ps(g, _mm256_set1_ps(0.7152)),
    );
    _mm256_add_ps(rg, _mm256_mul_ps(b, _mm256_set1_ps(0.0722)))
}

#[target_feature(enable = "avx2")]
fn luma<const N: usize>(src: &[u8; 24], dst: &mut [u8; N]) -> (__m256, __m256) {
    let [r, g, b] = channels(src);
    let y = weighted([r, g, b]);
    store(
        dst,
        _mm256_add_ps(
            _mm256_set1_ps(16.0),
            _mm256_mul_ps(y, _mm256_set1_ps(Y_SCALE)),
        ),
    );
    // Interleave Cb and Cr into separate vectors for even and odd columns.
    let cb = _mm256_sub_ps(b, y);
    let cr = _mm256_sub_ps(r, y);
    let lo = _mm256_unpacklo_ps(cb, cr);
    let hi = _mm256_unpackhi_ps(cb, cr);
    (
        _mm256_shuffle_ps::<0x44>(lo, hi),
        _mm256_shuffle_ps::<0xee>(lo, hi),
    )
}

#[target_feature(enable = "avx2")]
pub(super) fn pack<const N: usize>(src: &[u8], dst: &mut [u8], uv: &mut [u8]) -> usize {
    let (top, bottom) = src.split_at(src.len() / 2);
    let (first, second) = dst.split_at_mut(dst.len() / 2);
    let scale = _mm256_setr_ps(
        CB_SCALE, CR_SCALE, CB_SCALE, CR_SCALE, CB_SCALE, CR_SCALE, CB_SCALE, CR_SCALE,
    );
    let blocks = uv.as_chunks_mut::<N>().0;
    for (i, out) in blocks.iter_mut().enumerate() {
        let (a, b) = luma(
            &top.as_chunks::<24>().0[i],
            &mut first.as_chunks_mut::<N>().0[i],
        );
        let (c, d) = luma(
            &bottom.as_chunks::<24>().0[i],
            &mut second.as_chunks_mut::<N>().0[i],
        );
        let sum = _mm256_add_ps(_mm256_add_ps(_mm256_add_ps(a, b), c), d);
        store(
            out,
            _mm256_add_ps(_mm256_set1_ps(128.0), _mm256_mul_ps(sum, scale)),
        );
    }
    blocks.len() * 8
}

// Match hq::sample's reduction order. Each adjacent pair holds two copies of
// the same sum, ready to apply a shared chroma offset to both source pixels.
#[target_feature(enable = "avx2")]
fn block_sum(a: __m256, b: __m256) -> __m256 {
    let pairs = |x| _mm256_add_ps(x, _mm256_permute_ps::<0xb1>(x));
    _mm256_add_ps(pairs(a), pairs(b))
}

#[target_feature(enable = "avx2")]
fn weight([r, g, b]: [__m256; 3]) -> __m256 {
    let max = _mm256_max_ps(_mm256_max_ps(r, g), b);
    let min = _mm256_min_ps(_mm256_min_ps(r, g), b);
    _mm256_add_ps(
        _mm256_set1_ps(1.0),
        _mm256_mul_ps(_mm256_sub_ps(max, min), _mm256_set1_ps(super::hq::BIAS)),
    )
}

#[target_feature(enable = "avx2")]
fn energy(rgb: [__m256; 3]) -> __m256 {
    weighted(rgb.map(|x| _mm256_mul_ps(x, x)))
}

#[target_feature(enable = "avx2")]
fn corrected(rgb: [__m256; 3], y: __m256, c: [__m256; 3], variance: __m256) -> __m256 {
    let k = |x| _mm256_set1_ps(x);
    let clamp = |x, lo, hi| _mm256_min_ps(k(hi), _mm256_max_ps(x, k(lo)));
    let target = energy(rgb.map(|x| _mm256_add_ps(x, k(12.0))));
    let rms = _mm256_sqrt_ps(_mm256_max_ps(k(0.0), _mm256_sub_ps(target, variance)));
    let delta = clamp(_mm256_sub_ps(_mm256_sub_ps(rms, k(12.0)), y), -32.0, 45.0);
    let reconstructed = c.map(|x| _mm256_add_ps(_mm256_add_ps(y, delta), x));
    let clipped = reconstructed.map(|x| _mm256_add_ps(clamp(x, 0.0, 255.0), k(12.0)));
    let slope = weighted(reconstructed.map(|x| {
        let mask = _mm256_cmp_ps::<_CMP_EQ_OQ>(x, clamp(x, 0.0, 255.0));
        _mm256_and_ps(mask, _mm256_add_ps(x, k(12.0)))
    }));
    let step = _mm256_div_ps(
        _mm256_sub_ps(target, energy(clipped)),
        _mm256_max_ps(k(48.0), _mm256_add_ps(slope, slope)),
    );
    let correction = clamp(_mm256_add_ps(delta, clamp(step, -24.0, 24.0)), -32.0, 54.0);
    let luma = clamp(_mm256_add_ps(y, correction), 0.0, 255.0);
    _mm256_add_ps(k(16.0), _mm256_mul_ps(luma, k(Y_SCALE)))
}

#[target_feature(enable = "avx2")]
pub(super) fn pack_hq<const N: usize>(src: &[u8], dst: &mut [u8], uv: &mut [u8]) -> usize {
    let (top, bottom) = src.split_at(src.len() / 2);
    let (first, second) = dst.split_at_mut(dst.len() / 2);
    let blocks = uv.as_chunks_mut::<N>().0;
    let k = |x| _mm256_set1_ps(x);
    let scale = _mm256_blend_ps::<0xaa>(k(4.0 * CB_SCALE), k(4.0 * CR_SCALE));
    for (i, out) in blocks.iter_mut().enumerate() {
        let a = channels(&top.as_chunks::<24>().0[i]);
        let b = channels(&bottom.as_chunks::<24>().0[i]);
        let (ya, yb) = (weighted(a), weighted(b));
        let (wa, wb) = (weight(a), weight(b));
        let norm = _mm256_div_ps(k(1.0), block_sum(wa, wb));
        let offset = |j: usize| {
            let p = _mm256_mul_ps(_mm256_sub_ps(a[j], ya), wa);
            let q = _mm256_mul_ps(_mm256_sub_ps(b[j], yb), wb);
            _mm256_mul_ps(block_sum(p, q), norm)
        };
        let (u, v) = (offset(2), offset(0));
        let green = _mm256_div_ps(
            _mm256_add_ps(_mm256_mul_ps(k(0.2126), v), _mm256_mul_ps(k(0.0722), u)),
            k(-0.7152),
        );
        let c = [v, green, u];
        let variance = energy(c);
        store(
            &mut first.as_chunks_mut::<N>().0[i],
            corrected(a, ya, c, variance),
        );
        store(
            &mut second.as_chunks_mut::<N>().0[i],
            corrected(b, yb, c, variance),
        );
        store(
            out,
            _mm256_add_ps(
                k(128.0),
                _mm256_mul_ps(_mm256_blend_ps::<0xaa>(u, v), scale),
            ),
        );
    }
    blocks.len() * 8
}

#[target_feature(enable = "avx2")]
fn load<const N: usize>(block: &[u8; N]) -> __m256 {
    // SAFETY: The two arms have at least 8 and 16 bytes respectively.
    let samples = match N {
        8 => _mm256_cvtepu8_epi32(unsafe { _mm_loadl_epi64(block.as_ptr().cast()) }),
        16 => _mm256_cvtepu16_epi32(_mm_srli_epi16::<6>(unsafe {
            _mm_loadu_si128(block.as_ptr().cast())
        })),
        _ => unreachable!(),
    };
    _mm256_cvtepi32_ps(samples)
}

#[target_feature(enable = "avx2")]
fn channel(x: __m256) -> __m256i {
    // Round halves up after clipping. Adding 0.5 directly would also round
    // the f32 immediately below 0.5 up to 1.0.
    let x = _mm256_min_ps(_mm256_max_ps(x, _mm256_setzero_ps()), _mm256_set1_ps(255.0));
    let floor = _mm256_floor_ps(x);
    let up = _mm256_cmp_ps::<_CMP_GE_OQ>(x, _mm256_add_ps(floor, _mm256_set1_ps(0.5)));
    _mm256_sub_epi32(_mm256_cvttps_epi32(floor), _mm256_castps_si256(up))
}

#[target_feature(enable = "avx2")]
pub(super) fn unpack<const N: usize>(d: &Decoder, y: &[u8], uv: &[u8], rgb: &mut [u8]) -> usize {
    let blocks = rgb.as_chunks_mut::<24>().0;
    // Multiplication by this power of two is exact for every supported sample.
    let cb = 2.0 * (1.0 - d.kb);
    let cr = 2.0 * (1.0 - d.kr);
    let factors = _mm256_setr_ps(cb, cr, cb, cr, cb, cr, cb, cr);
    let mask = _mm_setr_epi8(0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1);
    for ((dst, y), uv) in blocks
        .iter_mut()
        .zip(y.as_chunks::<N>().0)
        .zip(uv.as_chunks::<N>().0)
    {
        let y = _mm256_mul_ps(
            _mm256_sub_ps(load(y), _mm256_set1_ps(d.black)),
            _mm256_set1_ps(d.ys),
        );
        let uv = _mm256_sub_ps(load(uv), _mm256_set1_ps(d.neutral));
        let uv = _mm256_mul_ps(_mm256_mul_ps(uv, _mm256_set1_ps(d.cs)), factors);
        let b = _mm256_moveldup_ps(uv);
        let r = _mm256_movehdup_ps(uv);
        let g = _mm256_add_ps(
            _mm256_mul_ps(r, _mm256_set1_ps(d.kr)),
            _mm256_mul_ps(b, _mm256_set1_ps(d.kb)),
        );
        let g = _mm256_div_ps(g, _mm256_set1_ps(d.kg));
        let red = channel(_mm256_add_ps(y, r));
        let green = _mm256_slli_epi32::<8>(channel(_mm256_sub_ps(y, g)));
        let blue = _mm256_slli_epi32::<16>(channel(_mm256_add_ps(y, b)));
        let rgbx = _mm256_or_si256(red, _mm256_or_si256(green, blue));
        let packed = _mm256_shuffle_epi8(rgbx, _mm256_broadcastsi128_si256(mask));
        // SAFETY: each packed lane contains four 3-byte RGB pixels.
        let bytes: [[u8; 16]; 2] = unsafe { std::mem::transmute(packed) };
        dst[..12].copy_from_slice(&bytes[0][..12]);
        dst[12..].copy_from_slice(&bytes[1][..12]);
    }
    blocks.len() * 8
}
