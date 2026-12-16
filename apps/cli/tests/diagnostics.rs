use imag2_core::*;
use std::{
    fs::{self, File},
    path::Path,
    process::{Command, ExitStatus, Stdio},
};
use tempfile::TempDir;

// Files avoid subprocess pipes, which are prohibited by the Windows sandbox.
fn invoke(root: &Path, args: &[&str]) -> (ExitStatus, serde_json::Value, String) {
    let stdout = root.join("stdout.json");
    let stderr = root.join("stderr.txt");
    let status = Command::new(env!("CARGO_BIN_EXE_imag2"))
        .current_dir(root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(File::create(&stdout).unwrap())
        .stderr(File::create(&stderr).unwrap())
        .status()
        .unwrap();
    let out = fs::read_to_string(stdout).unwrap();
    (
        status,
        serde_json::from_str(&out).unwrap_or(serde_json::Value::Null),
        fs::read_to_string(stderr).unwrap(),
    )
}

#[test]
fn global_failure_is_json_with_a_stable_code() {
    let root = TempDir::new().unwrap();
    let (status, _, stderr) = invoke(root.path(), &["validate", "missing.json"]);
    assert_eq!(status.code(), Some(2));
    let error: serde_json::Value = serde_json::from_str(stderr.trim()).unwrap();
    assert_eq!(error["code"], "io");
    assert!(error["message"].is_string());
}

fn report_fixture(root: &Path) {
    image::RgbImage::from_pixel(16, 16, image::Rgb([30, 80, 120]))
        .save(root.join("input.png"))
        .unwrap();
    let mut workflow = Workflow::example();
    for node in &mut workflow.nodes {
        if let NodeKind::Export { export } = &mut node.kind {
            export.encoder = EncoderConfig::Png {
                compression: PngCompression::Fast,
            };
            export.naming = "{stem}.{ext}".into();
        }
    }
    imag2_app::save_workflow(&root.join("workflow.json"), &workflow).unwrap();
}

#[test]
fn report_output_alias_is_rejected_before_run_or_resume() {
    for mode in ["run", "manifest", "resume"] {
        let root = TempDir::new().unwrap();
        report_fixture(root.path());
        let mut args = vec![
            "run",
            "--workflow",
            "workflow.json",
            "input.png",
            "--output",
            "outputs",
            "--report",
            "outputs/../outputs/input.png",
        ];
        if mode == "manifest" {
            args.extend(["--manifest", "batch.jsonl"]);
        } else if mode == "resume" {
            let app = imag2_app::AppService::new(Default::default());
            let req = BatchRequest {
                workflow: imag2_app::load_workflow(&root.path().join("workflow.json")).unwrap(),
                inputs: vec![root.path().join("input.png")],
                output_dir: root.path().join("outputs"),
                collision: CollisionPolicy::Error,
                scheduler: Default::default(),
            };
            drop(
                app.create_batch_manifest(&root.path().join("batch.jsonl"), &req, false)
                    .unwrap(),
            );
            args = vec![
                "resume",
                "batch.jsonl",
                "--report",
                "outputs/../outputs/input.png",
            ];
        }
        let (status, _, stderr) = invoke(root.path(), &args);
        assert_eq!(status.code(), Some(2), "{mode}: {stderr}");
        assert!(!stderr.contains("batch_started"), "{mode}: {stderr}");
        assert!(!root.path().join("outputs/input.png").exists(), "{mode}");
        assert!(stderr.contains("output_conflict"), "{mode}: {stderr}");
    }
}

#[test]
fn invalid_report_parent_does_not_run_the_batch() {
    let root = TempDir::new().unwrap();
    report_fixture(root.path());
    fs::write(root.path().join("not-a-directory"), b"keep").unwrap();
    let (status, _, stderr) = invoke(
        root.path(),
        &[
            "run",
            "--workflow",
            "workflow.json",
            "input.png",
            "--output",
            "outputs",
            "--report",
            "not-a-directory/report.json",
        ],
    );
    assert_eq!(status.code(), Some(2));
    assert!(!stderr.contains("batch_started"), "{stderr}");
    assert!(!root.path().join("outputs/input.png").exists());
    assert_eq!(
        fs::read(root.path().join("not-a-directory")).unwrap(),
        b"keep"
    );
}

#[test]
fn report_file_cannot_be_an_ancestor_or_child_of_a_planned_output() {
    for report in ["outputs", "outputs/input.png/report.json"] {
        let root = TempDir::new().unwrap();
        report_fixture(root.path());
        let (status, _, stderr) = invoke(
            root.path(),
            &[
                "run",
                "--workflow",
                "workflow.json",
                "input.png",
                "--output",
                "outputs",
                "--report",
                report,
            ],
        );
        assert_eq!(status.code(), Some(2), "{stderr}");
        assert!(!stderr.contains("batch_started"), "{stderr}");
        assert!(stderr.contains("output_conflict"), "{stderr}");
        assert!(!root.path().join("outputs").exists());
    }
}

#[cfg(windows)]
#[test]
fn native_paths_in_cli_output_and_dependency_diagnostics() {
    let root = TempDir::new().unwrap();
    let (status, _, stderr) = invoke(
        root.path(),
        &["init", "--output", r"目录\子目录/工作流.json"],
    );
    assert!(status.success(), "{stderr}");
    assert_eq!(
        fs::read_to_string(root.path().join("stdout.json"))
            .unwrap()
            .trim(),
        r"Created 目录\子目录\工作流.json"
    );
    let (status, report, _) = invoke(
        root.path(),
        &["deps", "--jxl-library", r".\missing/jxl.dll"],
    );
    assert_eq!(status.code(), Some(1));
    for key in ["runtime_dir", "lock"] {
        if let Some(path) = report[key].as_str() {
            assert!(!path.contains('/'), "{path}");
        }
    }
    let items = report["items"].as_array().unwrap();
    for item in items {
        if let Some(path) = item["path"].as_str() {
            assert!(!path.contains('/'), "{path}");
        }
    }
    let jxl = items.iter().find(|item| item["name"] == "libjxl").unwrap();
    assert!(
        jxl["detail"]
            .as_str()
            .unwrap()
            .contains(r".\missing\jxl.dll"),
        "{jxl}"
    );
}

#[cfg(windows)]
#[test]
fn native_paths_in_plan_and_saved_report() {
    let root = TempDir::new().unwrap();
    let dir = root.path().join("子目录");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("input.png"), b"not an image").unwrap();
    imag2_app::save_workflow(&dir.join("workflow.json"), &Workflow::example()).unwrap();
    let base = [
        "run",
        "--workflow",
        r".\子目录/workflow.json",
        r".\子目录/input.png",
        "--output",
        r".\子目录/结果",
        "--report",
        r".\子目录/report.json",
    ];
    let mut dry = base.to_vec();
    dry.push("--dry-run");
    let (status, plan, _) = invoke(root.path(), &dry);
    assert_eq!(status.code(), Some(1));
    let (status, report, stderr) = invoke(root.path(), &base);
    assert_eq!(status.code(), Some(1));
    assert!(stderr.contains(r"Report: .\子目录\report.json"), "{stderr}");
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("report.json")).unwrap()).unwrap();
    assert_eq!(saved, report);
    for data in [&plan, &report] {
        let job = &data["jobs"][0];
        for key in ["source", "output"] {
            let path = job[key].as_str().unwrap();
            assert!(!path.contains('/'), "{path}");
        }
    }
}

