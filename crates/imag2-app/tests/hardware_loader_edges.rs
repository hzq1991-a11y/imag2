//! Loader selection, geometry prediction and original-raster admission regressions.
use imag2_app::*;
use std::path::Path;

fn op(name: &str, args: &[(&str, &str)]) -> Operation {
    Operation::Vips {
        name: name.into(),
        args: args
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect(),
    }
}
fn graph(backend: BackendPreference, ops: Vec<Operation>) -> Workflow {
    let mut nodes = vec![Node {
        id: "source".into(),
        inputs: vec![],
        kind: NodeKind::Source,
    }];
    let mut previous = "source".to_owned();
    for (i, operation) in ops.into_iter().enumerate() {
        let id = format!("op{i}");
        nodes.push(Node {
            id: id.clone(),
            inputs: vec![previous],
            kind: NodeKind::Operation { operation },
        });
        previous = id;
    }
    nodes.push(Node {
        id: "output".into(),
        inputs: vec![previous],
        kind: NodeKind::Export {
            export: ExportSpec {
                encoder: EncoderConfig::Heic {
                    quality: 90,
                    bit_depth: 8,
                    chroma: Chroma::Cs420,
                    speed: Speed::Balanced,
                    quantization: Quantization::Standard,
                },
                backend,
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::Unmanaged,
                naming: "{stem}_{branch}.{ext}".into(),
            },
        },
    });
    Workflow {
        schema_version: SCHEMA_VERSION,
        name: "loader edge".into(),
        nodes,
    }
}
fn request(source: &Path, output: &Path, workflow: Workflow) -> BatchRequest {
    BatchRequest {
        workflow,
        inputs: vec![source.into()],
        output_dir: output.into(),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    }
}
fn multipage_tiff(path: &Path) {
    // Two equal-sized RGB pages, red then green, with ordinary classic TIFF IFDs.
    let width = 256u32;
    let bytes = width * width * 3;
    let ifd_size = 2 + 10 * 12 + 4;
    let first_pixels = 8 + 2 * ifd_size + 12;
    let mut data = b"II\x2a\0\x08\0\0\0".to_vec();
    for page in 0..2u32 {
        data.extend_from_slice(&10u16.to_le_bytes());
        for (tag, ty, count, value) in [
            (256u16, 4u16, 1u32, width),
            (257, 4, 1, width),
            (258, 3, 3, 8 + 2 * ifd_size + page * 6),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, first_pixels + page * bytes),
            (277, 3, 1, 3),
            (278, 4, 1, width),
            (279, 4, 1, bytes),
            (284, 3, 1, 1),
        ] {
            data.extend_from_slice(&tag.to_le_bytes());
            data.extend_from_slice(&ty.to_le_bytes());
            data.extend_from_slice(&count.to_le_bytes());
            data.extend_from_slice(&value.to_le_bytes());
        }
        data.extend_from_slice(&(if page == 0 { 8 + ifd_size } else { 0 }).to_le_bytes());
    }
    for _ in 0..6 {
        data.extend_from_slice(&8u16.to_le_bytes());
    }
    for color in [[240u8, 10, 10], [10, 240, 10]] {
        for _ in 0..width * width {
            data.extend_from_slice(&color);
        }
    }
    std::fs::write(path, data).unwrap();
}

