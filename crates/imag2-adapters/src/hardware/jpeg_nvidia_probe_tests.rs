//! Diagnostic collection only, never a production backend or fixed-engine claim.
//! IMAG2_NVIDIA_JPEG_REPORT must name a new JSON file when persistent evidence is
//! requested. IMAG2_NVIDIA_JPEG_INPUT adds platform-separated JPEG paths.
//! Set IMAG2_NVIDIA_JPEG_REQUIRE=1 to gate on at least one verified real decode.
//! Set IMAG2_NVIDIA_JPEG_REQUIRE_ALL=1 to gate on every collected attempt.
#![cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]

use image::GenericImageView;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::PathBuf, time::Instant};

#[repr(C)]
struct NativeReport {
    values: [i32; 32],
    device: [u8; 128],
    error: [u8; 256],
    driver_version: i32,
    details: [i32; 16],
}
const _: () = assert!(std::mem::size_of::<NativeReport>() == 580);
unsafe extern "C" {
    fn imag2_nv_jpeg_probe(
        flags: u32,
        width: i32,
        height: i32,
        input: *const u8,
        input_len: usize,
        output: *mut u8,
        capacity: usize,
        report: *mut NativeReport,
    ) -> i32;
}
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.split(|&b| b == 0).next().unwrap_or_default()).into_owned()
}
fn statuses(values: &[i32; 32]) -> Value {
    let keys = [
        "cuInit",
        "cuDeviceGet",
        "cuDevicePrimaryCtxRetain",
        "cuCtxPushCurrent",
        "cuvidCtxLockCreate",
        "cuvidGetDecoderCaps",
        "cuvidCreateVideoParser",
        "parse_input",
        "parse_eos",
        "cuvidCreateDecoder",
        "cuvidDecodePicture",
        "cuvidMapVideoFrame64",
        "cuvidGetDecodeStatus",
        "copy_y",
        "copy_uv",
        "cuvidUnmapVideoFrame64",
        "cuvidDestroyVideoParser",
        "cuvidDestroyDecoder",
        "cuvidCtxLockDestroy",
        "cuCtxPopCurrent",
        "cuDevicePrimaryCtxRelease",
        "sequence_callbacks",
        "picture_callbacks",
        "display_callbacks",
        "caps_supported",
        "caps_nvdec_count",
        "caps_output_mask",
        "caps_max_width",
        "caps_max_height",
        "coded_width",
        "coded_height",
        "mapped_pitch",
    ];
    keys.into_iter()
        .zip(values)
        .map(|(key, &value)| (key.to_owned(), json!(value)))
        .collect()
}
fn details(values: &[i32; 16]) -> Value {
    [
        "decode_state_before_sync",
        "cuCtxSynchronize",
        "decode_state_after_sync",
        "picture_bitstream_bytes",
        "picture_slice_count",
        "picture_width_mb",
        "picture_height_mb",
        "jpeg_component_count",
        "jpeg_bit_depth",
        "jpeg_restart_interval",
        "jpeg_has_quantization",
        "jpeg_has_huffman",
        "jpeg_scan0_offset",
        "jpeg_scan0_size",
        "jpeg_scan1_offset",
        "jpeg_scan1_size",
    ]
    .into_iter()
    .zip(values)
    .map(|(key, &value)| (key.to_owned(), json!(value)))
    .collect()
}
fn unpack(raw: &[u8], width: u32, height: u32) -> image::RgbImage {
    // JPEG full-range BT.601, deliberately independent of HEIF limited BT.709.
    // Nearest 2x2 chroma replication is the explicit diagnostic convention.
    let w = width as usize;
    let h = height as usize;
    let clamp = |v: i32| v.clamp(0, 255) as u8;
    image::RgbImage::from_fn(width, height, |x, y| {
        let (x, y) = (x as usize, y as usize);
        let luma = i32::from(raw[y * w + x]);
        let uv = w * h + (y / 2) * w + (x & !1);
        let u = i32::from(raw[uv]) - 128;
        let v = i32::from(raw[uv + 1]) - 128;
        image::Rgb([
            clamp(luma + ((91881 * v + 32768) >> 16)),
            clamp(luma - ((22554 * u + 46802 * v + 32768) >> 16)),
            clamp(luma + ((116130 * u + 32768) >> 16)),
        ])
    })
}

