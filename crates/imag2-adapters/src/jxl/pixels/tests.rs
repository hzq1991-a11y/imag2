use super::*;
use image::{ColorType, Rgba};
use std::mem::{align_of, offset_of, size_of};

macro_rules! offsets {
    ($ty:ty, $($field:ident = $offset:expr),+ $(,)?) => {
        $(assert_eq!(offset_of!($ty, $field), $offset, concat!(stringify!($ty), ".", stringify!($field)));)+
    };
}

#[test]
fn c_0130_struct_sizes_and_every_field_offset() {
    assert_eq!((size_of::<BitDepth>(), align_of::<BitDepth>()), (12, 4));
    offsets!(
        BitDepth,
        kind = 0,
        bits_per_sample = 4,
        exponent_bits_per_sample = 8
    );
    assert_eq!(
        (size_of::<PreviewHeader>(), align_of::<PreviewHeader>()),
        (8, 4)
    );
    offsets!(PreviewHeader, xsize = 0, ysize = 4);
    assert_eq!(
        (size_of::<AnimationHeader>(), align_of::<AnimationHeader>()),
        (16, 4)
    );
    offsets!(
        AnimationHeader,
        tps_numerator = 0,
        tps_denominator = 4,
        num_loops = 8,
        have_timecodes = 12
    );
    assert_eq!((size_of::<BasicInfo>(), align_of::<BasicInfo>()), (204, 4));
    offsets!(
        BasicInfo,
        have_container = 0,
        xsize = 4,
        ysize = 8,
        bits_per_sample = 12,
        exponent_bits_per_sample = 16,
        intensity_target = 20,
        min_nits = 24,
        relative_to_max_display = 28,
        linear_below = 32,
        uses_original_profile = 36,
        have_preview = 40,
        have_animation = 44,
        orientation = 48,
        num_color_channels = 52,
        num_extra_channels = 56,
        alpha_bits = 60,
        alpha_exponent_bits = 64,
        alpha_premultiplied = 68,
        preview = 72,
        animation = 80,
        intrinsic_xsize = 96,
        intrinsic_ysize = 100,
        padding = 104,
    );
    assert_eq!(
        (
            size_of::<ExtraChannelInfo>(),
            align_of::<ExtraChannelInfo>()
        ),
        (44, 4)
    );
    offsets!(
        ExtraChannelInfo,
        channel_type = 0,
        bits_per_sample = 4,
        exponent_bits_per_sample = 8,
        dim_shift = 12,
        name_length = 16,
        alpha_premultiplied = 20,
        spot_color = 24,
        cfa_channel = 40,
    );
    assert_eq!((size_of::<BlendInfo>(), align_of::<BlendInfo>()), (16, 4));
    offsets!(BlendInfo, blendmode = 0, source = 4, alpha = 8, clamp = 12);
    assert_eq!((size_of::<LayerInfo>(), align_of::<LayerInfo>()), (40, 4));
    offsets!(
        LayerInfo,
        have_crop = 0,
        crop_x0 = 4,
        crop_y0 = 8,
        xsize = 12,
        ysize = 16,
        blend_info = 20,
        save_as_reference = 36
    );
    assert_eq!(
        (size_of::<FrameHeader>(), align_of::<FrameHeader>()),
        (56, 4)
    );
    offsets!(
        FrameHeader,
        duration = 0,
        timecode = 4,
        name_length = 8,
        is_last = 12,
        layer_info = 16
    );
    // The bundled target is x64 Windows; the other supported 64-bit desktop
    // targets have the same double/size_t alignment for these structs.
    #[cfg(target_pointer_width = "64")]
    {
        assert_eq!(
            (size_of::<ColorEncoding>(), align_of::<ColorEncoding>()),
            (104, 8)
        );
        offsets!(
            ColorEncoding,
            color_space = 0,
            white_point = 4,
            white_point_xy = 8,
            primaries = 24,
            primaries_red_xy = 32,
            primaries_green_xy = 48,
            primaries_blue_xy = 64,
            transfer_function = 80,
            gamma = 88,
            rendering_intent = 96
        );
        assert_eq!(
            (size_of::<PixelFormat>(), align_of::<PixelFormat>()),
            (24, 8)
        );
        offsets!(
            PixelFormat,
            num_channels = 0,
            data_type = 4,
            endianness = 8,
            align = 16
        );
    }
}

fn basic() -> BasicInfo {
    BasicInfo {
        xsize: 4,
        ysize: 3,
        bits_per_sample: 8,
        orientation: 1,
        num_color_channels: 3,
        uses_original_profile: 1,
        ..BasicInfo::default()
    }
}

fn alpha() -> ExtraChannelInfo {
    ExtraChannelInfo {
        bits_per_sample: 8,
        ..ExtraChannelInfo::default()
    }
}

#[test]
fn version_pin_rejects_every_other_abi_and_mismatched_pair() {
    check_version(13_000, 13_000).unwrap();
    for versions in [
        (12_000, 13_000),
        (13_000, 13_001),
        (14_000, 14_000),
        (1_013_000, 1_013_000),
    ] {
        assert_eq!(
            check_version(versions.0, versions.1).unwrap_err().kind(),
            ErrorKind::BackendUnavailable
        );
    }
}

