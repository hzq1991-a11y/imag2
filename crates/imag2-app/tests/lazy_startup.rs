use imag2_app::*;
use imag2_engine::JobState;
use std::{
    path::Path,
    process::{Command, Stdio},
};

// Native module assertions need a fresh process, independent of other tests.
// Inherited stdio avoids subprocess pipes prohibited by the Windows sandbox.
fn isolated(name: &str, body: impl FnOnce()) {
    if std::env::var("IMAG2_LAZY_TEST_CHILD").as_deref() == Ok(name) {
        body();
        return;
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--include-ignored", "--nocapture"])
        .env("IMAG2_LAZY_TEST_CHILD", name)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .unwrap();
    assert!(status.success(), "isolated test {name} failed: {status}");
}

#[cfg(windows)]
fn jxl_loaded() -> bool {
    // The All bundle maps libjxl.dll via vips-jxl.dll at startup. The
    // standalone reconstruction backend uses its own jxl.dll.
    modules_loaded(&["jxl.dll", "libjxl-0.13.dll"])
}

#[cfg(windows)]
fn modules_loaded(names: &[&str]) -> bool {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }
    names.iter().any(|name| {
        let wide: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: the null-terminated name lives for the duration of this call;
        // GetModuleHandleW does not load or change the module reference count.
        !unsafe { GetModuleHandleW(wide.as_ptr()) }.is_null()
    })
}

fn png(path: &Path) {
    image::RgbImage::from_pixel(2, 1, image::Rgb([128, 96, 64]))
        .save(path)
        .unwrap();
}

fn jpeg(path: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode(&[128; 18], 3, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

fn request(source: &Path, output: &Path, encoder: EncoderConfig) -> BatchRequest {
    let reconstruction = encoder.is_reconstruction();
    BatchRequest {
        workflow: Workflow {
            schema_version: SCHEMA_VERSION,
            name: "Lazy native discovery".into(),
            nodes: vec![
                Node {
                    id: "source".into(),
                    inputs: vec![],
                    kind: NodeKind::Source,
                },
                Node {
                    id: "out".into(),
                    inputs: vec!["source".into()],
                    kind: NodeKind::Export {
                        export: ExportSpec {
                            encoder,
                            metadata: if reconstruction {
                                MetadataPolicy::Preserve
                            } else {
                                MetadataPolicy::Strip
                            },
                            color: if reconstruction {
                                ColorPolicy::PreserveIcc
                            } else {
                                ColorPolicy::Unmanaged
                            },
                            backend: BackendPreference::Auto,
                            naming: "{stem}.{ext}".into(),
                        },
                    },
                },
            ],
        },
        inputs: vec![source.into()],
        output_dir: output.into(),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    }
}

fn status<'a>(service: &'a AppService, id: &str) -> &'a ComponentStatus {
    service
        .components()
        .iter()
        .find(|status| status.id == id)
        .unwrap()
}

#[test]
fn registry_status_tracks_lazy_probe_without_loading_on_inspection() {
    let directory = tempfile::tempdir().unwrap();
    let lazy = std::sync::Arc::new(imag2_adapters::LazyJxlBackend::new(Some(
        &directory.path().join("status-missing.dll"),
    )));
    let registry = imag2_engine::BackendRegistry::new(vec![lazy.clone()]);
    let initial = registry.statuses();
    assert!(!initial[0].available);
    assert!(initial[0].version.is_none());
    assert!(
        initial[0]
            .detail
            .starts_with("not probed; loaded on first ")
    );
    lazy.probe_component();
    let probed = registry.statuses();
    assert!(!probed[0].available);
    assert!(probed[0].detail.contains("status-missing.dll"));
    assert!(!probed[0].detail.contains("not probed"));
}

#[test]
fn adapter_default_concurrency_matches_batch_scheduler() {
    assert_eq!(AdapterConfig::default().backend_threads, 2);
    assert_eq!(
        AdapterConfig::default().backend_threads,
        SchedulerConfig::default().backend_threads
    );
}

