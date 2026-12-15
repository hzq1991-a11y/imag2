//! Pixel-domain JPEG XL through the explicitly pinned libjxl 0.13.0 C ABI.
//!
//! Layouts below are transcribed from the downloaded 0.13.0 `types.h`,
//! `codestream_header.h`, and `color_encoding.h`. C enums deliberately use
//! `c_int`: an unexpected native discriminant must never create an invalid
//! Rust enum. The caller must retain the main Library longer than PixelApi.
use super::{Api, Decoder, Encoder, decoder_status, grow_buffer, symbol};
use imag2_core::{CancellationToken, Error, ErrorKind, ImageInfo, Result, SchedulerConfig};
use image::{DynamicImage, GrayAlphaImage, GrayImage, RgbaImage};
use libloading::Library;
use std::{
    borrow::Cow,
    ffi::{c_int, c_void},
    path::Path,
    ptr::{self, NonNull},
};

mod strip;

const ABI_VERSION: u32 = 13_000;
const BASIC_INFO: c_int = 0x40;
const COLOR_ENCODING: c_int = 0x100;
const FRAME: c_int = 0x400;
const FULL_IMAGE: c_int = 0x1000;
const BOX: c_int = 0x4000;
const FRAME_PROGRESSION: c_int = 0x8000;
const NEED_IMAGE_OUT_BUFFER: c_int = 5;
const SUCCESS: c_int = 0;
const ERROR: c_int = 1;
const NEED_MORE_INPUT: c_int = 2;
const NEED_MORE_OUTPUT: c_int = 2;
const TARGET_ORIGINAL: c_int = 0;
const TARGET_DATA: c_int = 1;
const CHANNEL_ALPHA: c_int = 0;
const FRAME_SETTING_EFFORT: c_int = 0;
const FRAME_SETTING_KEEP_INVISIBLE: c_int = 12;
const MAX_ICC_BYTES: usize = 16 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;
const SCAN_PIXELS: usize = 16 * 1024;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct PreviewHeader {
    xsize: u32,
    ysize: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct AnimationHeader {
    tps_numerator: u32,
    tps_denominator: u32,
    num_loops: u32,
    have_timecodes: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct BasicInfo {
    have_container: c_int,
    xsize: u32,
    ysize: u32,
    bits_per_sample: u32,
    exponent_bits_per_sample: u32,
    intensity_target: f32,
    min_nits: f32,
    relative_to_max_display: c_int,
    linear_below: f32,
    uses_original_profile: c_int,
    have_preview: c_int,
    have_animation: c_int,
    orientation: c_int,
    num_color_channels: u32,
    num_extra_channels: u32,
    alpha_bits: u32,
    alpha_exponent_bits: u32,
    alpha_premultiplied: c_int,
    preview: PreviewHeader,
    animation: AnimationHeader,
    intrinsic_xsize: u32,
    intrinsic_ysize: u32,
    padding: [u8; 100],
}

impl Default for BasicInfo {
    fn default() -> Self {
        // All fields are C integer/float types or byte arrays, for which zero
        // is a valid representation. The encoder still calls InitBasicInfo.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct ExtraChannelInfo {
    channel_type: c_int,
    bits_per_sample: u32,
    exponent_bits_per_sample: u32,
    dim_shift: u32,
    name_length: u32,
    alpha_premultiplied: c_int,
    spot_color: [f32; 4],
    cfa_channel: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct BlendInfo {
    blendmode: c_int,
    source: u32,
    alpha: u32,
    clamp: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct LayerInfo {
    have_crop: c_int,
    crop_x0: i32,
    crop_y0: i32,
    xsize: u32,
    ysize: u32,
    blend_info: BlendInfo,
    save_as_reference: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct FrameHeader {
    duration: u32,
    timecode: u32,
    name_length: u32,
    is_last: c_int,
    layer_info: LayerInfo,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct ColorEncoding {
    color_space: c_int,
    white_point: c_int,
    white_point_xy: [f64; 2],
    primaries: c_int,
    primaries_red_xy: [f64; 2],
    primaries_green_xy: [f64; 2],
    primaries_blue_xy: [f64; 2],
    transfer_function: c_int,
    gamma: f64,
    rendering_intent: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct PixelFormat {
    num_channels: u32,
    data_type: c_int,
    endianness: c_int,
    align: usize,
}

impl PixelFormat {
    fn u8(channels: u32) -> Self {
        Self {
            num_channels: channels,
            data_type: 2,  // JXL_TYPE_UINT8
            endianness: 0, // JXL_NATIVE_ENDIAN; immaterial for uint8_t
            align: 0,
        }
    }
}

#[repr(C)]
struct BitDepth {
    kind: c_int,
    bits_per_sample: u32,
    exponent_bits_per_sample: u32,
}

// JXL_BIT_DEPTH_FROM_CODESTREAM uses BasicInfo. The two custom fields are ignored.
const FROM_CODESTREAM: BitDepth = BitDepth {
    kind: 1,
    bits_per_sample: 0,
    exponent_bits_per_sample: 0,
};

type SetBitDepth = unsafe extern "C" fn(*mut c_void, *const BitDepth) -> c_int;
type InitBasicInfo = unsafe extern "C" fn(*mut BasicInfo);
type SetBasicInfo = unsafe extern "C" fn(*mut c_void, *const BasicInfo) -> c_int;
type GetBasicInfo = unsafe extern "C" fn(*const c_void, *mut BasicInfo) -> c_int;
type GetExtraChannelInfo =
    unsafe extern "C" fn(*const c_void, usize, *mut ExtraChannelInfo) -> c_int;
type GetFrameHeader = unsafe extern "C" fn(*const c_void, *mut FrameHeader) -> c_int;
type GetExtraBlendInfo = unsafe extern "C" fn(*const c_void, usize, *mut BlendInfo) -> c_int;
type ColorSetSrgb = unsafe extern "C" fn(*mut ColorEncoding, c_int);
type SetColorEncoding = unsafe extern "C" fn(*mut c_void, *const ColorEncoding) -> c_int;
type SetOutputColorProfile =
    unsafe extern "C" fn(*mut c_void, *const ColorEncoding, *const u8, usize) -> c_int;
type GetIccSize = unsafe extern "C" fn(*const c_void, c_int, *mut usize) -> c_int;
type GetIcc = unsafe extern "C" fn(*const c_void, c_int, *mut u8, usize) -> c_int;
type ImageOutBufferSize =
    unsafe extern "C" fn(*const c_void, *const PixelFormat, *mut usize) -> c_int;
type SetImageOutBuffer =
    unsafe extern "C" fn(*mut c_void, *const PixelFormat, *mut c_void, usize) -> c_int;
type AddImageFrame =
    unsafe extern "C" fn(*const c_void, *const PixelFormat, *const c_void, usize) -> c_int;
type SetFrameDistance = unsafe extern "C" fn(*mut c_void, f32) -> c_int;
type SetExtraDistance = unsafe extern "C" fn(*mut c_void, usize, f32) -> c_int;
type DistanceFromQuality = unsafe extern "C" fn(f32) -> f32;
type ParallelInit = unsafe extern "C" fn(*mut c_void, usize) -> c_int;
type ParallelFunction = unsafe extern "C" fn(*mut c_void, u32, usize);
type ParallelRunner = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    ParallelInit,
    ParallelFunction,
    u32,
    u32,
) -> c_int;
type SetParallelRunner =
    unsafe extern "C" fn(*mut c_void, Option<ParallelRunner>, *mut c_void) -> c_int;
type CreateRunner = unsafe extern "C" fn(*const c_void, usize) -> *mut c_void;

/// RGB files return RGBA8. Gray files return L8/LA8 so their actual GRAY ICC
/// remains valid; callers must not attach it to a converted RGB buffer.
pub(super) struct DecodedPixels {
    pub image: DynamicImage,
    pub icc: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DecodeMode {
    Full,
    Compact,
    List,
    Strip,
}

pub(super) struct PixelApi {
    base: Api,
    encoder_set_frame_bit_depth: Option<SetBitDepth>,
    decoder_set_image_out_bit_depth: Option<SetBitDepth>,
    encoder_init_basic_info: InitBasicInfo,
    encoder_set_basic_info: SetBasicInfo,
    encoder_set_color_encoding: SetColorEncoding,
    encoder_set_icc_profile: super::SetBytes,
    encoder_add_image_frame: AddImageFrame,
    encoder_set_frame_lossless: super::SetBool,
    encoder_set_frame_distance: SetFrameDistance,
    encoder_set_extra_channel_distance: SetExtraDistance,
    encoder_distance_from_quality: DistanceFromQuality,
    encoder_set_parallel_runner: SetParallelRunner,
    decoder_set_parallel_runner: SetParallelRunner,
    decoder_set_keep_orientation: super::SetBool,
    decoder_set_coalescing: super::SetBool,
    decoder_get_basic_info: GetBasicInfo,
    decoder_get_extra_channel_info: GetExtraChannelInfo,
    decoder_get_frame_header: GetFrameHeader,
    decoder_get_extra_blend_info: GetExtraBlendInfo,
    decoder_set_output_color_profile: SetOutputColorProfile,
    decoder_get_icc_size: GetIccSize,
    decoder_get_icc: GetIcc,
    decoder_image_out_buffer_size: ImageOutBufferSize,
    decoder_set_image_out_buffer: SetImageOutBuffer,
    decoder_flush_image: unsafe extern "C" fn(*mut c_void) -> c_int,
    decoder_skip_current_frame: unsafe extern "C" fn(*mut c_void) -> c_int,
    decoder_release_input: unsafe extern "C" fn(*mut c_void) -> usize,
    color_set_srgb: ColorSetSrgb,
    threads: ThreadApi,
}

impl PixelApi {
    /// `library_path` must identify the already loaded main library. The runner
    /// is loaded from its canonical directory, with no PATH fallback. Both
    /// encoder and decoder versions must be exactly 0.13.0 for these C structs.
    pub(super) fn load(library: &Library, library_path: &Path) -> Result<Self> {
        let base = Api::load(library)?;
        // SAFETY: the version functions take no arguments and are stateless.
        check_version(unsafe { (base.encoder_version)() }, unsafe {
            (base.decoder_version)()
        })?;
        let threads = ThreadApi::load(library_path)?;
        // SAFETY: signatures match the downloaded 0.13.0 headers. Main-library
        // symbols are copied; the parent backend must retain that Library.
        unsafe {
            Ok(Self {
                base,
                // Only RGB12 strips require these symbols. Keep the ordinary
                // pixel and full-range strip paths independent of them.
                encoder_set_frame_bit_depth: symbol(library, b"JxlEncoderSetFrameBitDepth\0").ok(),
                decoder_set_image_out_bit_depth: symbol(
                    library,
                    b"JxlDecoderSetImageOutBitDepth\0",
                )
                .ok(),
                encoder_init_basic_info: symbol(library, b"JxlEncoderInitBasicInfo\0")?,
                encoder_set_basic_info: symbol(library, b"JxlEncoderSetBasicInfo\0")?,
                encoder_set_color_encoding: symbol(library, b"JxlEncoderSetColorEncoding\0")?,
                encoder_set_icc_profile: symbol(library, b"JxlEncoderSetICCProfile\0")?,
                encoder_add_image_frame: symbol(library, b"JxlEncoderAddImageFrame\0")?,
                encoder_set_frame_lossless: symbol(library, b"JxlEncoderSetFrameLossless\0")?,
                encoder_set_frame_distance: symbol(library, b"JxlEncoderSetFrameDistance\0")?,
                encoder_set_extra_channel_distance: symbol(
                    library,
                    b"JxlEncoderSetExtraChannelDistance\0",
                )?,
                encoder_distance_from_quality: symbol(library, b"JxlEncoderDistanceFromQuality\0")?,
                encoder_set_parallel_runner: symbol(library, b"JxlEncoderSetParallelRunner\0")?,
                decoder_set_parallel_runner: symbol(library, b"JxlDecoderSetParallelRunner\0")?,
                decoder_set_keep_orientation: symbol(library, b"JxlDecoderSetKeepOrientation\0")?,
                decoder_set_coalescing: symbol(library, b"JxlDecoderSetCoalescing\0")?,
                decoder_get_basic_info: symbol(library, b"JxlDecoderGetBasicInfo\0")?,
                decoder_get_extra_channel_info: symbol(
                    library,
                    b"JxlDecoderGetExtraChannelInfo\0",
                )?,
                decoder_get_frame_header: symbol(library, b"JxlDecoderGetFrameHeader\0")?,
                decoder_get_extra_blend_info: symbol(
                    library,
                    b"JxlDecoderGetExtraChannelBlendInfo\0",
                )?,
                decoder_set_output_color_profile: symbol(
                    library,
                    b"JxlDecoderSetOutputColorProfile\0",
                )?,
                decoder_get_icc_size: symbol(library, b"JxlDecoderGetICCProfileSize\0")?,
                decoder_get_icc: symbol(library, b"JxlDecoderGetColorAsICCProfile\0")?,
                decoder_image_out_buffer_size: symbol(library, b"JxlDecoderImageOutBufferSize\0")?,
                decoder_set_image_out_buffer: symbol(library, b"JxlDecoderSetImageOutBuffer\0")?,
                decoder_flush_image: symbol(library, b"JxlDecoderFlushImage\0")?,
                decoder_skip_current_frame: symbol(library, b"JxlDecoderSkipCurrentFrame\0")?,
                decoder_release_input: symbol(library, b"JxlDecoderReleaseInput\0")?,
                color_set_srgb: symbol(library, b"JxlColorEncodingSetToSRGB\0")?,
                threads,
            })
        }
    }

    pub(super) fn probe(&self, input: &[u8], limits: &SchedulerConfig) -> Result<ImageInfo> {
        self.inspect(input, limits).map(|(info, _)| info)
    }

    /// Reads basic/color/first-frame headers, applies the same output color
    /// choice as decode, and returns TARGET_DATA ICC. No raster is decoded.
    /// Full stream integrity, including truncation, is checked by decode.
    pub(super) fn inspect(
        &self,
        input: &[u8],
        limits: &SchedulerConfig,
    ) -> Result<(ImageInfo, Vec<u8>)> {
        let header = self.inspect_target(input, limits, TARGET_DATA)?;
        Ok((header.info, header.icc))
    }

    /// Returns the original metadata color profile, which can differ from the
    /// actual sRGB decoder output for XYB. Never attach this to output pixels
    /// without checking/converting their color space.
    pub(super) fn original_icc(&self, input: &[u8], limits: &SchedulerConfig) -> Result<Vec<u8>> {
        self.inspect_target(input, limits, TARGET_ORIGINAL)
            .map(|header| header.icc)
    }

    fn inspect_target(
        &self,
        input: &[u8],
        limits: &SchedulerConfig,
        target: c_int,
    ) -> Result<Header> {
        let cancel = CancellationToken::default();
        validate_input(input, limits, &cancel)?;
        // Header-only probes never decode a raster. Use the caller thread
        // rather than starting a new pool for each supports/probe/ICC query.
        let runner = Runner::new(&self.threads, 1)?;
        let decoder = Decoder::new(&self.base)?;
        self.start_decoder(decoder.pointer.as_ptr(), &runner, input, DecodeMode::Full)?;
        self.read_header(
            decoder.pointer.as_ptr(),
            input.len(),
            limits,
            &cancel,
            target,
        )
    }

    pub(super) fn decode(
        &self,
        input: &[u8],
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<DecodedPixels> {
        self.decode_layout(input, limits, cancel, false)
    }

    pub(super) fn decode_layout(
        &self,
        input: &[u8],
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
        compact_rgb: bool,
    ) -> Result<DecodedPixels> {
        let mode = if compact_rgb {
            DecodeMode::Compact
        } else {
            DecodeMode::Full
        };
        self.decode_mode(input, limits, cancel, mode)
    }

    pub(super) fn decode_thumbnail(
        &self,
        input: &[u8],
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<DecodedPixels> {
        self.decode_mode(input, limits, cancel, DecodeMode::List)
    }

    fn decode_mode(
        &self,
        input: &[u8],
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
        mode: DecodeMode,
    ) -> Result<DecodedPixels> {
        cancel.check()?;
        let bounded_codestream = validate_input(input, limits, cancel)?;
        // SkipCurrentFrame cannot detect a truncated bare codestream. Only
        // use DC when an explicit container length covers the entire stream.
        let mode = if mode == DecodeMode::List && !bounded_codestream {
            DecodeMode::Compact
        } else {
            mode
        };
        let runner = Runner::new(&self.threads, limits.backend_threads)?;
        let decoder = Decoder::new(&self.base)?;
        let dec = decoder.pointer.as_ptr();
        self.start_decoder(dec, &runner, input, mode)?;
        let header = self.read_header(dec, input.len(), limits, cancel, TARGET_DATA)?;
        let format = PixelFormat::u8(if mode != DecodeMode::Full && header.info.channels == 3 {
            3
        } else {
            header.output_channels()
        });
        let expected = raster_len(header.info.width, header.info.height, format.num_channels)?;
        check_memory(&header.info, input.len(), header.icc.len(), limits)?;
        // Require whole 8x8 cells to preserve the exact display aspect ratio.
        let (width, height) = (header.info.width, header.info.height);
        let allow_dc = mode == DecodeMode::List
            && format.num_channels == 3
            && width.is_multiple_of(8)
            && height.is_multiple_of(8)
            && width.max(height) >= 96 * 8 * 2;
        let (pixels, dc) = self.decode_raster(
            decoder,
            format,
            header.info.bits_per_channel,
            expected,
            allow_dc,
            cancel,
        )?;
        let image = match format.num_channels {
            1 => DynamicImage::ImageLuma8(
                GrayImage::from_raw(header.info.width, header.info.height, pixels)
                    .ok_or_else(|| source_error("invalid grayscale raster length"))?,
            ),
            2 => DynamicImage::ImageLumaA8(
                GrayAlphaImage::from_raw(header.info.width, header.info.height, pixels)
                    .ok_or_else(|| source_error("invalid grayscale-alpha raster length"))?,
            ),
            3 if dc => {
                // FlushImage expands DC to a full-size raster. Take one sample
                // at each cell center before ICC conversion and display fit.
                let mut small = Vec::new();
                small
                    .try_reserve_exact(expected / 64)
                    .map_err(|_| budget_error("cannot reserve DC thumbnail"))?;
                for rows in pixels.chunks_exact(width as usize * 3 * 8) {
                    cancel.check()?;
                    let row = width as usize * 3;
                    for cell in rows[4 * row..5 * row].as_chunks::<24>().0 {
                        small.extend_from_slice(&cell[12..15]);
                    }
                }
                DynamicImage::ImageRgb8(
                    image::RgbImage::from_raw(width / 8, height / 8, small)
                        .ok_or_else(|| source_error("invalid JPEG XL DC raster length"))?,
                )
            }
            3 => DynamicImage::ImageRgb8(
                image::RgbImage::from_raw(header.info.width, header.info.height, pixels)
                    .ok_or_else(|| source_error("invalid RGB raster length"))?,
            ),
            4 => DynamicImage::ImageRgba8(
                RgbaImage::from_raw(header.info.width, header.info.height, pixels)
                    .ok_or_else(|| source_error("invalid RGBA raster length"))?,
            ),
            _ => unreachable!("only Gray, GrayAlpha, RGB or RGBA are admitted"),
        };
        Ok(DecodedPixels {
            image,
            icc: header.icc,
        })
    }

    fn decode_raster(
        &self,
        context: Decoder<'_>,
        format: PixelFormat,
        bits: u8,
        expected: usize,
        allow_dc: bool,
        cancel: &CancellationToken,
    ) -> Result<(Vec<u8>, bool)> {
        // Move the guard AFTER the buffer so decoder destruction precedes
        // deallocation on every early return. The caller retains input/runner.
        let mut pixels = Vec::new();
        let decoder = context;
        let dec = decoder.pointer.as_ptr();
        let mut buffer_set = false;
        let mut complete = false;
        let mut dc = false;
        loop {
            cancel.check()?;
            // SAFETY: decoder, input, runner, and any registered raster are live.
            let status = unsafe { (self.base.decoder_process_input)(dec) };
            cancel.check()?;
            match status {
                NEED_IMAGE_OUT_BUFFER => {
                    if buffer_set || complete {
                        return Err(unsupported("JPEG XL has more than one raster/frame"));
                    }
                    let mut native_size = 0;
                    // SAFETY: a complete supported frame header was checked
                    // before this point, and both pointers refer to live values.
                    decoder_status(
                        unsafe {
                            (self.decoder_image_out_buffer_size)(dec, &format, &mut native_size)
                        },
                        "ImageOutBufferSize",
                    )?;
                    if native_size != expected {
                        return Err(source_error(format!(
                            "libjxl raster size {native_size} differs from checked header size {expected}"
                        )));
                    }
                    cancel.check()?;
                    allocate_zeroed(&mut pixels, expected, "JPEG XL raster")?;
                    decoder_status(
                        unsafe {
                            (self.decoder_set_image_out_buffer)(
                                dec,
                                &format,
                                pixels.as_mut_ptr().cast(),
                                pixels.len(),
                            )
                        },
                        "SetImageOutBuffer",
                    )?;
                    if bits == 12 {
                        // libjxl requires a registered output buffer first.
                        let set_depth = self.decoder_set_image_out_bit_depth.ok_or_else(|| {
                            Error::coded(
                                ErrorKind::BackendUnavailable,
                                "RGB12 strips require JxlDecoderSetImageOutBitDepth",
                            )
                        })?;
                        decoder_status(
                            unsafe { set_depth(dec, &FROM_CODESTREAM) },
                            "SetImageOutBitDepth",
                        )?;
                    }
                    buffer_set = true;
                }
                FRAME_PROGRESSION => {
                    // Pinned libjxl defaults to kDC. A failed flush is nonfatal
                    // and streams without a DC step go straight to FULL_IMAGE.
                    if allow_dc
                        && buffer_set
                        && !complete
                        && unsafe { (self.decoder_flush_image)(dec) } == SUCCESS
                    {
                        cancel.check()?;
                        // Skip fine detail only for an interactive list row.
                        // Keep processing to SUCCESS to check the frame extent
                        // and trailing boxes. AC coefficients are not verified.
                        decoder_status(
                            unsafe { (self.decoder_skip_current_frame)(dec) },
                            "SkipCurrentFrame",
                        )?;
                        complete = true;
                        dc = true;
                    }
                }
                FULL_IMAGE => {
                    if !buffer_set || complete {
                        return Err(source_error(
                            "JPEG XL did not produce exactly one complete raster",
                        ));
                    }
                    complete = true;
                    // FULL_IMAGE alone is not completion: continue to SUCCESS.
                }
                SUCCESS => {
                    if !buffer_set || !complete {
                        return Err(source_error(
                            "JPEG XL ended before completing its only raster",
                        ));
                    }
                    let unprocessed = unsafe { (self.decoder_release_input)(dec) };
                    if unprocessed != 0 {
                        return Err(source_error(format!(
                            "JPEG XL has {unprocessed} unconsumed bytes after complete decoding"
                        )));
                    }
                    drop(decoder);
                    cancel.check()?;
                    return Ok((pixels, dc));
                }
                BOX => {} // No box output buffer: metadata is skipped without allocating it.
                FRAME => {
                    return Err(unsupported(
                        "multi-frame or multi-layer JPEG XL is unsupported",
                    ));
                }
                NEED_MORE_INPUT => return Err(source_error("truncated JPEG XL after CloseInput")),
                ERROR => {
                    return Err(source_error(
                        "libjxl pixel ProcessInput failed (decoder status 1)",
                    ));
                }
                _ => {
                    return Err(source_error(format!(
                        "libjxl returned unexpected pixel decoder status {status:#x}"
                    )));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &self,
        image: &RgbaImage,
        profile: Option<&[u8]>,
        quality: u8,
        lossless: bool,
        effort: u8,
        limit: usize,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        cancel.check()?;
        if quality > 100 || !(1..=9).contains(&effort) {
            return Err(Error::Invalid(
                "JPEG XL quality must be 0..100 and effort 1..9".into(),
            ));
        }
        if limit < 32 {
            return Err(super::output_limit_error(limit));
        }
        check_threads(threads)?;
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 || raster_len(width, height, 4)? != image.as_raw().len() {
            return Err(Error::Invalid(
                "JPEG XL needs a nonempty, tightly packed RGBA8 image".into(),
            ));
        }
        let gray = match profile {
            Some(profile) => icc_kind(profile)? == IccKind::Gray,
            None => false,
        };
        let prepared = prepare_input(image, gray, cancel)?;
        self.encode_prepared(
            prepared,
            (width, height),
            profile,
            quality,
            lossless,
            effort,
            limit,
            threads,
            cancel,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_prepared(
        &self,
        prepared: PreparedInput<'_>,
        (width, height): (u32, u32),
        profile: Option<&[u8]>,
        quality: u8,
        lossless: bool,
        effort: u8,
        limit: usize,
        threads: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let gray = prepared.format.num_channels <= 2;
        let mut output = Vec::new();
        let runner = Runner::new(&self.threads, threads)?;
        let encoder = Encoder::new(&self.base)?;
        let enc = encoder.pointer.as_ptr();
        let mut info = BasicInfo::default();
        // SAFETY: every pointer refers to a live correctly laid out C object.
        // InitBasicInfo is mandatory before assigning encoder metadata fields.
        unsafe {
            (self.encoder_init_basic_info)(&mut info);
            info.xsize = width;
            info.ysize = height;
            info.bits_per_sample = prepared.bits;
            info.exponent_bits_per_sample = 0;
            info.orientation = 1;
            info.num_color_channels = if gray { 1 } else { 3 };
            info.num_extra_channels = u32::from(prepared.has_alpha);
            info.alpha_bits = if prepared.has_alpha { prepared.bits } else { 0 };
            info.alpha_exponent_bits = 0;
            info.alpha_premultiplied = 0;
            // An attached ICC describes the unconverted input values. Preserve
            // that space in both lossy and lossless encodings; XYB is used only
            // for ordinary profile-less lossy sRGB input.
            info.uses_original_profile = c_int::from(lossless || profile.is_some());
            self.base.encoder_status(
                enc,
                (self.encoder_set_parallel_runner)(
                    enc,
                    Some(self.threads.run),
                    runner.pointer.as_ptr(),
                ),
                "SetParallelRunner",
            )?;
            self.base.encoder_status(
                enc,
                (self.encoder_set_basic_info)(enc, &info),
                "SetBasicInfo",
            )?;
            match profile {
                Some(profile) => self.base.encoder_status(
                    enc,
                    (self.encoder_set_icc_profile)(enc, profile.as_ptr(), profile.len()),
                    "SetICCProfile",
                )?,
                None => {
                    let mut color = ColorEncoding::default();
                    (self.color_set_srgb)(&mut color, c_int::from(gray));
                    self.base.encoder_status(
                        enc,
                        (self.encoder_set_color_encoding)(enc, &color),
                        "SetColorEncoding(sRGB)",
                    )?;
                }
            }
            let settings = (self.base.frame_settings_create)(enc, ptr::null());
            if settings.is_null() {
                return Err(budget_error("libjxl FrameSettingsCreate returned null"));
            }
            self.base.encoder_status(
                enc,
                (self.base.frame_settings_set_option)(
                    settings,
                    FRAME_SETTING_EFFORT,
                    i64::from(effort),
                ),
                "FrameSettingsSetOption(effort)",
            )?;
            self.base.encoder_status(
                enc,
                (self.base.frame_settings_set_option)(settings, FRAME_SETTING_KEEP_INVISIBLE, 1),
                "FrameSettingsSetOption(KEEP_INVISIBLE)",
            )?;
            // Use libjxl's own quality mapping, including quality=100. Setting
            // distance zero alone never substitutes for SetFrameLossless.
            let distance = (self.encoder_distance_from_quality)(f32::from(quality));
            if !distance.is_finite() || !(0.0..=25.0).contains(&distance) {
                return Err(Error::Processing(
                    "libjxl returned an invalid quality distance".into(),
                ));
            }
            self.base.encoder_status(
                enc,
                (self.encoder_set_frame_distance)(settings, distance),
                "SetFrameDistance",
            )?;
            self.base.encoder_status(
                enc,
                (self.encoder_set_frame_lossless)(settings, c_int::from(lossless)),
                "SetFrameLossless",
            )?;
            if prepared.has_alpha {
                // Alpha is always exact, independent of RGB quality/distance.
                self.base.encoder_status(
                    enc,
                    (self.encoder_set_extra_channel_distance)(settings, 0, 0.0),
                    "SetExtraChannelDistance(alpha=0)",
                )?;
            }
            if prepared.bits == 12 {
                let set_depth = self.encoder_set_frame_bit_depth.ok_or_else(|| {
                    Error::coded(
                        ErrorKind::BackendUnavailable,
                        "RGB12 strips require JxlEncoderSetFrameBitDepth",
                    )
                })?;
                self.base.encoder_status(
                    enc,
                    set_depth(settings, &FROM_CODESTREAM),
                    "SetFrameBitDepth",
                )?;
            }
            cancel.check()?;
            let status = (self.encoder_add_image_frame)(
                settings,
                &prepared.format,
                prepared.bytes.as_ptr().cast(),
                prepared.bytes.len(),
            );
            cancel.check()?;
            self.base.encoder_status(enc, status, "AddImageFrame")?;
            (self.base.encoder_close_input)(enc);
        }
        grow_buffer(&mut output, limit)?;
        let mut used = 0;
        loop {
            cancel.check()?;
            if output.len() - used < 32 {
                grow_buffer(&mut output, limit)?;
                if output.len() - used < 32 {
                    return Err(super::output_limit_error(limit));
                }
            }
            let available = output.len() - used;
            // ProcessOutput never retains this slice between calls. Even so,
            // output was declared before encoder for conservative drop order.
            let mut next = unsafe { output.as_mut_ptr().add(used) };
            let mut remaining = available;
            let status =
                unsafe { (self.base.encoder_process_output)(enc, &mut next, &mut remaining) };
            cancel.check()?;
            if remaining > available {
                return Err(Error::Processing(
                    "libjxl returned an invalid pixel output count".into(),
                ));
            }
            used += available - remaining;
            match status {
                SUCCESS => {
                    if used == 0 {
                        return Err(Error::Processing(
                            "libjxl produced an empty pixel output".into(),
                        ));
                    }
                    output.truncate(used);
                    check_signature(&output)?;
                    return Ok(output);
                }
                NEED_MORE_OUTPUT => grow_buffer(&mut output, limit)?,
                _ => self
                    .base
                    .encoder_status(enc, status, "ProcessOutput(pixels)")?,
            }
        }
    }

    fn start_decoder(
        &self,
        dec: *mut c_void,
        runner: &Runner<'_>,
        input: &[u8],
        mode: DecodeMode,
    ) -> Result<()> {
        let raw_strip = mode == DecodeMode::Strip;
        // All these settings are applied before the first ProcessInput. Disable
        // coalescing to expose and reject multiple image layers instead of
        // silently treating a composite of several regular frames as one image.
        unsafe {
            decoder_status(
                (self.decoder_set_parallel_runner)(
                    dec,
                    Some(self.threads.run),
                    runner.pointer.as_ptr(),
                ),
                "SetParallelRunner",
            )?;
            decoder_status(
                (self.decoder_set_keep_orientation)(dec, c_int::from(raw_strip)),
                "SetKeepOrientation",
            )?;
            decoder_status(
                (self.decoder_set_coalescing)(dec, 0),
                "SetCoalescing(false)",
            )?;
            decoder_status(
                (self.base.decoder_subscribe_events)(
                    dec,
                    if raw_strip {
                        BASIC_INFO | FRAME | FULL_IMAGE
                    } else if mode == DecodeMode::List {
                        BASIC_INFO | COLOR_ENCODING | FRAME | FULL_IMAGE | BOX | FRAME_PROGRESSION
                    } else {
                        BASIC_INFO | COLOR_ENCODING | FRAME | FULL_IMAGE | BOX
                    },
                ),
                "SubscribeEvents(pixels)",
            )?;
            decoder_status(
                (self.base.decoder_set_input)(dec, input.as_ptr(), input.len()),
                "SetInput",
            )?;
            (self.base.decoder_close_input)(dec);
        }
        Ok(())
    }

    fn read_header(
        &self,
        dec: *mut c_void,
        input_len: usize,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
        target: c_int,
    ) -> Result<Header> {
        let mut basic = None;
        let mut image_info = None;
        let mut icc = None;
        loop {
            cancel.check()?;
            // SAFETY: caller holds decoder/input/runner for the entire loop.
            let status = unsafe { (self.base.decoder_process_input)(dec) };
            cancel.check()?;
            match status {
                BASIC_INFO => {
                    if basic.is_some() {
                        return Err(source_error("libjxl repeated its basic image header"));
                    }
                    let mut value = BasicInfo::default();
                    decoder_status(
                        unsafe { (self.decoder_get_basic_info)(dec, &mut value) },
                        "GetBasicInfo",
                    )?;
                    let info = validate_basic(&value, input_len, limits)?;
                    if value.num_extra_channels == 1 {
                        let mut extra = ExtraChannelInfo::default();
                        decoder_status(
                            unsafe { (self.decoder_get_extra_channel_info)(dec, 0, &mut extra) },
                            "GetExtraChannelInfo",
                        )?;
                        validate_extra(&extra)?;
                    }
                    basic = Some(value);
                    image_info = Some(info);
                }
                COLOR_ENCODING => {
                    if icc.is_some() {
                        return Err(source_error("libjxl repeated its color header"));
                    }
                    let basic = basic
                        .as_ref()
                        .ok_or_else(|| source_error("color header precedes basic info"))?;
                    if basic.uses_original_profile == 0 {
                        let mut color = ColorEncoding::default();
                        // RGB/Gray output must match the buffer's channel model.
                        // No CMS is needed for XYB -> structured sRGB in 0.13.0.
                        unsafe {
                            (self.color_set_srgb)(
                                &mut color,
                                c_int::from(basic.num_color_channels == 1),
                            )
                        };
                        decoder_status(
                            unsafe {
                                (self.decoder_set_output_color_profile)(dec, &color, ptr::null(), 0)
                            },
                            "SetOutputColorProfile(sRGB)",
                        )?;
                    }
                    let info = image_info.as_ref().expect("basic header validated above");
                    icc = Some(self.read_icc(dec, target, info, input_len, limits)?);
                }
                FRAME => {
                    let basic = basic.ok_or_else(|| source_error("frame precedes basic info"))?;
                    let info = image_info
                        .ok_or_else(|| source_error("frame precedes image dimensions"))?;
                    let icc = icc.ok_or_else(|| source_error("frame precedes color profile"))?;
                    let mut frame = FrameHeader::default();
                    decoder_status(
                        unsafe { (self.decoder_get_frame_header)(dec, &mut frame) },
                        "GetFrameHeader",
                    )?;
                    validate_frame(&frame, info.width, info.height)?;
                    if basic.num_extra_channels == 1 {
                        let mut blend = BlendInfo::default();
                        decoder_status(
                            unsafe { (self.decoder_get_extra_blend_info)(dec, 0, &mut blend) },
                            "GetExtraChannelBlendInfo",
                        )?;
                        if blend.blendmode != 0 {
                            return Err(unsupported("JPEG XL alpha frame blending is unsupported"));
                        }
                    }
                    return Ok(Header { basic, info, icc });
                }
                BOX => {} // Container headers can precede BASIC_INFO/COLOR_ENCODING.
                NEED_MORE_INPUT => {
                    return Err(source_error("truncated JPEG XL header after CloseInput"));
                }
                ERROR => {
                    return Err(source_error(
                        "libjxl cannot read the JPEG XL pixel header (decoder status 1)",
                    ));
                }
                SUCCESS => return Err(source_error("JPEG XL ended before its only frame header")),
                _ => {
                    return Err(source_error(format!(
                        "unexpected JPEG XL header event {status:#x}"
                    )));
                }
            }
        }
    }

    fn read_icc(
        &self,
        dec: *mut c_void,
        target: c_int,
        info: &ImageInfo,
        input_len: usize,
        limits: &SchedulerConfig,
    ) -> Result<Vec<u8>> {
        let mut length = 0;
        let status = unsafe { (self.decoder_get_icc_size)(dec, target, &mut length) };
        if status != SUCCESS {
            return Err(unsupported(format!(
                "JPEG XL target {target} has no usable RGB/Gray ICC profile (decoder status {status})"
            )));
        }
        if length > MAX_ICC_BYTES {
            return Err(budget_error(format!(
                "JPEG XL ICC exceeds {MAX_ICC_BYTES} bytes"
            )));
        }
        check_memory(info, input_len, length, limits)?;
        let mut icc = Vec::new();
        allocate_zeroed(&mut icc, length, "JPEG XL ICC profile")?;
        decoder_status(
            unsafe { (self.decoder_get_icc)(dec, target, icc.as_mut_ptr(), icc.len()) },
            "GetColorAsICCProfile",
        )?;
        let kind = icc_kind(&icc)?;
        let expected = if info.channels <= 2 {
            IccKind::Gray
        } else {
            IccKind::Rgb
        };
        if kind != expected {
            return Err(unsupported(
                "JPEG XL color profile does not match its RGB/Gray channel layout",
            ));
        }
        Ok(icc)
    }
}

struct Header {
    basic: BasicInfo,
    info: ImageInfo,
    icc: Vec<u8>,
}

impl Header {
    fn output_channels(&self) -> u32 {
        if self.basic.num_color_channels == 1 {
            if self.info.has_alpha { 2 } else { 1 }
        } else {
            4
        }
    }
}

struct ThreadApi {
    create: CreateRunner,
    destroy: super::Destroy,
    run: ParallelRunner,
    // Must outlive every copied runner symbol and every Runner guard.
    _library: Library,
}

impl ThreadApi {
    fn load(main_path: &Path) -> Result<Self> {
        let absolute = std::fs::canonicalize(main_path).map_err(|error| {
            Error::coded(
                ErrorKind::BackendUnavailable,
                format!(
                    "cannot resolve libjxl path for its sibling thread runner {}: {error}",
                    main_path.display()
                ),
            )
        })?;
        let directory = absolute.parent().ok_or_else(|| {
            Error::coded(
                ErrorKind::BackendUnavailable,
                "libjxl path has no parent directory for its runner",
            )
        })?;
        #[cfg(windows)]
        let names = ["jxl_threads.dll"];
        #[cfg(target_os = "linux")]
        let names = ["libjxl_threads.so.0.13", "libjxl_threads.so"];
        #[cfg(target_os = "macos")]
        let names = ["libjxl_threads.0.13.dylib", "libjxl_threads.dylib"];
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let names = ["libjxl_threads.so"];
        let mut failures = Vec::new();
        for name in names {
            let path = directory.join(name);
            match super::open_library(&path) {
                Ok(library) => {
                    // SAFETY: signatures are from thread_parallel_runner.h;
                    // this struct owns the runner DLL for all guard lifetimes.
                    return unsafe {
                        Ok(Self {
                            create: symbol(&library, b"JxlThreadParallelRunnerCreate\0")?,
                            destroy: symbol(&library, b"JxlThreadParallelRunnerDestroy\0")?,
                            run: symbol(&library, b"JxlThreadParallelRunner\0")?,
                            _library: library,
                        })
                    };
                }
                Err(error) => failures.push(error.to_string()),
            }
        }
        Err(Error::coded(
            ErrorKind::BackendUnavailable,
            format!(
                "libjxl sibling thread runner is unavailable; no serial fallback: {}",
                failures.join("; ")
            ),
        ))
    }
}

struct Runner<'a> {
    pointer: NonNull<c_void>,
    api: &'a ThreadApi,
}

impl<'a> Runner<'a> {
    fn new(api: &'a ThreadApi, threads: usize) -> Result<Self> {
        check_threads(threads)?;
        // With zero workers libjxl's runner executes on the calling thread.
        // Otherwise it runs exactly the requested number of workers and waits
        // on the calling thread (which does not execute range tasks).
        let workers = if threads == 1 { 0 } else { threads };
        let pointer = NonNull::new(unsafe { (api.create)(ptr::null(), workers) })
            .ok_or_else(|| budget_error("libjxl thread runner allocation failed"))?;
        Ok(Self { pointer, api })
    }
}

impl Drop for Runner<'_> {
    fn drop(&mut self) {
        // Native context was declared after this guard, and is already gone.
        unsafe { (self.api.destroy)(self.pointer.as_ptr()) };
    }
}

struct PreparedInput<'a> {
    bytes: Cow<'a, [u8]>,
    format: PixelFormat,
    bits: u32,
    has_alpha: bool,
}

fn prepare_input<'a>(
    image: &'a RgbaImage,
    gray: bool,
    cancel: &CancellationToken,
) -> Result<PreparedInput<'a>> {
    let mut has_alpha = false;
    for block in image.as_raw().chunks(SCAN_PIXELS * 4) {
        cancel.check()?;
        for pixel in block.as_chunks::<4>().0 {
            has_alpha |= pixel[3] != 255;
            if gray && (pixel[0] != pixel[1] || pixel[0] != pixel[2]) {
                return Err(Error::coded(
                    ErrorKind::UnsupportedPolicy,
                    "a grayscale ICC profile requires identical R, G, and B samples",
                ));
            }
        }
    }
    cancel.check()?;
    if !gray && has_alpha {
        return Ok(PreparedInput {
            bytes: Cow::Borrowed(image.as_raw()),
            format: PixelFormat::u8(4),
            bits: 8,
            has_alpha,
        });
    }
    let channels = if gray { 1 + u32::from(has_alpha) } else { 3 };
    let length = raster_len(image.width(), image.height(), channels)?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(length).map_err(|error| {
        budget_error(format!("cannot allocate JPEG XL input channels: {error}"))
    })?;
    for block in image.as_raw().chunks(SCAN_PIXELS * 4) {
        cancel.check()?;
        for pixel in block.as_chunks::<4>().0 {
            if gray {
                pixels.push(pixel[0]);
                if has_alpha {
                    pixels.push(pixel[3]);
                }
            } else {
                pixels.extend_from_slice(&pixel[..3]);
            }
        }
    }
    cancel.check()?;
    Ok(PreparedInput {
        bytes: Cow::Owned(pixels),
        format: PixelFormat::u8(channels),
        bits: 8,
        has_alpha,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IccKind {
    Rgb,
    Gray,
}

fn icc_kind(icc: &[u8]) -> Result<IccKind> {
    if icc.len() > MAX_ICC_BYTES {
        return Err(budget_error(format!(
            "ICC profile exceeds {MAX_ICC_BYTES} bytes"
        )));
    }
    if icc.len() < 132 || icc.get(36..40) != Some(b"acsp") {
        return Err(Error::coded(
            ErrorKind::UnsupportedPolicy,
            "invalid ICC profile header",
        ));
    }
    let declared = u32::from_be_bytes([icc[0], icc[1], icc[2], icc[3]]) as usize;
    if declared != icc.len() {
        return Err(Error::coded(
            ErrorKind::UnsupportedPolicy,
            "ICC declared size differs from its buffer",
        ));
    }
    match &icc[16..20] {
        b"RGB " => Ok(IccKind::Rgb),
        b"GRAY" => Ok(IccKind::Gray),
        _ => Err(Error::coded(
            ErrorKind::UnsupportedPolicy,
            "JPEG XL pixels only accept RGB or GRAY ICC profiles",
        )),
    }
}

fn check_version(encoder: u32, decoder: u32) -> Result<()> {
    if encoder == ABI_VERSION && decoder == ABI_VERSION {
        Ok(())
    } else {
        Err(Error::coded(
            ErrorKind::BackendUnavailable,
            format!(
                "JPEG XL pixels require exactly libjxl 0.13.0; encoder {}, decoder {}",
                super::format_version(encoder),
                super::format_version(decoder)
            ),
        ))
    }
}

fn check_threads(threads: usize) -> Result<()> {
    if !(1..=64).contains(&threads) {
        Err(Error::Invalid(
            "JPEG XL backend threads must be 1..64".into(),
        ))
    } else {
        Ok(())
    }
}

fn check_signature(input: &[u8]) -> Result<()> {
    if input.starts_with(&[0xff, 0x0a]) || input.starts_with(super::JXL_CONTAINER_SIGNATURE) {
        Ok(())
    } else {
        Err(unsupported(
            "JPEG XL pixel input requires a JPEG XL signature",
        ))
    }
}

fn validate_input(
    input: &[u8],
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> Result<bool> {
    cancel.check()?;
    limits.validate()?;
    if input.len() as u64 > limits.max_input_bytes {
        return Err(budget_error(format!(
            "JPEG XL input exceeds {} bytes",
            limits.max_input_bytes
        )));
    }
    check_signature(input)?;
    check_container(input, cancel)
}

/// libjxl can skip an uninterested trailing metadata box after its header.
/// Check raw BMFF lengths independently so truncated skipped boxes and a second
/// complete codestream cannot disappear behind an otherwise successful raster.
/// Returns true only for one explicitly sized, contiguous jxlc box.
fn check_container(input: &[u8], cancel: &CancellationToken) -> Result<bool> {
    if input.starts_with(&[0xff, 0x0a]) {
        return Ok(false);
    }
    let mut bounded_codestream = false;
    let mut offset = 0_usize;
    let mut saw_codestream = false;
    let mut saw_last_part = false;
    let mut next_part = 0_u32;
    while offset < input.len() {
        cancel.check()?;
        let remaining = input.len() - offset;
        if remaining < 8 {
            return Err(source_error("truncated JPEG XL container box header"));
        }
        let short_size = u32::from_be_bytes(input[offset..offset + 4].try_into().unwrap());
        let box_type = &input[offset + 4..offset + 8];
        let (header_len, box_size) = match short_size {
            0 => (8_usize, remaining as u64),
            1 => {
                if remaining < 16 {
                    return Err(source_error("truncated JPEG XL extended box size"));
                }
                (
                    16_usize,
                    u64::from_be_bytes(input[offset + 8..offset + 16].try_into().unwrap()),
                )
            }
            size => (8_usize, u64::from(size)),
        };
        if box_size < header_len as u64 || box_size > remaining as u64 {
            return Err(source_error(
                "truncated or invalid JPEG XL container box length",
            ));
        }
        let box_size = usize::try_from(box_size)
            .map_err(|_| budget_error("JPEG XL box size does not fit this platform"))?;
        let payload_start = offset + header_len;
        match box_type {
            b"jxlc" => {
                if saw_codestream || next_part != 0 {
                    return Err(unsupported("JPEG XL container has multiple codestreams"));
                }
                saw_codestream = true;
                bounded_codestream = short_size != 0;
                saw_last_part = true;
            }
            b"jxlp" => {
                if saw_codestream || saw_last_part || box_size < header_len + 4 {
                    return Err(source_error("invalid JPEG XL partial codestream sequence"));
                }
                let part =
                    u32::from_be_bytes(input[payload_start..payload_start + 4].try_into().unwrap());
                if part & 0x7fff_ffff != next_part {
                    return Err(source_error(
                        "out-of-order JPEG XL partial codestream index",
                    ));
                }
                saw_last_part = part & 0x8000_0000 != 0;
                next_part = next_part
                    .checked_add(1)
                    .ok_or_else(|| source_error("JPEG XL partial codestream index overflow"))?;
            }
            _ => {}
        }
        offset += box_size;
    }
    if !saw_last_part {
        return Err(source_error(
            "JPEG XL container lacks a complete codestream box",
        ));
    }
    Ok(bounded_codestream)
}

fn validate_basic(
    basic: &BasicInfo,
    input_len: usize,
    limits: &SchedulerConfig,
) -> Result<ImageInfo> {
    if basic.have_animation != 0 {
        return Err(unsupported("animated JPEG XL is unsupported"));
    }
    if basic.bits_per_sample != 8 || basic.exponent_bits_per_sample != 0 {
        return Err(unsupported(
            "JPEG XL pixels require 8-bit unsigned integer color samples",
        ));
    }
    if !matches!(basic.num_color_channels, 1 | 3) {
        return Err(unsupported(
            "JPEG XL pixels require one gray or three RGB color channels",
        ));
    }
    if basic.alpha_premultiplied != 0 || basic.alpha_exponent_bits != 0 {
        return Err(unsupported(
            "JPEG XL premultiplied or floating-point alpha is unsupported",
        ));
    }
    if !matches!(basic.alpha_bits, 0 | 8) {
        return Err(unsupported(
            "JPEG XL alpha must be absent or 8-bit unsigned integer",
        ));
    }
    let has_alpha = basic.alpha_bits != 0;
    if basic.num_extra_channels != u32::from(has_alpha) {
        return Err(unsupported(
            "JPEG XL depth, spot, extra alpha, and other extra channels are unsupported",
        ));
    }
    if basic.orientation != 1 {
        return Err(source_error("libjxl failed to normalize image orientation"));
    }
    let pixels = u64::from(basic.xsize)
        .checked_mul(u64::from(basic.ysize))
        .ok_or_else(|| budget_error("JPEG XL pixel count overflow"))?;
    if pixels == 0 || pixels > limits.max_pixels {
        return Err(budget_error(format!(
            "JPEG XL dimensions {}x{} exceed max_pixels={}",
            basic.xsize, basic.ysize, limits.max_pixels
        )));
    }
    let info = ImageInfo {
        width: basic.xsize,
        height: basic.ysize,
        channels: (basic.num_color_channels + u32::from(has_alpha)) as u8,
        bits_per_channel: 8,
        frames: 1,
        format: "jxl".into(),
        has_alpha,
    };
    raster_len(info.width, info.height, 4)?;
    check_memory(&info, input_len, 0, limits)?;
    Ok(info)
}

fn validate_extra(extra: &ExtraChannelInfo) -> Result<()> {
    if extra.channel_type != CHANNEL_ALPHA
        || extra.bits_per_sample != 8
        || extra.exponent_bits_per_sample != 0
        || extra.alpha_premultiplied != 0
        || extra.dim_shift != 0
    {
        return Err(unsupported(
            "JPEG XL only supports one full-resolution straight 8-bit alpha channel",
        ));
    }
    Ok(())
}

fn validate_frame(frame: &FrameHeader, width: u32, height: u32) -> Result<()> {
    let layer = &frame.layer_info;
    if frame.is_last != 1 || frame.duration != 0 || frame.timecode != 0 {
        return Err(unsupported("JPEG XL must contain exactly one static frame"));
    }
    if layer.have_crop != 0
        || layer.crop_x0 != 0
        || layer.crop_y0 != 0
        || layer.xsize != width
        || layer.ysize != height
        || layer.blend_info.blendmode != 0
    {
        return Err(unsupported(
            "JPEG XL cropped, blended, or layered frames are unsupported",
        ));
    }
    Ok(())
}

fn raster_len(width: u32, height: u32, channels: u32) -> Result<usize> {
    u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(u64::from(channels)))
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or_else(|| budget_error("JPEG XL raster length overflow"))
}

fn check_memory(
    info: &ImageInfo,
    input_len: usize,
    icc_len: usize,
    limits: &SchedulerConfig,
) -> Result<()> {
    // Local native/raster allowance; the parent scheduler separately accounts
    // for its operation graph and concurrently retained source/result images.
    let estimate = u64::from(info.width)
        .checked_mul(u64::from(info.height))
        .and_then(|pixels| pixels.checked_mul(32))
        .and_then(|pixels| {
            (input_len as u64)
                .checked_mul(4)
                .and_then(|input| pixels.checked_add(input))
        })
        .and_then(|bytes| {
            (icc_len as u64)
                .checked_mul(2)
                .and_then(|icc| bytes.checked_add(icc))
        })
        .and_then(|bytes| bytes.checked_add(64 * MIB))
        .ok_or_else(|| budget_error("JPEG XL local memory estimate overflow"))?;
    let budget = limits
        .memory_budget_mb
        .checked_mul(MIB)
        .ok_or_else(|| budget_error("JPEG XL memory budget overflow"))?;
    if estimate > budget {
        return Err(budget_error(format!(
            "JPEG XL local memory estimate {estimate} exceeds budget {budget}"
        )));
    }
    Ok(())
}

fn allocate_zeroed(output: &mut Vec<u8>, length: usize, purpose: &str) -> Result<()> {
    output
        .try_reserve_exact(length.saturating_sub(output.len()))
        .map_err(|error| budget_error(format!("cannot allocate {purpose}: {error}")))?;
    output.resize(length, 0);
    Ok(())
}

fn unsupported(message: impl Into<String>) -> Error {
    Error::coded(ErrorKind::UnsupportedFormat, message)
}
fn source_error(message: impl Into<String>) -> Error {
    Error::coded(ErrorKind::SourceUnreadable, message)
}
fn budget_error(message: impl Into<String>) -> Error {
    Error::coded(ErrorKind::BudgetExceeded, message)
}

#[cfg(test)]
mod tests;
