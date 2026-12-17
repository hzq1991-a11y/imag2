//! Typed seams for oneVPL/NVENC and a replaceable HEIF container adapter.
//! No GPU is advertised as usable until native session + still-image tests pass.
mod alpha;
#[cfg(test)]
mod alpha_decode_tests;
mod avif;
mod bmff;
mod codec;
mod gpu;
mod heic;
mod heif;
mod hevc;
mod jpeg;
mod jpeg_native;
mod jpeg_nvidia_native;
#[cfg(test)]
mod jpeg_nvidia_probe_tests;
#[cfg(test)]
mod jpeg_session_tests;
pub(crate) use jpeg::JpegBackend;
mod native;
mod readback;
pub use codec::ffmpeg_path;
pub use readback::probe_heif;
mod sequence;
mod stream;
mod yuv;

#[derive(Debug)]
struct Layout {
    payloads: bmff::Payloads,
    // Coded geometry for the SDK and SPS. User operations use display_info().
    info: imag2_core::ImageInfo,
    // `irot`/`imir`/`clap` in `ipma` association order.
    transforms: heif::Transforms,
    // True when the general parser, not the private writer profile, read this
    // file: a driver refusal there may only be a limit of the SDK, never a
    // property of an image this program produced.
    third_party: bool,
    file_len: u64,
    matrix: u8,
    full_range: bool,
    chroma_position: u8,
}
impl Layout {
    fn display_info(&self) -> imag2_core::ImageInfo {
        let mut info = self.info.clone();
        (info.width, info.height) = self.transforms.apply((info.width, info.height));
        info
    }
}
pub(crate) use gpu::Gpu;
use imag2_core::{Chroma, ComponentStatus, Error, Result, Speed};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImageCodec {
    Av1,
    Hevc,
}
impl ImageCodec {
    fn from_path(path: &std::path::Path) -> Option<Self> {
        let ext = path.extension()?;
        if ext.eq_ignore_ascii_case("avif") {
            Some(Self::Av1)
        } else if ext.eq_ignore_ascii_case("heic") || ext.eq_ignore_ascii_case("heif") {
            Some(Self::Hevc)
        } else {
            None
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Av1 => "AVIF",
            Self::Hevc => "HEIC",
        }
    }
    fn encoder(self) -> &'static str {
        match self {
            Self::Av1 => "av1_nvenc",
            Self::Hevc => "hevc_nvenc",
        }
    }
    fn decoder(self) -> &'static str {
        match self {
            Self::Av1 => "av1_cuvid",
            Self::Hevc => "hevc_cuvid",
        }
    }
    fn verifier(self) -> &'static str {
        match self {
            Self::Av1 => "libheif",
            Self::Hevc => "libheif 1.23.7 + libde265",
        }
    }
    fn inspect(
        self,
        path: &std::path::Path,
        limits: &imag2_core::SchedulerConfig,
    ) -> Result<Layout> {
        match self {
            Self::Av1 => avif::inspect(path, limits),
            Self::Hevc => heic::inspect(path, limits),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PixelLayout {
    Rgba8,
    Nv12,
    P010,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorInfo {
    pub full_range: bool,
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    pub icc: Option<Vec<u8>>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuDevice {
    pub id: String,
    pub vendor: String,
    pub name: String,
    pub driver: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncoderCapabilities {
    pub device_id: String,
    pub codec: ImageCodec,
    pub bit_depths: Vec<u8>,
    pub chroma: Vec<Chroma>,
    pub input_layouts: Vec<PixelLayout>,
    pub max_width: u32,
    pub max_height: u32,
    pub still_picture_verified: bool,
    pub alpha: bool,
}
#[derive(Debug, Clone)]
pub struct EncoderConfig {
    pub device_id: String,
    pub codec: ImageCodec,
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub chroma: Chroma,
    pub quality: u8,
    pub speed: Speed,
    pub color: ColorInfo,
}
/// Planes carry explicit stride/extent. Pixel conversion belongs at this seam.
pub struct Plane<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub rows: usize,
}
pub struct InputFrame<'a> {
    pub layout: PixelLayout,
    pub width: u32,
    pub height: u32,
    pub planes: Vec<Plane<'a>>,
    pub color: ColorInfo,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BitstreamLayout {
    Av1Obu,
    HevcNalUnits,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncodedStillImage {
    pub codec: ImageCodec,
    pub layout: BitstreamLayout,
    pub packets: Vec<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub chroma: Chroma,
    pub color: ColorInfo,
    pub actual_device_id: String,
    pub actual_encoder: String,
}

pub trait HardwareImageEncoder: Send + Sync {
    fn enumerate_devices(&self) -> Result<Vec<GpuDevice>>;
    fn query_capabilities(
        &self,
        device: &GpuDevice,
        codec: ImageCodec,
    ) -> Result<EncoderCapabilities>;
    fn create_session(&self, config: &EncoderConfig) -> Result<Box<dyn EncoderSession>>;
}
pub trait EncoderSession: Send {
    fn encode_still(&mut self, input: &InputFrame<'_>) -> Result<EncodedStillImage>;
}
pub trait PixelConverter: Send + Sync {
    fn convert(&self, input: &InputFrame<'_>, output: PixelLayout) -> Result<Vec<Vec<u8>>>;
}
pub trait HeifContainerWriter: Send + Sync {
    fn validate_stream(&self, encoded: &EncodedStillImage) -> Result<()>;
    fn write(&self, encoded: &EncodedStillImage, destination: &std::path::Path) -> Result<()>;
}

impl InputFrame<'_> {
    pub fn validate(&self) -> Result<()> {
        if self.width == 0 || self.height == 0 {
            return Err(Error::Invalid("frame dimensions must be nonzero".into()));
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let expected: Vec<(usize, usize)> = match self.layout {
            PixelLayout::Rgba8 => vec![(
                w.checked_mul(4)
                    .ok_or_else(|| Error::Invalid("stride overflow".into()))?,
                h,
            )],
            PixelLayout::Nv12 | PixelLayout::P010 => {
                let bytes = if self.layout == PixelLayout::Nv12 {
                    1
                } else {
                    2
                };
                let y = w
                    .checked_mul(bytes)
                    .ok_or_else(|| Error::Invalid("luma stride overflow".into()))?;
                // Each subsampled position stores both U and V, even on odd widths.
                let uv = w
                    .div_ceil(2)
                    .checked_mul(2 * bytes)
                    .ok_or_else(|| Error::Invalid("chroma stride overflow".into()))?;
                vec![(y, h), (uv, h.div_ceil(2))]
            }
        };
        if self.planes.len() != expected.len() {
            return Err(Error::Invalid(
                "pixel plane count does not match layout".into(),
            ));
        }
        for (plane, (minimum_stride, rows)) in self.planes.iter().zip(expected) {
            if plane.rows != rows
                || plane.stride < minimum_stride
                || plane
                    .stride
                    .checked_mul(rows)
                    .is_none_or(|size| size > plane.data.len())
            {
                return Err(Error::Invalid(
                    "pixel plane stride/extent is invalid".into(),
                ));
            }
        }
        Ok(())
    }
}

pub fn component_statuses() -> Vec<ComponentStatus> {
    vec![ComponentStatus {
        id: "heif-container".into(),
        available: false,
        version: None,
        detail: "generic libheif encoder plugin pending; GPU paths use single-item writers".into(),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color() -> ColorInfo {
        ColorInfo {
            full_range: true,
            primaries: 1,
            transfer: 13,
            matrix: 6,
            icc: None,
        }
    }

    #[test]
    fn odd_chroma_extents_include_both_components() {
        for (layout, bytes) in [(PixelLayout::Nv12, 1), (PixelLayout::P010, 2)] {
            let y = vec![0u8; 5 * 3 * bytes];
            let uv = vec![0u8; 6 * 2 * bytes];
            let mut frame = InputFrame {
                layout,
                width: 5,
                height: 3,
                color: color(),
                planes: vec![
                    Plane {
                        data: &y,
                        stride: 5 * bytes,
                        rows: 3,
                    },
                    Plane {
                        data: &uv,
                        stride: 6 * bytes,
                        rows: 2,
                    },
                ],
            };
            assert!(frame.validate().is_ok());
            frame.planes[1].stride -= 1;
            assert!(frame.validate().is_err());
            frame.planes[1].stride += 1;
            frame.planes[1].data = &uv[..uv.len() - 1];
            assert!(frame.validate().is_err());
        }
    }

    #[test]
    fn nv12_requires_two_planes_with_even_chroma_rows() {
        let luma = vec![0u8; 64 * 32];
        let chroma = vec![0u8; 64 * 16];
        let frame = InputFrame {
            layout: PixelLayout::Nv12,
            width: 64,
            height: 32,
            color: color(),
            planes: vec![
                Plane {
                    data: &luma,
                    stride: 64,
                    rows: 32,
                },
                Plane {
                    data: &chroma,
                    stride: 64,
                    rows: 16,
                },
            ],
        };
        assert!(frame.validate().is_ok());
        let short = InputFrame {
            planes: vec![Plane {
                data: &luma,
                stride: 64,
                rows: 32,
            }],
            ..frame
        };
        assert!(short.validate().is_err());
    }

    #[test]
    fn p010_rows_and_minimum_stride_are_enforced() {
        let y = vec![0u8; 64 * 2 * 32];
        let c = vec![0u8; 32 * 4 * 16];
        let valid = InputFrame {
            layout: PixelLayout::P010,
            width: 64,
            height: 32,
            color: color(),
            planes: vec![
                Plane {
                    data: &y,
                    stride: 128,
                    rows: 32,
                },
                Plane {
                    data: &c,
                    stride: 128,
                    rows: 16,
                },
            ],
        };
        assert!(valid.validate().is_ok());
        let undersized = InputFrame {
            planes: vec![
                Plane {
                    data: &y,
                    stride: 128,
                    rows: 32,
                },
                Plane {
                    data: &c,
                    stride: 63,
                    rows: 16,
                },
            ],
            ..valid
        };
        assert!(undersized.validate().is_err());
    }

    #[test]
    fn zero_dimensions_and_short_padded_buffers_are_rejected() {
        let data = vec![0u8; 16];
        let tiny = InputFrame {
            layout: PixelLayout::Rgba8,
            width: 0,
            height: 1,
            color: color(),
            planes: vec![Plane {
                data: &data,
                stride: 4,
                rows: 1,
            }],
        };
        assert!(tiny.validate().is_err());
        let padded = InputFrame {
            layout: PixelLayout::Rgba8,
            width: 8,
            height: 4,
            color: color(),
            planes: vec![Plane {
                data: &data,
                stride: 32,
                rows: 4,
            }],
        };
        assert!(padded.validate().is_err());
    }

    fn thirdparty_sample(name: &str) -> Option<std::path::PathBuf> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../out/thirdparty-heic")
            .join(name);
        path.is_file().then_some(path)
    }

    #[test]
    fn reads_a_libheif_written_single_image_end_to_end() {
        let Some(path) = thirdparty_sample("libheif-single.heic") else {
            eprintln!("skipping: out/thirdparty-heic/libheif-single.heic is absent");
            return;
        };
        let limits = imag2_core::SchedulerConfig::default();
        let layout = ImageCodec::Hevc.inspect(&path, &limits).unwrap();
        assert_eq!((layout.info.width, layout.info.height), (1024, 768));
        assert_eq!(layout.info.bits_per_channel, 8);
        assert_eq!(layout.info.format, "heic");
        assert_eq!((layout.matrix, layout.full_range), (6, true));
        let stream = stream::extract(ImageCodec::Hevc, &path, &layout).unwrap();
        let mut at = 0;
        let mut kinds = Vec::new();
        while at + 4 <= stream.len() {
            assert_eq!(&stream[at..at + 4], &[0, 0, 0, 1]);
            kinds.push(stream[at + 4] >> 1);
            at = stream[at + 4..]
                .windows(4)
                .position(|window| window == [0, 0, 0, 1])
                .map_or(stream.len(), |next| at + 4 + next);
        }
        assert_eq!(kinds, vec![32, 33, 34, 20]);
        assert_eq!(at, stream.len());
    }

    #[test]
    fn rejects_the_multi_image_sample_with_a_clear_message() {
        let Some(path) = thirdparty_sample("example.heic") else {
            eprintln!("skipping: out/thirdparty-heic/example.heic is absent");
            return;
        };
        let limits = imag2_core::SchedulerConfig::default();
        let error = ImageCodec::Hevc
            .inspect(&path, &limits)
            .expect_err("multi-image sample must be rejected");
        let message = error.to_string();
        assert!(
            message.contains("multiple images") && message.contains("grid layout"),
            "{message}"
        );
    }
}
