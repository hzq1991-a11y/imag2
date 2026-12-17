//! Tightly packed NV12 / little-endian P010. RGB is always 8-bit sRGB here.
use imag2_core::{Axis, CancellationToken, Error, Operation, Result};
use image::RgbImage;

#[cfg(target_arch = "x86_64")]
mod avx2;
mod hq;

const Y_SCALE: f32 = 219.0 / 255.0;
const CB_SCALE: f32 = 224.0 / (8.0 * 0.9278 * 255.0);
const CR_SCALE: f32 = 224.0 / (8.0 * 0.7874 * 255.0);

/// Each band owns whole pairs of rows and the corresponding interleaved UV row.
/// Small frames and the capability probes run on the calling thread.
fn bands(
    pixels: usize,
    rows: usize,
    threads: usize,
    mut output: &mut [u8],
    mut uv: &mut [u8],
    convert: impl Fn(usize, &mut [u8], &mut [u8]) -> Result<()> + Sync,
) -> Result<()> {
    let count = threads.clamp(1, 64).min(pixels.div_ceil(512 * 1024));
    if count <= 1 {
        return convert(0, output, uv);
    }
    let height = rows.div_ceil(count).next_multiple_of(2);
    let y_step = output.len() / rows * height;
    let uv_step = uv.len() / rows.div_ceil(2) * (height / 2);
    let convert = &convert;
    std::thread::scope(move |scope| {
        let mut handles = Vec::new();
        let mut offset = 0;
        while output.len() > y_step {
            let (y, rest) = output.split_at_mut(y_step);
            let (chroma, tail) = uv.split_at_mut(uv_step);
            handles.push(
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || convert(offset, y, chroma))?,
            );
            output = rest;
            uv = tail;
            offset += height;
        }
        let result = convert(offset, output, uv);
        for handle in handles {
            handle
                .join()
                .map_err(|_| Error::Processing("YUV conversion worker panicked".into()))??;
        }
        result
    })
}

pub(super) fn extent(w: usize, h: usize, depth: u8) -> Result<usize> {
    if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) || !matches!(depth, 8 | 10) {
        return Err(Error::Invalid(
            "invalid hardware frame dimensions/depth".into(),
        ));
    }
    Ok((w * h + w.next_multiple_of(2) * h.div_ceil(2)) * if depth == 8 { 1 } else { 2 })
}

pub(super) fn pack(
    rgb: &RgbImage,
    depth: u8,
    threads: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    pack_impl::<true, false>(rgb, depth, threads, cancel)
}

pub(super) fn pack_hq(
    rgb: &RgbImage,
    depth: u8,
    threads: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    pack_impl::<true, true>(rgb, depth, threads, cancel)
}

