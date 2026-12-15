//! Standalone classic TIFF generator. Build leaf directories first so that even
//! IFD0 moves on rewrite. Each block has padding outside its byte count.

#[derive(Clone, Copy, Debug)]
pub enum Order {
    Little,
    Big,
}

impl Order {
    fn short(self, x: u16) -> [u8; 2] {
        match self {
            Self::Little => x.to_le_bytes(),
            Self::Big => x.to_be_bytes(),
        }
    }

    fn long(self, x: u32) -> [u8; 4] {
        match self {
            Self::Little => x.to_le_bytes(),
            Self::Big => x.to_be_bytes(),
        }
    }

    fn shorts(self, tag: u16, values: &[u16]) -> Field {
        Field(
            tag,
            3,
            values.len() as u32,
            values.iter().flat_map(|&x| self.short(x)).collect(),
        )
    }

    fn longs(self, tag: u16, values: &[u32]) -> Field {
        Field(
            tag,
            4,
            values.len() as u32,
            values.iter().flat_map(|&x| self.long(x)).collect(),
        )
    }

    fn rationals(self, tag: u16, kind: u16, numerators: &[i32], denominator: u32) -> Field {
        let bytes = numerators
            .iter()
            .flat_map(|&n| [n as u32, denominator])
            .flat_map(|v| self.long(v))
            .collect();
        Field(tag, kind, numerators.len() as u32, bytes)
    }

    fn ifd(self, data: &mut Vec<u8>, mut fields: Vec<Field>, next: u32) -> u32 {
        fields.sort_unstable_by_key(|field| field.0);
        let mut directory = self.short(fields.len() as u16).to_vec();
        for Field(id, kind, count, mut bytes) in fields {
            directory.extend(self.short(id));
            directory.extend(self.short(kind));
            directory.extend(self.long(count));
            if bytes.len() <= 4 {
                bytes.resize(4, 0);
                directory.extend(bytes);
            } else {
                directory.extend(self.long(append(data, &bytes)));
            }
        }
        directory.extend(self.long(next));
        append(data, &directory)
    }
}

struct Field(u16, u16, u32, Vec<u8>);

fn bytes(tag: u16, kind: u16, data: &[u8]) -> Field {
    Field(tag, kind, data.len() as u32, data.to_vec())
}

fn append(data: &mut Vec<u8>, block: &[u8]) -> u32 {
    if data.len() % 2 == 1 {
        data.push(0);
    }
    let offset = data.len() as u32;
    data.extend_from_slice(block);
    offset
}

#[derive(Clone, Copy, Debug)]
pub struct Fixture {
    pub order: Order,
    pub bits: u16,
    pub width: u32,
    pub height: u32,
    pub rows: u32,
    pub sub_ifd: bool,
}

pub const SINGLE: Fixture = Fixture {
    order: Order::Little,
    bits: 8,
    width: 67,
    height: 53,
    rows: 53,
    sub_ifd: false,
};
pub const MULTI: Fixture = Fixture {
    order: Order::Big,
    bits: 16,
    rows: 13,
    sub_ifd: true,
    ..SINGLE
};

pub fn matrix() -> impl Iterator<Item = Fixture> {
    [Order::Little, Order::Big].into_iter().flat_map(|order| {
        [8, 12, 16].into_iter().flat_map(move |bits| {
            [SINGLE, MULTI].map(|f| Fixture {
                order,
                bits,
                width: if bits == 12 { 68 } else { f.width },
                ..f
            })
        })
    })
}

impl Fixture {
    fn image(self, data: &mut Vec<u8>, preview: bool, tiled: bool) -> Vec<Field> {
        let o = self.order;
        let mut offsets = Vec::new();
        let mut counts = Vec::new();
        for y0 in (0..self.height).step_by(self.rows as usize) {
            // Include low-order bits, high values and independent RGB channels.
            // Large samples use the same smooth gradients without wrapping.
            let mut pixels = Vec::new();
            let mut pending: Option<u32> = None;
            for y in y0..(y0 + self.rows).min(self.height) {
                for x in 0..self.width {
                    let rgb = [x * 31 + y, y * 41 + x, 65535 - x * 13 - y * 19];
                    for value in rgb {
                        match self.bits {
                            8 => pixels.push(value as u8),
                            12 => {
                                let v = value & 4095;
                                if let Some(first) = pending.take() {
                                    pixels
                                        .extend_from_slice(&((first << 12) | v).to_be_bytes()[1..]);
                                } else {
                                    pending = Some(v);
                                }
                            }
                            16 => pixels.extend(o.short(value as u16)),
                            _ => unreachable!(),
                        }
                    }
                }
            }
            offsets.push(append(data, &pixels));
            counts.push(pixels.len() as u32);
            data.extend([0xde, 0xad, 0xbe, 0xef]);
        }
        self.fields(preview, 1, tiled.then_some(self.width), &offsets, &counts)
    }

