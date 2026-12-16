use imag2_app::*;
use std::{fs, path::Path};

fn preset(name: &str) -> Workflow {
    load_workflow(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name),
    )
    .unwrap()
}
fn request(path: &Path, output: &Path, name: &str) -> BatchRequest {
    BatchRequest {
        workflow: preset(name),
        inputs: vec![path.to_owned()],
        output_dir: output.to_owned(),
        collision: CollisionPolicy::Error,
        scheduler: SchedulerConfig::default(),
    }
}
fn export(w: &mut Workflow) -> &mut ExportSpec {
    let NodeKind::Export { export } = &mut w.nodes[1].kind else {
        unreachable!()
    };
    export
}
#[test]
fn avif_policy_errors_do_not_need_a_device_or_create_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("input.png");
    image::RgbImage::new(256, 256).save(&source).unwrap();
    let app = AppService::new(AdapterConfig {
        vips_library: Some(dir.path().join("missing.dll")),
        ..Default::default()
    });
    assert!(
        app.components()
            .iter()
            .any(|s| s.id == "nvidia-avif" && !s.available && s.detail.contains("not probed"))
    );
    let base = request(&source, &dir.path().join("output"), "nvidia-avif.json");
    for (case, code) in [
        (0, ErrorKind::BackendUnavailable),
        (1, ErrorKind::BackendUnavailable),
        (2, ErrorKind::BackendUnavailable),
        (3, ErrorKind::UnsupportedFormat),
        (4, ErrorKind::BackendUnavailable),
    ] {
        let mut req = base.clone();
        let spec = export(&mut req.workflow);
        spec.backend = BackendPreference::Auto;
        let EncoderConfig::Avif {
            bit_depth, chroma, ..
        } = &mut spec.encoder
        else {
            unreachable!()
        };
        match case {
            0 => spec.color = ColorPolicy::PreserveIcc,
            1 => spec.metadata = MetadataPolicy::Preserve,
            2 => *bit_depth = 10,
            3 => *chroma = Chroma::Cs444,
            _ => {}
        }
        let plan = app.plan(&req).unwrap();
        assert_eq!(plan.jobs[0].preflight_error.as_ref().unwrap().code, code);
    }
    assert!(!base.output_dir.exists());
}

#[test]
fn iq_rejects_unsupported_transports_before_loading_libraries() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("input.png");
    image::RgbImage::new(256, 256).save(&source).unwrap();
    let app = AppService::new(AdapterConfig {
        vips_library: Some(dir.path().join("missing.dll")),
        ..Default::default()
    });
    let mut req = request(&source, &dir.path().join("out"), "nvidia-avif-iq-plus.json");
    for backend in [
        BackendPreference::Intel,
        BackendPreference::Nvidia,
        BackendPreference::Auto,
    ] {
        let unsupported = !cfg!(all(
            target_os = "windows",
            target_arch = "x86_64",
            target_env = "msvc"
        )) || (backend != BackendPreference::Intel
            && std::env::var_os("IMAG2_FFMPEG").is_some());
        for mode in [Quantization::IqPlus, Quantization::Iq] {
            let spec = export(&mut req.workflow);
            spec.backend = backend;
            let EncoderConfig::Avif { quantization, .. } = &mut spec.encoder else {
                unreachable!()
            };
            *quantization = mode;
            let plan = app.plan(&req).unwrap();
            assert_eq!(
                plan.jobs[0].preflight_error.as_ref().unwrap().code,
                if unsupported {
                    ErrorKind::UnsupportedPolicy
                } else {
                    ErrorKind::BackendUnavailable
                }
            );
        }
    }
    assert!(!req.output_dir.exists());
}

