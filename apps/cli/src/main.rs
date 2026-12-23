use clap::{Parser, Subcommand, ValueEnum, builder::TypedValueParser};
use imag2_app::*;
use std::path::PathBuf;

fn path_parser() -> impl TypedValueParser<Value = PathBuf> {
    clap::builder::PathBufValueParser::new().map(native_path)
}

#[derive(Parser)]
#[command(
    name = "imag2",
    version,
    about = "Native batch image workstation — shared workflow CLI"
)]
struct Cli {
    #[arg(long, global = true, env = "IMAG2_VIPS_DLL", value_parser = path_parser())]
    vips_library: Option<PathBuf>,
    #[arg(long, global = true, env = "IMAG2_JXL_DLL", value_parser = path_parser())]
    jxl_library: Option<PathBuf>,
    #[arg(long, global = true, env = "IMAG2_JPEGLI_DLL", value_parser = path_parser())]
    jpegli_library: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// List workflow-safe operations or inspect the fields of a libvips operation.
    Vips { name: Option<String> },
    /// Show native component availability (no GPU inferred from device names).
    Doctor {
        /// Probe AVIF and HEIC hardware encode/decode separately for 8 and 10 bits.
        #[arg(long)]
        gpu: bool,
    },
    /// Inspect native libraries and optional tools. Only --install downloads.
    Deps {
        /// Download and unpack the pinned official runtime archives.
        #[arg(long)]
        install: bool,
        /// Use only verified local archives; never access the network.
        #[arg(long, requires = "install")]
        offline: bool,
        /// HTTP CONNECT proxy (http://host:port). Defaults to environment settings.
        #[arg(long, requires = "install", conflicts_with_all = ["offline", "no_proxy"])]
        proxy: Option<String>,
        /// Connect directly, ignoring proxy environment variables.
        #[arg(long, requires = "install", conflicts_with = "offline")]
        no_proxy: bool,
        /// Also install the optional FFmpeg compatibility tool if missing.
        #[arg(long, requires = "install")]
        with_ffmpeg: bool,
    },
    /// Write the canonical workflow JSON Schema.
    Schema {
        #[arg(long, value_parser = path_parser())]
        output: Option<PathBuf>,
    },
    /// Generate a validated example preset.
    Init {
        #[arg(long, value_parser = path_parser(), default_value_os_t = native_path("examples/web-images.json"))]
        output: PathBuf,
    },
    /// Validate DAG and parameters without importing files.
    Validate {
        #[arg(value_parser = path_parser())]
        workflow: PathBuf,
    },
    /// Inspect TIFF/DNG structure and JXL layout eligibility; never rewrites RAW.
    InspectDng {
        /// Include selected camera, exposure, white balance and RAW crop tags.
        #[arg(long)]
        camera: bool,
        #[arg(value_parser = path_parser())]
        input: PathBuf,
    },
    /// Verify LinearRaw samples or recover and compare every original lossy JPEG segment.
    VerifyDng {
        #[arg(value_parser = path_parser())]
        source: PathBuf,
        #[arg(value_parser = path_parser())]
        output: PathBuf,
    },
    /// Verify completed outputs and continue an interrupted local batch.
    Resume {
        #[arg(value_parser = path_parser())]
        manifest: PathBuf,
        #[arg(long, value_parser = path_parser())]
        report: Option<PathBuf>,
    },
    /// Compile, route and preflight a batch, optionally executing it.
    Run {
        #[arg(long, value_parser = path_parser())]
        workflow: PathBuf,
        #[arg(required = true, value_parser = path_parser())]
        inputs: Vec<PathBuf>,
        /// Common output directory. By default each file goes beside its source.
        #[arg(short = 'o', long, value_parser = path_parser())]
        output: Option<PathBuf>,
        #[arg(long)]
        recursive: bool,
        #[arg(long)]
        dry_run: bool,
        /// Create a new JSONL journal. Continue with `imag2 resume PATH`.
        #[arg(long, conflicts_with="dry_run", value_parser = path_parser())]
        manifest: Option<PathBuf>,
        /// Defaults to number beside sources, error with --output.
        #[arg(long, value_enum)]
        collision: Option<Collision>,
        #[arg(long, default_value_t = SchedulerConfig::default().file_workers)]
        workers: usize,
        /// Threads per file (default: 4; explicit range 1..64).
        #[arg(long, default_value_t = SchedulerConfig::default().backend_threads)]
        backend_threads: usize,
        /// Shared admission budget in MiB. Jobs queue until their estimate fits.
        #[arg(long, default_value_t = SchedulerConfig::default().memory_budget_mb)]
        memory_mb: u64,
        #[arg(long, default_value_t = 100_000_000)]
        max_pixels: u64,
        #[arg(long, value_parser = path_parser())]
        report: Option<PathBuf>,
    },
}
#[derive(Clone, Copy, ValueEnum)]
enum Collision {
    Error,
    Skip,
    Number,
}