#[test]
#[ignore = "requires native NVIDIA/Intel HEVC and libvips/libheif"]
fn selected_tiff_page_and_deterministic_native_geometry_export() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("rgb.png");
    image::RgbImage::from_fn(512, 512, |x, y| image::Rgb([x as u8, y as u8, 90]))
        .save(&png)
        .unwrap();
    let tiff = dir.path().join("pages.tif");
    multipage_tiff(&tiff);
    let app = AppService::new(AdapterConfig::default());
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let cancel = CancellationToken::default();
    for backend in [BackendPreference::Nvidia, BackendPreference::Intel] {
        for (label, source, operations) in [
            (
                "geometry",
                &png,
                vec![
                    op("subsample", &[("xfac", "2"), ("yfac", "2")]),
                    op("bandfold", &[("factor", "2")]),
                    op("bandunfold", &[("factor", "2")]),
                ],
            ),
            (
                "page",
                &tiff,
                vec![op("tiffload", &[("page", "1"), ("n", "1")])],
            ),
        ] {
            let workflow = graph(backend, operations);
            let req = request(
                source,
                &dir.path().join(format!("{backend:?}-{label}")),
                workflow.clone(),
            );
            let plan = app.plan(&req).unwrap();
            assert!(plan.jobs[0].preflight_error.is_none(), "{plan:#?}");
            let report = app.execute_plan(plan, &cancel, |_| {});
            assert_eq!(report.summary.succeeded, 1, "{report:#?}");
            let view = PreviewRequest {
                source: source.clone(),
                workflow,
                branch: "output".into(),
                maximum_edge: 256,
                scheduler: SchedulerConfig::default(),
            };
            for pixels in [
                previews.render_interactive(&view, &cancel).unwrap(),
                previews.render(&view, &cancel).unwrap(),
            ] {
                assert_eq!((pixels.width, pixels.height), (256, 256));
                if label == "page" {
                    assert!(pixels.rgba[1] > 220 && pixels.rgba[0] < 30);
                }
            }
        }
        let req = request(
            &tiff,
            &dir.path().join(format!("stack-{backend:?}")),
            graph(backend, vec![op("tiffload", &[("n", "-1")])]),
        );
        let result = app.run(&req, &cancel, |_| {}).unwrap();
        assert_eq!(
            result.summary.succeeded, 0,
            "stacked pages must not be relabelled as one selected page"
        );
        let req = request(
            &png,
            &dir.path().join(format!("unknown-{backend:?}")),
            graph(backend, vec![op("bandunfold", &[])]),
        );
        let plan = app.plan(&req).unwrap();
        assert_eq!(
            plan.jobs[0].preflight_error.as_ref().unwrap().code,
            ErrorKind::UnsupportedFormat
        );
        assert!(!req.output_dir.exists());
    }
}

#[test]
#[ignore = "requires native NVIDIA/Intel HEVC and libvips"]
fn scaled_webp_still_charges_original_source_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("rgb.webp");
    image::RgbImage::from_pixel(1024, 1024, image::Rgb([20, 100, 180]))
        .save(&source)
        .unwrap();
    let app = AppService::new(AdapterConfig::default());
    for backend in [BackendPreference::Nvidia, BackendPreference::Intel] {
        let mut req = request(
            &source,
            &dir.path().join(format!("{backend:?}")),
            graph(backend, vec![op("webpload", &[("scale", "0.5")])]),
        );
        let plan = app.plan(&req).unwrap();
        assert!(plan.jobs[0].preflight_error.is_none(), "{plan:#?}");
        assert_eq!(
            (
                plan.jobs[0].image_info.as_ref().unwrap().width,
                plan.jobs[0].image_info.as_ref().unwrap().height
            ),
            (512, 512)
        );
        assert!(plan.jobs[0].estimated_memory_bytes >= 1024 * 1024 * 32);
        let result = app.execute_plan(plan, &CancellationToken::default(), |_| {});
        assert_eq!(result.summary.succeeded, 1, "{result:#?}");
        let verification = result.jobs[0].verification.as_ref().unwrap();
        assert_eq!(
            (verification.width, verification.height),
            (Some(512), Some(512))
        );
        req.output_dir = dir.path().join(format!("limited-{backend:?}"));
        req.scheduler.max_pixels = 300_000;
        let plan = app.plan(&req).unwrap();
        assert_eq!(
            plan.jobs[0].preflight_error.as_ref().unwrap().code,
            ErrorKind::BudgetExceeded
        );
    }
}