#[test]
fn unsupported_layouts_are_rejected_by_header_checks() {
    let limits = SchedulerConfig::default();
    validate_basic(&basic(), 20, &limits).unwrap();
    for change in [
        |v: &mut BasicInfo| v.have_animation = 1,
        |v: &mut BasicInfo| v.bits_per_sample = 16,
        |v: &mut BasicInfo| v.exponent_bits_per_sample = 5,
        |v: &mut BasicInfo| v.num_color_channels = 4,
        |v: &mut BasicInfo| v.alpha_premultiplied = 1,
        |v: &mut BasicInfo| v.alpha_exponent_bits = 5,
        |v: &mut BasicInfo| v.alpha_bits = 16,
        |v: &mut BasicInfo| v.num_extra_channels = 1,
        |v: &mut BasicInfo| {
            v.num_extra_channels = 2;
            v.alpha_bits = 8;
        },
        |v: &mut BasicInfo| v.alpha_bits = 8,
    ] {
        let mut value = basic();
        change(&mut value);
        assert_eq!(
            validate_basic(&value, 20, &limits).unwrap_err().kind(),
            ErrorKind::UnsupportedFormat
        );
    }
    validate_extra(&alpha()).unwrap();
    for change in [
        |v: &mut ExtraChannelInfo| v.channel_type = 1, // depth
        |v: &mut ExtraChannelInfo| v.channel_type = 2, // spot
        |v: &mut ExtraChannelInfo| v.bits_per_sample = 16,
        |v: &mut ExtraChannelInfo| v.exponent_bits_per_sample = 5,
        |v: &mut ExtraChannelInfo| v.alpha_premultiplied = 1,
        |v: &mut ExtraChannelInfo| v.dim_shift = 1,
    ] {
        let mut value = alpha();
        change(&mut value);
        assert_eq!(
            validate_extra(&value).unwrap_err().kind(),
            ErrorKind::UnsupportedFormat
        );
    }
}

#[test]
fn budgets_and_frame_properties_are_checked_before_raster_allocation() {
    let limits = SchedulerConfig {
        max_pixels: 11,
        ..SchedulerConfig::default()
    };
    assert_eq!(
        validate_basic(&basic(), 20, &limits).unwrap_err().kind(),
        ErrorKind::BudgetExceeded
    );
    let limits = SchedulerConfig {
        memory_budget_mb: 1,
        ..SchedulerConfig::default()
    };
    assert_eq!(
        validate_basic(&basic(), 20, &limits).unwrap_err().kind(),
        ErrorKind::BudgetExceeded
    );
    let info = validate_basic(&basic(), 20, &SchedulerConfig::default()).unwrap();
    let frame = FrameHeader {
        is_last: 1,
        layer_info: LayerInfo {
            xsize: 4,
            ysize: 3,
            ..LayerInfo::default()
        },
        ..FrameHeader::default()
    };
    validate_frame(&frame, info.width, info.height).unwrap();
    for change in [
        |v: &mut FrameHeader| v.is_last = 0,
        |v: &mut FrameHeader| v.duration = 1,
        |v: &mut FrameHeader| v.timecode = 1,
        |v: &mut FrameHeader| v.layer_info.have_crop = 1,
        |v: &mut FrameHeader| v.layer_info.xsize = 5,
        |v: &mut FrameHeader| v.layer_info.crop_x0 = -1,
        |v: &mut FrameHeader| v.layer_info.blend_info.blendmode = 2,
    ] {
        let mut value = frame;
        change(&mut value);
        assert_eq!(
            validate_frame(&value, info.width, info.height)
                .unwrap_err()
                .kind(),
            ErrorKind::UnsupportedFormat
        );
    }
}

#[test]
fn prepared_input_keeps_invisible_colors_and_validates_gray_profile_samples() {
    let image = RgbaImage::from_raw(2, 1, vec![17, 29, 53, 0, 80, 90, 100, 255]).unwrap();
    let value = prepare_input(&image, false, &CancellationToken::default()).unwrap();
    assert!(matches!(value.bytes, Cow::Borrowed(_)));
    assert_eq!(value.bytes.as_ref(), image.as_raw());
    assert_eq!(value.format.num_channels, 4);
    assert!(prepare_input(&image, true, &CancellationToken::default()).is_err());
    let image = RgbaImage::from_raw(2, 1, vec![17, 17, 17, 0, 80, 80, 80, 255]).unwrap();
    let value = prepare_input(&image, true, &CancellationToken::default()).unwrap();
    assert_eq!(value.bytes.as_ref(), &[17, 0, 80, 255]);
    assert_eq!(value.format.num_channels, 2);
    let cancelled = CancellationToken::default();
    cancelled.cancel();
    assert_eq!(
        prepare_input(&image, true, &cancelled)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Cancelled
    );
}

fn push_box(output: &mut Vec<u8>, box_type: &[u8; 4], payload: &[u8]) {
    output.extend_from_slice(&u32::try_from(payload.len() + 8).unwrap().to_be_bytes());
    output.extend_from_slice(box_type);
    output.extend_from_slice(payload);
}

fn container(codestream: &[u8]) -> Vec<u8> {
    let mut output = super::super::JXL_CONTAINER_SIGNATURE.to_vec();
    push_box(&mut output, b"ftyp", b"jxl \0\0\0\0jxl ");
    push_box(&mut output, b"jxlc", codestream);
    output
}

#[test]
fn container_bounds_partial_sequences_and_repeated_codestreams_are_preflighted() {
    let cancel = CancellationToken::default();
    let raw = b"\xff\x0a\x00\x00";
    assert!(!check_container(raw, &cancel).unwrap());
    let mut complete = container(raw);
    assert!(check_container(&complete, &cancel).unwrap());
    push_box(&mut complete, b"xml ", b"metadata");
    assert!(check_container(&complete, &cancel).unwrap());
    for missing in 1..=8 {
        assert!(check_container(&complete[..complete.len() - missing], &cancel).is_err());
    }
    let mut duplicate = container(raw);
    push_box(&mut duplicate, b"jxlc", raw);
    assert_eq!(
        check_container(&duplicate, &cancel).unwrap_err().kind(),
        ErrorKind::UnsupportedFormat
    );
    let mut partial = super::super::JXL_CONTAINER_SIGNATURE.to_vec();
    push_box(&mut partial, b"jxlp", &[0, 0, 0, 0, 0xff, 0x0a]);
    assert!(check_container(&partial, &cancel).is_err());
    push_box(&mut partial, b"jxlp", &[0x80, 0, 0, 1, 0, 0]);
    assert!(!check_container(&partial, &cancel).unwrap());
    let mut out_of_order = super::super::JXL_CONTAINER_SIGNATURE.to_vec();
    push_box(&mut out_of_order, b"jxlp", &[0x80, 0, 0, 1, 0xff, 0x0a]);
    assert!(check_container(&out_of_order, &cancel).is_err());
    let mut extended = super::super::JXL_CONTAINER_SIGNATURE.to_vec();
    extended.extend_from_slice(&1_u32.to_be_bytes());
    extended.extend_from_slice(b"jxlc");
    extended.extend_from_slice(&20_u64.to_be_bytes());
    extended.extend_from_slice(raw);
    assert!(check_container(&extended, &cancel).unwrap());
    assert!(check_container(&extended[..extended.len() - 1], &cancel).is_err());
    let mut unbounded = super::super::JXL_CONTAINER_SIGNATURE.to_vec();
    unbounded.extend_from_slice(&0_u32.to_be_bytes());
    unbounded.extend_from_slice(b"jxlc");
    unbounded.extend_from_slice(raw);
    assert!(!check_container(&unbounded, &cancel).unwrap());
    cancel.cancel();
    assert_eq!(
        check_container(&complete, &cancel).unwrap_err().kind(),
        ErrorKind::Cancelled
    );
}