#[test]
fn dry_run_and_execution_report_the_same_policy_error() {
    let root = TempDir::new().unwrap();
    // A nonempty regular file is sufficient: support rejection precedes probing.
    fs::write(
        root.path().join("input.png"),
        b"not decoded for unsupported policy",
    )
    .unwrap();
    let mut workflow = Workflow::example();
    for node in &mut workflow.nodes {
        if let NodeKind::Export { export } = &mut node.kind {
            export.backend = BackendPreference::Auto;
            export.encoder = EncoderConfig::Jxl {
                quality: 90,
                lossless: true,
                effort: 2,
            };
            export.metadata = MetadataPolicy::Preserve;
        }
    }
    fs::write(
        root.path().join("workflow.json"),
        serde_json::to_vec(&workflow).unwrap(),
    )
    .unwrap();
    let base = [
        "run",
        "--workflow",
        "workflow.json",
        "input.png",
        "--output",
        "outputs",
    ];
    let mut dry_args = base.to_vec();
    dry_args.push("--dry-run");
    let (status, plan, _) = invoke(root.path(), &dry_args);
    assert_eq!(status.code(), Some(1));
    assert_eq!(
        plan["jobs"][0]["preflight_error"]["code"],
        "unsupported_policy"
    );
    assert!(!root.path().join("outputs").exists());
    let (status, report, stderr) = invoke(root.path(), &base);
    assert_eq!(status.code(), Some(1));
    assert_eq!(report["jobs"][0]["error"]["code"], "unsupported_policy");
    assert_eq!(report["summary"]["failed"], 1);
    assert!(stderr.contains("\"code\":\"unsupported_policy\""));
    assert!(!root.path().join("outputs").exists());
}