#[test]
#[ignore = "requires native NVENC/NVDEC, CUDA JIT and libheif"]
fn iq_preview_budget_and_device_transcode() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("input.png");
    image::RgbImage::from_fn(514, 322, |x, y| {
        image::Rgb(
            [if x < 256 {
                120
            } else {
                (x * 53 + y * 127) as u8
            }; 3],
        )
    })
    .save(&source)
    .unwrap();
    let app = AppService::new(AdapterConfig::default());
    let token = CancellationToken::default();
    let mut req = request(
        &source,
        &dir.path().join("encoded"),
        "nvidia-avif-iq-plus.json",
    );
    let report = app.run(&req, &token, |_| {}).unwrap();
    assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
    let intermediate = report.jobs[0].output.clone();
    req.inputs = vec![intermediate.clone()];
    let service = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let mut budgets = Vec::new();
    for (mode, label) in [
        (Quantization::Standard, ""),
        (Quantization::Iq, "IQ spatial"),
        (Quantization::IqPlus, "IQ+ 64x64"),
    ] {
        let spec = export(&mut req.workflow);
        spec.backend = BackendPreference::Auto;
        let EncoderConfig::Avif { quantization, .. } = &mut spec.encoder else {
            unreachable!()
        };
        *quantization = mode;
        req.output_dir = dir.path().join(format!("direct-{mode:?}"));
        budgets.push(app.plan(&req).unwrap().jobs[0].estimated_memory_bytes);
        let report = app.run(&req, &token, |_| {}).unwrap();
        assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
        let method = &report.jobs[0].verification.as_ref().unwrap().method;
        assert!(
            method.contains("direct P010") && method.contains(label),
            "{method}"
        );
        assert_eq!(method.contains("IQ"), mode != Quantization::Standard);
        let preview = PreviewRequest {
            source: intermediate.clone(),
            workflow: req.workflow.clone(),
            branch: "gpu".into(),
            maximum_edge: 256,
            scheduler: req.scheduler.clone(),
        };
        assert!(!service.render(&preview, &token).unwrap().cache_hit);
        assert!(service.render(&preview, &token).unwrap().cache_hit);
    }
    assert_eq!(budgets[0], budgets[1]);
    assert_eq!(budgets[2] - budgets[0], 65 * 41 * 8 + 9 * 6 * 5);
}

#[test]
#[ignore = "requires libvips/heifload and AV1 NVENC/NVDEC on GPU 0"]
fn nvidia_real_avif_roundtrip_preview_and_failure_isolation() {
    roundtrip("nvidia-avif.json", 8);
}

#[test]
#[ignore = "requires 10-bit NVENC, NVDEC and libheif"]
fn nvidia_10bit_roundtrip_preview_and_failure_isolation() {
    roundtrip("nvidia-avif-10.json", 10);
}

#[test]
#[ignore = "requires AV1 NVDEC and libvips"]
fn pillow_full_range_bt601_decode_matches_color_patches() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("pillow.avif");
    let bytes = include_bytes!("../../imag2-adapters/src/hardware/pillow.avif");
    fs::write(&source, bytes).unwrap();
    let mut bad = bytes.to_vec();
    let nclx = bad.windows(4).position(|v| v == b"nclx").unwrap();
    bad[nclx + 10] = 0;
    let mismatch = dir.path().join("mismatch.avif");
    fs::write(&mismatch, bad).unwrap();
    let app = AppService::new(AdapterConfig::default());
    let mut req = request(&source, &dir.path().join("decoded"), "nvidia-decode.json");
    req.inputs.push(mismatch);
    let result = app
        .run(&req, &CancellationToken::default(), |_| {})
        .unwrap();
    assert_eq!(result.summary.succeeded, 1, "{:?}", result.jobs);
    let output = &result.jobs[0];
    assert!(
        output
            .verification
            .as_ref()
            .unwrap()
            .method
            .contains("NVDEC")
    );
    let actual = image::open(&output.output).unwrap().into_rgb8();
    for (x, expected) in [(64, [255, 0, 0]), (192, [0, 0, 255])] {
        let pixel = actual.get_pixel(x, 128).0;
        assert!(
            pixel
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 4),
            "{pixel:?}"
        );
    }
    let failed = &result.jobs[1];
    assert_eq!(
        failed.error.as_ref().unwrap().code,
        ErrorKind::UnsupportedFormat
    );
    assert!(!failed.output.exists());
    assert_eq!(&fs::read(source).unwrap(), bytes);
}

#[test]
#[ignore = "requires HEVC NVENC/NVDEC and the isolated HEIC verifier"]
fn nvidia_heic_roundtrip_both_depths() {
    roundtrip("nvidia-heic.json", 8);
    roundtrip("nvidia-heic-10.json", 10);
}