struct Native {
    api: PixelApi,
    // Struct fields drop in order: main library must be last.
    _library: Library,
}

fn native() -> Native {
    let path = std::env::var_os("IMAG2_JXL_DLL")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../third_party/libjxl-0.13.0/x64-windows/bin/jxl.dll")
        });
    let library = super::super::open_library(&path).unwrap();
    let api = PixelApi::load(&library, &path).unwrap();
    Native {
        api,
        _library: library,
    }
}

fn patterned_image(transparent: bool) -> RgbaImage {
    RgbaImage::from_fn(96, 80, |x, y| {
        let n = x
            .wrapping_mul(73)
            .wrapping_add(y.wrapping_mul(151))
            .wrapping_add(x * y * 7);
        Rgba([
            ((x * 3 + y * 2 + n % 53) % 256) as u8,
            ((x * 2 + y * 5 + n % 31) % 256) as u8,
            ((x * 7 + y + n % 43) % 256) as u8,
            if transparent {
                ((x * 13 + y * 19) % 256) as u8
            } else {
                255
            },
        ])
    })
}

fn encode(
    api: &PixelApi,
    image: &RgbaImage,
    profile: Option<&[u8]>,
    quality: u8,
    lossless: bool,
) -> Vec<u8> {
    api.encode(
        image,
        profile,
        quality,
        lossless,
        3,
        8 * 1024 * 1024,
        2,
        &CancellationToken::default(),
    )
    .unwrap()
}

fn decode(api: &PixelApi, bytes: &[u8]) -> DecodedPixels {
    api.decode(
        bytes,
        &SchedulerConfig::default(),
        &CancellationToken::default(),
    )
    .unwrap()
}

#[test]
#[ignore = "requires the pinned libjxl decoder and thread runner"]
fn native_list_dc_keeps_profile_geometry_and_full_decode_guards() {
    let native = native();
    let api = &native.api;
    let limits = SchedulerConfig::default();
    let cancel = CancellationToken::default();
    let image = RgbaImage::from_fn(1600, 320, |x, y| {
        Rgba([(x / 8) as u8, (y / 2) as u8, 128, 255])
    });
    let raw = encode(api, &image, None, 90, false);
    assert!(
        api.decode_thumbnail(&raw[..raw.len() - 1], &limits, &cancel)
            .is_err()
    );
    let bytes = container(&raw);
    let dc = api.decode_thumbnail(&bytes, &limits, &cancel).unwrap();
    let full = api.decode_layout(&bytes, &limits, &cancel, true).unwrap();
    assert_eq!(full.image.as_rgb8().unwrap().dimensions(), (1600, 320));
    assert_eq!(dc.icc, full.icc);
    let reduced = dc.image.as_rgb8().unwrap();
    assert_eq!(reduced.dimensions(), (200, 40));
    for (x, y, pixel) in reduced.enumerate_pixels() {
        let original = full
            .image
            .as_rgb8()
            .unwrap()
            .get_pixel(x * 8 + 4, y * 8 + 4);
        for c in 0..3 {
            assert!(pixel[c].abs_diff(original[c]) < 12);
        }
    }
    let tight = SchedulerConfig {
        max_pixels: 1600 * 320 - 1,
        ..limits.clone()
    };
    assert_eq!(
        api.decode_thumbnail(&bytes, &tight, &cancel)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    let truncated = &bytes[..bytes.len() - 1];
    assert!(api.decode_thumbnail(truncated, &limits, &cancel).is_err());
    let mut transparent = image;
    transparent.get_pixel_mut(50, 75)[3] = 0;
    let bytes = container(&encode(api, &transparent, None, 90, false));
    let row = api.decode_thumbnail(&bytes, &limits, &cancel).unwrap();
    assert_eq!(row.image, decode(api, &bytes).image);
    cancel.cancel();
    assert_eq!(
        api.decode_thumbnail(&bytes, &limits, &cancel)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Cancelled
    );
}

#[test]
#[ignore = "requires native thread runner; verifies configured parallel worker count"]
fn native_thread_runner_honors_configured_workers() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct Probe {
        expected: usize,
        seen: AtomicUsize,
        invalid: AtomicBool,
        counts: Vec<AtomicUsize>,
    }
    unsafe extern "C" fn init(opaque: *mut c_void, threads: usize) -> c_int {
        let probe = unsafe { &*opaque.cast::<Probe>() };
        probe.seen.store(threads, Ordering::Release);
        if threads == probe.expected { 0 } else { -1 }
    }
    unsafe extern "C" fn task(opaque: *mut c_void, value: u32, thread_id: usize) {
        let probe = unsafe { &*opaque.cast::<Probe>() };
        if thread_id >= probe.expected {
            probe.invalid.store(true, Ordering::Release);
        }
        match probe.counts.get(value as usize) {
            Some(count) => {
                count.fetch_add(1, Ordering::Relaxed);
            }
            None => {
                probe.invalid.store(true, Ordering::Release);
            }
        }
    }
    let native = native();
    for threads in [1, 2, 4] {
        let probe = Probe {
            expected: threads,
            seen: AtomicUsize::new(0),
            invalid: AtomicBool::new(false),
            counts: (0..4096).map(|_| AtomicUsize::new(0)).collect(),
        };
        let runner = Runner::new(&native.api.threads, threads).unwrap();
        let status = unsafe {
            (native.api.threads.run)(
                runner.pointer.as_ptr(),
                (&probe as *const Probe).cast_mut().cast(),
                init,
                task,
                0,
                4096,
            )
        };
        assert_eq!(status, 0);
        assert_eq!(probe.seen.load(Ordering::Acquire), threads);
        assert!(!probe.invalid.load(Ordering::Acquire));
        assert!(
            probe
                .counts
                .iter()
                .all(|count| count.load(Ordering::Relaxed) == 1)
        );
    }
}

