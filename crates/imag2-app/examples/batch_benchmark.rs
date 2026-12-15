//! One fresh process per sample for an independent OS high-water mark.
//! cargo run --offline --release -p imag2-app --example batch_benchmark -- NEW_DIR small|large|mixed|cancel [5k_jxl]
use imag2_app::{
    AdapterConfig, AppService, BackendPreference, BatchEvent, BatchReport, BatchRequest,
    CancellationToken, CollisionPolicy, ColorPolicy, EncoderConfig, ErrorKind, ExportSpec, Fit,
    MetadataPolicy, Node, NodeKind, Operation, SCHEMA_VERSION, SchedulerConfig, Workflow,
    import_paths, save_json_new,
};
use imag2_engine::JobState;
use image::{Rgb, RgbImage, codecs::jpeg::JpegEncoder};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn workflow() -> Workflow {
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "M6 batch export".into(),
        nodes: vec![
            Node {
                id: "input".into(),
                inputs: vec![],
                kind: NodeKind::Source,
            },
            Node {
                id: "size".into(),
                inputs: vec!["input".into()],
                kind: NodeKind::Operation {
                    operation: Operation::Resize {
                        width: 1280,
                        height: 1280,
                        fit: Fit::Inside,
                        upscale: false,
                    },
                },
            },
            Node {
                id: "jpeg".into(),
                inputs: vec!["size".into()],
                kind: NodeKind::Export {
                    export: ExportSpec {
                        encoder: EncoderConfig::Jpeg {
                            quality: 88,
                            background: [255; 3],
                        },
                        metadata: MetadataPolicy::Strip,
                        color: ColorPolicy::ConvertSrgb,
                        backend: BackendPreference::Auto,
                        naming: "{stem}_导出.{ext}".into(),
                    },
                },
            },
        ],
    }
}

fn corpus(dir: &Path, jxl: &Path, large: usize, small: usize) -> Result<()> {
    fs::create_dir(dir)?;
    if large > 0 {
        let mut files = import_paths(&[jxl.into()], false, 100_000)?.files;
        files.retain(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("jxl")));
        if files.len() < large {
            return Err(format!("need {large} 5K JXL inputs in {}", jxl.display()).into());
        }
        for file in &files[..large] {
            let name = format!("大图 {}", file.file_name().unwrap().to_string_lossy());
            io::copy(
                &mut fs::File::open(file)?,
                &mut fs::File::create_new(dir.join(name))?,
            )?;
        }
    }
    for i in 0..small as u32 {
        let image = RgbImage::from_fn(160, 120, |x, y| {
            Rgb([
                (x + i) as u8,
                (y * 2 + i / 4) as u8,
                (x ^ y ^ (i * 7)) as u8,
            ])
        });
        let mut bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut bytes, 90).encode_image(&image)?;
        fs::File::create_new(dir.join(format!("小图 {i:04}.jpg")))?.write_all(&bytes)?;
    }
    Ok(())
}

fn sha256(file: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(file)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

// Include all native allocations and runtime setup through the end of execute_plan.
#[cfg(windows)]
fn peak_rss() -> io::Result<Option<usize>> {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        other_sizes: [usize; 7],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut Counters,
            cb: u32,
        ) -> i32;
    }
    let mut counters = Counters {
        cb: size_of::<Counters>() as u32,
        ..Default::default()
    };
    // SAFETY: the current-process pseudo handle is valid and counters matches
    // PROCESS_MEMORY_COUNTERS (two DWORDs, eight SIZE_Ts) for the whole call.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Some(counters.peak_working_set_size))
}

#[cfg(not(windows))]
fn peak_rss() -> io::Result<Option<usize>> {
    Ok(fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            let fields = text.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
            fields
                .split_whitespace()
                .next()?
                .parse::<usize>()
                .ok()?
                .checked_mul(1024)
        }))
}