    fn fields(
        self,
        preview: bool,
        compression: u16,
        tile_width: Option<u32>,
        offsets: &[u32],
        counts: &[u32],
    ) -> Vec<Field> {
        let o = self.order;
        let mut fields = vec![
            o.longs(254, &[u32::from(preview)]),
            o.longs(256, &[self.width]),
            o.longs(257, &[self.height]),
            o.shorts(258, &[self.bits; 3]),
            o.shorts(259, &[compression]),
            o.shorts(262, &[if preview { 2 } else { 34892 }]),
            o.shorts(277, &[3]),
            o.shorts(284, &[1]),
            o.shorts(339, &[1; 3]),
        ];
        if let Some(width) = tile_width {
            fields.extend([
                o.longs(322, &[width]),
                o.longs(323, &[self.rows]),
                o.longs(324, offsets),
                o.longs(325, counts),
            ]);
        } else {
            fields.extend([
                o.longs(273, offsets),
                o.longs(278, &[self.rows]),
                o.longs(279, counts),
            ]);
        }
        if !preview {
            fields.extend([
                o.shorts(50713, &[1, 1]),
                o.shorts(50714, &[1, 2, 3]),
                o.longs(50717, &[(1 << self.bits) - 1; 3]),
            ]);
        }
        fields
    }

    pub fn build(self) -> Vec<u8> {
        self.container(false)
    }

    fn container(self, tiled: bool) -> Vec<u8> {
        self.wrap(4, 3, None, |data| self.image(data, false, tiled))
    }

    fn wrap(
        self,
        minor: u8,
        backward: u8,
        digest: Option<(u16, [u8; 16])>,
        image: impl FnOnce(&mut Vec<u8>) -> Vec<Field>,
    ) -> Vec<u8> {
        let o = self.order;
        let mut data = match o {
            Order::Little => b"II".to_vec(),
            Order::Big => b"MM".to_vec(),
        };
        data.extend(o.short(42));
        data.extend([0; 4]);
        let raw = image(&mut data);
        let preview = Self {
            width: 8,
            height: 5,
            rows: 5,
            bits: 8,
            ..self
        }
        .image(&mut data, true, false);
        let (mut root, next) = if self.sub_ifd {
            let sub = o.ifd(&mut data, raw, 0);
            let mut root = preview;
            root.push(o.longs(330, &[sub]));
            (root, 0)
        } else {
            (raw, o.ifd(&mut data, preview, 0))
        };
        let exif = o.ifd(
            &mut data,
            vec![
                o.rationals(33434, 5, &[1], 125),
                bytes(36864, 7, b"0232"),
                bytes(36867, 2, b"2026:01:02 03:04:05\0"),
            ],
            0,
        );
        let gps = o.ifd(
            &mut data,
            vec![
                bytes(0, 1, &[2, 3, 0, 0]),
                bytes(1, 2, b"N\0"),
                o.rationals(2, 5, &[35, 41, 22], 1),
                bytes(3, 2, b"E\0"),
                o.rationals(4, 5, &[139, 42, 30], 1),
            ],
            0,
        );
        root.extend([
            o.shorts(274, &[1]),
            o.longs(34665, &[exif]),
            o.longs(34853, &[gps]),
            bytes(50706, 1, &[1, minor, 0, 0]),
            bytes(50707, 1, &[1, backward, 0, 0]),
            bytes(50708, 2, b"imag2 synthetic RGB\0"),
            o.rationals(50721, 10, &[110, -10, 0, 0, 100, 0, 0, -5, 105], 100),
            o.rationals(50728, 5, &[1, 2, 1], 2),
            o.shorts(50778, &[21]),
            bytes(65000, 7, b"opaque\x00\xfe\x80"),
        ]);
        if let Some((id, value)) = digest {
            root.push(bytes(id, 1, &value));
        }
        let ifd0 = o.ifd(&mut data, root, next);
        data[4..8].copy_from_slice(&o.long(ifd0));
        data
    }
}

pub fn tiled() -> Vec<u8> {
    Fixture {
        width: 64,
        height: 48,
        rows: 48,
        ..SINGLE
    }
    .container(true)
}

#[derive(Clone, Copy, Debug)]
pub enum Jpeg {
    Lossless(u8),
    Baseline,
}

impl Jpeg {
    pub fn compression(self) -> u16 {
        match self {
            Self::Lossless(_) => 7,
            Self::Baseline => 34892,
        }
    }