#[cfg(windows)]
fn install_cancel_handler(token: CancellationToken) -> Result<()> {
    use std::sync::OnceLock;
    static TOKEN: OnceLock<CancellationToken> = OnceLock::new();
    unsafe extern "system" fn handler(event: u32) -> i32 {
        if event == 0 || event == 1 {
            if let Some(token) = TOKEN.get() {
                token.cancel();
            }
            1
        } else {
            0
        }
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }
    TOKEN
        .set(token)
        .map_err(|_| Error::Processing("console handler already installed".into()))?;
    // SAFETY: callback has the documented ABI and uses process-lifetime storage only.
    if unsafe { SetConsoleCtrlHandler(Some(handler), 1) } == 0 {
        return Err(Error::Io(std::io::Error::last_os_error()));
    }
    Ok(())
}
#[cfg(not(windows))]
fn install_cancel_handler(_token: CancellationToken) -> Result<()> {
    Ok(())
}

fn main() {
    let code = match run(Cli::parse()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!(
                "{}",
                serde_json::to_string(&imag2_engine::JobError::from(&error))
                    .expect("error serialization")
            );
            2
        }
    };
    std::process::exit(code);
}
fn print_json(value: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
fn execute(
    report: Option<PathBuf>,
    batch: impl FnOnce(&CancellationToken, fn(BatchEvent)) -> Result<BatchReport>,
) -> Result<i32> {
    let cancel = CancellationToken::default();
    install_cancel_handler(cancel.clone())?;
    let result = batch(&cancel, |event| {
        eprintln!("{}", serde_json::to_string(&event).unwrap_or_default())
    })?;
    publish_result(&result, report.as_deref(), &mut std::io::stdout().lock())?;
    Ok(if cancel.is_cancelled() || result.summary.cancelled > 0 {
        130
    } else {
        i32::from(result.summary.failed > 0)
    })
}

fn publish_result(
    result: &BatchReport,
    report: Option<&std::path::Path>,
    stdout: &mut impl std::io::Write,
) -> Result<()> {
    // A late report write error must not hide already committed job results.
    serde_json::to_writer_pretty(&mut *stdout, result)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
    if let Some(path) = report {
        save_json_new(path, result)?;
        eprintln!("Report: {}", path.display());
    }
    Ok(())
}
fn run(cli: Cli) -> Result<i32> {
    match cli.command {
        Command::Vips { name } => {
            if let Some(name) = name {
                let spec = vips::catalog()
                    .iter()
                    .find(|s| s.name == name)
                    .ok_or_else(|| Error::Invalid(format!("unknown libvips operation: {name}")))?;
                print_json(
                    &serde_json::json!({"name":spec.name,"label":spec.label,"description":spec.description,"kind":spec.kind,"fields":spec.fields().collect::<Vec<_>>(),"defaults":spec.defaults(),"outputs":spec.outputs,"extension":spec.extension}),
                )?;
            } else {
                for s in vips::catalog() {
                    println!("{}\t{}\t{}\t{}", s.kind, s.category, s.name, s.label);
                }
            }
        }
        Command::Deps {
            install,
            offline,
            proxy,
            no_proxy,
            with_ffmpeg,
        } => {
            let config = AdapterConfig {
                vips_library: cli.vips_library,
                jxl_library: cli.jxl_library,
                jpegli_library: cli.jpegli_library,
                backend_threads: SchedulerConfig::default().backend_threads,
            };
            let options = dependencies::InstallOptions {
                offline,
                proxy: if no_proxy { Some("off".into()) } else { proxy },
                with_ffmpeg,
            };
            let report = dependencies::manage_with_options(&config, install, &options, |line| {
                eprintln!("{line}")
            });
            print_json(&report)?;
            return Ok(i32::from(
                !report.ok() || (install && report.message.is_some()),
            ));
        }
        Command::Schema { output } => {
            let schema = imag2_core::workflow_schema();
            if let Some(path) = output {
                save_json_new(&path, &schema)?;
                println!("Created {}", path.display());
            } else {
                print_json(&schema)?;
            }
        }
        Command::Init { output } => {
            save_workflow(&output, &Workflow::example())?;
            println!("Created {}", output.display());
        }
        Command::Validate { workflow } => {
            let w = load_workflow(&workflow)?;
            let compiled = imag2_engine::compile_workflow(&w)?;
            print_json(&compiled)?;
        }
        Command::InspectDng { input, camera } => {
            if camera {
                print_json(&imag2_adapters::dng::inspect_dng_camera(&input)?)?;
            } else {
                print_json(&imag2_adapters::dng::inspect_dng(&input)?)?;
            }
        }
        Command::VerifyDng { source, output } => {
            let codec = imag2_adapters::JxlBackend::load(cli.jxl_library.as_deref())?;
            let method = imag2_adapters::dng::verify_dng(&source, &output, &codec)?;
            print_json(&serde_json::json!({"verified": true, "method": method}))?;
        }
        Command::Doctor { gpu } => {
            let config = AdapterConfig {
                vips_library: cli.vips_library,
                jxl_library: cli.jxl_library,
                jpegli_library: cli.jpegli_library,
                backend_threads: SchedulerConfig::default().backend_threads,
            };
            if gpu {
                print_json(&imag2_adapters::discover_gpu(&config).components)?;
            } else {
                print_json(&AppService::new_with_probe(config).components())?;
            }
        }
        Command::Resume { manifest, report } => {
            if report.as_ref().is_some_and(|p| p.exists()) {
                return Err(Error::coded(
                    ErrorKind::OutputConflict,
                    "choose a new report path",
                ));
            }
            let batch = RecoverableBatch::open(&manifest)?;
            if let Some(path) = &report {
                batch.validate_report_path(path)?;
            }
            let service = AppService::new(AdapterConfig {
                vips_library: cli.vips_library,
                jxl_library: cli.jxl_library,
                jpegli_library: cli.jpegli_library,
                backend_threads: batch.backend_threads(),
            });
            return execute(report, |cancel, emit| {
                service.execute_manifest(batch, cancel, emit)
            });
        }
        Command::Run {
            workflow,
            inputs,
            output,
            recursive,
            dry_run,
            manifest,
            collision,
            workers,
            backend_threads,
            memory_mb,
            max_pixels,
            report,
        } => {
            // Early occupied-path check; the resolved plan is checked below.
            if report.as_ref().is_some_and(|p| p.exists()) {
                return Err(Error::coded(
                    ErrorKind::OutputConflict,
                    "report path already exists; choose a new path",
                ));
            }
            let scheduler = SchedulerConfig {
                file_workers: workers,
                backend_threads,
                memory_budget_mb: memory_mb,
                max_pixels,
                ..Default::default()
            };
            scheduler.validate()?;
            let imported = import_paths(&inputs, recursive, scheduler.max_files)?;
            eprintln!(
                "Imported {} image(s), skipped {} entries",
                imported.files.len(),
                imported.skipped.len()
            );
            let service = AppService::new(AdapterConfig {
                vips_library: cli.vips_library,
                jxl_library: cli.jxl_library,
                jpegli_library: cli.jpegli_library,
                backend_threads,
            });
            let beside_sources = output.is_none();
            let request = BatchRequest {
                workflow: load_workflow(&workflow)?,
                inputs: imported.files,
                output_dir: output.unwrap_or_default(),
                collision: match collision.unwrap_or(if beside_sources {
                    Collision::Number
                } else {
                    Collision::Error
                }) {
                    Collision::Error => CollisionPolicy::Error,
                    Collision::Skip => CollisionPolicy::Skip,
                    Collision::Number => CollisionPolicy::Number,
                },
                scheduler,
            };
            if let Some(path) = manifest {
                if report
                    .as_ref()
                    .is_some_and(|r| std::path::absolute(r).ok() == std::path::absolute(&path).ok())
                {
                    return Err(Error::Invalid(
                        "choose distinct manifest and report paths".into(),
                    ));
                }
                let batch = service.create_batch_manifest(&path, &request, beside_sources)?;
                if let Some(path) = &report {
                    batch.validate_report_path(path)?;
                }
                return execute(report, |cancel, emit| {
                    service.execute_manifest(batch, cancel, emit)
                });
            }
            let plan = if beside_sources {
                service.plan_beside_sources(&request)?
            } else {
                service.plan(&request)?
            };
            if let Some(path) = &report {
                plan.validate_report_path(path)?;
            }
            if dry_run {
                print_json(&plan)?;
                if plan
                    .jobs
                    .iter()
                    .any(|job| job.state == imag2_engine::JobState::Failed)
                {
                    return Ok(1);
                }
            } else {
                return execute(report, |cancel, emit| {
                    Ok(service.execute_plan(plan, cancel, emit))
                });
            }
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_defaults_to_four_internal_threads_independent_of_workers() {
        let Cli {
            command:
                Command::Run {
                    workers,
                    backend_threads,
                    ..
                },
            ..
        } = Cli::try_parse_from(["imag2", "run", "--workflow", "workflow.json", "input.jpg"])
            .unwrap()
        else {
            panic!("expected run command");
        };
        assert_eq!(workers, 2);
        assert_eq!(backend_threads, 4);

        let Cli {
            command:
                Command::Run {
                    workers,
                    backend_threads,
                    ..
                },
            ..
        } = Cli::try_parse_from([
            "imag2",
            "run",
            "--workflow",
            "workflow.json",
            "--workers",
            "6",
            "input.jpg",
        ])
        .unwrap()
        else {
            panic!("expected run command");
        };
        assert_eq!(workers, 6);
        assert_eq!(backend_threads, 4);
    }

    #[test]
    fn late_report_conflict_preserves_stdout_and_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("report.json");
        std::fs::write(&path, b"external writer").unwrap();
        let result = BatchReport {
            jobs: vec![],
            summary: Default::default(),
            elapsed_ms: 17,
            peak_memory_bytes: 1024,
            callback_panics: 0,
        };
        let mut stdout = Vec::new();
        let error = publish_result(&result, Some(&path), &mut stdout).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::OutputConflict);
        assert_eq!(std::fs::read(&path).unwrap(), b"external writer");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&stdout).unwrap(),
            serde_json::to_value(result).unwrap()
        );
    }
}