#[test]
#[ignore = "requires HEVC NVDEC, libvips and the isolated HEIC verifier"]
fn thirdparty_rotation_reaches_the_output_and_the_preview_once() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("rotated.heic");
    fs::write(
        &source,
        include_bytes!("../../imag2-adapters/src/hardware/rotated-256x192.heic"),
    )
    .unwrap();
    let app = AppService::new(AdapterConfig::default());
    let token = CancellationToken::default();
    let mut batch = request(&source, &dir.path().join("decoded"), "nvidia-decode.json");
    export(&mut batch.workflow).backend = BackendPreference::Auto;
    let report = app.run(&batch, &token, |_| {}).unwrap();
    let job = &report.jobs[0];
    assert_eq!(report.summary.succeeded, 1, "{job:?}");
    assert!(
        job.verification.as_ref().unwrap().method.contains("NVDEC"),
        "{:?}",
        job.verification
    );
    // 256x192 coded with irot 1 and imir 1: one 90 degree turn and one mirror.
    let decoded = image::open(&job.output).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (192, 256));
    let service = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    let preview = PreviewRequest {
        source: source.clone(),
        workflow: batch.workflow.clone(),
        branch: "png".into(),
        maximum_edge: 256,
        scheduler: batch.scheduler.clone(),
    };
    let fast = service.render_interactive(&preview, &token).unwrap();
    assert_eq!((fast.width, fast.height), (192, 256));
    let exact = service.render(&preview, &token).unwrap();
    assert_eq!((exact.width, exact.height), (192, 256));
    assert_eq!(fast.source_info.width, 192);
    assert_eq!(fast.source_info.height, 256);
}

#[test]
#[ignore = "requires AV1 and HEVC NVENC/NVDEC and both verifiers"]
fn hardware_transcodes_select_source_decoder_and_target_encoder() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let mut source = dir.path().join("input.HEIF");
    fs::write(
        &source,
        include_bytes!("../../imag2-adapters/src/hardware/red-blue-10.heic"),
    )
    .unwrap();
    let bridge = std::env::var_os("IMAG2_FFMPEG").is_some()
        || !cfg!(all(
            target_os = "windows",
            target_arch = "x86_64",
            target_env = "msvc"
        ));
    for (preset, backend, decoder, encoder) in [
        (
            "nvidia-avif.json",
            "nvidia-avif",
            if bridge {
                "hevc_cuvid"
            } else {
                "NVDEC SDK HEVC"
            },
            if bridge { "av1_nvenc" } else { "NVENC SDK AV1" },
        ),
        (
            "nvidia-heic-10.json",
            "nvidia-heic",
            if bridge { "av1_cuvid" } else { "NVDEC SDK AV1" },
            if bridge {
                "hevc_nvenc"
            } else {
                "NVENC SDK HEVC"
            },
        ),
    ] {
        let mut req = request(&source, &dir.path().join(backend), preset);
        export(&mut req.workflow).backend = BackendPreference::Auto;
        let result = app
            .run(&req, &CancellationToken::default(), |_| {})
            .unwrap();
        let job = &result.jobs[0];
        assert_eq!(result.summary.succeeded, 1, "{job:?}");
        assert_eq!(job.backend.as_deref(), Some(backend));
        let method = &job.verification.as_ref().unwrap().method;
        assert!(
            method.contains(decoder) && method.contains(encoder),
            "{method}"
        );
        assert!(method.contains("from RGB8"), "depth change: {method}");
        source = job.output.clone();
    }
}

#[test]
#[ignore = "requires Intel and NVIDIA AV1/HEVC and both independent verifiers"]
fn direct_same_depth_transcodes_and_aligned_crop() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let token = CancellationToken::default();
    let source = dir.path().join("bands.png");
    image::RgbImage::from_fn(520, 320, |x, _| {
        image::Rgb(if x < 260 { [255, 0, 0] } else { [0, 0, 255] })
    })
    .save(&source)
    .unwrap();
    for (preset, target, decode, plane) in [
        (
            "nvidia-avif.json",
            "nvidia-heic.json",
            "nvidia-decode.json",
            "NV12",
        ),
        (
            "intel-heic-10.json",
            "intel-avif-10.json",
            "intel-decode.json",
            "P010",
        ),
    ] {
        let root = dir.path().join(plane);
        let run = |req: &BatchRequest| {
            let report = app.run(req, &token, |_| {}).unwrap();
            assert_eq!(report.summary.succeeded, 1, "{:?}", report.jobs);
            report.jobs.into_iter().next().unwrap()
        };
        let encoded = run(&request(&source, &root.join("source"), preset));
        let original = fs::read(&encoded.output).unwrap();
        let bridge = plane == "NV12" && std::env::var_os("IMAG2_FFMPEG").is_some();
        for (name, x) in [("aligned", 260), ("odd", 259)] {
            let mut req = request(&encoded.output, &root.join(name), target);
            req.workflow.nodes[1].inputs = vec!["crop".into()];
            req.workflow.nodes.push(Node {
                id: "crop".into(),
                inputs: vec!["source".into()],
                kind: NodeKind::Operation {
                    operation: Operation::Crop {
                        x,
                        y: 2,
                        width: 256,
                        height: 256,
                    },
                },
            });
            let result = run(&req);
            let method = result.verification.unwrap().method;
            if name == "aligned" && !bridge {
                assert!(
                    method.contains(&format!("direct {plane} aligned crop")),
                    "{method}"
                );
                let device = if plane == "NV12" { "CUDA" } else { "D3D11" };
                assert!(
                    method.contains(&format!("{device} device memory")),
                    "{method}"
                );
            } else {
                assert!(method.contains("from RGB8"), "{method}");
            }
            let decoded = run(&request(
                &result.output,
                &root.join(format!("{name}-decoded")),
                decode,
            ));
            let rgb = image::open(decoded.output).unwrap().into_rgb8();
            assert_eq!(rgb.dimensions(), (256, 256));
            let [r, g, b] = rgb.get_pixel(30, 30).0;
            assert!(r < 10 && g < 10 && b > 245);
        }
        assert_eq!(fs::read(encoded.output).unwrap(), original);
    }
}