#[test]
fn startup_pixels_and_missing_jxl_remain_isolated() {
    isolated("startup_pixels_and_missing_jxl_remain_isolated", || {
        #[cfg(windows)]
        assert!(!jxl_loaded(), "isolated process must start without libjxl");
        let directory = tempfile::tempdir().unwrap();
        let library = directory.path().join("missing-jxl.dll");
        // Keep normal discovery so the All bundle can register its JXL module.
        let service = AppService::new(AdapterConfig {
            jxl_library: Some(library.clone()),
            ..AdapterConfig::default()
        });
        let component = status(&service, "jxl");
        assert!(!component.available);
        assert!(component.version.is_none());
        assert!(component.detail.starts_with("not probed; loaded on first "));
        assert_eq!(
            service
                .components()
                .iter()
                .filter(|status| status.id == "metadata-color")
                .count(),
            1
        );
        #[cfg(windows)]
        assert!(!jxl_loaded(), "normal startup loaded standalone jxl.dll");
        let source = directory.path().join("source.png");
        png(&source);
        let pixels = request(
            &source,
            &directory.path().join("pixels"),
            EncoderConfig::WebpLossless,
        );
        let report = service
            .run(&pixels, &CancellationToken::default(), |_| {})
            .unwrap();
        assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
        #[cfg(windows)]
        assert!(!jxl_loaded(), "pixel task loaded standalone jxl.dll");
        #[cfg(windows)]
        assert!(
            !modules_loaded(&[
                "nvEncodeAPI64.dll",
                "nvcuvid.dll",
                "nvcuda.dll",
                "libvpl.dll"
            ]),
            "unrelated pixel task loaded a GPU SDK"
        );
        for id in [
            "nvidia-avif",
            "nvidia-heic",
            "intel-avif",
            "intel-heic",
            "intel-jpeg",
            "nvidia-jpeg",
        ] {
            let component = status(&service, id);
            assert!(!component.available && component.detail.contains("not probed"));
        }
        let reconstruction = directory.path().join("source.jpg");
        jpeg(&reconstruction);
        let reconstruction = request(
            &reconstruction,
            &directory.path().join("jxl"),
            EncoderConfig::JpegToJxl { effort: 3 },
        );
        let plan = service.plan(&reconstruction).unwrap();
        assert_eq!(plan.jobs[0].state, JobState::Failed);
        let error = plan.jobs[0].preflight_error.as_ref().unwrap();
        assert_eq!(error.code, ErrorKind::BackendUnavailable);
        assert!(error.message.contains("missing-jxl.dll"));
        assert!(!reconstruction.output_dir.exists());
        let later_pixels = request(
            &source,
            &directory.path().join("pixels-again"),
            EncoderConfig::WebpLossless,
        );
        assert_eq!(
            service
                .run(&later_pixels, &CancellationToken::default(), |_| {})
                .unwrap()
                .summary
                .succeeded,
            1
        );
        #[cfg(windows)]
        assert!(
            !jxl_loaded(),
            "missing override must never fall back to a bundled libjxl"
        );
    });
}

#[test]
fn explicit_deep_discovery_reports_real_missing_library_failure() {
    let directory = tempfile::tempdir().unwrap();
    let service = AppService::new_with_probe(AdapterConfig {
        jxl_library: Some(directory.path().join("doctor-missing.dll")),
        vips_library: Some(directory.path().join("missing-vips.dll")),
        ..AdapterConfig::default()
    });
    let component = status(&service, "jxl");
    assert!(!component.available);
    assert!(component.version.is_none());
    assert!(component.detail.contains("doctor-missing.dll"));
    assert!(!component.detail.contains("not probed"));
}

#[test]
#[ignore = "requires libjxl v0.13.0+ via IMAG2_JXL_DLL or bundled directory"]
fn first_reconstruction_loads_and_reuses_libjxl_without_pixel_fallback() {
    isolated(
        "first_reconstruction_loads_and_reuses_libjxl_without_pixel_fallback",
        || {
            #[cfg(windows)]
            assert!(!jxl_loaded());
            let directory = tempfile::tempdir().unwrap();
            let source = directory.path().join("source.jpg");
            let original = jpeg(&source);
            let service = AppService::new(AdapterConfig {
                vips_library: Some(directory.path().join("missing-vips.dll")),
                ..AdapterConfig::default()
            });
            #[cfg(windows)]
            assert!(!jxl_loaded());
            let forward = request(
                &source,
                &directory.path().join("encoded"),
                EncoderConfig::JpegToJxl { effort: 3 },
            );
            let plan = service.plan(&forward).unwrap();
            assert_eq!(plan.jobs[0].backend_id.as_deref(), Some("jxl"));
            assert!(plan.jobs[0].preflight_error.is_none(), "{:?}", plan.jobs[0]);
            #[cfg(windows)]
            assert!(
                jxl_loaded(),
                "first related supports/probe must load libjxl"
            );
            let report = service.execute_plan(plan, &CancellationToken::default(), |_| {});
            assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
            assert_eq!(report.jobs[0].backend.as_deref(), Some("jxl"));
            let encoded = forward.output_dir.join("source.jxl");
            let reverse = request(
                &encoded,
                &directory.path().join("decoded"),
                EncoderConfig::JxlToJpeg,
            );
            let report = service
                .run(&reverse, &CancellationToken::default(), |_| {})
                .unwrap();
            assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
            assert_eq!(
                std::fs::read(reverse.output_dir.join("source.jpg")).unwrap(),
                original
            );
        },
    );
}
