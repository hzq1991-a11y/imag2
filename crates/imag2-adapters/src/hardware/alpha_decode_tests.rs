//! Decode-only device comparison. Does not invoke either hardware encoder.
//! Opt in with --ignored --nocapture --test-threads=1 on Windows x64 MSVC.
//! IMAG2_ALPHA_DECODE_INPUT optionally supplies platform-separated input paths;
//! IMAG2_ALPHA_DECODE_REPORT writes JSON with create-new protection.
#![cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]

use super::{ImageCodec, alpha, native::Vendor, readback};
use imag2_core::{CancellationToken, SchedulerConfig};
use image::RgbaImage;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};

fn inputs(root: &Path) -> Vec<PathBuf> {
    if let Some(value) = std::env::var_os("IMAG2_ALPHA_DECODE_INPUT") {
        let paths: Vec<_> = std::env::split_paths(&value).collect();
        assert!(!paths.is_empty(), "IMAG2_ALPHA_DECODE_INPUT has no paths");
        return paths;
    }
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    [8, 10]
        .into_iter()
        .map(|depth| {
            let existing = project.join(format!(
                "out/v30-heic-alpha-cli-verified/nvidia-{depth}/encoded/rgba_encoded.heic"
            ));
            if existing.is_file() {
                return existing;
            }
            // CPU-only mux of frozen streams keeps this test usable without
            // previous acceptance artifacts or a working hardware encoder.
            let (primary, auxiliary): (&[u8], &[u8]) = if depth == 8 {
                (
                    include_bytes!("alpha-primary-8.heic"),
                    include_bytes!("alpha-plane-8.hevc"),
                )
            } else {
                (
                    include_bytes!("alpha-primary-10.heic"),
                    include_bytes!("alpha-plane-10.hevc"),
                )
            };
            let picture = root.join(format!("primary-{depth}.heic"));
            let combined = root.join(format!("combined-{depth}.heic"));
            fs::write(&picture, primary).unwrap();
            alpha::write(
                &picture,
                auxiliary,
                (512, 320),
                depth,
                &combined,
                &Default::default(),
                &CancellationToken::default(),
            )
            .unwrap();
            combined
        })
        .collect()
}

