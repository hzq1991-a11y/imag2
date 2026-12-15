//! Desktop list request, with a fresh preview service per round. Run from the project root.
use imag2_app::*;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

fn request(source: PathBuf, scheduler: SchedulerConfig) -> Result<PreviewRequest> {
    let dng = source
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("dng"));
    let workflow = if dng {
        load_workflow(Path::new("examples/dng-jxl.json"))?
    } else {
        Workflow {
            schema_version: SCHEMA_VERSION,
            name: "Input thumbnail".into(),
            nodes: vec![
                Node {
                    id: "input".into(),
                    inputs: vec![],
                    kind: NodeKind::Source,
                },
                Node {
                    id: "thumbnail_size".into(),
                    inputs: vec!["input".into()],
                    kind: NodeKind::Operation {
                        operation: Operation::Resize {
                            width: 96,
                            height: 96,
                            fit: Fit::Inside,
                            upscale: false,
                        },
                    },
                },
                Node {
                    id: "thumbnail".into(),
                    inputs: vec!["thumbnail_size".into()],
                    kind: NodeKind::Export {
                        export: ExportSpec {
                            encoder: EncoderConfig::Png {
                                compression: PngCompression::Fast,
                            },
                            metadata: MetadataPolicy::Strip,
                            color: if vips::needs_native_loader(&source) {
                                ColorPolicy::Unmanaged
                            } else {
                                ColorPolicy::ConvertSrgb
                            },
                            backend: BackendPreference::Auto,
                            naming: "{stem}_{branch}.{ext}".into(),
                        },
                    },
                },
            ],
        }
    };
    Ok(PreviewRequest {
        source,
        scheduler,
        workflow,
        branch: if dng { "raw" } else { "thumbnail" }.into(),
        maximum_edge: 96,
    })
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let output = args
        .next()
        .ok_or("usage: thumbnail_latency NEW_OUTPUT_DIR FILE...")?;
    let mut limits = SchedulerConfig::default();
    limits.backend_threads = SchedulerConfig::recommended_threads(limits.file_workers);
    let inputs = args
        .map(|p| request(p, limits.clone()))
        .collect::<Result<Vec<_>>>()?;
    assert!(!inputs.is_empty());
    std::fs::create_dir(&output)?;
    let cancel = CancellationToken::default();
    let mut rows = Vec::new();
    let mut dng_rows = Vec::new();
    for round in 0..=5 {
        let temp = tempfile::tempdir()?;
        let service = PreviewService::new(
            AppService::new(AdapterConfig {
                backend_threads: limits.backend_threads,
                ..Default::default()
            }),
            PreviewConfig {
                directory: temp.path().into(),
                ..Default::default()
            },
        )?;
        for (i, req) in inputs.iter().enumerate() {
            let start = Instant::now();
            let image = service.render_interactive(req, &cancel)?;
            let ms = start.elapsed().as_secs_f64() * 1000.;
            assert!(!image.cache_hit);
            let hit = service.render_interactive(req, &cancel)?;
            assert!(hit.cache_hit && hit.rgba == image.rgba);
            if round == 0 {
                std::fs::write(output.join(format!("{i}.rgba")), &image.rgba)?;
            } else {
                rows.push(json!({"round":round,"i":i,"file":req.source,"ms":ms,"width":image.width,"height":image.height,"backend":image.backend_id}));
            }
            if image.backend_id == "dng-dcrawload" {
                service.refresh_interactive();
                let selected = service.render_interactive(
                    &PreviewRequest {
                        maximum_edge: 512,
                        ..req.clone()
                    },
                    &cancel,
                )?;
                let start = Instant::now();
                let list = service.render_interactive(req, &cancel)?;
                let list_ms = start.elapsed().as_secs_f64() * 1000.;
                assert_eq!((image.width, image.height), (list.width, list.height));
                let error: u64 = list
                    .rgba
                    .iter()
                    .zip(image.rgba.iter())
                    .map(|(x, y)| u64::from(x.abs_diff(*y)))
                    .sum();
                let mae = error as f64 / (3 * image.width * image.height) as f64;
                if round != 0 {
                    dng_rows.push(json!({"round":round,"file":req.source,"selected_ms":selected.elapsed_ms,"list_ms":list_ms,"rgb_mae":mae,"version":list.backend_version}));
                }
            }
        }
        println!("round {round} complete");
    }
    for (i, req) in inputs.iter().enumerate() {
        let mut samples: Vec<_> = rows
            .iter()
            .filter(|r| r["i"] == i)
            .map(|r| r["ms"].as_f64().unwrap())
            .collect();
        samples.sort_by(f64::total_cmp);
        println!("{:.2} ms {}", samples[2], req.source.display());
    }
    save_json_new(
        &output.join("report.json"),
        &json!({"scheduler":limits,"samples":rows,"dng_after_selection":dng_rows}),
    )?;
    Ok(())
}