fn roundtrip(workflow: &str, depth: u8) {
    roundtrip_on(workflow, depth, false);
}

#[test]
#[ignore = "requires Intel oneVPL HW AV1 and libheif"]
fn intel_avif_roundtrip_both_depths() {
    roundtrip_on("intel-avif.json", 8, true);
    roundtrip_on("intel-avif-10.json", 10, true);
}

#[test]
#[ignore = "requires Intel oneVPL HW HEVC and libde265"]
fn intel_heic_roundtrip_both_depths() {
    roundtrip_on("intel-heic.json", 8, true);
    roundtrip_on("intel-heic-10.json", 10, true);
}

fn roundtrip_on(workflow: &str, depth: u8, intel: bool) {
    let backend = match (intel, workflow.contains("heic")) {
        (false, true) => "nvidia-heic",
        (false, false) => "nvidia-avif",
        (true, true) => "intel-heic",
        (true, false) => "intel-avif",
    };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("渐变 RGB.png");
    let rgb = image::RgbImage::from_fn(514, 320, |x, y| {
        image::Rgb([
            (x * 255 / 513) as u8,
            (y * 255 / 319) as u8,
            ((x + y) * 255 / 832) as u8,
        ])
    });
    rgb.save(&source).unwrap();
    let bytes = fs::read(&source).unwrap();
    let app = AppService::new(AdapterConfig::default());
    let mut batch = request(&source, &dir.path().join("encoded"), workflow);
    let odd = dir.path().join("odd.png");
    image::RgbImage::new(257, 320).save(&odd).unwrap();
    let alpha = dir.path().join("alpha.png");
    image::RgbaImage::new(514, 320).save(&alpha).unwrap();
    batch.inputs.extend([odd, alpha]);
    let token = CancellationToken::default();
    let report = app.run(&batch, &token, |_| {}).unwrap();
    let heic = workflow.contains("heic");
    assert_eq!(
        report.summary.succeeded,
        if heic { 2 } else { 1 },
        "{:?}",
        report.jobs
    );
    let encoded = &report.jobs[0];
    assert!(
        encoded
            .verification
            .as_ref()
            .unwrap()
            .method
            .contains(if intel { "oneVPL HW encode" } else { "NVENC" })
    );
    for job in &report.jobs[1..if heic { 2 } else { 3 }] {
        assert_eq!(
            job.error.as_ref().unwrap().code,
            ErrorKind::UnsupportedFormat
        );
        assert!(!job.output.exists());
    }
    if heic {
        assert!(
            report.jobs[2]
                .verification
                .as_ref()
                .unwrap()
                .method
                .contains("alpha")
        );
        assert!(report.jobs[2].output.exists());
    }
    assert_eq!(fs::read(&source).unwrap(), bytes);
    let mut decode = request(
        &encoded.output,
        &dir.path().join("decoded"),
        if intel {
            "intel-decode.json"
        } else {
            "nvidia-decode.json"
        },
    );
    if !intel {
        export(&mut decode.workflow).backend = BackendPreference::Auto;
    }
    let decoded = app.run(&decode, &token, |_| {}).unwrap();
    let out = &decoded.jobs[0];
    assert_eq!(decoded.summary.succeeded, 1, "{out:?}");
    assert_eq!(out.backend.as_deref(), Some(backend));
    assert!(
        out.verification
            .as_ref()
            .unwrap()
            .method
            .contains(if intel { "oneVPL HW decode" } else { "NVDEC" })
    );
    let actual = image::open(&out.output).unwrap().into_rgb8();
    assert_eq!(actual.dimensions(), rgb.dimensions());
    let mse = actual
        .as_raw()
        .iter()
        .zip(rgb.as_raw())
        .map(|(&a, &b)| f64::from(a.abs_diff(b)).powi(2))
        .sum::<f64>()
        / rgb.as_raw().len() as f64;
    let psnr = 10.0 * (255.0 * 255.0 / mse).log10();
    eprintln!(
        "{backend} {depth}-bit 514x320 Q88: {psnr:.2} dB RGB PSNR, {} bytes",
        fs::metadata(&encoded.output).unwrap().len()
    );
    assert!(psnr > 35.0);
    let service = PreviewService::new(
        app.clone(),
        PreviewConfig {
            directory: dir.path().join("cache"),
            ..Default::default()
        },
    )
    .unwrap();
    for (req, branch) in [(&batch, "gpu"), (&decode, "png")] {
        let preview = PreviewRequest {
            source: req.inputs[0].clone(),
            workflow: req.workflow.clone(),
            branch: branch.into(),
            maximum_edge: 96,
            scheduler: req.scheduler.clone(),
        };
        let fast = service.render_interactive(&preview, &token).unwrap();
        let exact = service.render(&preview, &token).unwrap();
        assert_eq!((fast.width, fast.height), (96, 60));
        assert_eq!((exact.width, exact.height), (96, 60));
        assert_eq!(exact.backend_id, backend);
        if branch == "png" {
            assert_eq!(fast.backend_id, backend);
            assert_eq!(fast.source_info.bits_per_channel, depth);
            assert_eq!(exact.source_info.bits_per_channel, depth);
        }
        assert!(service.render(&preview, &token).unwrap().cache_hit);
    }
    decode.output_dir = dir.path().join("small");
    decode.scheduler.memory_budget_mb = 1;
    let plan = app.plan(&decode).unwrap();
    assert_eq!(
        plan.jobs[0].preflight_error.as_ref().unwrap().code,
        ErrorKind::BudgetExceeded
    );
    assert!(!decode.output_dir.exists());
}