#[test]
#[ignore = "collects NVIDIA JPEG Hybrid capability and actual decode evidence; unsupported is recorded, not verified"]
fn collect_nvidia_jpeg_hybrid_probe() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let destination = std::env::var_os("IMAG2_NVIDIA_JPEG_REPORT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join(format!(
                "out/nvidia-jpeg-hybrid-probe-{}.json",
                std::process::id()
            ))
        });
    assert!(
        !destination.exists(),
        "refusing to overwrite probe evidence: {}",
        destination.display()
    );
    let mut sources = vec![(
        "frozen-wic-baseline420".to_owned(),
        include_bytes!("jpeg-baseline-420.jpg").to_vec(),
    )];
    if let Some(paths) = std::env::var_os("IMAG2_NVIDIA_JPEG_INPUT") {
        for path in std::env::split_paths(&paths) {
            let size = fs::metadata(&path).unwrap().len();
            assert!(size <= 512 * 1024 * 1024, "probe input exceeds 512 MiB");
            sources.push((path.display().to_string(), fs::read(path).unwrap()));
        }
    }
    let mut rows = Vec::new();
    let mut verified = 0;
    let mut mismatches = 0;
    for (source, bytes) in sources {
        let reference =
            image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).unwrap();
        let (width, height) = reference.dimensions();
        assert!(
            (16..=8192).contains(&width)
                && (16..=8192).contains(&height)
                && (width | height) & 1 == 0
        );
        let reference = reference.into_rgb8();
        let length = width as usize * height as usize * 3 / 2;
        for (name, flags) in [("default", 0), ("prefer_cuda", 1), ("prefer_cuvid", 4)] {
            println!("NVIDIA JPEG Hybrid probe: {source}, {width}x{height}, {name}");
            let mut report = NativeReport {
                values: [-999; 32],
                device: [0; 128],
                error: [0; 256],
                driver_version: 0,
                details: [-999; 16],
            };
            let mut raw = vec![0xcc; length + 64];
            let start = Instant::now();
            // SAFETY: ABI sizes match the native static_assert. Input and output
            // live throughout the synchronous call, which writes at most length.
            let code = unsafe {
                imag2_nv_jpeg_probe(
                    flags,
                    width as i32,
                    height as i32,
                    bytes.as_ptr(),
                    bytes.len(),
                    raw.as_mut_ptr(),
                    length,
                    &mut report,
                )
            };
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            assert!(
                raw[length..].iter().all(|&v| v == 0xcc),
                "native JPEG probe overran output"
            );
            let mut quality = Value::Null;
            let mut accepted = false;
            if code == 0 {
                let actual = unpack(&raw[..length], width, height);
                let mut sum = 0u64;
                let mut maximum = 0u8;
                for (&a, &b) in actual.as_raw().iter().zip(reference.as_raw()) {
                    let error = a.abs_diff(b);
                    sum += u64::from(error);
                    maximum = maximum.max(error);
                }
                let mae = sum as f64 / actual.as_raw().len() as f64;
                let mut centers = 0u8;
                for (x, y) in [
                    (width / 4, height / 4),
                    (3 * width / 4, height / 4),
                    (width / 4, 3 * height / 4),
                    (3 * width / 4, 3 * height / 4),
                ] {
                    for (&a, &b) in actual
                        .get_pixel(x, y)
                        .0
                        .iter()
                        .zip(&reference.get_pixel(x, y).0)
                    {
                        centers = centers.max(a.abs_diff(b));
                    }
                }
                // Frozen uniform-quadrant centers are strict, full MAE tolerates
                // the independent software decoder's different chroma upsampling.
                accepted = mae <= 3.0 && (source != "frozen-wic-baseline420" || centers <= 3);
                quality = json!({"rgb_mae": mae, "rgb_max": maximum, "center_max": centers, "accepted": accepted,
                    "conversion": "CPU full-range BT.601, nearest 2x2 chroma; independent image JPEG software reference"});
                if !accepted {
                    mismatches += 1;
                }
            }
            if accepted {
                verified += 1;
            }
            println!(
                "  {}: return={code}, verified={accepted}, {:.3} ms, {}",
                text(&report.device),
                elapsed_ms,
                text(&report.error)
            );
            rows.push(
                json!({"source": source, "input_sha256": format!("{:x}", Sha256::digest(&bytes)),
                "size": [width, height], "creation_preference": name, "creation_flags": flags,
                "native_return": code, "actual_decode_verified": accepted,
                "device": text(&report.device), "cuda_driver_api_version": report.driver_version,
                "error": text(&report.error), "native_call_ms": elapsed_ms,
                "fields": statuses(&report.values), "decode_details": details(&report.details), "pixel_comparison": quality}),
            );
        }
    }
    let count = rows.len();
    let result = json!({"scope": "diagnostic collection; NVIDIA documented JPEG Hybrid (CUDA + CPU); no fixed NVDEC engine claim; no production route",
        "limitation": "this probes NVIDIA's software parser route; parser refusal does not establish that a custom JPEG parser with CUVIDJPEGPICPARAMS would fail",
        "build_profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "status": if verified == count { "all_verified" } else if verified > 0 { "partial" } else { "unavailable" },
        "collection_completed": true, "attempt_count": count, "verified_attempts": verified, "pixel_mismatches": mismatches,
        "uncalled_status": -999, "timing_scope": "single cold native call including modules/context/decoder/map/copy/cleanup; not CPU throughput comparison",
        "attempts": rows});
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&destination)
        .unwrap();
    file.write_all(serde_json::to_string_pretty(&result).unwrap().as_bytes())
        .unwrap();
    file.write_all(b"\n").unwrap();
    file.sync_all().unwrap();
    println!(
        "JPEG Hybrid collection complete: verified={verified}, mismatches={mismatches}; {}",
        destination.display()
    );
    assert_eq!(
        mismatches, 0,
        "native decode completed but pixel verification failed; see report"
    );
    if std::env::var_os("IMAG2_NVIDIA_JPEG_REQUIRE").is_some_and(|v| v == "1") {
        assert!(
            verified > 0,
            "no verified NVIDIA JPEG Hybrid decode; report is diagnostic evidence, not hardware acceptance"
        );
    }
    if std::env::var_os("IMAG2_NVIDIA_JPEG_REQUIRE_ALL").is_some_and(|v| v == "1") {
        assert_eq!(
            verified, count,
            "not every NVIDIA JPEG Hybrid attempt verified; see diagnostic report"
        );
    }
}