#[test]
#[ignore = "requires the pinned libjxl 0.13.0 DLL and sibling jxl_threads.dll"]
fn native_lossless_rgb_rgba_keep_rgb_under_zero_alpha() {
    let native = native();
    for transparent in [false, true] {
        let mut image = patterned_image(transparent);
        if transparent {
            image.put_pixel(0, 0, Rgba([17, 29, 53, 0]));
        }
        let bytes = encode(&native.api, &image, None, 90, true);
        let (info, icc) = native
            .api
            .inspect(&bytes, &SchedulerConfig::default())
            .unwrap();
        assert_eq!(
            (info.width, info.height, info.channels, info.has_alpha),
            (96, 80, if transparent { 4 } else { 3 }, transparent)
        );
        let decoded = decode(&native.api, &bytes);
        assert_eq!(decoded.image.color(), ColorType::Rgba8);
        let compact = native
            .api
            .decode_layout(
                &bytes,
                &SchedulerConfig::default(),
                &CancellationToken::default(),
                true,
            )
            .unwrap();
        assert_eq!(
            compact.image.color(),
            if transparent {
                ColorType::Rgba8
            } else {
                ColorType::Rgb8
            }
        );
        assert_eq!(compact.image.into_rgba8(), image);
        assert_eq!(compact.icc, icc);
        assert_eq!(decoded.image.into_rgba8(), image);
        assert_eq!(decoded.icc, icc);
        assert_eq!(
            native
                .api
                .original_icc(&bytes, &SchedulerConfig::default())
                .unwrap(),
            icc
        );
    }
}

fn squared_rgb_error(original: &RgbaImage, decoded: &RgbaImage) -> u64 {
    original
        .pixels()
        .zip(decoded.pixels())
        .map(|(a, b)| {
            (0..3)
                .map(|channel| {
                    let delta = i32::from(a[channel]) - i32::from(b[channel]);
                    (delta * delta) as u64
                })
                .sum::<u64>()
        })
        .sum()
}

#[test]
#[ignore = "requires the pinned native codec; verifies quality changes pixels and alpha stays exact"]
fn native_quality_changes_rgb_and_keeps_alpha_lossless() {
    let native = native();
    let image = patterned_image(true);
    let low = encode(&native.api, &image, None, 25, false);
    let high = encode(&native.api, &image, None, 95, false);
    assert_ne!(low, high);
    let low_pixels = decode(&native.api, &low).image.into_rgba8();
    let high_pixels = decode(&native.api, &high).image.into_rgba8();
    let low_error = squared_rgb_error(&image, &low_pixels);
    let high_error = squared_rgb_error(&image, &high_pixels);
    assert!(
        high_error < low_error,
        "quality 25 error={low_error}, quality 95 error={high_error}"
    );
    for ((original, low), high) in image
        .pixels()
        .zip(low_pixels.pixels())
        .zip(high_pixels.pixels())
    {
        assert_eq!(original[3], low[3]);
        assert_eq!(original[3], high[3]);
    }
    assert_eq!(
        unsafe { (native.api.encoder_distance_from_quality)(90.0) },
        1.0
    );
}

#[test]
#[ignore = "requires native decoding of complete and truncated containers"]
fn native_container_tail_truncation_partial_parts_and_extra_raw_bytes() {
    let native = native();
    let image = patterned_image(true);
    let raw = encode(&native.api, &image, None, 90, true);
    assert!(raw.starts_with(&[0xff, 0x0a]));
    let mut boxed = container(&raw);
    push_box(&mut boxed, b"xml ", b"complete trailing metadata");
    assert_eq!(decode(&native.api, &boxed).image.into_rgba8(), image);
    let cut = &boxed[..boxed.len() - 1];
    assert!(
        native
            .api
            .inspect(cut, &SchedulerConfig::default())
            .is_err()
    );
    assert!(
        native
            .api
            .decode(
                cut,
                &SchedulerConfig::default(),
                &CancellationToken::default()
            )
            .is_err()
    );
    let mut partial = super::super::JXL_CONTAINER_SIGNATURE.to_vec();
    push_box(&mut partial, b"ftyp", b"jxl \0\0\0\0jxl ");
    let halfway = raw.len() / 2;
    let mut first = 0_u32.to_be_bytes().to_vec();
    first.extend_from_slice(&raw[..halfway]);
    push_box(&mut partial, b"jxlp", &first);
    let mut last = 0x8000_0001_u32.to_be_bytes().to_vec();
    last.extend_from_slice(&raw[halfway..]);
    push_box(&mut partial, b"jxlp", &last);
    assert_eq!(decode(&native.api, &partial).image.into_rgba8(), image);
    let mut extra = raw.clone();
    extra.extend_from_slice(b"unconsumed bytes");
    assert!(
        native
            .api
            .decode(
                &extra,
                &SchedulerConfig::default(),
                &CancellationToken::default()
            )
            .is_err()
    );
    let mut duplicate = raw.clone();
    duplicate.extend_from_slice(&raw);
    assert!(
        native
            .api
            .decode(
                &duplicate,
                &SchedulerConfig::default(),
                &CancellationToken::default()
            )
            .is_err()
    );
}

