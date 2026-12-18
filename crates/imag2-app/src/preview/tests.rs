use super::*;
use imag2_adapters::RasterBackend;
use imag2_engine::BackendRegistry;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counted {
    calls: AtomicUsize,
    version: AtomicUsize,
    fail: AtomicUsize,
    mutate_source: Mutex<Option<PathBuf>>,
    block: Mutex<bool>,
    entered: Condvar,
}
impl Counted {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            version: AtomicUsize::new(1),
            fail: AtomicUsize::new(0),
            mutate_source: Mutex::new(None),
            block: Mutex::new(false),
            entered: Condvar::new(),
        }
    }
}
impl ProcessingBackend for Counted {
    fn id(&self) -> &str {
        "raster"
    }
    fn version(&self) -> String {
        format!("test-{}", self.version.load(Ordering::Relaxed))
    }
    fn supports(&self, job: &ImageJob) -> Result<()> {
        RasterBackend.supports(job)
    }
    fn probe(&self, path: &Path, limits: &SchedulerConfig) -> Result<ImageInfo> {
        RasterBackend.probe(path, limits)
    }
    fn estimate_memory(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        RasterBackend.estimate_memory(job, info)
    }
    fn execute(
        &self,
        job: &ImageJob,
        output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        let call = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
        if call == 2
            && let Some(path) = lock(&self.mutate_source).take()
        {
            fixture(&path, 32, 24, 101);
        }
        let mut blocked = lock(&self.block);
        self.entered.notify_all();
        while *blocked {
            cancel.check()?;
            blocked = self.entered.wait_timeout(blocked, WAIT).unwrap().0;
        }
        drop(blocked);
        if self.fail.load(Ordering::Relaxed) != 0 {
            return Err(Error::coded(
                ErrorKind::ProcessingFailed,
                "injected preview error",
            ));
        }
        RasterBackend.execute(job, output, limits, cancel)
    }
    fn preview_pixels(
        &self,
        job: &ImageJob,
        maximum_edge: u32,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<PreviewPixels> {
        RasterBackend.preview_pixels(job, maximum_edge, limits, cancel)
    }
}
fn setup(dir: &Path, capacity: u64) -> (PreviewService, Arc<Counted>, PreviewRequest) {
    let backend = Arc::new(Counted::new());
    let app = AppService {
        registry: Arc::new(BackendRegistry::new(vec![backend.clone()])),
        components: vec![],
    };
    let source = dir.join("source.png");
    fixture(&source, 32, 24, 0);
    let request = PreviewRequest {
        source,
        workflow: branch_workflow(&BranchPlan {
            id: "output".into(),
            operations: vec![],
            export: ExportSpec {
                encoder: EncoderConfig::Png {
                    compression: PngCompression::Fast,
                },
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                backend: BackendPreference::Raster,
                naming: "{stem}.{ext}".into(),
            },
        }),
        branch: "output".into(),
        maximum_edge: 64,
        scheduler: SchedulerConfig::default(),
    };
    (
        PreviewService::new(
            app,
            PreviewConfig {
                directory: dir.join("cache"),
                capacity_bytes: capacity,
            },
        )
        .unwrap(),
        backend,
        request,
    )
}
fn fixture(path: &Path, width: u32, height: u32, seed: u8) {
    image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([
            (x * 5) as u8 ^ seed,
            (y * 7) as u8,
            (x * 3 + y * 2) as u8,
            if x % 3 == 0 { 80 } else { 255 },
        ])
    })
    .save(path)
    .unwrap();
}
fn export_mut(workflow: &mut Workflow) -> &mut ExportSpec {
    match &mut workflow.nodes.last_mut().unwrap().kind {
        NodeKind::Export { export } => export,
        _ => unreachable!(),
    }
}
fn cache_files(service: &PreviewService) -> usize {
    fs::read_dir(&service.0.config.directory)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_str().and_then(cache_key).is_some())
        .count()
}
fn render(service: &PreviewService, request: &PreviewRequest) -> PreviewImage {
    service
        .render(request, &CancellationToken::default())
        .unwrap()
}

