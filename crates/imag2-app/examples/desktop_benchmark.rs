//! Reproducible path-import and real-JXL preview benchmarks; never reports UI frame times.
use imag2_app::{
    AdapterConfig, AppService, BackendPreference, CancellationToken, ColorPolicy, EncoderConfig,
    ExportSpec, MetadataPolicy, Node, NodeKind, PngCompression, SCHEMA_VERSION, SchedulerConfig,
    Workflow, import_paths,
    preview::{PreviewConfig, PreviewRequest, PreviewService},
    save_json_new,
};
use image::{ImageBuffer, Rgb, codecs::jpeg::JpegEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let output = PathBuf::from(
        args.next()
            .ok_or("usage: desktop_benchmark OUTPUT [JXL_DIRECTORY]")?,
    );
    let jxl = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err("too many arguments".into());
    }
    println!("imag2 benchmark: output={} jxl={jxl:?}", output.display());
    fs::create_dir_all(&output)?;
    let corpus = output.join("synthetic-500");
    create_corpus(&corpus)?;
    let synthetic = import_samples(&corpus, 500)?;
    println!("500-file path import: {}", synthetic["milliseconds"]);
    let mut result = json!({
        "schema": 1,
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
        "logical_processors": std::thread::available_parallelism()?.get(),
        "synthetic_corpus": {
            "directory": corpus,
            "count": 500,
            "width": 6000,
            "height": 4000,
            "unique_pixel_patterns": 10,
            "copies_per_pattern": 50,
            "jpeg_quality": 90,
            "description": "deterministic synthetic RGB; independent files, repeated content; not 500 real photographs"
        },
        "import_500": synthetic,
        "measurement_boundary": "path enumeration/canonicalization/deduplication only; no hashing, decoding, GPUI layout, GPU upload or presentation",
        "cache_condition": "normal OS cache; first sample not asserted cold; corpus construction excluded",
        "ui_scroll_frames": { "measured": false }
    });
    if let Some(jxl) = jxl {
        result["jxl_import"] = import_samples(&jxl, 145)?;
        result["jxl_previews"] = jxl_previews(&jxl, &output)?;
        result["jxl_interactive_previews"] = interactive_previews(&jxl, &output)?;
    }
    let report = output.join("desktop-benchmark-interactive.json");
    save_json_new(&report, &result)?;
    println!("benchmark complete: {}", report.display());
    Ok(())
}

fn create_corpus(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(root)?;
    for pattern in 0..10_u32 {
        let first = root.join(format!("image-{pattern:02}-00.jpg"));
        if !first.exists() {
            println!("generating 24MP pattern {}/10", pattern + 1);
            let image = ImageBuffer::from_fn(6000, 4000, |x, y| {
                let checker = ((x / 192 + y / 192 + pattern) % 2) * 36;
                Rgb([
                    ((x / 24 + pattern * 19 + checker) % 256) as u8,
                    ((y / 16 + pattern * 37) % 256) as u8,
                    (((x + y) / 40 + pattern * 13 + checker) % 256) as u8,
                ])
            });
            let file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&first)?;
            JpegEncoder::new_with_quality(file, 90).encode_image(&image)?;
        }
        if image::image_dimensions(&first)? != (6000, 4000) {
            return Err("existing corpus has wrong dimensions".into());
        }
        let bytes = fs::read(&first)?;
        for copy in 1..50_u32 {
            let path = root.join(format!("image-{pattern:02}-{copy:02}.jpg"));
            if path.exists() {
                if fs::read(&path)? != bytes {
                    return Err(format!("corpus file differs: {}", path.display()).into());
                }
            } else {
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)?;
                std::io::Write::write_all(&mut file, &bytes)?;
            }
        }
    }
    Ok(())
}
fn import_samples(root: &Path, expected: usize) -> Result<Value, Box<dyn std::error::Error>> {
    let mut milliseconds = Vec::new();
    let mut paths_hash = String::new();
    let mut total_bytes = 0_u64;
    let mut skipped = 0;
    for sample in 0..10 {
        let start = Instant::now();
        let report = import_paths(&[root.to_path_buf()], true, 100_000)?;
        milliseconds.push(start.elapsed().as_secs_f64() * 1000.);
        if report.files.len() != expected {
            return Err(format!("expected {expected} files, found {}", report.files.len()).into());
        }
        if sample == 0 {
            skipped = report.skipped.len();
            let mut hasher = Sha256::new();
            for path in &report.files {
                let len = fs::metadata(path)?.len();
                total_bytes += len;
                hasher.update(
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_bytes(),
                );
                hasher.update([0]);
                hasher.update(len.to_le_bytes());
            }
            paths_hash = format!("{:x}", hasher.finalize());
        }
    }
    Ok(
        json!({ "files": expected, "skipped": skipped, "total_bytes": total_bytes, "name_size_manifest_sha256": paths_hash, "milliseconds": milliseconds }),
    )
}
fn workflow(thumbnail: bool) -> Workflow {
    let mut nodes = vec![Node {
        id: "input".into(),
        inputs: vec![],
        kind: NodeKind::Source,
    }];
    if thumbnail {
        nodes.push(Node {
            id: "thumbnail_size".into(),
            inputs: vec!["input".into()],
            kind: NodeKind::Operation {
                operation: imag2_app::Operation::Resize {
                    width: 96,
                    height: 96,
                    fit: imag2_app::Fit::Inside,
                    upscale: false,
                },
            },
        });
    }
    nodes.push(Node {
        id: "thumbnail".into(),
        inputs: vec![if thumbnail { "thumbnail_size" } else { "input" }.into()],
        kind: NodeKind::Export {
            export: ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::ConvertSrgb,
                backend: BackendPreference::Auto,
                naming: "{stem}_{branch}.{ext}".into(),
            },
        },
    });
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "M3 thumbnail acceptance".into(),
        nodes,
    }
}
fn interactive_previews(root: &Path, output: &Path) -> Result<Value, Box<dyn std::error::Error>> {
    let directory = output.join("interactive-cache");
    if directory.exists() {
        fs::remove_dir_all(&directory)?;
    }
    let app = AppService::new(AdapterConfig::default());
    let service = PreviewService::new(
        app,
        PreviewConfig {
            directory,
            ..PreviewConfig::default()
        },
    )?;
    let files = import_paths(&[root.to_path_buf()], true, 100_000)?.files;
    let mut samples = Vec::new();
    for (index, source) in files.iter().take(12).enumerate() {
        println!(
            "interactive JXL preview {}/12: {}",
            index + 1,
            source.file_name().unwrap_or_default().to_string_lossy()
        );
        let mut request = PreviewRequest {
            source: source.clone(),
            workflow: workflow(true),
            branch: "thumbnail".into(),
            maximum_edge: 96,
            scheduler: SchedulerConfig {
                memory_budget_mb: 2048,
                ..SchedulerConfig::default()
            },
        };
        let start = Instant::now();
        let thumbnail = service.render_interactive(&request, &CancellationToken::default())?;
        let thumbnail_ms = start.elapsed().as_secs_f64() * 1000.;
        let start = Instant::now();
        let repeated = service.render_interactive(&request, &CancellationToken::default())?;
        let hit_ms = start.elapsed().as_secs_f64() * 1000.;
        assert!(repeated.cache_hit);
        assert_eq!(thumbnail.rgba, repeated.rgba);
        let selected = if index < 3 {
            request.maximum_edge = 1024;
            request.workflow = workflow(false);
            let start = Instant::now();
            let preview = service.render_interactive(&request, &CancellationToken::default())?;
            json!({ "width": preview.width, "height": preview.height, "elapsed_ms": start.elapsed().as_secs_f64() * 1000., "cache_hit": preview.cache_hit })
        } else {
            Value::Null
        };
        samples.push(json!({
            "source": source, "source_width": thumbnail.source_info.width, "source_height": thumbnail.source_info.height,
            "width": thumbnail.width, "height": thumbnail.height, "elapsed_ms": thumbnail_ms,
            "cache_hit": thumbnail.cache_hit, "repeated_hit_ms": hit_ms,
            "backend": thumbnail.backend_id, "backend_version": thumbnail.backend_version, "selected": selected,
        }));
    }
    Ok(
        json!({ "samples": samples, "measurement_boundary": "PreviewService::render_interactive; fresh cache directory removed before the run; decode/process/resize/RGBA only; no export encode, temp file, output verification, BGRA, GPU or window" }),
    )
}