    pub fn block(self, width: u32, height: u32, index: u8) -> Vec<u8> {
        match self {
            Self::Lossless(precision) => {
                // Single DC table: category 0 = 00, category 1 = 01 plus a sign bit.
                let mut data = vec![0xff, 0xd8, 0xff, 0xc4, 0, 21, 0, 0, 2];
                data.extend([0; 14]);
                data.extend([0, 1]);
                data.extend([0xff, 0xc3, 0, 17, precision]);
                data.extend((height as u16).to_be_bytes());
                data.extend((width as u16).to_be_bytes());
                data.extend([3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
                data.extend([0xff, 0xda, 0, 12, 3, 1, 0, 2, 0, 3, 0, 1, 0, 0]);
                // Predictor 1, differences (0, ±1, ±1). Each RGB pixel is
                // exactly one byte, with a different ramp for each block.
                let pixel = 0x12 | ((index & 2) << 2) | (index & 1);
                data.extend(std::iter::repeat_n(pixel, (width * height) as usize));
                data.extend([0xff, 0xd9]);
                data
            }
            Self::Baseline => {
                let pixels = image::RgbImage::from_fn(width, height, |x, y| {
                    image::Rgb([(7 * x) as u8, (9 * y) as u8, 31 * index])
                });
                let mut data = Vec::new();
                image::codecs::jpeg::JpegEncoder::new(&mut data)
                    .encode_image(&pixels)
                    .unwrap();
                // A COM marker distinguishes byte reconstruction from pixel equivalence.
                data.splice(2..2, [0xff, 0xfe, 0, 3, index]);
                data
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct JpegFixture {
    pub sample: Fixture,
    pub codec: Jpeg,
    pub tiled: bool,
    pub digest: Option<(u16, [u8; 16])>,
}

impl JpegFixture {
    pub fn new(order: Order, bits: u16, codec: Jpeg, tiled: bool) -> Self {
        // Two strips (16 + 3 rows) or a 2x2 grid of full 16x16 tiles.
        let sample = Fixture {
            order,
            bits,
            width: 30,
            height: 19,
            rows: 16,
            sub_ifd: tiled,
        };
        Self {
            sample,
            codec,
            tiled,
            digest: None,
        }
    }

    pub fn build(self) -> Vec<u8> {
        self.with_last_block(|_| {})
    }

    pub fn with_last_block(self, edit: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let s = self.sample;
        let minor = match self.codec {
            Jpeg::Lossless(_) => 1,
            Jpeg::Baseline => 4,
        };
        s.wrap(
            if self.digest.is_some() { 4 } else { minor },
            minor,
            self.digest,
            |data| {
                let tile_width = self.tiled.then_some(16);
                let width = tile_width.unwrap_or(s.width);
                let mut blocks = Vec::new();
                for y in (0..s.height).step_by(s.rows as usize) {
                    let height = if self.tiled {
                        s.rows
                    } else {
                        s.rows.min(s.height - y)
                    };
                    for _ in 0..s.width.div_ceil(width) {
                        blocks.push(self.codec.block(width, height, blocks.len() as u8));
                    }
                }
                edit(blocks.last_mut().unwrap());
                let mut offsets = Vec::new();
                let mut counts = Vec::new();
                for block in blocks {
                    offsets.push(append(data, &block));
                    counts.push(block.len() as u32);
                    data.extend([0xde, 0xad, 0xbe, 0xef]);
                }
                s.fields(
                    false,
                    self.codec.compression(),
                    tile_width,
                    &offsets,
                    &counts,
                )
            },
        )
    }
}

mod preview;

/// RAW in IFD0 followed by one or more camera JPEGs in the listed order.
pub fn with_jpegs(
    order: Order,
    orientation: u16,
    color: u32,
    images: &[(u32, u32, &[u8])],
) -> Vec<u8> {
    let sample = Fixture {
        order,
        bits: 16,
        ..SINGLE
    };
    let mut data = match order {
        Order::Little => b"II".to_vec(),
        Order::Big => b"MM".to_vec(),
    };
    data.extend(order.short(42));
    data.extend([0; 4]);
    let mut root = sample.image(&mut data, false, false);
    root.extend([
        order.shorts(274, &[orientation]),
        bytes(50706, 1, &[1, 4, 0, 0]),
    ]);
    let mut next = 0;
    for &(width, height, jpeg) in images.iter().rev() {
        let start = append(&mut data, jpeg);
        next = order.ifd(
            &mut data,
            vec![
                order.longs(254, &[1]),
                order.longs(256, &[width]),
                order.longs(257, &[height]),
                order.shorts(258, &[8; 3]),
                order.shorts(259, &[7]),
                order.shorts(262, &[6]),
                order.longs(273, &[start]),
                order.shorts(277, &[3]),
                order.longs(278, &[height]),
                order.longs(279, &[jpeg.len() as u32]),
                order.longs(50970, &[color]),
            ],
            next,
        );
    }
    let start = order.ifd(&mut data, root, next);
    data[4..8].copy_from_slice(&order.long(start));
    data
}
