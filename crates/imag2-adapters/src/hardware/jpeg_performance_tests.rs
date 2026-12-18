//! Opt-in release measurements of the file -> processed RGB8 seam. Native
//! stamps use the strict production flow, not the permissive capability probe.
#![cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]

use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Instant};

unsafe extern "C" {
    fn imag2_nv_jpeg_decode_timed(
        width: i32,
        height: i32,
        input: *const u8,
        input_len: usize,
        output: *mut u8,
        capacity: usize,
        error: *mut u8,
        error_cap: usize,
        timings: *mut u64,
        count: usize,
    ) -> i32;
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn measured_nvidia(
    backend: &JpegBackend,
    job: &ImageJob,
    limits: &SchedulerConfig,
    cancel: &CancellationToken,
) -> (RgbImage, Value) {
    let total = Instant::now();
    let bytes = retained(&job.source, limits, cancel).unwrap();
    let (_, orientation) = source_info(&bytes, limits).unwrap();
    let size = inspect(&bytes).unwrap();
    let read_header_ms = ms(total);
    let allocation = Instant::now();
    let length = size.0 as usize * size.1 as usize * 3 / 2;
    let mut raw = vec![0; length + 64];
    raw[length..].fill(0xcc);
    let allocate_ms = ms(allocation);
    let mut error = [0u8; 512];
    let mut stamps = [0u64; 8];
    let native = Instant::now();
    // SAFETY: same bounded sizes as the production wrapper; the driver may
    // write only length bytes. The extra sentinel is checked after the call.
    let status = unsafe {
        imag2_nv_jpeg_decode_timed(
            size.0 as i32,
            size.1 as i32,
            bytes.as_ptr(),
            bytes.len(),
            raw.as_mut_ptr(),
            length,
            error.as_mut_ptr(),
            error.len(),
            stamps.as_mut_ptr(),
            stamps.len(),
        )
    };
    let native_ms = ms(native);
    assert_eq!(status, 0, "{}", String::from_utf8_lossy(&error));
    assert!(stamps.windows(2).all(|p| p[1] >= p[0]));
    let convert = Instant::now();
    let rgb =
        jpeg_native::color::unpack(&raw[..length], size, limits.backend_threads, cancel).unwrap();
    let convert_ms = ms(convert);
    let handoff = Instant::now();
    let mut image = DynamicImage::ImageRgb8(rgb);
    image.apply_orientation(orientation);
    let image = backend
        .vips()
        .unwrap()
        .process_pixels(image, None, &graph(job), limits, cancel)
        .unwrap()
        .0
        .into_rgb8();
    let handoff_ms = ms(handoff);
    let total_ms = ms(total);
    // Quality and sentinel checks are deliberately outside every timed stage.
    assert!(raw[length..].iter().all(|&byte| byte == 0xcc));
    let stages: serde_json::Map<String, Value> = [
        "modules_symbols",
        "init_context_lock",
        "parser_setup",
        "parse_create_decode_eos",
        "map_status_sync",
        "download_nv12",
        "cleanup_decoder_parser_lock",
    ]
    .into_iter()
    .zip(stamps.windows(2))
    .map(|(key, pair)| (key.to_owned(), json!((pair[1] - pair[0]) as f64 / 1e6)))
    .collect();
    (
        image,
        json!({"total_ms": total_ms, "read_header_ms": read_header_ms,
        "allocate_nv12_ms": allocate_ms, "native_ms": native_ms,
        "nv12_to_rgb_ms": convert_ms, "orientation_vips_handoff_ms": handoff_ms,
        "native_stages_ms": stages}),
    )
}

fn difference(actual: &RgbImage, reference: &RgbImage) -> Value {
    assert_eq!(actual.dimensions(), reference.dimensions());
    let (sum, max) =
        actual
            .as_raw()
            .iter()
            .zip(reference.as_raw())
            .fold((0u64, 0u8), |(sum, max), (&a, &b)| {
                let delta = a.abs_diff(b);
                (sum + u64::from(delta), max.max(delta))
            });
    let mae = sum as f64 / actual.as_raw().len() as f64;
    assert!(mae <= 3.0, "gross JPEG color error: RGB MAE {mae}");
    json!({"rgb_mae": mae, "rgb_max": max})
}

#[test]
#[ignore = "requires NVIDIA/Intel JPEG and libvips; opt-in stage benchmark, use --release"]
fn jpeg_decode_stage_comparison() {
    let temporary = tempfile::tempdir().unwrap();
    let sources: Vec<PathBuf> = if let Some(paths) = std::env::var_os("IMAG2_JPEG_PERF_INPUT") {
        std::env::split_paths(&paths).collect()
    } else {
        let path = temporary.path().join("frozen.jpg");
        fs::write(&path, include_bytes!("jpeg-baseline-420.jpg")).unwrap();
        vec![path]
    };
    assert!(!sources.is_empty());
    let threads = SchedulerConfig::default().backend_threads;
    let limits = SchedulerConfig {
        backend_threads: threads,
        memory_budget_mb: 4096,
        ..Default::default()
    };
    let cancel = CancellationToken::default();
    let vips = VipsBackend::load(None, threads).unwrap();
    let backend = |vendor| {
        JpegBackend::new(
            vendor,
            Some(vips.clone()),
            std::sync::Arc::new(crate::LazyJxlBackend::new(None)),
            threads,
        )
    };
    let nvidia = backend(JpegVendor::Nvidia);
    let intel = backend(JpegVendor::Intel);
    let mut rows = Vec::new();
    for source in sources {
        let before = fs::read(&source).unwrap();
        let size = inspect(&before).unwrap();
        println!("JPEG stages: {} ({}x{})", source.display(), size.0, size.1);
        let mut job = ImageJob {
            source: source.clone(),
            operations: vec![],
            export: ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                backend: BackendPreference::Nvidia,
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                naming: "{stem}.{ext}".into(),
            },
        };
        nvidia.admit(&job, &limits, &cancel).unwrap();
        job.export.backend = BackendPreference::Intel;
        intel.admit(&job, &limits, &cancel).unwrap();
        // Independent software oracle and warmups are outside the measurements.
        let reference = image::load_from_memory_with_format(&before, image::ImageFormat::Jpeg)
            .unwrap()
            .into_rgb8();
        let mut oracle = DynamicImage::ImageRgb8(reference);
        oracle.apply_orientation(source_info(&before, &limits).unwrap().1);
        let reference = oracle.into_rgb8();
        let production = nvidia.pixels(&job, &limits, &cancel).unwrap().into_rgb8();
        let (profiled, _) = measured_nvidia(&nvidia, &job, &limits, &cancel);
        assert_eq!(
            profiled.as_raw(),
            production.as_raw(),
            "timing path changed pixels"
        );
        drop(intel.pixels(&job, &limits, &cancel).unwrap());
        let software_job = graph(&job);
        drop(
            vips.process_file_pixels(&software_job, &limits, &cancel)
                .unwrap(),
        );
        let mut attempts = Vec::new();
        for round in 0..5 {
            // Rotate which backend runs first, preventing a permanent order bias.
            for offset in 0..3 {
                let kind = (round + offset) % 3;
                let (name, image, timing) = match kind {
                    0 => {
                        let (image, timing) = measured_nvidia(&nvidia, &job, &limits, &cancel);
                        ("nvidia", image, timing)
                    }
                    1 => {
                        let start = Instant::now();
                        let image = intel.pixels(&job, &limits, &cancel).unwrap().into_rgb8();
                        ("intel", image, json!({"total_ms": ms(start)}))
                    }
                    _ => {
                        let start = Instant::now();
                        let image = vips
                            .process_file_pixels(&software_job, &limits, &cancel)
                            .unwrap()
                            .0
                            .into_rgb8();
                        ("auto_vips", image, json!({"total_ms": ms(start)}))
                    }
                };
                let quality = difference(&image, &reference);
                attempts.push(json!({"backend": name, "round": round,
                    "timing": timing, "quality": quality}));
            }
        }
        assert_eq!(fs::read(&source).unwrap(), before, "source changed");
        rows.push(json!({"source": source, "size": size,
            "input_sha256": format!("{:x}", Sha256::digest(&before)),
            "profiled_equals_production": true, "attempts": attempts}));
    }
    let report = json!({"build_profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "backend_threads": 2, "memory_mb": 4096, "workers": 1, "rounds": 5,
        "scope": "warm-process file to orientation-normalized, processed host RGB8; includes file read, header checks, native resource lifetime, download, CPU conversion and libvips handoff; excludes startup, preflight, encoding, validation and commit",
        "native_scope": "strict production flow, default creation flags, no diagnostic Caps; parse phase includes callbacks and decoder creation; map phase includes status and conditional synchronization; cumulative monotonic stamps differenced into disjoint stages",
        "quality_gate": "all complete RGB frames against independent image JPEG: MAE <= 3; gross-color gate, not equal-quality codec comparison; timing path also byte-equal to uninstrumented production",
        "results": rows});
    if let Some(path) = std::env::var_os("IMAG2_JPEG_PERF_REPORT") {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        serde_json::to_writer_pretty(&mut file, &report).unwrap();
        file.write_all(b"\n").unwrap();
        file.sync_all().unwrap();
        println!("JPEG stages saved: {}", Path::new(&path).display());
    }
}
