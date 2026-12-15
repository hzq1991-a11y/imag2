//! Optional camera acceptance for embedded JPEG and sensor-derived display.
use imag2_app::*;
use std::{fs, path::Path, sync::Arc};

#[test]
#[ignore = "requires the local vivo CFA sample and libvips All with LibRaw"]
fn vivo_cfa_without_jpeg_uses_raw_display_and_keeps_archival_restrictions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("无内嵌图.DNG");
    let original = root.join("IMG_20250412_122548.dng");
    fs::copy(&original, &source).unwrap();
    let service = PreviewService::new(
        AppService::new(AdapterConfig {
            jxl_library: Some(temp.path().join("missing-jxl.dll")),
            ..Default::default()
        }),
        PreviewConfig {
            directory: temp.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let mut request = PreviewRequest {
        source,
        workflow: load_workflow(&root.join("examples/dng-jxl.json")).unwrap(),
        scheduler: SchedulerConfig::default(),
        branch: "raw".into(),
        maximum_edge: 96,
    };
    let cancel = CancellationToken::default();
    for edge in [96, 512] {
        request.maximum_edge = edge;
        let image = service.render_interactive(&request, &cancel).unwrap();
        let info = &image.source_info;
        assert_eq!(
            (
                info.width,
                info.height,
                info.channels,
                info.bits_per_channel
            ),
            (4096, 3072, 1, 16)
        );
        assert_eq!(image.backend_id, "dng-dcrawload");
        assert_eq!((image.width, image.height), (edge, edge * 3 / 4));
        assert!(!image.cache_hit);
        let pixels = image.rgba.as_chunks::<4>().0;
        assert!(pixels.iter().all(|p| p[3] == 255));
        assert!(pixels.iter().any(|p| p[0].abs_diff(p[2]) > 30));
        let ascii = service
            .render_interactive(
                &PreviewRequest {
                    source: original.clone(),
                    ..request.clone()
                },
                &cancel,
            )
            .unwrap();
        assert!(ascii.rgba == image.rgba);
        let hot = service.render_interactive(&request, &cancel).unwrap();
        assert!(hot.cache_hit && Arc::ptr_eq(&hot.rgba, &image.rgba));
        eprintln!(
            "vivo {edge}: cold {} ms, hit {} ms",
            image.elapsed_ms, hot.elapsed_ms
        );
    }
    service.refresh_interactive();
    let direct = service
        .render_interactive(
            &PreviewRequest {
                maximum_edge: 96,
                ..request.clone()
            },
            &cancel,
        )
        .unwrap();
    service.refresh_interactive();
    service.render_interactive(&request, &cancel).unwrap();
    let reduced = service
        .render_interactive(
            &PreviewRequest {
                maximum_edge: 96,
                ..request.clone()
            },
            &cancel,
        )
        .unwrap();
    assert!(reduced.backend_version.ends_with("512px"));
    assert_eq!((reduced.width, reduced.height), (96, 72));
    let diff: u64 = reduced
        .rgba
        .iter()
        .zip(direct.rgba.iter())
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    assert!(diff < 3 * 96 * 72 * 3, "unexpected thumbnail error {diff}");
    eprintln!(
        "selected then list {} ms vs standalone {} ms",
        reduced.elapsed_ms, direct.elapsed_ms
    );
    assert_eq!(
        service.render(&request, &cancel).unwrap_err().kind(),
        ErrorKind::UnsupportedFormat
    );
    request.scheduler.memory_budget_mb = 256;
    assert_eq!(
        service
            .render_interactive(&request, &cancel)
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    assert!(fs::read(&request.source).unwrap() == fs::read(original).unwrap());
}

#[test]
#[ignore = "requires the local vivo CFA sample and libvips All with LibRaw"]
fn vivo_auto_develops_pixels_for_exact_and_interactive_workflows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("相机.DnG");
    fs::copy(root.join("IMG_20250412_122548.dng"), &source).unwrap();
    let service = PreviewService::new(
        AppService::new(AdapterConfig::default()),
        PreviewConfig {
            directory: temp.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let mut request = PreviewRequest {
        source,
        workflow: load_workflow(&root.join("examples/srgb-png.json")).unwrap(),
        branch: "srgb".into(),
        maximum_edge: 256,
        scheduler: SchedulerConfig {
            memory_budget_mb: 2048,
            ..Default::default()
        },
    };
    let cancel = CancellationToken::default();
    let display = service.render_interactive(&request, &cancel).unwrap();
    let exact = service.render(&request, &cancel).unwrap();
    assert_eq!(
        (exact.source_info.width, exact.source_info.height),
        (4096, 3072)
    );
    assert_eq!((exact.width, exact.height), (256, 192));
    assert_eq!(display.rgba.len(), exact.rgba.len());
    let diff: u64 = display
        .rgba
        .iter()
        .zip(exact.rgba.iter())
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    assert!(diff < 3 * 256 * 192 * 3, "unexpected preview error {diff}");
    request.scheduler.max_pixels = 10_000_000;
    assert_eq!(
        service
            .render_interactive(&request, &cancel)
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    request.scheduler.max_pixels = 100_000_000;
    request.scheduler.memory_budget_mb = 256;
    assert_eq!(
        service
            .render_interactive(&request, &cancel)
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    request.scheduler.memory_budget_mb = 2048;
    let NodeKind::Export { export } = &mut request.workflow.nodes.last_mut().unwrap().kind else {
        panic!()
    };
    export.color = ColorPolicy::PreserveIcc;
    assert_eq!(
        service
            .render_interactive(&request, &cancel)
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedPolicy
    );
}

#[test]
#[ignore = "requires the local Sigma raw.pixls.us sample and its imag2 output"]
fn sigma_embedded_preview_is_independent_of_jxl_and_export_eligibility() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    let app = AppService::new(AdapterConfig {
        jxl_library: Some(temp.path().join("missing-jxl.dll")),
        vips_library: Some(temp.path().join("missing-vips.dll")),
        ..Default::default()
    });
    let service = PreviewService::new(
        app,
        PreviewConfig {
            directory: cache.clone(),
            capacity_bytes: 1024 * 1024,
        },
    )
    .unwrap();
    let mut request = PreviewRequest {
        source: root.join("out/m4/camera/sigma-sd-quattro.dng"),
        workflow: load_workflow(&root.join("examples/dng-jxl.json")).unwrap(),
        scheduler: SchedulerConfig::default(),
        branch: "raw".into(),
        maximum_edge: 96,
    };
    let output = root.join("out/m4/camera-result/sigma-sd-quattro_jxl.dng");
    let cancel = CancellationToken::default();
    for (edge, jpeg, dimensions) in [
        (96, "160×120", (96, 72)),
        (512, "640×480", (512, 384)),
        (1024, "5424×3616", (1024, 683)),
    ] {
        request.maximum_edge = edge;
        let original = service.render_interactive(&request, &cancel).unwrap();
        assert!(!original.cache_hit);
        assert_eq!(original.backend_id, "dng-embedded-jpeg");
        assert!(original.backend_version.ends_with(jpeg));
        assert_eq!((original.width, original.height), dimensions);
        assert_eq!(
            (
                original.source_info.width,
                original.source_info.height,
                original.source_info.bits_per_channel
            ),
            (5888, 3776, 12)
        );
        let hot = service.render_interactive(&request, &cancel).unwrap();
        assert!(hot.cache_hit && Arc::ptr_eq(&original.rgba, &hot.rgba));
        let copy = service
            .render_interactive(
                &PreviewRequest {
                    source: output.clone(),
                    ..request.clone()
                },
                &cancel,
            )
            .unwrap();
        assert_ne!(original.key, copy.key);
        assert_eq!(original.rgba.as_ref(), copy.rgba.as_ref());
        eprintln!(
            "edge {edge}: {jpeg}, {dimensions:?}, source {} ms, output {} ms, hit {} ms",
            original.elapsed_ms, copy.elapsed_ms, hot.elapsed_ms
        );
    }
    request.scheduler.memory_budget_mb = 64;
    let smaller = service.render_interactive(&request, &cancel).unwrap();
    assert!(!smaller.cache_hit);
    assert_eq!((smaller.width, smaller.height), (640, 480));
    service.refresh_interactive();
    assert!(
        !service
            .render_interactive(&request, &cancel)
            .unwrap()
            .cache_hit
    );
    for scheduler in [
        SchedulerConfig {
            memory_budget_mb: 32,
            ..Default::default()
        },
        SchedulerConfig {
            max_pixels: 1000,
            ..Default::default()
        },
        SchedulerConfig {
            max_input_bytes: 1024,
            ..Default::default()
        },
    ] {
        let limited = PreviewRequest {
            scheduler,
            ..request.clone()
        };
        assert_eq!(
            service
                .render_interactive(&limited, &cancel)
                .unwrap_err()
                .kind(),
            ErrorKind::BudgetExceeded
        );
    }
    assert_eq!(
        service.render(&request, &cancel).unwrap_err().kind(),
        ErrorKind::UnsupportedFormat
    );
    let stopped = CancellationToken::default();
    stopped.cancel();
    assert_eq!(
        service
            .render_interactive(&request, &stopped)
            .unwrap_err()
            .kind(),
        ErrorKind::Cancelled
    );
    if let NodeKind::Export { export } = &mut request.workflow.nodes[1].kind {
        export.metadata = MetadataPolicy::Strip;
    }
    assert_eq!(
        service
            .render_interactive(&request, &cancel)
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedPolicy
    );
    assert_eq!(
        fs::read_dir(cache).unwrap().count(),
        1,
        "only the cache lease"
    );
}
