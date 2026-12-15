//! Smoke-test the public desktop/CLI service, including the preview readback path.
use imag2_app::*;
use std::{fs, path::Path};

fn request(path: &Path, loader: &str, options: &[(&str, &str)], saver: &str) -> PreviewRequest {
    let mut workflow = load_workflow(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/vips-svg-gif.json"),
    )
    .unwrap();
    workflow.nodes[1].kind = NodeKind::Operation {
        operation: Operation::Vips {
            name: loader.into(),
            args: options.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
        },
    };
    let NodeKind::Export { export } = &mut workflow.nodes[2].kind else {
        unreachable!()
    };
    export.encoder = EncoderConfig::Vips {
        name: saver.into(),
        args: Default::default(),
    };
    PreviewRequest {
        source: path.into(),
        workflow,
        branch: "gif".into(),
        maximum_edge: 128,
        scheduler: SchedulerConfig::default(),
    }
}

#[test]
#[ignore = "requires bundled libvips"]
fn native_preview_and_atomic_export() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let svg = root.join("图 片.svg");
    let raw = root.join("样本.raw");
    let png = root.join("RGB16.png");
    fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="24pt" height="12pt"><rect width="100%" height="100%" fill="red"/></svg>"#).unwrap();
    fs::write(&raw, [255, 0, 0, 0, 255, 0]).unwrap();
    image::ImageBuffer::from_pixel(5, 4, image::Rgb([65535u16, 0, 0]))
        .save(&png)
        .unwrap();
    assert_eq!(
        import_paths(&[root.into()], false, 5).unwrap().files.len(),
        3
    );
    let app = AppService::new(AdapterConfig::default());
    let preview = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: root.join("cache"),
            capacity_bytes: 1 << 20,
        },
    )
    .unwrap();
    let token = CancellationToken::default();
    for (req, dims) in [
        (
            request(&svg, "svgload", &[("dpi", "144")], "gifsave"),
            (48, 24),
        ),
        (
            request(
                &raw,
                "rawload",
                &[("width", "2"), ("height", "1"), ("bands", "3")],
                "pngsave",
            ),
            (2, 1),
        ),
        (request(&png, "pngload", &[], "pngsave"), (5, 4)),
    ] {
        let quick = preview.render_interactive(&req, &token).unwrap();
        let exact = preview.render(&req, &token).unwrap();
        for image in [&quick, &exact] {
            assert_eq!((image.width, image.height), dims);
            assert_eq!(&image.rgba[..4], &[255, 0, 0, 255]);
        }
        assert!(preview.render(&req, &token).unwrap().cache_hit);
    }
    let mut req = request(&svg, "svgload", &[("dpi", "144")], "vipssave");
    req.scheduler.max_pixels = 100;
    assert!(preview.render_interactive(&req, &token).is_err());
    let batch = BatchRequest {
        workflow: req.workflow,
        inputs: vec![svg],
        output_dir: root.join("outputs"),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    };
    let report = app.run(&batch, &token, |_| {}).unwrap();
    assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
    let old = fs::read(&report.jobs[0].output).unwrap();
    assert_eq!(
        app.run(&batch, &token, |_| {}).unwrap_err().kind(),
        ErrorKind::OutputConflict
    );
    assert_eq!(fs::read(&report.jobs[0].output).unwrap(), old);
}

#[test]
#[ignore = "requires the Windows x64 All runtime"]
fn all_bundle_outputs_preview_and_reimport() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("输入.png");
    let rgb = image::RgbImage::from_fn(513, 307, |x, y| {
        image::Rgb([x as u8, y as u8, (x ^ y) as u8])
    });
    rgb.save(&source).unwrap();
    let app = AppService::new(AdapterConfig::default());
    let previews = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: root.join("cache"),
            capacity_bytes: 1 << 20,
        },
    )
    .unwrap();
    let cancel = CancellationToken::default();
    for saver in [
        "jp2ksave",
        "jxlsave",
        "qoisave",
        "ppmsave",
        "pgmsave",
        "pbmsave",
        "pfmsave",
        "radsave",
        "fitssave",
        "niftisave",
    ] {
        let mut req = request(&source, "pngload", &[], saver);
        let NodeKind::Export { export } = &mut req.workflow.nodes[2].kind else {
            unreachable!()
        };
        let EncoderConfig::Vips { args, .. } = &mut export.encoder else {
            unreachable!()
        };
        if matches!(saver, "jp2ksave" | "jxlsave") {
            args.insert("lossless".into(), "true".into());
        }
        if saver == "pgmsave" {
            args.insert("ascii".into(), "true".into());
        }
        let exact = previews
            .render(&req, &cancel)
            .unwrap_or_else(|e| panic!("{saver}: {e}"));
        assert_eq!((exact.width, exact.height), (128, 77), "{saver}");
        let mut batch = BatchRequest {
            workflow: req.workflow,
            inputs: vec![source.clone()],
            output_dir: root.join("输出"),
            collision: CollisionPolicy::Error,
            scheduler: SchedulerConfig::default(),
        };
        let report = app.run(&batch, &cancel, |_| {}).unwrap();
        assert_eq!(report.summary.succeeded, 1, "{saver} {:?}", report.jobs);
        let path = &report.jobs[0].output;
        assert_eq!(
            path.extension().unwrap(),
            vips::find(saver).unwrap().extension.as_str()
        );
        assert_eq!(
            import_paths(std::slice::from_ref(path), false, 1)
                .unwrap()
                .files
                .len(),
            1
        );
        if matches!(
            saver,
            "qoisave" | "jp2ksave" | "jxlsave" | "ppmsave" | "niftisave"
        ) {
            batch.workflow = request(path, vips::readback(saver).unwrap(), &[], "pngsave").workflow;
            batch.inputs = vec![path.clone()];
            batch.output_dir = root.join(saver);
            let round_trip = app.run(&batch, &cancel, |_| {}).unwrap();
            assert_eq!(round_trip.summary.succeeded, 1, "{:?}", round_trip.jobs);
            let actual = image::open(&round_trip.jobs[0].output).unwrap().into_rgb8();
            assert!(actual == rgb, "{saver} lossless RGB mismatch");
        }
    }
}