fn jxl_previews(root: &Path, output: &Path) -> Result<Value, Box<dyn std::error::Error>> {
    let directory = output.join("preview-cache-optimized");
    if directory.exists() {
        fs::remove_dir_all(&directory)?;
    }
    let app = AppService::new(AdapterConfig::default());
    let service = PreviewService::new(
        app,
        PreviewConfig {
            directory,
            ..PreviewConfig::default()
        },
    )?;
    let files = import_paths(&[root.to_path_buf()], true, 100_000)?.files;
    let mut samples = Vec::new();
    for (index, source) in files.iter().take(12).enumerate() {
        println!(
            "JXL visible thumbnail {}/12: {}",
            index + 1,
            source.file_name().unwrap_or_default().to_string_lossy()
        );
        let mut request = PreviewRequest {
            source: source.clone(),
            workflow: workflow(true),
            branch: "thumbnail".into(),
            maximum_edge: 96,
            scheduler: SchedulerConfig {
                memory_budget_mb: 2048,
                ..SchedulerConfig::default()
            },
        };
        let start = Instant::now();
        let thumbnail = service.render(&request, &CancellationToken::default())?;
        let thumbnail_ms = start.elapsed().as_secs_f64() * 1000.;
        assert!(!thumbnail.cache_hit, "first exact sample must start cold");
        let start = Instant::now();
        let repeated = service.render(&request, &CancellationToken::default())?;
        let hit_ms = start.elapsed().as_secs_f64() * 1000.;
        assert!(repeated.cache_hit);
        assert_eq!(thumbnail.rgba, repeated.rgba);
        let selected = if index < 3 {
            request.maximum_edge = 1024;
            request.workflow = workflow(false);
            let start = Instant::now();
            let preview = service.render(&request, &CancellationToken::default())?;
            json!({ "width": preview.width, "height": preview.height, "elapsed_ms": start.elapsed().as_secs_f64() * 1000., "cache_hit": preview.cache_hit })
        } else {
            Value::Null
        };
        samples.push(json!({
            "source": source, "source_width": thumbnail.source_info.width, "source_height": thumbnail.source_info.height,
            "width": thumbnail.width, "height": thumbnail.height, "elapsed_ms": thumbnail_ms,
            "cache_hit": thumbnail.cache_hit, "repeated_hit_ms": hit_ms,
            "backend": thumbnail.backend_id, "backend_version": thumbnail.backend_version, "selected": selected,
        }));
    }
    Ok(
        json!({ "samples": samples, "measurement_boundary": "PreviewService::render; fresh cache directory removed before the run; includes real export and validation, excludes desktop event polling/BGRA/GPU/window" }),
    )
}
