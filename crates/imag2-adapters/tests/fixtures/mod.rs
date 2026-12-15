//! Deterministic, generated fixtures: no external image license or binary assets.
use image::{DynamicImage, GrayImage, Luma, Rgb, RgbImage, Rgba, RgbaImage};

#[derive(Clone, Copy, Debug)]
pub enum Mode {
    Rgb,
    Rgba,
    Gray,
}
impl Mode {
    pub const ALL: [Self; 3] = [Self::Rgb, Self::Rgba, Self::Gray];
    pub fn name(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::Rgba => "RGBA",
            Self::Gray => "gray",
        }
    }
}

pub fn image(mode: Mode, stress: bool) -> DynamicImage {
    let (w, h) = (96, 64);
    let color = |x: u32, y: u32| {
        if stress {
            return [
                ((x * 29 + y * 7) % 256) as u8,
                ((x * 3 + y * 43) % 256) as u8,
                ((x * 17 + y * 11) % 256) as u8,
            ];
        }
        let base = 40.0
            + 1.2 * x as f64
            + 0.7 * y as f64
            + 10.0 * (x as f64 * 0.35).sin()
            + 7.0 * (y as f64 * 0.42).cos();
        [
            base as u8,
            (base * 0.88 + 12.0) as u8,
            (base * 0.72 + 24.0) as u8,
        ]
    };
    match mode {
        Mode::Rgb => DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, y| Rgb(color(x, y)))),
        Mode::Rgba => DynamicImage::ImageRgba8(RgbaImage::from_fn(w, h, |x, y| {
            let c = color(x, y);
            Rgba([
                c[0],
                c[1],
                c[2],
                [0, 1, 64, 128, 254, 255][((x / 7 + y / 5) % 6) as usize],
            ])
        })),
        Mode::Gray => {
            DynamicImage::ImageLuma8(GrayImage::from_fn(w, h, |x, y| Luma([color(x, y)[0]])))
        }
    }
}