fn check(
    report: &BatchReport,
    request: &BatchRequest,
    hashes: &[String],
    cancel: bool,
) -> Result<()> {
    let n = request.inputs.len();
    let summary = &report.summary;
    if report.callback_panics != 0
        || report.jobs.len() != n
        || summary.total != n
        || summary.skipped + summary.failed != 0
        || summary.succeeded + summary.cancelled != n
        || cancel != (summary.cancelled > 0)
    {
        return Err(format!(
            "invalid batch summary: {summary:?}, first error: {:?}",
            report.jobs.iter().find_map(|j| j.error.as_ref())
        )
        .into());
    }
    let mut success = 0;
    let mut cancelled_in_backend = false;
    for (i, job) in report.jobs.iter().enumerate() {
        let input = &request.inputs[i];
        let stem = input.file_stem().unwrap().to_string_lossy();
        let output = request.output_dir.join(format!("{stem}_导出.jpg"));
        if job.job_id != i
            || &job.source != input
            || job.output != output
            || job.branch != "jpeg"
            || job.source_hash != hashes[i]
            || sha256(input)? != hashes[i]
        {
            return Err(format!("job {i}: source changed or mapping mismatch").into());
        }
        match job.state {
            JobState::Succeeded => {
                let expected = if stem.starts_with("大图") {
                    (1280, 720)
                } else {
                    (160, 120)
                };
                if job.error.is_some()
                    || job.backend.is_none()
                    || job.backend_version.is_none()
                    || job.hash.as_ref() != Some(&sha256(&output)?)
                    || image::image_dimensions(&output)? != expected
                    || !job.verification.as_ref().is_some_and(|v| {
                        (v.width, v.height) == (Some(expected.0), Some(expected.1))
                    })
                {
                    return Err(format!("job {i}: invalid success report or output").into());
                }
                success += 1;
            }
            JobState::Cancelled
                if cancel
                    && job.hash.is_none()
                    && job.verification.is_none()
                    && job.error.as_ref().is_some_and(|e| {
                        e.code == ErrorKind::Cancelled && !e.message.is_empty()
                    })
                    && !output.try_exists()? =>
            {
                cancelled_in_backend |= job.timings.execute_us > 0;
            }
            _ => {
                return Err(
                    format!("job {i}: unexpected state or incomplete report: {job:?}").into(),
                );
            }
        }
    }
    let entries = fs::read_dir(&request.output_dir)?.collect::<io::Result<Vec<_>>>()?;
    if success != summary.succeeded || entries.len() != success || cancel != cancelled_in_backend {
        return Err(
            "unexpected output, count mismatch or cancellation missed backend execution".into(),
        );
    }
    Ok(())
}

fn ms(value: Duration) -> f64 {
    value.as_secs_f64() * 1000.0
}