#[test]
fn raster_preserve_icc_preview_accepts_untagged_pixels_and_rejects_unconverted_profiles() {
    use image::ImageEncoder;

    let dir = tempfile::tempdir().unwrap();
    let (service, _, mut request) = setup(dir.path(), 1 << 20);
    export_mut(&mut request.workflow).color = ColorPolicy::PreserveIcc;
    let expected = image::open(&request.source).unwrap().into_rgba8();
    let quick = service
        .render_interactive(&request, &CancellationToken::default())
        .unwrap();
    let exact = render(&service, &request);
    assert_eq!(quick.rgba.as_ref(), expected.as_raw());
    assert_eq!(quick.rgba, exact.rgba);

    let mut encoder = image::codecs::png::PngEncoder::new(File::create(&request.source).unwrap());
    encoder
        .set_icc_profile(
            include_bytes!("../../../imag2-adapters/tests/fixtures/icc/DisplayP3.icc").to_vec(),
        )
        .unwrap();
    encoder
        .write_image(
            expected.as_raw(),
            expected.width(),
            expected.height(),
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    service.refresh_interactive();
    let error = service
        .render_interactive(&request, &CancellationToken::default())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnsupportedPolicy);
    assert!(error.to_string().contains("explicit display conversion"));
}

#[test]
fn preview_matches_real_jpeg_quality_background_and_operation_order() {
    let dir = tempfile::tempdir().unwrap();
    let (service, _, mut request) = setup(dir.path(), 1 << 20);
    let branch = BranchPlan {
        id: "output".into(),
        operations: vec![
            Operation::Crop {
                x: 3,
                y: 2,
                width: 20,
                height: 12,
            },
            Operation::Rotate { degrees: 90 },
            Operation::Brightness { value: 13 },
        ],
        export: ExportSpec {
            encoder: EncoderConfig::Jpeg {
                quality: 37,
                background: [4, 29, 51],
            },
            metadata: MetadataPolicy::Strip,
            color: ColorPolicy::Unmanaged,
            backend: BackendPreference::Raster,
            naming: "result.{ext}".into(),
        },
    };
    request.workflow = branch_workflow(&branch);
    let before = fs::read(&request.source).unwrap();
    let output = dir.path().join("oracle.jpg");
    RasterBackend
        .execute(
            &ImageJob {
                source: request.source.clone(),
                operations: branch.operations,
                export: branch.export,
            },
            &output,
            &request.scheduler,
            &CancellationToken::default(),
        )
        .unwrap();
    let expected = image::open(output).unwrap().into_rgba8();
    let preview = render(&service, &request);
    assert_eq!((preview.width, preview.height), (12, 20));
    assert_eq!(preview.rgba.as_ref(), expected.as_raw());
    assert_eq!(fs::read(&request.source).unwrap(), before);
    assert_eq!(
        (preview.source_info.width, preview.source_info.height),
        (32, 24)
    );
    let second = render(&service, &request);
    assert!(second.cache_hit);
    assert_eq!(second.rgba, preview.rgba);
    assert_eq!(
        cache_files(&service),
        1,
        "scratch directories must be cleaned"
    );
}

