//! Release benchmark for cold renders, cached hits and editing a selected file.
use imag2_app::{
    AdapterConfig, AppService, CancellationToken, ColorPolicy, NodeKind, Operation,
    SchedulerConfig, import_paths, load_workflow,
    preview::{PreviewRequest, PreviewService},
    save_json_new,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let report = PathBuf::from(
        args.next()
            .ok_or("usage: preview_latency REPORT [THREADS]")?,
    );
    let mut scheduler = SchedulerConfig::default();
    scheduler.backend_threads = SchedulerConfig::recommended_threads(scheduler.file_workers);
    if let Some(n) = args.next() {
        scheduler.backend_threads = n.to_str().ok_or("invalid threads")?.parse()?;
    }
    scheduler.validate()?;
    let app = AppService::new(AdapterConfig {
        backend_threads: scheduler.backend_threads,
        ..Default::default()
    });
    let cache = tempfile::tempdir()?;
    let service = PreviewService::new(
        app,
        imag2_app::preview::PreviewConfig {
            directory: cache.path().to_owned(),
            ..Default::default()
        },
    )?;
    let files = import_paths(&["5k_jxl".into()], false, 1000)?.files;
    let cancel = CancellationToken::default();
    let mut results = Vec::new();
    println!(
        "{} threads, {} files",
        scheduler.backend_threads,
        files.len().min(12)
    );
    for source in files.into_iter().take(12) {
        let mut row = json!({"file":source});
        for (kind, edge) in [
            ("thumbnail", 96),
            ("selected", 1024),
            ("edit", 1024),
            ("hit", 1024),
        ] {
            if kind == "selected" {
                service.refresh_interactive();
            }
            let mut workflow = load_workflow(std::path::Path::new("examples/srgb-png.json"))?;
            if matches!(kind, "edit" | "hit") {
                workflow = load_workflow(std::path::Path::new("examples/web-images.json"))?;
                for node in &mut workflow.nodes {
                    match &mut node.kind {
                        NodeKind::Operation {
                            operation: Operation::Gamma { value },
                        } => *value = 1.15,
                        NodeKind::Export { export } => export.color = ColorPolicy::ConvertSrgb,
                        _ => (),
                    }
                }
            }
            let request = PreviewRequest {
                source: source.clone(),
                branch: workflow.nodes.last().unwrap().id.clone(),
                workflow,
                maximum_edge: edge,
                scheduler: scheduler.clone(),
            };
            let start = Instant::now();
            let image = service.render_interactive(&request, &cancel)?;
            let ms = start.elapsed().as_secs_f64() * 1000.;
            assert_eq!(image.cache_hit, kind == "hit");
            row[kind] = json!({"ms":ms,"hash":format!("{:x}",Sha256::digest(&image.rgba))});
        }
        assert_eq!(row["edit"]["hash"], row["hit"]["hash"]);
        results.push(row);
    }
    assert!(!results.is_empty());
    for kind in ["thumbnail", "selected", "edit", "hit"] {
        let mut ms: Vec<_> = results
            .iter()
            .map(|r| r[kind]["ms"].as_f64().unwrap())
            .collect();
        ms.sort_by(f64::total_cmp);
        println!(
            "{kind} median {:.2} ms",
            (ms[(ms.len() - 1) / 2] + ms[ms.len() / 2]) / 2.
        );
    }
    save_json_new(&report, &json!({"scheduler":scheduler, "samples":results}))?;
    Ok(())
}