fn main() -> Result<()> {
    const USAGE: &str = "usage: batch_benchmark NEW_DIR small|large|mixed|cancel [5k_jxl]";
    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or(USAGE)?);
    let case = args.next().ok_or(USAGE)?;
    let (large, small) = match case.to_str() {
        Some("small") => (0, 1000),
        Some("large") => (8, 0),
        Some("mixed") => (8, 64),
        Some("cancel") => (8, 992),
        _ => return Err(USAGE.into()),
    };
    let cancel = case == "cancel";
    let jxl = PathBuf::from(args.next().unwrap_or_else(|| "5k_jxl".into()));
    if args.next().is_some() {
        return Err(USAGE.into());
    }
    println!(
        "{case:?}: {} ({large} large + {small} small)",
        root.display()
    );
    fs::create_dir_all(root.parent().ok_or(USAGE)?)?;
    fs::create_dir(&root)?;
    let root = root.canonicalize()?;
    let dir = root.join("输入");
    corpus(&dir, &jxl, large, small)?;
    let scheduler = SchedulerConfig {
        file_workers: 2,
        backend_threads: 12,
        ..Default::default()
    };
    let app = AppService::new(AdapterConfig {
        backend_threads: scheduler.backend_threads,
        ..Default::default()
    });
    let start = Instant::now();
    let imported = import_paths(&[dir], false, scheduler.max_files)?;
    let import_ms = ms(start.elapsed());
    if !imported.skipped.is_empty() || imported.files.len() != large + small {
        return Err("unexpected import result".into());
    }
    let request = BatchRequest {
        workflow: workflow(),
        inputs: imported.files,
        output_dir: root.join("输出"),
        collision: CollisionPolicy::Error,
        scheduler,
    };
    let hashes = request
        .inputs
        .iter()
        .map(|p| sha256(p))
        .collect::<Result<Vec<_>>>()?;
    let start = Instant::now();
    let plan = app.plan(&request)?;
    let planning_ms = ms(start.elapsed());
    if let Some(job) = plan.jobs.iter().find(|job| job.state != JobState::Planned) {
        return Err(format!(
            "preflight {}: {:?}",
            job.source.display(),
            job.preflight_error
        )
        .into());
    }
    if plan.jobs.len() != large + small
        || plan.jobs.iter().enumerate().any(|(i, j)| {
            j.image_info.as_ref().map(|info| (info.width, info.height))
                != Some(if i < large { (5120, 2880) } else { (160, 120) })
        })
    {
        return Err("unexpected corpus order or dimensions".into());
    }
    let token = CancellationToken::default();
    let (report, wall_ms, cancel_ms) = thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(1);
        let token_ref = &token;
        let timer = cancel.then(|| {
            scope.spawn(move || {
                rx.recv().ok()?;
                thread::sleep(Duration::from_millis(20));
                let requested = Instant::now();
                token_ref.cancel();
                Some(requested)
            })
        });
        let start = Instant::now();
        let report = app.execute_plan(plan, &token, |event| {
            if cancel
                && matches!(
                    event,
                    BatchEvent::JobStateChanged {
                        state: JobState::Running,
                        ..
                    }
                )
            {
                let _ = tx.try_send(());
            }
        });
        let end = Instant::now();
        drop(tx);
        let latency = timer
            .and_then(|t| t.join().unwrap())
            .and_then(|t| end.checked_duration_since(t))
            .map(ms);
        (report, ms(end - start), latency)
    });
    let peak = peak_rss()?;
    save_json_new(&root.join("jobs.json"), &report)?;
    check(&report, &request, &hashes, cancel)?;
    if cancel != cancel_ms.is_some() {
        return Err("cancel timer missed execution".into());
    }
    let result = json!({
        "schema": 1, "case": case.to_str(), "large_5k_jxl": large, "small_160x120_jpeg_q90": small,
        "binary_sha256": sha256(&std::env::current_exe()?)?,
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
        "logical_processors": thread::available_parallelism()?.get(), "os": std::env::consts::OS,
        "scheduler": request.scheduler, "workflow": request.workflow, "summary": report.summary,
        "ordered_source_hashes_sha256": format!("{:x}", Sha256::digest(hashes.concat())),
        "timing_ms": { "import_wall": import_ms, "plan_wall": planning_ms, "run_wall_including_commit": wall_ms,
            "execute_worker_sum": report.jobs.iter().map(|j| j.timings.execute_us).sum::<u64>() as f64 / 1000.0,
            "commit_worker_sum": report.jobs.iter().map(|j| j.timings.commit_us).sum::<u64>() as f64 / 1000.0,
            "cancel_to_return": cancel_ms },
        "process_peak_rss_bytes_through_run": peak, "admission_peak_bytes": report.peak_memory_bytes,
        "checks": "job identity, summary, input and output SHA-256, JPEG dimensions, verification, no extra output files",
        "scope": "Fresh process. Corpus creation, app startup, input manifest and checks excluded from timing. Normal OS cache. Worker sums overlap and use per-job microseconds. Execute includes verification. Commit covers persist_noclobber only. In the cancel case a timer waits 20 ms after the first Running notification."
    });
    save_json_new(&root.join("summary.json"), &result)?;
    println!(
        "{} {} RSS={peak:?} admission={}",
        result["summary"], result["timing_ms"], report.peak_memory_bytes
    );
    Ok(())
}