// Generates small native fixtures whose headers public encode intentionally
// cannot produce: gray, wide bit depth, animation, orientation and extra planes.
fn fixture(
    native: &Native,
    mut info: BasicInfo,
    extras: &[ExtraChannelInfo],
    color: Option<ColorEncoding>,
    frames: usize,
    pixels: &[u8],
    channels: u32,
) -> Vec<u8> {
    type SetExtraInfo = unsafe extern "C" fn(*mut c_void, usize, *const ExtraChannelInfo) -> c_int;
    type SetExtraBuffer =
        unsafe extern "C" fn(*const c_void, *const PixelFormat, *const c_void, usize, u32) -> c_int;
    type InitFrame = unsafe extern "C" fn(*mut FrameHeader);
    type SetFrame = unsafe extern "C" fn(*mut c_void, *const FrameHeader) -> c_int;
    let api = &native.api;
    let set_extra: SetExtraInfo =
        unsafe { symbol(&native._library, b"JxlEncoderSetExtraChannelInfo\0") }.unwrap();
    let set_extra_buffer: SetExtraBuffer =
        unsafe { symbol(&native._library, b"JxlEncoderSetExtraChannelBuffer\0") }.unwrap();
    let init_frame: InitFrame =
        unsafe { symbol(&native._library, b"JxlEncoderInitFrameHeader\0") }.unwrap();
    let set_frame: SetFrame =
        unsafe { symbol(&native._library, b"JxlEncoderSetFrameHeader\0") }.unwrap();
    let encoder = Encoder::new(&api.base).unwrap();
    let enc = encoder.pointer.as_ptr();
    // Supply default tone mapping/animation fields by initializing a real C
    // struct, then retain the explicitly chosen fixture layout.
    let chosen = info;
    unsafe { (api.encoder_init_basic_info)(&mut info) };
    info.xsize = chosen.xsize;
    info.ysize = chosen.ysize;
    info.bits_per_sample = chosen.bits_per_sample;
    info.exponent_bits_per_sample = chosen.exponent_bits_per_sample;
    info.orientation = chosen.orientation;
    info.num_color_channels = chosen.num_color_channels;
    info.num_extra_channels = chosen.num_extra_channels;
    info.alpha_bits = chosen.alpha_bits;
    info.alpha_exponent_bits = chosen.alpha_exponent_bits;
    info.alpha_premultiplied = chosen.alpha_premultiplied;
    info.uses_original_profile = chosen.uses_original_profile;
    info.have_animation = chosen.have_animation;
    info.animation.tps_numerator = 100;
    info.animation.tps_denominator = 1;
    let status = |value, operation| api.base.encoder_status(enc, value, operation).unwrap();
    unsafe {
        status((api.encoder_set_basic_info)(enc, &info), "fixture basic");
        let mut encoding = color.unwrap_or_default();
        if color.is_none() {
            (api.color_set_srgb)(&mut encoding, c_int::from(info.num_color_channels == 1));
        }
        status(
            (api.encoder_set_color_encoding)(enc, &encoding),
            "fixture color",
        );
        for (index, extra) in extras.iter().enumerate() {
            status(set_extra(enc, index, extra), "fixture extra");
        }
        let settings = (api.base.frame_settings_create)(enc, ptr::null());
        assert!(!settings.is_null());
        status(
            (api.base.frame_settings_set_option)(settings, FRAME_SETTING_EFFORT, 3),
            "fixture effort",
        );
        status(
            (api.base.frame_settings_set_option)(settings, FRAME_SETTING_KEEP_INVISIBLE, 1),
            "fixture invisible",
        );
        status(
            (api.encoder_set_frame_lossless)(
                settings,
                c_int::from(info.uses_original_profile == 1 && info.exponent_bits_per_sample == 0),
            ),
            "fixture lossless",
        );
        for _ in 0..frames {
            let mut frame = FrameHeader::default();
            init_frame(&mut frame);
            frame.duration = u32::from(info.have_animation != 0);
            status(set_frame(settings, &frame), "fixture frame");
            status(
                (api.encoder_add_image_frame)(
                    settings,
                    &PixelFormat::u8(channels),
                    pixels.as_ptr().cast(),
                    pixels.len(),
                ),
                "fixture image",
            );
            let extra_pixels = vec![127_u8; (info.xsize * info.ysize) as usize];
            let mut supplied_alpha = channels.is_multiple_of(2);
            for (index, extra) in extras.iter().enumerate() {
                if supplied_alpha && extra.channel_type == CHANNEL_ALPHA {
                    supplied_alpha = false;
                    continue;
                }
                status(
                    set_extra_buffer(
                        settings,
                        &PixelFormat::u8(1),
                        extra_pixels.as_ptr().cast(),
                        extra_pixels.len(),
                        index as u32,
                    ),
                    "fixture extra buffer",
                );
            }
        }
        (api.base.encoder_close_input)(enc);
    }
    let mut output = vec![0_u8; 1024 * 1024];
    let mut next = output.as_mut_ptr();
    let mut left = output.len();
    assert_eq!(
        unsafe { (api.base.encoder_process_output)(enc, &mut next, &mut left) },
        SUCCESS
    );
    output.truncate(output.len() - left);
    output
}

#[test]
#[ignore = "requires libjxl 0.13.0 and its sibling thread runner"]
fn native_cfa_lossless_full_uint16_range_and_rgb_isolation() {
    let backend = crate::JxlBackend::load(None).unwrap();
    let cancel = CancellationToken::default();
    let samples: Vec<u8> = (0..=u16::MAX)
        .flat_map(|i| i.wrapping_mul(31_337).to_le_bytes())
        .collect();
    for effort in [1, 7, 9] {
        let stream = backend
            .encode_cfa(&samples, 256, 256, effort, 2, &cancel)
            .unwrap();
        assert!(stream.starts_with(b"\xff\x0a"));
        let decoded = backend.decode_cfa(&stream, 256, 256, 1, &cancel).unwrap();
        assert!(decoded == samples, "CFA16 mismatch at effort {effort}");
        assert!(
            backend
                .decode_strip(&stream, 256, 256, 16, true, 1, &cancel)
                .is_err()
        );
    }
}