fn pack_impl<const SIMD: bool, const HQ: bool>(
    rgb: &RgbImage,
    depth: u8,
    threads: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    cancel.check()?;
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let mut dst = vec![0; extent(w, h, depth)?];
    if w % 2 != 0 || h % 2 != 0 {
        return Err(Error::Invalid(
            "4:2:0 encoding requires even dimensions".into(),
        ));
    }
    let scale = if depth == 8 { 1.0 } else { 4.0 };
    let store = |dst: &mut [u8], i: usize, v: f32| {
        let sample = (v * scale).round() as u16;
        if depth == 8 {
            dst[i] = sample as u8;
        } else {
            dst[i * 2..i * 2 + 2].copy_from_slice(&(sample << 6).to_le_bytes());
        }
    };
    let stride = w * if depth == 8 { 1 } else { 2 };
    let (luma, chroma) = dst.split_at_mut(stride * h);
    #[cfg(target_arch = "x86_64")]
    let vectorize = SIMD && w >= 8 && std::is_x86_feature_detected!("avx2");
    bands(w * h, h, threads, luma, chroma, |offset, luma, chroma| {
        let src = &rgb.as_raw()[offset * w * 3..];
        // BT.709 limited. Reduce each 2x2 block before quantizing.
        for row in (0..luma.len() / stride).step_by(2) {
            cancel.check()?;
            #[cfg(not(target_arch = "x86_64"))]
            let done = 0;
            #[cfg(target_arch = "x86_64")]
            let done = if vectorize {
                let rgb = &src[row * w * 3..(row + 2) * w * 3];
                let y = &mut luma[row * stride..(row + 2) * stride];
                let uv = &mut chroma[row / 2 * stride..(row / 2 + 1) * stride];
                // SAFETY: AVX2 is detected above. Slices cover a complete row pair.
                unsafe {
                    if HQ && depth == 8 {
                        avx2::pack_hq::<8>(rgb, y, uv)
                    } else if HQ {
                        avx2::pack_hq::<16>(rgb, y, uv)
                    } else if depth == 8 {
                        avx2::pack::<8>(rgb, y, uv)
                    } else {
                        avx2::pack::<16>(rgb, y, uv)
                    }
                }
            } else {
                0
            };
            for x in (done..w).step_by(2) {
                let i = row * w + x;
                if HQ {
                    let indices = [i, i + 1, i + w, i + w + 1];
                    let pixels = indices.map(|p| src.as_chunks::<3>().0[p].map(f32::from));
                    let (ys, u, v) = hq::sample(pixels);
                    for (p, y) in indices.into_iter().zip(ys) {
                        store(luma, p, 16.0 + y * Y_SCALE);
                    }
                    let uv = row / 2 * w + x;
                    store(chroma, uv, 128.0 + u * (4.0 * CB_SCALE));
                    store(chroma, uv + 1, 128.0 + v * (4.0 * CR_SCALE));
                    continue;
                }
                let (mut cb, mut cr) = (0.0, 0.0);
                for p in [i, i + 1, i + w, i + w + 1] {
                    let r = f32::from(src[3 * p]);
                    let g = f32::from(src[3 * p + 1]);
                    let b = f32::from(src[3 * p + 2]);
                    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    store(luma, p, 16.0 + y * Y_SCALE);
                    cb += b - y;
                    cr += r - y;
                }
                let uv = row / 2 * w + x;
                store(chroma, uv, 128.0 + cb * CB_SCALE);
                store(chroma, uv + 1, 128.0 + cr * CR_SCALE);
            }
        }
        Ok(())
    })?;
    Ok(dst)
}

struct Decoder {
    kr: f32,
    kb: f32,
    kg: f32,
    black: f32,
    neutral: f32,
    ys: f32,
    cs: f32,
}

impl Decoder {
    fn chroma(&self, u: f32, v: f32) -> [f32; 3] {
        let b = (u - self.neutral) * self.cs * 2.0 * (1.0 - self.kb);
        let r = (v - self.neutral) * self.cs * 2.0 * (1.0 - self.kr);
        [r, (self.kr * r + self.kb * b) / self.kg, b]
    }

    fn pixel(&self, y: f32, [r, g, b]: [f32; 3]) -> [u8; 3] {
        let y = (y - self.black) * self.ys;
        [y + r, y - g, y + b].map(|x| x.round() as u8)
    }
}

pub(super) fn unpack(
    src: &[u8],
    size: (u32, u32),
    depth: u8,
    matrix: u8,
    full: bool,
    threads: usize,
    cancel: &CancellationToken,
) -> Result<RgbImage> {
    unpack_impl::<true>(src, size, depth, matrix, full, threads, cancel)
}