fn differences(actual: &RgbaImage, reference: &RgbaImage) -> (u8, u8, u64) {
    assert_eq!(actual.dimensions(), reference.dimensions());
    let mut rgb_max = 0;
    let mut alpha_max = 0;
    let mut alpha_different = 0;
    for (actual, reference) in actual.pixels().zip(reference.pixels()) {
        for c in 0..3 {
            rgb_max = rgb_max.max(actual[c].abs_diff(reference[c]));
        }
        let error = actual[3].abs_diff(reference[3]);
        alpha_max = alpha_max.max(error);
        alpha_different += u64::from(error != 0);
    }
    (rgb_max, alpha_max, alpha_different)
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

#[test]
#[ignore = "requires NVIDIA and Intel HEVC hardware plus independent libheif; records actual decode timings"]
fn heic_alpha_decode_comparison() {
    let temporary = tempfile::tempdir().unwrap();
    let limits = SchedulerConfig {
        backend_threads: 2,
        memory_budget_mb: 2048,
        ..Default::default()
    };
    let cancel = CancellationToken::default();
    let sources = inputs(temporary.path());
    let mut results = Vec::<Value>::new();
    let mut failures = Vec::new();
    for source in sources {
        let layout = ImageCodec::Hevc.inspect(&source, &limits).unwrap();
        assert!(layout.info.has_alpha, "expected canonical HEIC alpha input");
        let size = (layout.info.width, layout.info.height);
        for (name, vendor) in [("nvidia", Vendor::Nvidia), ("intel", Vendor::Intel)] {
            println!(
                "alpha decode comparison: {name}, {}-bit, {}x{}, {}",
                layout.info.bits_per_channel,
                size.0,
                size.1,
                source.display()
            );
            let comparison = || -> imag2_core::Result<Value> {
                // Initialize each decoder once outside the timed rounds.
                drop(readback::decode_alpha(&source, &layout, &limits, &cancel)?);
                drop(vendor.decode_alpha(&source, &layout, &limits, &cancel)?);
                let mut cpu_ms = Vec::new();
                let mut hardware_ms = Vec::new();
                let mut rgb_max = 0;
                let mut alpha_max = 0;
                let mut alpha_different = 0;
                for round in 0..3 {
                    // Alternate order to avoid consistently favoring the second
                    // reader through the OS file cache. Both include file reads.
                    let cpu = || -> imag2_core::Result<(RgbaImage, f64)> {
                        let start = Instant::now();
                        let image = readback::decode_alpha(&source, &layout, &limits, &cancel)?
                            .into_rgba8();
                        Ok((image, start.elapsed().as_secs_f64() * 1000.0))
                    };
                    let hardware = || -> imag2_core::Result<(RgbaImage, f64)> {
                        let start = Instant::now();
                        let image = vendor
                            .decode_alpha(&source, &layout, &limits, &cancel)?
                            .into_rgba8();
                        Ok((image, start.elapsed().as_secs_f64() * 1000.0))
                    };
                    let ((reference, cpu_time), (actual, hardware_time)) = if round % 2 == 0 {
                        (cpu()?, hardware()?)
                    } else {
                        let actual = hardware()?;
                        (cpu()?, actual)
                    };
                    let (rgb, alpha, different) = differences(&actual, &reference);
                    rgb_max = rgb_max.max(rgb);
                    alpha_max = alpha_max.max(alpha);
                    alpha_different = alpha_different.max(different);
                    cpu_ms.push(cpu_time);
                    hardware_ms.push(hardware_time);
                    println!(
                        "  round {}: CPU {cpu_time:.3} ms, hardware {hardware_time:.3} ms; RGB max {rgb}, alpha max {alpha}, alpha mismatches {different}",
                        round + 1
                    );
                }
                Ok(json!({
                    "cpu_ms": cpu_ms,
                    "hardware_ms": hardware_ms,
                    "cpu_median_ms": median(&cpu_ms),
                    "hardware_median_ms": median(&hardware_ms),
                    "rgb_max": rgb_max,
                    "alpha_max": alpha_max,
                    "alpha_different_pixels_max_per_round": alpha_different,
                    "passed": rgb_max <= 3 && alpha_different == 0,
                }))
            };
            let mut result = match comparison() {
                Ok(result) => result,
                Err(error) => json!({"passed": false, "error": error.to_string()}),
            };
            result["vendor"] = json!(name);
            result["input"] = json!(source);
            result["width"] = json!(size.0);
            result["height"] = json!(size.1);
            result["depth"] = json!(layout.info.bits_per_channel);
            result["input_bytes"] = json!(layout.file_len);
            if result["passed"] != json!(true) {
                failures.push(result.clone());
            }
            results.push(result);
        }
    }
    let report = json!({
        "method": "decode-only CPU libheif versus selected device dual HEVC, including bounded extraction and CPU YUV/RGBA conversion",
        "rounds": 3,
        "warmup_per_decoder": 1,
        "build_profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "backend_threads": limits.backend_threads,
        "memory_budget_mb": limits.memory_budget_mb,
        "timing_scope": "warm process, file reads included; excludes inspection, probes, image encoding and output validation",
        "quality_gate": "RGB maximum absolute difference <= 3; RGBA8 alpha byte-exact with independent libheif",
        "results": results,
    });
    if let Some(path) = std::env::var_os("IMAG2_ALPHA_DECODE_REPORT") {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        serde_json::to_writer_pretty(&mut file, &report).unwrap();
        file.write_all(b"\n").unwrap();
        file.flush().unwrap();
        println!("alpha decode report: {}", Path::new(&path).display());
    }
    assert!(
        failures.is_empty(),
        "alpha decode comparison failures: {failures:#?}"
    );
}