#[test]
#[ignore = "requires native JPEG XL CFA16 and malformed layout fixtures"]
fn native_cfa_rejects_incompatible_headers_truncation_and_extra_bytes() {
    let backend = crate::JxlBackend::load(None).unwrap();
    let cancel = CancellationToken::default();
    let encode = |bytes: &[u8], effort| backend.encode_cfa(bytes, 4, 3, effort, 1, &cancel);
    let decode = |bytes: &[u8]| backend.decode_cfa(bytes, 4, 3, 1, &cancel);
    let samples = [37; 24];
    let stream = encode(&samples, 3).unwrap();
    assert_eq!(decode(&stream).unwrap(), samples);
    assert!(encode(&samples[1..], 3).is_err());
    assert!(encode(&samples, 0).is_err());
    assert!(encode(&samples, 10).is_err());
    assert!(backend.decode_cfa(&stream, 3, 4, 1, &cancel).is_err());
    assert!(decode(&container(&stream)).is_err());
    assert!(decode(&stream[..stream.len() - 1]).is_err());
    assert!(decode(&[&stream[..], &[0]].concat()).is_err());
    assert!(decode(&stream.repeat(2)).is_err());
    let mut legacy_container = super::super::JXL_CONTAINER_SIGNATURE.to_vec();
    legacy_container.extend_from_slice(b"\0\0\0\x14ftypjxl \0\0\0\0jxl ");
    legacy_container.extend_from_slice(b"\0\0\0\x09jxll\x0a");
    push_box(&mut legacy_container, b"jxlc", &stream);
    assert_eq!(decode(&legacy_container).unwrap(), samples);
    let rgb = backend
        .encode_strip(&[37; 72], 4, 3, 16, true, 3, 1, &cancel)
        .unwrap();
    assert!(decode(&rgb).is_err());

    let native = native();
    let gray = BasicInfo {
        bits_per_sample: 16,
        num_color_channels: 1,
        ..basic()
    };
    for info in [
        BasicInfo {
            bits_per_sample: 8,
            ..gray
        },
        BasicInfo {
            orientation: 3,
            ..gray
        },
        BasicInfo {
            have_animation: 1,
            ..gray
        },
    ] {
        let frames = if info.have_animation == 1 { 2 } else { 1 };
        let fixture = fixture(&native, info, &[], None, frames, &[17; 12], 1);
        assert!(decode(&fixture).is_err());
    }
    let gray_alpha = BasicInfo {
        num_extra_channels: 1,
        alpha_bits: 8,
        ..gray
    };
    let with_alpha = fixture(&native, gray_alpha, &[alpha()], None, 1, &[17; 24], 2);
    assert!(decode(&with_alpha).is_err());
    cancel.cancel();
    assert_eq!(
        encode(&samples, 3).unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    assert_eq!(decode(&stream).unwrap_err().kind(), ErrorKind::Cancelled);
}

#[test]
#[ignore = "requires libjxl 0.13.0 and its sibling thread runner"]
fn native_strip_lossless_rgb8_and_rgb16_cross_endian() {
    let backend = crate::JxlBackend::load(None).unwrap();
    let cancel = CancellationToken::default();
    let (width, height) = (257, 89);
    let samples: Vec<_> = (0..width * height * 3)
        .map(|i| (i as u16).wrapping_mul(31_337))
        .collect();
    let bytes = |bits, little| -> Vec<u8> {
        match (bits, little) {
            (8, _) => samples.iter().map(|&x| x as u8).collect(),
            (_, true) => samples.iter().flat_map(|x| x.to_le_bytes()).collect(),
            (_, false) => samples.iter().flat_map(|x| x.to_be_bytes()).collect(),
        }
    };
    for (bits, little, effort) in [
        (8, true, 3),
        (8, false, 1),
        (16, true, 1),
        (16, false, 1),
        (16, false, 7),
    ] {
        let original = bytes(bits, little);
        let encoded = backend
            .encode_strip(&original, width, height, bits, little, effort, 2, &cancel)
            .unwrap();
        assert!(encoded.starts_with(b"\xff\x0a"));
        for order in [true, false] {
            let decoded = backend
                .decode_strip(&encoded, width, height, bits, order, 1, &cancel)
                .unwrap();
            assert_eq!(decoded, bytes(bits, order));
        }
    }
}

#[test]
#[ignore = "requires libjxl 0.13.0 bit-depth selection and its thread runner"]
fn native_strip_rgb12_preserves_right_aligned_samples_and_rejects_overflow() {
    let backend = crate::JxlBackend::load(None).unwrap();
    let cancel = CancellationToken::default();
    let (width, height) = (257, 67);
    let bytes = |little: bool| -> Vec<u8> {
        (0..width * height * 3)
            .flat_map(|i| {
                let x = (i as u16).wrapping_mul(31337) & 4095;
                if little {
                    x.to_le_bytes()
                } else {
                    x.to_be_bytes()
                }
            })
            .collect()
    };
    for little in [true, false] {
        let mut samples = bytes(little);
        for effort in [1, 7] {
            let encoded = backend
                .encode_strip(&samples, width, height, 12, little, effort, 2, &cancel)
                .unwrap();
            assert!(encoded.starts_with(b"\xff\x0a"));
            assert!(
                backend
                    .decode_strip(&encoded, width, height, 16, little, 1, &cancel)
                    .is_err()
            );
            for order in [true, false] {
                let decoded = backend
                    .decode_strip(&encoded, width, height, 12, order, 2, &cancel)
                    .unwrap();
                assert!(
                    decoded == bytes(order),
                    "RGB12 mismatch at effort {effort}, input little={little}, output little={order}"
                );
            }
        }
        let last = samples.len() - 2;
        for value in [4096u16, u16::MAX] {
            let invalid = if little {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            };
            samples[last..].copy_from_slice(&invalid);
            let err = backend
                .encode_strip(&samples, width, height, 12, little, 3, 1, &cancel)
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::SourceUnreadable);
        }
    }
}