fn unpack_impl<const SIMD: bool>(
    src: &[u8],
    size: (u32, u32),
    depth: u8,
    matrix: u8,
    full: bool,
    threads: usize,
    cancel: &CancellationToken,
) -> Result<RgbImage> {
    cancel.check()?;
    let (w, h) = (size.0 as usize, size.1 as usize);
    if src.len() != extent(w, h, depth)? {
        return Err(Error::Processing("unexpected NV12/P010 length".into()));
    }
    let (kr, kb) = match matrix {
        1 => (0.2126, 0.0722),
        6 => (0.299, 0.114),
        _ => return Err(Error::Processing("unsupported YUV matrix".into())),
    };
    let kg = 1.0 - kr - kb;
    let scale = if depth == 8 { 1.0 } else { 4.0 };
    let max = ((1 << depth) - 1) as f32;
    let black = if full { 0.0 } else { 16.0 * scale };
    let ys = 255.0 / if full { max } else { 219.0 * scale };
    let cs = 255.0 / if full { max } else { 224.0 * scale };
    let decoder = Decoder {
        kr,
        kb,
        kg,
        black,
        neutral: 128.0 * scale,
        ys,
        cs,
    };
    #[cfg(target_arch = "x86_64")]
    let vectorize = SIMD && w >= 8 && std::is_x86_feature_detected!("avx2");
    let load = |i: usize| {
        if depth == 8 {
            f32::from(src[i])
        } else {
            f32::from(u16::from_le_bytes([src[2 * i], src[2 * i + 1]]) >> 6)
        }
    };
    let mut image = RgbImage::new(size.0, size.1);
    bands(
        w * h,
        h,
        threads,
        image.as_mut(),
        &mut [],
        |offset, rgb, _| {
            for (local, line) in rgb.chunks_exact_mut(w * 3).enumerate() {
                let row = local + offset;
                cancel.check()?;
                let uv = w * h + row / 2 * w.next_multiple_of(2);
                #[cfg(not(target_arch = "x86_64"))]
                let done = 0;
                #[cfg(target_arch = "x86_64")]
                let done = if vectorize {
                    let n = if depth == 8 { 1 } else { 2 };
                    let y = &src[row * w * n..(row + 1) * w * n];
                    let uv = &src[uv * n..(uv + w.next_multiple_of(2)) * n];
                    // SAFETY: AVX2 is detected above. All slices are bounds-checked.
                    unsafe {
                        if n == 1 {
                            avx2::unpack::<8>(&decoder, y, uv, line)
                        } else {
                            avx2::unpack::<16>(&decoder, y, uv, line)
                        }
                    }
                } else {
                    0
                };
                for (pair, pixels) in line[done * 3..].chunks_mut(6).enumerate() {
                    let x = done + pair * 2;
                    let c = decoder.chroma(load(uv + x), load(uv + x + 1));
                    for (i, rgb) in pixels.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                        *rgb = decoder.pixel(load(row * w + x + i), c);
                    }
                }
            }
            Ok(())
        },
    )?;
    Ok(image)
}

/// Inverse mapping from the final image to the original source. Each operation
/// keeps complete 2x2 blocks, so UV uses the same steps and half the origin.
#[derive(Debug, PartialEq)]
pub(super) struct Region {
    pub origin: [i32; 2],
    pub du: [i32; 2],
    pub dv: [i32; 2],
    pub size: (u32, u32),
}

impl Region {
    pub fn translated(&self) -> bool {
        self.du == [1, 0] && self.dv == [0, 1]
    }

    fn move_origin(&mut self, u: u32, v: u32) {
        for i in 0..2 {
            self.origin[i] += self.du[i] * u as i32 + self.dv[i] * v as i32;
        }
    }

    pub fn plan(layout: &super::Layout, depth: u8, ops: &[Operation]) -> Option<Self> {
        let info = &layout.info;
        if info.has_alpha
            || depth != info.bits_per_channel
            || !(2..=8192).contains(&info.width)
            || !(2..=8192).contains(&info.height)
            || layout.full_range
            || layout.matrix != 1
            || layout.chroma_position != 0
            || !info.width.is_multiple_of(2)
            || !info.height.is_multiple_of(2)
        {
            return None;
        }
        let mut operations: Vec<Operation> = layout.transforms.operations().collect();
        operations.extend_from_slice(ops);
        Self::plan_pixels((info.width, info.height), &operations)
    }