#[test]
fn cache_invalidates_source_operations_size_policy_branch_and_backend_version() {
    let dir = tempfile::tempdir().unwrap();
    let (service, backend, request) = setup(dir.path(), 1 << 20);
    let first = render(&service, &request);
    assert!(render(&service, &request).cache_hit);
    assert_eq!(backend.calls.load(Ordering::Relaxed), 2);
    let mut smaller = request.clone();
    smaller.maximum_edge = 16;
    let small = render(&service, &smaller);
    assert_eq!((small.width, small.height), (16, 12));
    assert_ne!(small.key, first.key);
    let mut policy = request.clone();
    export_mut(&mut policy.workflow).metadata = MetadataPolicy::Preserve;
    assert_ne!(render(&service, &policy).key, first.key);
    export_mut(&mut policy.workflow).color = ColorPolicy::PreserveIcc;
    let color = render(&service, &policy);
    assert_ne!(color.key, first.key);
    policy.workflow = branch_workflow(&BranchPlan {
        id: "output".into(),
        operations: vec![Operation::Brightness { value: 31 }],
        export: export_mut(&mut request.workflow.clone()).clone(),
    });
    let changed = render(&service, &policy);
    assert_ne!(changed.key, first.key);
    assert_ne!(changed.rgba, first.rgba);
    let mut other = request.clone();
    let mut node = other.workflow.nodes.last().unwrap().clone();
    node.id = "second".into();
    other.workflow.nodes.push(node);
    let branch1 = render(&service, &other);
    other.branch = "second".into();
    assert_ne!(render(&service, &other).key, branch1.key);
    backend.version.store(2, Ordering::Relaxed);
    let versioned = render(&service, &request);
    assert_ne!(versioned.key, first.key);
    assert_eq!(versioned.backend_version, "test-2");
    let mtime = fs::metadata(&request.source).unwrap().modified().unwrap();
    fixture(&request.source, 32, 24, 63);
    File::options()
        .write(true)
        .open(&request.source)
        .unwrap()
        .set_times(FileTimes::new().set_modified(mtime))
        .unwrap();
    assert_ne!(
        render(&service, &request).key,
        versioned.key,
        "mtime is not a content digest"
    );
}

#[test]
fn concurrent_requests_share_generation_and_failure_does_not_stick() {
    let dir = tempfile::tempdir().unwrap();
    let (service, backend, request) = setup(dir.path(), 1 << 20);
    *lock(&backend.block) = true;
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let service = service.clone();
            let request = request.clone();
            std::thread::spawn(move || service.render(&request, &CancellationToken::default()))
        })
        .collect();
    let start = Instant::now();
    loop {
        let joined = lock(&service.0.state)
            .flights
            .values()
            .any(|flight| Arc::strong_count(flight) >= 9);
        if joined {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "requests did not join the in-flight render"
        );
        std::thread::yield_now();
    }
    *lock(&backend.block) = false;
    backend.entered.notify_all();
    let images: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap().unwrap())
        .collect();
    assert_eq!(
        backend.calls.load(Ordering::Relaxed),
        2,
        "one export + one display reduction for all callers"
    );
    for image in &images[1..] {
        assert!(Arc::ptr_eq(&image.rgba, &images[0].rgba));
    }
    let mut bad = request.clone();
    bad.maximum_edge = 17;
    backend.fail.store(1, Ordering::Relaxed);
    assert_eq!(
        service
            .render(&bad, &CancellationToken::default())
            .unwrap_err()
            .kind(),
        ErrorKind::ProcessingFailed
    );
    backend.fail.store(0, Ordering::Relaxed);
    assert!(
        !render(&service, &bad).cache_hit,
        "a failed flight must be retryable"
    );
}

#[test]
fn lru_is_bounded_persists_across_services_and_recovers_corrupt_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let (service, _, a) = setup(dir.path(), 1 << 20);
    let first = render(&service, &a);
    let bytes = fs::metadata(service.path(&first.key)).unwrap().len();
    let app = service.0.app.clone();
    drop(service);
    let config = PreviewConfig {
        directory: dir.path().join("cache"),
        capacity_bytes: bytes * 2,
    };
    let service = PreviewService::new(app.clone(), config.clone()).unwrap();
    assert!(render(&service, &a).cache_hit);
    let mut b = a.clone();
    b.maximum_edge = 65;
    let second = render(&service, &b);
    assert!(render(&service, &a).cache_hit); // A is more recent than B.
    drop(service);
    let service = PreviewService::new(app.clone(), config.clone()).unwrap();
    let mut c = a.clone();
    c.maximum_edge = 66;
    let third = render(&service, &c);
    assert!(service.path(&first.key).exists());
    assert!(!service.path(&second.key).exists());
    assert!(service.path(&third.key).exists());
    let unrelated = dir.path().join("cache").join("keep.txt");
    fs::write(&unrelated, "not a cache entry").unwrap();
    let path = service.path(&first.key);
    let mut corrupted = fs::read(&path).unwrap();
    *corrupted.last_mut().unwrap() ^= 1;
    fs::write(path, corrupted).unwrap();
    drop(service);
    let service = PreviewService::new(app, config).unwrap();
    let repaired = render(&service, &a);
    assert!(!repaired.cache_hit);
    assert_eq!(repaired.rgba, first.rgba);
    assert!(unrelated.exists());
    assert!(lock(&service.0.state).used <= bytes * 2);
}