fn gps_jpeg(path: &Path, opaque: bool) {
    image::RgbImage::from_pixel(8, 6, image::Rgb([19, 91, 173]))
        .save(path)
        .unwrap();
    let mut exif = vec![0; 112];
    exif[..8].copy_from_slice(b"II*\0\x08\0\0\0");
    exif[8..10].copy_from_slice(&2u16.to_le_bytes());
    let entry = |exif: &mut [u8], at: usize, tag: u16, kind: u16, count: u32, value: u32| {
        exif[at..at + 2].copy_from_slice(&tag.to_le_bytes());
        exif[at + 2..at + 4].copy_from_slice(&kind.to_le_bytes());
        exif[at + 4..at + 8].copy_from_slice(&count.to_le_bytes());
        exif[at + 8..at + 12].copy_from_slice(&value.to_le_bytes());
    };
    entry(&mut exif, 10, 270, 2, 8, 40);
    exif[40..48].copy_from_slice(b"camera!\0");
    entry(&mut exif, 22, 34853, 4, 1, 48);
    exif[48..50].copy_from_slice(&2u16.to_le_bytes());
    entry(&mut exif, 50, 1, 2, 2, u32::from(b'N'));
    entry(&mut exif, 62, 2, 5, 3, 88);
    for (index, value) in [31u32, 1, 13, 1, 4537, 100].into_iter().enumerate() {
        exif[88 + index * 4..92 + index * 4].copy_from_slice(&value.to_le_bytes());
    }
    let original = fs::read(path).unwrap();
    let mut bytes = b"\xff\xd8\xff\xe1".to_vec();
    bytes.extend_from_slice(&((exif.len() + 8) as u16).to_be_bytes());
    bytes.extend_from_slice(b"Exif\0\0");
    bytes.extend_from_slice(&exif);
    if opaque {
        let packet = b"http://ns.adobe.com/xap/1.0/\0<x/>";
        bytes.extend_from_slice(b"\xff\xe1");
        bytes.extend_from_slice(&((packet.len() + 2) as u16).to_be_bytes());
        bytes.extend_from_slice(packet);
    }
    bytes.extend_from_slice(&original[2..]);
    fs::write(path, bytes).unwrap();
}

#[test]
fn remove_gps_preflight_and_execution_isolate_opaque_metadata_and_preserve_sources() {
    use image::ImageDecoder;
    let root = TempDir::new().unwrap();
    let inputs = root.path().join("inputs");
    fs::create_dir(&inputs).unwrap();
    let good = inputs.join("good.jpg");
    let rejected = inputs.join("opaque.jpg");
    gps_jpeg(&good, false);
    gps_jpeg(&rejected, true);
    let before = [fs::read(&good).unwrap(), fs::read(&rejected).unwrap()];
    let mut workflow = Workflow::example();
    workflow.nodes.remove(1);
    workflow.nodes[1].inputs = vec!["input".into()];
    if let NodeKind::Export { export } = &mut workflow.nodes[1].kind {
        export.encoder = EncoderConfig::Png {
            compression: PngCompression::Fast,
        };
        export.metadata = MetadataPolicy::RemoveGps;
        export.backend = BackendPreference::Auto;
        export.naming = "{stem}.{ext}".into();
    }
    fs::write(
        root.path().join("workflow.json"),
        serde_json::to_vec(&workflow).unwrap(),
    )
    .unwrap();
    let base = [
        "run",
        "--workflow",
        "workflow.json",
        "inputs",
        "--output",
        "outputs",
    ];
    let mut dry_args = base.to_vec();
    dry_args.push("--dry-run");
    let (status, plan, _) = invoke(root.path(), &dry_args);
    assert_eq!(status.code(), Some(1));
    let jobs = plan["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(
        jobs.iter()
            .filter(|j| j["preflight_error"].is_null())
            .count(),
        1
    );
    assert_eq!(
        jobs.iter()
            .find(|j| !j["preflight_error"].is_null())
            .unwrap()["preflight_error"]["code"],
        "unsupported_policy"
    );
    assert!(!root.path().join("outputs").exists());
    let (status, report, _) = invoke(root.path(), &base);
    assert_eq!(status.code(), Some(1));
    assert_eq!(report["summary"]["succeeded"], 1);
    assert_eq!(report["summary"]["failed"], 1);
    let jobs = report["jobs"].as_array().unwrap();
    assert!(
        jobs.iter()
            .any(|j| j["error"]["code"] == "unsupported_policy")
    );
    let output = root.path().join("outputs/good.png");
    assert!(output.exists());
    assert!(!root.path().join("outputs/opaque.png").exists());
    let mut decoder = image::ImageReader::open(&output)
        .unwrap()
        .into_decoder()
        .unwrap();
    let exif = decoder.exif_metadata().unwrap().unwrap();
    assert_eq!(u16::from_le_bytes(exif[8..10].try_into().unwrap()), 1);
    assert_eq!(&exif[40..48], b"camera!\0");
    assert!(exif[22..38].iter().all(|&b| b == 0));
    assert!(exif[48..78].iter().all(|&b| b == 0));
    assert!(exif[88..112].iter().all(|&b| b == 0));
    assert_eq!(
        image::open(output).unwrap().to_rgba8(),
        image::open(&good).unwrap().to_rgba8()
    );
    assert_eq!(fs::read(good).unwrap(), before[0]);
    assert_eq!(fs::read(rejected).unwrap(), before[1]);
}