    /// Geometry-only planning for a decoder whose samples already have the
    /// format required by the encoder (for example JPEG full-range BT.601).
    /// The caller remains responsible for the color/range contract.
    pub fn plan_pixels(size: (u32, u32), operations: &[Operation]) -> Option<Self> {
        let (width, height) = size;
        if !(2..=8192).contains(&width)
            || !(2..=8192).contains(&height)
            || !width.is_multiple_of(2)
            || !height.is_multiple_of(2)
        {
            return None;
        }
        let mut region = Self {
            origin: [0, 0],
            du: [1, 0],
            dv: [0, 1],
            size,
        };
        for op in operations.iter().cloned() {
            let (w, h) = region.size;
            match op {
                Operation::Crop {
                    x,
                    y,
                    width,
                    height,
                } => {
                    if (x | y | width | height) & 1 != 0
                        || width == 0
                        || height == 0
                        || x.checked_add(width)? > w
                        || y.checked_add(height)? > h
                    {
                        return None;
                    }
                    region.move_origin(x, y);
                    region.size = (width, height);
                }
                Operation::Flip {
                    axis: Axis::Horizontal,
                } => {
                    region.move_origin(w - 1, 0);
                    region.du = region.du.map(|d| -d);
                }
                Operation::Flip {
                    axis: Axis::Vertical,
                } => {
                    region.move_origin(0, h - 1);
                    region.dv = region.dv.map(|d| -d);
                }
                Operation::Rotate {
                    degrees: degrees @ (90 | 180 | 270),
                } => {
                    for _ in 0..degrees / 90 {
                        let (w, h) = region.size;
                        region.move_origin(0, h - 1);
                        (region.du, region.dv) = (region.dv.map(|d| -d), region.du);
                        region.size = (h, w);
                    }
                }
                _ => return None,
            }
        }
        Some(region)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(depth: u8) -> super::super::Layout {
        super::super::Layout {
            transforms: Default::default(),
            third_party: false,
            payloads: Default::default(),
            info: imag2_core::ImageInfo {
                width: 12,
                height: 8,
                channels: 3,
                bits_per_channel: depth,
                frames: 1,
                format: "avif".into(),
                has_alpha: false,
            },
            file_len: 0,
            matrix: 1,
            full_range: false,
            chroma_position: 0,
        }
    }

    #[test]
    fn orthogonal_maps_match_independent_luma_and_chroma_images() {
        use image::imageops::*;
        for degrees in [0, 90, 180, 270] {
            for flip in [None, Some(Axis::Horizontal), Some(Axis::Vertical)] {
                let mut ops = vec![Operation::Crop {
                    x: 2,
                    y: 0,
                    width: 10,
                    height: 8,
                }];
                if degrees != 0 {
                    ops.push(Operation::Rotate { degrees });
                }
                if let Some(axis) = flip {
                    ops.push(Operation::Flip { axis });
                }
                ops.push(Operation::Crop {
                    x: 2,
                    y: 2,
                    width: 6,
                    height: 4,
                });
                let plan = Region::plan(&layout(10), 10, &ops).unwrap();
                assert_eq!(plan.size, (6, 4));
                for s in [1, 2] {
                    let original = image::GrayImage::from_fn(12 / s, 8 / s, |x, y| {
                        image::Luma([(y * 12 + x) as u8])
                    });
                    let cropped = crop_imm(&original, 2 / s, 0, 10 / s, 8 / s).to_image();
                    let rotated = match degrees {
                        90 => rotate90(&cropped),
                        180 => rotate180(&cropped),
                        270 => rotate270(&cropped),
                        _ => cropped,
                    };
                    let oriented = match flip {
                        Some(Axis::Horizontal) => flip_horizontal(&rotated),
                        Some(Axis::Vertical) => flip_vertical(&rotated),
                        None => rotated,
                    };
                    for (u, v, sample) in crop_imm(&oriented, 2 / s, 2 / s, 6 / s, 4 / s)
                        .to_image()
                        .enumerate_pixels()
                    {
                        let [x, y] = [0, 1].map(|i| {
                            (plan.origin[i] / s as i32
                                + plan.du[i] * u as i32
                                + plan.dv[i] * v as i32) as u32
                        });
                        assert_eq!(original.get_pixel(x, y), sample);
                    }
                }
            }
        }
    }

    #[test]
    fn container_transforms_compose_like_explicit_operations() {
        let cases: &[&[Operation]] = &[
            &[],
            &[Operation::Rotate { degrees: 90 }],
            &[Operation::Rotate { degrees: 180 }],
            &[
                Operation::Flip {
                    axis: Axis::Horizontal,
                },
                Operation::Rotate { degrees: 270 },
            ],
            &[
                Operation::Rotate { degrees: 270 },
                Operation::Flip {
                    axis: Axis::Vertical,
                },
            ],
            // `clap` before the rotation crops the coded frame.
            &[
                Operation::Crop {
                    x: 2,
                    y: 2,
                    width: 8,
                    height: 4,
                },
                Operation::Rotate { degrees: 270 },
            ],
            // `clap` after the rotation crops the rotated frame.
            &[
                Operation::Rotate { degrees: 270 },
                Operation::Crop {
                    x: 2,
                    y: 2,
                    width: 4,
                    height: 8,
                },
            ],
        ];
        for container in cases {
            let mut oriented = layout(8);
            oriented.transforms = super::super::heif::Transforms::from_ops(container.to_vec());
            let ops = vec![
                Operation::Crop {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                },
                Operation::Rotate { degrees: 90 },
                Operation::Flip {
                    axis: Axis::Vertical,
                },
            ];
            let expected: Vec<Operation> = container.iter().chain(ops.iter()).cloned().collect();
            assert_eq!(
                Region::plan(&oriented, 8, &ops).unwrap(),
                Region::plan(&layout(8), 8, &expected).unwrap(),
                "{container:?}"
            );
        }
        let mut swapped = layout(8);
        swapped.transforms =
            super::super::heif::Transforms::from_ops(vec![Operation::Rotate { degrees: 270 }]);
        assert_eq!(Region::plan(&swapped, 8, &[]).unwrap().size, (8, 12));
        swapped.transforms =
            super::super::heif::Transforms::from_ops(vec![Operation::Rotate { degrees: 180 }]);
        assert_eq!(Region::plan(&swapped, 8, &[]).unwrap().size, (12, 8));
    }

    #[test]
    fn direct_requires_identical_color_depth_and_aligned_geometry() {
        let mut l = layout(10);
        assert!(Region::plan(&l, 8, &[]).is_none());
        for op in [
            Operation::Grayscale,
            Operation::Rotate { degrees: 45 },
            Operation::Crop {
                x: 1,
                y: 0,
                width: 6,
                height: 4,
            },
            Operation::Crop {
                x: 0,
                y: 1,
                width: 6,
                height: 4,
            },
            Operation::Crop {
                x: 0,
                y: 0,
                width: 5,
                height: 4,
            },
            Operation::Crop {
                x: 8,
                y: 0,
                width: 6,
                height: 4,
            },
        ] {
            assert!(Region::plan(&l, 10, &[op]).is_none());
        }
        l.full_range = true;
        assert!(Region::plan(&l, 10, &[]).is_none());
        l.full_range = false;
        l.matrix = 6;
        assert!(Region::plan(&l, 10, &[]).is_none());
        l.matrix = 1;
        l.chroma_position = 2;
        assert!(Region::plan(&l, 10, &[]).is_none());
        l.chroma_position = 0;
        l.info.width = 11;
        assert!(Region::plan(&l, 10, &[]).is_none());
    }

    #[test]
    fn vector_rows_match_scalar_samples_including_tails() {
        let token = CancellationToken::default();
        let mut seed = 0x5eed1234_u32;
        let mut bytes = |len| {
            (0..len)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    seed as u8
                })
                .collect::<Vec<_>>()
        };
        for depth in [8, 10] {
            for w in (1..=23).chain([1024, 1025]) {
                let h = 32 + w % 2;
                let size = (w as u32, h as u32);
                if w % 2 == 0 {
                    let rgb = RgbImage::from_raw(size.0, size.1, bytes(w * h * 3)).unwrap();
                    let expected = pack_impl::<false, false>(&rgb, depth, 1, &token).unwrap();
                    assert_eq!(
                        pack_impl::<false, true>(&rgb, depth, 1, &token).unwrap(),
                        pack_hq(&rgb, depth, 1, &token).unwrap()
                    );
                    assert!(
                        pack(&rgb, depth, 1, &token).unwrap() == expected,
                        "pack {size:?} {depth}"
                    );
                }
                // Arbitrary bytes cover out-of-range samples and nonzero P010 padding.
                let data = bytes(extent(w, h, depth).unwrap());
                for matrix in [1, 6] {
                    for full in [false, true] {
                        let expected =
                            unpack_impl::<false>(&data, size, depth, matrix, full, 1, &token)
                                .unwrap();
                        let image = unpack(&data, size, depth, matrix, full, 1, &token).unwrap();
                        assert!(image == expected, "unpack {size:?} {depth} {matrix} {full}");
                    }
                }
            }
        }
    }

    #[test]
    fn threaded_conversion_matches_one_thread_at_band_boundaries() {
        let token = CancellationToken::default();
        let rgb = RgbImage::from_fn(1222, 866, |x, y| {
            image::Rgb([x as u8, y as u8, (x * y) as u8])
        });
        for depth in [8, 10] {
            let data = pack(&rgb, depth, 1, &token).unwrap();
            assert!(data == pack(&rgb, depth, 3, &token).unwrap());
            assert!(
                pack_hq(&rgb, depth, 1, &token).unwrap()
                    == pack_hq(&rgb, depth, 3, &token).unwrap()
            );
            let decode = |n| unpack(&data, rgb.dimensions(), depth, 1, false, n, &token).unwrap();
            assert!(decode(1) == decode(3));
            let odd = &data[..extent(1221, 865, depth).unwrap()];
            let decode_odd = |n| unpack(odd, (1221, 865), depth, 6, true, n, &token).unwrap();
            assert!(decode_odd(1) == decode_odd(4));
        }
        token.cancel();
        assert!(pack(&rgb, 8, 2, &token).is_err());
        assert!(unpack(&[], (0, 0), 8, 1, false, 2, &token).is_err());
    }
    #[test]
    fn hq_preserves_neutral_ramps_and_legal_codes() {
        let token = CancellationToken::default();
        let ramp = RgbImage::from_fn(256, 2, |x, _| image::Rgb([x as u8; 3]));
        let colors = RgbImage::from_fn(18, 22, |x, y| {
            let n = (x + y * 3) % 8;
            image::Rgb([1, 2, 4].map(|bit| if n & bit == 0 { 0 } else { 255 }))
        });
        for depth in [8, 10] {
            assert_eq!(
                pack_hq(&ramp, depth, 1, &token).unwrap(),
                pack(&ramp, depth, 1, &token).unwrap()
            );
            let packed = pack_hq(&colors, depth, 1, &token).unwrap();
            let samples: Vec<u16> = if depth == 8 {
                packed.into_iter().map(|x| u16::from(x) * 4).collect()
            } else {
                packed
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|v| {
                        assert_eq!(v[0] & 63, 0);
                        u16::from_le_bytes(*v) >> 6
                    })
                    .collect()
            };
            let (y, uv) = samples.split_at(18 * 22);
            assert!(y.iter().all(|v| (64..=940).contains(v)));
            assert!(uv.iter().all(|v| (64..=960).contains(v)));
        }
        assert!(pack_hq(&RgbImage::new(13, 8), 8, 1, &token).is_err());
        assert!(pack_hq(&colors, 12, 1, &token).is_err());
        token.cancel();
        assert!(pack_hq(&colors, 8, 1, &token).is_err());
    }

    #[test]
    fn hq_reduces_linear_light_error_on_colored_hairlines() {
        let token = CancellationToken::default();
        let image = RgbImage::from_fn(30, 4, |x, _| {
            image::Rgb(match x % 6 {
                0 => [255, 32, 32],
                2 => [16, 64, 255],
                4 => [0, 220, 80],
                _ => [40, 40, 40],
            })
        });
        let light = |p: &image::Rgb<u8>| {
            let [r, g, b] = p.0.map(|x| {
                let v = f32::from(x) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        for depth in [8, 10] {
            let error = |buf: Vec<u8>| {
                let rgb = unpack(&buf, image.dimensions(), depth, 1, false, 1, &token).unwrap();
                image
                    .pixels()
                    .zip(rgb.pixels())
                    .map(|(a, b)| (light(a) - light(b)).abs())
                    .sum::<f32>()
            };
            let standard = error(pack(&image, depth, 1, &token).unwrap());
            let hq = error(pack_hq(&image, depth, 1, &token).unwrap());
            assert!(hq < standard * 0.7, "{depth} bits: {hq} vs {standard}");
        }
    }

    #[test]
    fn limited_levels_and_p010_alignment() {
        let token = CancellationToken::default();
        let image = RgbImage::from_fn(6, 2, |x, _| {
            image::Rgb(match x / 2 {
                0 => [0; 3],
                1 => [255; 3],
                _ => [255, 0, 0],
            })
        });
        for depth in [8, 10] {
            let bytes = pack(&image, depth, 1, &token).unwrap();
            if depth == 8 {
                assert_eq!(&bytes[..6], &[16, 16, 235, 235, 63, 63]);
                assert_eq!(&bytes[12..], &[128, 128, 128, 128, 102, 240]);
            } else {
                assert!(bytes.as_chunks::<2>().0.iter().all(|v| v[0] & 63 == 0));
                assert_eq!(&bytes[..6], &[0, 16, 0, 16, 0, 235]);
            }
            let back = unpack(&bytes, (6, 2), depth, 1, false, 1, &token).unwrap();
            assert!(
                image
                    .iter()
                    .zip(back.iter())
                    .all(|(a, b)| a.abs_diff(*b) <= 2)
            );
        }
    }
    #[test]
    fn full_range_odd_and_truncated_chroma() {
        let token = CancellationToken::default();
        let mut src = vec![128; 17];
        src[8] = 255;
        let back = unpack(&src, (3, 3), 8, 6, true, 1, &token).unwrap();
        assert_eq!(back.get_pixel(2, 2).0, [255; 3]);
        assert!(unpack(&src[..16], (3, 3), 8, 6, true, 1, &token).is_err());
        assert!(extent(8193, 1, 8).is_err());
    }
}