#[test]
#[ignore = "requires native JPEG XL strip and malformed layout fixtures"]
fn native_strip_rejects_mismatched_headers_and_incomplete_or_extra_data() {
    let backend = crate::JxlBackend::load(None).unwrap();
    let cancel = CancellationToken::default();
    let rgb = [17; 36];
    let encode = |input: &[u8]| backend.encode_strip(input, 4, 3, 8, true, 3, 1, &cancel);
    let decode = |input: &[u8]| backend.decode_strip(input, 4, 3, 8, true, 1, &cancel);
    let raw = encode(&rgb).unwrap();
    assert_eq!(decode(&raw).unwrap(), rgb);
    assert!(encode(&rgb[1..]).is_err());
    assert!(
        backend
            .decode_strip(&raw, 3, 4, 8, true, 1, &cancel)
            .is_err()
    );
    assert!(
        backend
            .decode_strip(&raw, 4, 3, 16, true, 1, &cancel)
            .is_err()
    );
    assert!(decode(&container(&raw)).is_err());
    assert!(decode(&raw[..raw.len() - 1]).is_err());
    assert!(decode(&[&raw[..], &[0]].concat()).is_err());
    assert!(decode(&raw.repeat(2)).is_err());
    let native = native();
    for info in [
        BasicInfo {
            have_animation: 1,
            ..basic()
        },
        BasicInfo {
            orientation: 3,
            ..basic()
        },
        BasicInfo {
            uses_original_profile: 0,
            ..basic()
        },
    ] {
        let frames = if info.have_animation == 1 { 2 } else { 1 };
        assert!(decode(&fixture(&native, info, &[], None, frames, &rgb, 3)).is_err());
    }
    let rgba = BasicInfo {
        alpha_bits: 8,
        num_extra_channels: 1,
        ..basic()
    };
    assert!(decode(&fixture(&native, rgba, &[alpha()], None, 1, &[17; 48], 4)).is_err());
    cancel.cancel();
    assert_eq!(encode(&rgb).unwrap_err().kind(), ErrorKind::Cancelled);
    assert_eq!(decode(&raw).unwrap_err().kind(), ErrorKind::Cancelled);
}

#[test]
#[ignore = "requires native fixture generation for Gray/GrayAlpha and RGB profile preservation"]
fn native_gray_profiles_match_luma_and_attached_rgb_profiles_match_original_data() {
    let native = native();
    for has_alpha in [false, true] {
        let info = BasicInfo {
            num_color_channels: 1,
            num_extra_channels: u32::from(has_alpha),
            alpha_bits: if has_alpha { 8 } else { 0 },
            ..basic()
        };
        let mut pixels: Vec<u8> = (0..12)
            .flat_map(|v| {
                if has_alpha {
                    vec![(v * 19) as u8, (v * 23) as u8]
                } else {
                    vec![(v * 19) as u8]
                }
            })
            .collect();
        if has_alpha {
            pixels[0] = 17;
        }
        let extras = if has_alpha { vec![alpha()] } else { vec![] };
        let bytes = fixture(
            &native,
            info,
            &extras,
            None,
            1,
            &pixels,
            if has_alpha { 2 } else { 1 },
        );
        let decoded = decode(&native.api, &bytes);
        assert_eq!(
            decoded.image.color(),
            if has_alpha {
                ColorType::La8
            } else {
                ColorType::L8
            }
        );
        assert_eq!(decoded.image.as_bytes(), pixels);
        assert_eq!(icc_kind(&decoded.icc).unwrap(), IccKind::Gray);
        let rgba = decoded.image.to_rgba8();
        let encoded = encode(&native.api, &rgba, Some(&decoded.icc), 90, true);
        let roundtrip = decode(&native.api, &encoded);
        assert_eq!(roundtrip.image.to_rgba8(), rgba);
        assert_eq!(roundtrip.icc, decoded.icc);
    }
    let mut gray_linear = ColorEncoding::default();
    unsafe { (native.api.color_set_srgb)(&mut gray_linear, 1) };
    gray_linear.transfer_function = 8;
    let gray_info = BasicInfo {
        num_color_channels: 1,
        uses_original_profile: 0,
        ..basic()
    };
    let gray_xyb = fixture(&native, gray_info, &[], Some(gray_linear), 1, &[97; 12], 1);
    let gray_decoded = decode(&native.api, &gray_xyb);
    assert_eq!(gray_decoded.image.color(), ColorType::L8);
    assert_eq!(icc_kind(&gray_decoded.icc).unwrap(), IccKind::Gray);
    assert_eq!(
        gray_decoded.icc,
        native
            .api
            .inspect(&gray_xyb, &SchedulerConfig::default())
            .unwrap()
            .1
    );
    assert_ne!(
        gray_decoded.icc,
        native
            .api
            .original_icc(&gray_xyb, &SchedulerConfig::default())
            .unwrap()
    );
    let gray_srgb = fixture(
        &native,
        BasicInfo {
            num_color_channels: 1,
            ..basic()
        },
        &[],
        None,
        1,
        &[97; 12],
        1,
    );
    assert_eq!(gray_decoded.icc, decode(&native.api, &gray_srgb).icc);
    let mut linear = ColorEncoding::default();
    unsafe { (native.api.color_set_srgb)(&mut linear, 0) };
    linear.transfer_function = 8; // linear sRGB, explicitly different from ordinary sRGB
    let pixels: Vec<u8> = (0..36).map(|v| (v * 7) as u8).collect();
    let bytes = fixture(&native, basic(), &[], Some(linear), 1, &pixels, 3);
    let decoded = decode(&native.api, &bytes);
    assert_eq!(decoded.image.to_rgb8().as_raw(), &pixels);
    let lossless = encode(
        &native.api,
        &decoded.image.to_rgba8(),
        Some(&decoded.icc),
        95,
        true,
    );
    let roundtrip = decode(&native.api, &lossless);
    assert_eq!(roundtrip.image.to_rgb8().as_raw(), &pixels);
    assert_eq!(roundtrip.icc, decoded.icc);
    let lossy = encode(
        &native.api,
        &decoded.image.to_rgba8(),
        Some(&decoded.icc),
        80,
        false,
    );
    assert_eq!(decode(&native.api, &lossy).icc, decoded.icc);
    assert_eq!(
        native
            .api
            .original_icc(&lossy, &SchedulerConfig::default())
            .unwrap(),
        decoded.icc
    );
}

