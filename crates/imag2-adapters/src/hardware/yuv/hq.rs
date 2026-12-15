//! Perceptual 4:2:0. A 2x2 block shares one chroma pair but retains four
//! independent lumas. Work in RGB code units until the final limited-range
//! quantization. See `avx2::pack_hq` for the corresponding eight-lane path.

// A saturated pixel has at most 1.6 times the weight of a neutral neighbor.
pub(super) const BIAS: f32 = 0.6 / 255.0;

fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn energy(rgb: [f32; 3]) -> f32 {
    luma(rgb.map(|v| v * v))
}

pub(super) fn sample(rgb: [[f32; 3]; 4]) -> ([f32; 4], f32, f32) {
    let ys = rgb.map(luma);
    let weights = rgb.map(|[r, g, b]| 1.0 + (r.max(g).max(b) - r.min(g).min(b)) * BIAS);
    let sum = |[a, b, c, d]: [f32; 4]| (a + b) + (c + d);
    let norm = 1.0 / sum(weights);
    let offset = |channel: usize| {
        sum(std::array::from_fn(|i| {
            (rgb[i][channel] - ys[i]) * weights[i]
        })) * norm
    };
    let u = offset(2);
    let v = offset(0);
    let c = [v, -(0.2126 * v + 0.0722 * u) / 0.7152, u];
    let chroma_energy = energy(c);
    let corrected = std::array::from_fn(|i| {
        let y = ys[i];
        // (x + 12)^2 approximates the sRGB light response for this correction
        // only. The weighted mean of c is zero, so the reconstructed energy
        // before gamut clipping is (Y' + 12)^2 + energy(c).
        let target = energy(rgb[i].map(|x| x + 12.0));
        let delta = ((target - chroma_energy).max(0.0).sqrt() - 12.0 - y).clamp(-32.0, 45.0);
        let reconstructed = c.map(|x| y + delta + x);
        let clipped = reconstructed.map(|x| x.clamp(0.0, 255.0) + 12.0);
        // One bounded Newton step accounts for channels clipped by RGB output.
        let slope = 2.0
            * luma(reconstructed.map(|x| {
                if (0.0..=255.0).contains(&x) {
                    x + 12.0
                } else {
                    0.0
                }
            }));
        let step = ((target - energy(clipped)) / slope.max(48.0)).clamp(-24.0, 24.0);
        (y + (delta + step).clamp(-32.0, 54.0)).clamp(0.0, 255.0)
    });
    (corrected, u, v)
}