#[test]
#[ignore = "requires native NVIDIA/Intel hardware encoders and libvips"]
fn flatten_alpha_png_before_hardware_avif_and_heic() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("alpha.png");
    image::RgbaImage::from_fn(514, 320, |x, y| {
        image::Rgba([
            (x * 3) as u8,
            (y * 5) as u8,
            (x + y) as u8,
            if x < 128 { 0 } else { 255 },
        ])
    })
    .save(&source)
    .unwrap();
    let app = AppService::new(AdapterConfig::default());
    let token = CancellationToken::default();
    for (preset_name, backend) in [
        ("nvidia-avif.json", "nvidia-avif"),
        ("intel-heic.json", "intel-heic"),
    ] {
        let mut req = request(&source, &dir.path().join(backend), preset_name);
        let mut workflow = req.workflow;
        let mut export_node = workflow.nodes.pop().unwrap();
        let source_id = workflow.nodes[0].id.clone();
        workflow.nodes.push(Node {
            id: "flatten".into(),
            inputs: vec![source_id],
            kind: NodeKind::Operation {
                operation: Operation::Vips {
                    name: "flatten".into(),
                    args: [("background".into(), "255,255,255".into())].into(),
                },
            },
        });
        export_node.inputs = vec!["flatten".into()];
        workflow.nodes.push(export_node);
        req.workflow = workflow;

        let report = app.run(&req, &token, |_| {}).unwrap();
        assert_eq!(report.summary.succeeded, 1, "{backend}: {:?}", report.jobs);
        let job = &report.jobs[0];
        assert_eq!(job.backend.as_deref(), Some(backend));
        assert!(
            job.verification
                .as_ref()
                .unwrap()
                .method
                .contains("from RGB8"),
            "{backend}: {:?}",
            job.verification
        );

        let service = PreviewService::new(
            app.clone(),
            PreviewConfig {
                directory: dir.path().join(format!("cache-{backend}")),
                ..Default::default()
            },
        )
        .unwrap();
        let preview = PreviewRequest {
            source: source.clone(),
            workflow: req.workflow.clone(),
            branch: "gpu".into(),
            maximum_edge: 96,
            scheduler: req.scheduler.clone(),
        };
        for view in [
            service.render_interactive(&preview, &token).unwrap(),
            service.render(&preview, &token).unwrap(),
        ] {
            assert_eq!((view.width, view.height), (96, 60));
            assert!(view.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        }
    }
}