#[test]
#[ignore = "requires native fixtures; checks orientation, XYB output ICC, and header-only inspection"]
fn native_orientation_xyb_output_and_header_only_probe() {
    let native = native();
    let pixels: Vec<u8> = (0..36).map(|v| (v * 7) as u8).collect();
    let rotated = fixture(
        &native,
        BasicInfo {
            orientation: 6,
            ..basic()
        },
        &[],
        None,
        1,
        &pixels,
        3,
    );
    let decoded = decode(&native.api, &rotated);
    assert_eq!((decoded.image.width(), decoded.image.height()), (3, 4));
    let original = image::RgbImage::from_raw(4, 3, pixels.clone()).unwrap();
    assert_eq!(
        decoded.image.to_rgb8(),
        image::imageops::rotate90(&original)
    );
    let mut linear = ColorEncoding::default();
    unsafe { (native.api.color_set_srgb)(&mut linear, 0) };
    linear.transfer_function = 8;
    let xyb = fixture(
        &native,
        BasicInfo {
            uses_original_profile: 0,
            ..basic()
        },
        &[],
        Some(linear),
        1,
        &pixels,
        3,
    );
    let decoded = decode(&native.api, &xyb);
    let (_, actual_icc) = native
        .api
        .inspect(&xyb, &SchedulerConfig::default())
        .unwrap();
    assert_eq!(decoded.icc, actual_icc);
    assert_ne!(
        decoded.icc,
        native
            .api
            .original_icc(&xyb, &SchedulerConfig::default())
            .unwrap()
    );
    let srgb = encode(&native.api, &patterned_image(false), None, 90, true);
    assert_eq!(decoded.icc, decode(&native.api, &srgb).icc);
    // Some prefix contains all headers but lacks the full raster. Inspection
    // must succeed there without requiring pixel data; decode must still fail.
    let prefix = (2..srgb.len())
        .find(|&length| {
            native
                .api
                .inspect(&srgb[..length], &SchedulerConfig::default())
                .is_ok()
        })
        .unwrap();
    assert!(prefix < srgb.len());
    assert!(
        native
            .api
            .decode(
                &srgb[..prefix],
                &SchedulerConfig::default(),
                &CancellationToken::default()
            )
            .is_err()
    );
}

#[test]
#[ignore = "requires native codec; validates truncation, bounds, cancellation, and unsupported header layouts"]
fn native_truncation_bounds_cancellation_and_unsupported_layout_preflight() {
    let native = native();
    let image = patterned_image(true);
    let bytes = encode(&native.api, &image, None, 90, true);
    for length in [0, 2, bytes.len() / 2, bytes.len() - 1] {
        assert!(
            native
                .api
                .decode(
                    &bytes[..length],
                    &SchedulerConfig::default(),
                    &CancellationToken::default()
                )
                .is_err()
        );
    }
    let error = native
        .api
        .encode(
            &image,
            None,
            90,
            true,
            3,
            32,
            2,
            &CancellationToken::default(),
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::BudgetExceeded);
    let cancel = CancellationToken::default();
    cancel.cancel();
    assert_eq!(
        native
            .api
            .decode(&bytes, &SchedulerConfig::default(), &cancel)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Cancelled
    );
    assert_eq!(
        native
            .api
            .encode(&image, None, 90, true, 3, 1 << 20, 2, &cancel)
            .unwrap_err()
            .kind(),
        ErrorKind::Cancelled
    );
    let rgb = vec![97_u8; 36];
    let rgba = vec![97_u8; 48];
    let cases = [
        (
            BasicInfo {
                bits_per_sample: 16,
                ..basic()
            },
            vec![],
            rgb.clone(),
            3,
            1,
        ),
        (
            BasicInfo {
                bits_per_sample: 32,
                exponent_bits_per_sample: 8,
                ..basic()
            },
            vec![],
            rgb.clone(),
            3,
            1,
        ),
        (
            BasicInfo {
                have_animation: 1,
                ..basic()
            },
            vec![],
            rgb.clone(),
            3,
            2,
        ),
        (
            BasicInfo {
                num_extra_channels: 1,
                alpha_bits: 8,
                alpha_premultiplied: 1,
                ..basic()
            },
            vec![ExtraChannelInfo {
                alpha_premultiplied: 1,
                ..alpha()
            }],
            rgba.clone(),
            4,
            1,
        ),
        (
            BasicInfo {
                num_extra_channels: 1,
                ..basic()
            },
            vec![ExtraChannelInfo {
                channel_type: 1,
                ..alpha()
            }],
            rgb.clone(),
            3,
            1,
        ),
        (
            BasicInfo {
                num_extra_channels: 1,
                ..basic()
            },
            vec![ExtraChannelInfo {
                channel_type: 2,
                ..alpha()
            }],
            rgb.clone(),
            3,
            1,
        ),
        (
            BasicInfo {
                num_extra_channels: 2,
                alpha_bits: 8,
                ..basic()
            },
            vec![alpha(), alpha()],
            rgba,
            4,
            1,
        ),
    ];
    for (info, extras, pixels, channels, frames) in cases {
        let fixture = fixture(&native, info, &extras, None, frames, &pixels, channels);
        assert_eq!(
            native
                .api
                .probe(&fixture, &SchedulerConfig::default())
                .unwrap_err()
                .kind(),
            ErrorKind::UnsupportedFormat
        );
    }
}
