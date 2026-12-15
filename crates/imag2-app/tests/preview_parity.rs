//! Same source and display size, cold display vs verified export and both caches.
use imag2_app::*;
use std::path::Path;

#[test]
#[ignore = "requires libvips All and native NVIDIA and Intel AV1"]
fn display_vs_verified_export() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("display.png");
    image::RgbImage::from_fn(1024, 640, |x, y| {
        let bar = if (x / 64 + y / 64) % 2 == 0 { 60 } else { 0 };
        image::Rgb([
            (x * 190 / 1024) as u8 + bar,
            (y * 250 / 640) as u8,
            ((x + y) / 8) as u8,
        ])
    })
    .save(&source)
    .unwrap();
    let service = PreviewService::new(
        AppService::new(AdapterConfig::default()),
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let cancel = CancellationToken::default();
    for name in ["srgb-png", "vips-photo-srgb", "nvidia-avif", "intel-avif"] {
        let workflow = load_workflow(&examples.join(format!("{name}.json"))).unwrap();
        let request = PreviewRequest {
            source: source.clone(),
            branch: workflow.nodes.last().unwrap().id.clone(),
            workflow,
            maximum_edge: 384,
            scheduler: SchedulerConfig::default(),
        };
        let fast = service.render_interactive(&request, &cancel).unwrap();
        let exact = service.render(&request, &cancel).unwrap();
        assert!(!fast.cache_hit && !exact.cache_hit);
        let fast_hit = service.render_interactive(&request, &cancel).unwrap();
        let exact_hit = service.render(&request, &cancel).unwrap();
        assert!(fast_hit.cache_hit && exact_hit.cache_hit);
        assert!(fast_hit.rgba == fast.rgba && exact_hit.rgba == exact.rgba);
        assert_eq!((fast.width, fast.height), (384, 240));
        assert_eq!((exact.width, exact.height), (384, 240));
        let mut sum = 0u64;
        let mut max = 0;
        for (a, b) in fast
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(exact.rgba.as_chunks::<4>().0)
        {
            assert_eq!((a[3], b[3]), (255, 255));
            for c in 0..3 {
                let diff = a[c].abs_diff(b[c]);
                max = max.max(diff);
                sum += u64::from(diff);
            }
        }
        let mae = sum as f64 / (384. * 240. * 3.);
        eprintln!(
            "{name} RGB MAE {mae:.4} max {max} cold {}/{} ms warm {}/{} ms",
            fast.elapsed_ms, exact.elapsed_ms, fast_hit.elapsed_ms, exact_hit.elapsed_ms
        );
        if name.ends_with("avif") {
            assert!(mae < 3.0 && max < 50, "{name}: {mae}, {max}");
        } else {
            assert_eq!(max, 0, "{name}");
        }
    }
}