#[test]
fn limits_and_cancellation_apply_even_on_cache_hits_and_oversize_is_uncached() {
    let dir = tempfile::tempdir().unwrap();
    let (service, backend, request) = setup(dir.path(), 1 << 20);
    render(&service, &request);
    let mut limited = request.clone();
    limited.scheduler.max_pixels = 12;
    assert_eq!(
        service
            .render(&limited, &CancellationToken::default())
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    limited = request.clone();
    limited.scheduler.memory_budget_mb = 1;
    assert_eq!(
        service
            .render(&limited, &CancellationToken::default())
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    limited = request.clone();
    limited.scheduler.max_input_bytes = 4;
    assert_eq!(
        service
            .render(&limited, &CancellationToken::default())
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    let cancelled = CancellationToken::default();
    cancelled.cancel();
    assert_eq!(
        service.render(&request, &cancelled).unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    assert_eq!(backend.calls.load(Ordering::Relaxed), 2);
    let tiny = PreviewService::new(
        service.0.app.clone(),
        PreviewConfig {
            directory: dir.path().join("tiny"),
            capacity_bytes: 1,
        },
    )
    .unwrap();
    assert!(!render(&tiny, &request).cache_hit);
    assert!(!render(&tiny, &request).cache_hit);
    assert_eq!(cache_files(&tiny), 0);
    let mut enlarged = request.clone();
    enlarged.workflow = branch_workflow(&BranchPlan {
        id: "output".into(),
        operations: vec![
            Operation::Resize {
                width: 128,
                height: 96,
                fit: Fit::Exact,
                upscale: true,
            },
            Operation::Resize {
                width: 32,
                height: 24,
                fit: Fit::Exact,
                upscale: false,
            },
        ],
        export: export_mut(&mut enlarged.workflow).clone(),
    });
    render(&service, &enlarged);
    enlarged.scheduler.max_pixels = 1000;
    assert_eq!(
        service
            .render(&enlarged, &CancellationToken::default())
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    let mut strict = request.clone();
    export_mut(&mut strict.workflow).encoder = EncoderConfig::JpegToJxl { effort: 7 };
    assert_eq!(
        service
            .render(&strict, &CancellationToken::default())
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedFormat
    );
    assert!(
        PreviewService::new(
            service.0.app.clone(),
            PreviewConfig {
                directory: dir.path().join("invalid"),
                capacity_bytes: 0
            }
        )
        .is_err()
    );
}

#[test]
fn desktop_uses_private_cache_then_memory_without_weakening_the_lease() {
    let dir = tempfile::tempdir().unwrap();
    let (owner, _, request) = setup(dir.path(), 1 << 20);
    let app = AppService {
        registry: Arc::new(BackendRegistry::new(vec![Arc::new(RasterBackend)])),
        components: vec![],
    };
    let config = owner.0.config.clone();
    let (private, warning) = PreviewService::with_fallback(app.clone(), config.clone(), dir.path());
    assert!(warning.unwrap().contains("临时缓存"));
    let scratch = private.0.config.directory.clone();
    assert_ne!(scratch, config.directory);
    assert_eq!(render(&private, &request).width, 32);
    drop(private);
    assert!(!scratch.exists());
    let (memory, warning) = PreviewService::with_fallback(app, config, &request.source);
    assert!(warning.unwrap().contains("仅快速"));
    let cancel = CancellationToken::default();
    assert_eq!(
        memory.render_interactive(&request, &cancel).unwrap().width,
        32
    );
    assert_eq!(
        memory.render(&request, &cancel).unwrap_err().kind(),
        ErrorKind::Io
    );
    assert_eq!(cache_files(&owner), 0);
}

#[test]
fn cache_directory_has_one_owner_and_reopens_after_last_clone() {
    let dir = tempfile::tempdir().unwrap();
    let (service, _, _) = setup(dir.path(), 1 << 20);
    let app = service.0.app.clone();
    let config = service.0.config.clone();
    let clone = service.clone();
    drop(service);
    let error = PreviewService::new(app.clone(), config.clone())
        .err()
        .unwrap();
    assert_eq!(error.kind(), ErrorKind::OutputConflict);
    drop(clone);
    assert!(PreviewService::new(app, config).is_ok());
}

#[test]
fn original_source_change_during_display_is_rejected_before_cache_publish() {
    let dir = tempfile::tempdir().unwrap();
    let (service, backend, request) = setup(dir.path(), 1 << 20);
    *lock(&backend.mutate_source) = Some(request.source.clone());
    assert_eq!(
        service
            .render(&request, &CancellationToken::default())
            .unwrap_err()
            .kind(),
        ErrorKind::SourceChanged
    );
    assert_eq!(cache_files(&service), 0);
    assert!(!render(&service, &request).cache_hit);
}

#[test]
fn corrupt_maximum_dimensions_are_rejected_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let (service, _, request) = setup(dir.path(), 1 << 20);
    let expected = render(&service, &request);
    let path = service.path(&expected.key);
    let bytes = fs::read(&path).unwrap();
    let size = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let mut header: Header = serde_json::from_slice(&bytes[12..12 + size]).unwrap();
    header.width = u32::MAX;
    header.height = u32::MAX;
    let header = serde_json::to_vec(&header).unwrap();
    let mut corrupted = MAGIC.to_vec();
    corrupted.extend_from_slice(&(header.len() as u32).to_le_bytes());
    corrupted.extend_from_slice(&header);
    corrupted.extend_from_slice(&bytes[12 + size..]);
    fs::write(path, corrupted).unwrap();
    let repaired = render(&service, &request);
    assert!(!repaired.cache_hit);
    assert_eq!(repaired.rgba, expected.rgba);
}

#[test]
fn cancelled_owner_releases_joiners_and_render_permit() {
    let dir = tempfile::tempdir().unwrap();
    let (service, backend, request) = setup(dir.path(), 1 << 20);
    *lock(&backend.block) = true;
    let cancel = CancellationToken::default();
    let owner = {
        let service = service.clone();
        let request = request.clone();
        let cancel = cancel.clone();
        std::thread::spawn(move || service.render(&request, &cancel))
    };
    let mut blocked = lock(&backend.block);
    while backend.calls.load(Ordering::Relaxed) == 0 {
        let wait = backend
            .entered
            .wait_timeout(blocked, Duration::from_secs(5))
            .unwrap();
        assert!(!wait.1.timed_out());
        blocked = wait.0;
    }
    drop(blocked);
    let joiner = {
        let service = service.clone();
        let request = request.clone();
        std::thread::spawn(move || service.render(&request, &CancellationToken::default()))
    };
    let start = Instant::now();
    while !lock(&service.0.state)
        .flights
        .values()
        .any(|flight| Arc::strong_count(flight) >= 3)
    {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::yield_now();
    }
    cancel.cancel();
    assert_eq!(
        owner.join().unwrap().unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    assert_eq!(
        joiner.join().unwrap().unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    *lock(&backend.block) = false;
    backend.entered.notify_all();
    assert!(!render(&service, &request).cache_hit);
}

#[test]
#[ignore = "requires the pinned libvips and LCMS bundle"]
fn native_preview_converts_preserved_p3_for_display_and_honors_operation_order() {
    use image::ImageEncoder;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("p3.png");
    let pixels = [180, 60, 50, 70, 50, 180, 75, 230];
    let mut encoder = image::codecs::png::PngEncoder::new(File::create(&source).unwrap());
    encoder
        .set_icc_profile(
            include_bytes!("../../../imag2-adapters/tests/fixtures/icc/DisplayP3.icc").to_vec(),
        )
        .unwrap();
    encoder
        .write_image(&pixels, 2, 1, image::ExtendedColorType::Rgba8)
        .unwrap();
    let service = PreviewService::new(
        AppService::new(crate::AdapterConfig::default()),
        PreviewConfig {
            directory: dir.path().join("cache"),
            capacity_bytes: 1 << 20,
        },
    )
    .unwrap();
    let mut branch = BranchPlan {
        id: "output".into(),
        operations: vec![
            Operation::Rotate { degrees: 90 },
            Operation::Brightness { value: 10 },
        ],
        export: ExportSpec {
            encoder: EncoderConfig::Png {
                compression: PngCompression::Fast,
            },
            metadata: MetadataPolicy::Strip,
            color: ColorPolicy::PreserveIcc,
            backend: BackendPreference::Vips,
            naming: "p3.{ext}".into(),
        },
    };
    let request = PreviewRequest {
        source: source.clone(),
        workflow: branch_workflow(&branch),
        branch: "output".into(),
        maximum_edge: 64,
        scheduler: SchedulerConfig::default(),
    };
    let image = render(&service, &request);
    assert_eq!((image.width, image.height), (1, 2));
    assert_eq!((image.rgba[3], image.rgba[7]), (70, 230));
    // An independent native export with an explicit second display conversion
    // checks that the service does not show P3 samples as if they were sRGB.
    let vips = imag2_adapters::VipsBackend::load(None, SchedulerConfig::default().backend_threads)
        .unwrap();
    let p3 = dir.path().join("export.png");
    vips.execute(
        &ImageJob {
            source,
            operations: branch.operations.clone(),
            export: branch.export.clone(),
        },
        &p3,
        &request.scheduler,
        &CancellationToken::default(),
    )
    .unwrap();
    branch.export.color = ColorPolicy::ConvertSrgb;
    let srgb = dir.path().join("display.png");
    vips.execute(
        &ImageJob {
            source: p3.clone(),
            operations: vec![],
            export: branch.export.clone(),
        },
        &srgb,
        &request.scheduler,
        &CancellationToken::default(),
    )
    .unwrap();
    assert_eq!(
        image.rgba.as_ref(),
        image::open(srgb).unwrap().into_rgba8().as_raw()
    );
    assert_ne!(
        image.rgba.as_ref(),
        image::open(p3).unwrap().into_rgba8().as_raw()
    );
    assert!(render(&service, &request).cache_hit);
    let mut wrong_threads = request.clone();
    wrong_threads.scheduler.backend_threads = 1;
    assert_eq!(
        service
            .render(&wrong_threads, &CancellationToken::default())
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidRequest
    );
}

#[test]
fn exif_orientation_is_applied_before_operations_and_is_not_applied_twice() {
    let dir = tempfile::tempdir().unwrap();
    let (service, _, mut request) = setup(dir.path(), 1 << 20);
    let original = image::open(&request.source).unwrap().into_rgba8();
    // Minimal independent classic TIFF IFD0 with Orientation=6.
    let exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let mut chunk = b"eXIf".to_vec();
    chunk.extend_from_slice(exif);
    let crc = chunk.iter().fold(!0_u32, |mut crc, byte| {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320_u32 & (0_u32.wrapping_sub(crc & 1)));
        }
        crc
    }) ^ !0;
    let bytes = fs::read(&request.source).unwrap();
    let mut tagged = bytes[..33].to_vec();
    tagged.extend_from_slice(&(exif.len() as u32).to_be_bytes());
    tagged.extend_from_slice(&chunk);
    tagged.extend_from_slice(&crc.to_be_bytes());
    tagged.extend_from_slice(&bytes[33..]);
    fs::write(&request.source, &tagged).unwrap();
    request.workflow = branch_workflow(&BranchPlan {
        id: "output".into(),
        operations: vec![Operation::Rotate { degrees: 90 }],
        export: ExportSpec {
            metadata: MetadataPolicy::Preserve,
            ..export_mut(&mut request.workflow).clone()
        },
    });
    let preview = render(&service, &request);
    assert_eq!((preview.width, preview.height), (32, 24));
    assert_eq!(
        preview.rgba.as_ref(),
        image::imageops::rotate180(&original).as_raw()
    );
    assert_eq!(fs::read(&request.source).unwrap(), tagged);
}

#[test]
#[ignore = "24MP native cache benchmark; writes out/preview-benchmark.json"]
fn preview_24mp_cache_hit_benchmark() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("24mp.jpg");
    let pixels = image::RgbImage::from_fn(6000, 4000, |x, y| {
        image::Rgb([
            (x / 8 + y / 16) as u8,
            (x / 24 + y / 8) as u8,
            (x / 16 + y / 32) as u8,
        ])
    });
    image::codecs::jpeg::JpegEncoder::new_with_quality(File::create(&source).unwrap(), 90)
        .encode_image(&pixels)
        .unwrap();
    drop(pixels);
    let source_bytes = fs::metadata(&source).unwrap().len();
    let app = AppService::new(crate::AdapterConfig::default());
    let config = PreviewConfig {
        directory: dir.path().join("cache"),
        capacity_bytes: 64 * 1024 * 1024,
    };
    let service = PreviewService::new(app.clone(), config.clone()).unwrap();
    let workflow = branch_workflow(&BranchPlan {
        id: "output".into(),
        operations: vec![],
        export: ExportSpec {
            encoder: EncoderConfig::Jpeg {
                quality: 90,
                background: [255; 3],
            },
            metadata: MetadataPolicy::Strip,
            color: ColorPolicy::Unmanaged,
            backend: BackendPreference::Vips,
            naming: "result.{ext}".into(),
        },
    });
    let request = PreviewRequest {
        source,
        workflow,
        branch: "output".into(),
        maximum_edge: 1024,
        scheduler: SchedulerConfig::default(),
    };
    let cold = render(&service, &request);
    assert!(!cold.cache_hit);
    drop(service);
    // New service reads persisted bytes, without retaining the image in its cache.
    let service = PreviewService::new(app, config).unwrap();
    let mut milliseconds = Vec::new();
    for _ in 0..10 {
        let start = Instant::now();
        let hit = render(&service, &request);
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        assert!(hit.cache_hit);
        assert_eq!(hit.rgba, cold.rgba);
        milliseconds.push(elapsed);
    }
    milliseconds.sort_by(f64::total_cmp);
    let median = (milliseconds[4] + milliseconds[5]) / 2.0;
    let maximum = milliseconds[9];
    let report = serde_json::json!({
        "fixture": "synthetic 6000x4000 RGB JPEG quality90", "source_bytes": source_bytes,
        "maximum_edge": 1024, "preview_dimensions": [cold.width, cold.height],
        "backend": cold.backend_id, "backend_version": cold.backend_version,
        "cold_ms": cold.elapsed_ms, "hit_samples_ms": milliseconds,
        "hit_median_ms": median, "hit_max_ms": maximum,
        "build_profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "os": std::env::consts::OS, "logical_cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        "scope": "blocking PreviewService::render including content SHA/probe/disk/header/pixel hash; excludes UI upload and presentation",
    });
    let output = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../out");
    fs::create_dir_all(&output).unwrap();
    fs::write(
        output.join("preview-benchmark.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    println!("PREVIEW_BENCHMARK {report}");
    assert!(
        maximum < 100.0,
        "cache hit exceeded local 100ms acceptance: {maximum:.2}ms"
    );
}
