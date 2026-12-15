//! Exercise the source-preview, explicit 16-bit and ordinary DNG graphs.
use imag2_app::*;
use std::{fs, path::Path};

#[test]
#[ignore = "requires the local vivo CFA sample and libvips All with LibRaw"]
fn mirrored_dng_is_oriented_once_before_edits_and_in_both_tiff_previews() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let temp = tempfile::tempdir().unwrap();
    let original = root.join("IMG_20250412_122548.dng");
    let mut bytes = fs::read(&original).unwrap();
    let doc = imag2_adapters::dng::inspect_dng(&original).unwrap();
    assert_eq!(doc.byte_order, "little_endian");
    let tag = doc.ifds[0].tags.iter().find(|t| t.id == 274).unwrap();
    let offset = tag.value_offset as usize;
    assert_eq!(&bytes[offset..offset + 2], &[1, 0]);
    bytes[offset] = 5; // main-diagonal transpose
    let mirrored = temp.path().join("转置.DNG");
    fs::write(&mirrored, &bytes).unwrap();
    let service = PreviewService::new(
        AppService::new(AdapterConfig::default()),
        PreviewConfig {
            directory: temp.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let cancel = CancellationToken::default();
    let mut request = PreviewRequest {
        source: original.clone(),
        workflow: load_workflow(&root.join("examples/dng-jxl.json")).unwrap(),
        branch: "raw".into(),
        maximum_edge: 256,
        scheduler: SchedulerConfig {
            memory_budget_mb: 2048,
            ..Default::default()
        },
    };
    for tiff in [false, true] {
        if tiff {
            request.workflow = load_workflow(&root.join("examples/dng-srgb16-tiff.json")).unwrap();
            request.branch = "srgb16".into();
        }
        request.source = original.clone();
        let base = service.render_interactive(&request, &cancel).unwrap();
        request.source = mirrored.clone();
        let view = service.render_interactive(&request, &cancel).unwrap();
        assert_eq!((view.width, view.height), (192, 256));
        let mut diff = 0u64;
        for y in 0..192 {
            for x in 0..256 {
                for c in 0..3 {
                    diff += u64::from(
                        base.rgba[4 * (256 * y + x) + c].abs_diff(view.rgba[4 * (192 * x + y) + c]),
                    );
                }
            }
        }
        assert!(diff < 3 * 192 * 256 * 2, "transpose error sum {diff}");
        if tiff {
            let exact = service.render(&request, &cancel).unwrap();
            assert_eq!((exact.width, exact.height), (192, 256));
            assert_eq!(
                (exact.source_info.width, exact.source_info.height),
                (3072, 4096)
            );
            let delta: u64 = exact
                .rgba
                .iter()
                .zip(view.rgba.iter())
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum();
            assert!(delta < 3 * 192 * 256 * 2, "TIFF preview error sum {delta}");
            assert!(service.render(&request, &cancel).unwrap().cache_hit);
        }
    }
    // LibRaw unpacks the entire Bayer plane even for half-size output.
    let mut half = request.clone();
    let NodeKind::Operation {
        operation: Operation::Vips { args, .. },
    } = &mut half.workflow.nodes[1].kind
    else {
        panic!()
    };
    args.insert("half-size".into(), "true".into());
    half.scheduler.max_pixels = 4_000_000;
    assert_eq!(
        service
            .render_interactive(&half, &cancel)
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    half.scheduler.max_pixels = 100_000_000;
    half.scheduler.memory_budget_mb = 256;
    assert_eq!(
        service
            .render_interactive(&half, &cancel)
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    // This crop is legal only in portrait geometry, after orientation.
    request.workflow = load_workflow(&root.join("examples/srgb-png.json")).unwrap();
    request.branch = "srgb".into();
    request.workflow.nodes[1].inputs = vec!["crop".into()];
    request.workflow.nodes.insert(
        1,
        Node {
            id: "crop".into(),
            inputs: vec!["source".into()],
            kind: NodeKind::Operation {
                operation: Operation::Crop {
                    x: 20,
                    y: 3500,
                    width: 128,
                    height: 80,
                },
            },
        },
    );
    let crop = service.render_interactive(&request, &cancel).unwrap();
    assert_eq!((crop.width, crop.height), (128, 80));
    bytes[offset] = 9;
    request.source = temp.path().join("invalid.dng");
    fs::write(&request.source, &bytes).unwrap();
    let error = service.render_interactive(&request, &cancel).unwrap_err();
    assert!(error.to_string().contains("orientation"), "{error}");
}

#[test]
#[ignore = "requires the local vivo CFA sample and libvips All with LibRaw"]
fn dng_srgb16_example_embeds_icc_without_changing_samples_or_depth() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = root.join("IMG_20250412_122548.dng");
    let workflow = load_workflow(&root.join("examples/dng-srgb16-tiff.json")).unwrap();
    let service = AppService::new(AdapterConfig::default());
    let temp = tempfile::tempdir().unwrap();
    let export = |color: ColorPolicy, name: &str| {
        let mut workflow = workflow.clone();
        for node in &mut workflow.nodes {
            if let NodeKind::Export { export } = &mut node.kind {
                export.color = color;
            }
        }
        let report = service
            .run(
                &BatchRequest {
                    workflow,
                    inputs: vec![source.clone()],
                    output_dir: temp.path().join(name),
                    collision: CollisionPolicy::Error,
                    scheduler: SchedulerConfig::default(),
                },
                &CancellationToken::default(),
                |_| {},
            )
            .unwrap();
        assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
        let output = report.jobs[0].output.clone();
        let mut decoder = image::codecs::tiff::TiffDecoder::new(std::io::BufReader::new(
            fs::File::open(&output).unwrap(),
        ))
        .unwrap();
        let profile = image::ImageDecoder::icc_profile(&mut decoder).unwrap();
        let pixels = image::DynamicImage::from_decoder(decoder).unwrap();
        (profile, pixels)
    };
    let (tagged_profile, tagged) = export(ColorPolicy::TagSrgb, "tagged");
    let (untagged_profile, untagged) = export(ColorPolicy::Unmanaged, "untagged");
    let expected = include_bytes!("../../imag2-adapters/src/srgb.icc");
    assert_eq!(tagged_profile.as_deref(), Some(expected.as_slice()));
    assert_eq!(untagged_profile, None);
    assert_eq!(tagged.color(), image::ColorType::Rgb16);
    assert_eq!(untagged.color(), image::ColorType::Rgb16);
    assert_eq!((tagged.width(), tagged.height()), (4096, 3072));
    assert_eq!(tagged.to_rgb16().as_raw(), untagged.to_rgb16().as_raw());
}
