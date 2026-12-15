use std::{
    fs::{self, File},
    path::Path,
    process::{Command, ExitStatus, Stdio},
};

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
    let stdout = fs::read_to_string(stdout).unwrap();
    (
        status,
        serde_json::from_str(&stdout).unwrap_or(serde_json::Value::Null),
        fs::read_to_string(stderr).unwrap(),
    )
}

#[test]
fn doctor_deep_probes_authoritative_missing_override() {
    let directory = tempfile::tempdir().unwrap();
    let (status, components, stderr) = invoke(
        directory.path(),
        &[
            "--jxl-library",
            "doctor-missing.dll",
            "--vips-library",
            "missing-vips.dll",
            "doctor",
        ],
    );
    assert!(status.success(), "{stderr}");
    let jxl = components
        .as_array()
        .unwrap()
        .iter()
        .find(|status| status["id"] == "jxl")
        .unwrap();
    assert_eq!(jxl["available"], false);
    assert!(jxl["version"].is_null());
    let detail = jxl["detail"].as_str().unwrap();
    assert!(detail.contains("doctor-missing.dll"), "{detail}");
    assert!(
        !detail.contains("not probed"),
        "doctor must actually probe: {detail}"
    );
}

#[test]
fn gpu_override_is_authoritative_and_vendor_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let stdout = dir.path().join("doctor.json");
    let status = Command::new(env!("CARGO_BIN_EXE_imag2"))
        .args(["--vips-library", "missing-vips.dll", "doctor", "--gpu"])
        .env("IMAG2_FFMPEG", dir.path().join("missing-bridge.exe"))
        .stdout(File::create(&stdout).unwrap())
        .status()
        .unwrap();
    assert!(status.success());
    let entries: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(stdout).unwrap()).unwrap();
    for id in ["nvidia-avif", "nvidia-heic", "intel-avif", "intel-heic"] {
        let item = entries.iter().find(|item| item["id"] == id).unwrap();
        assert_eq!(item["available"], false);
        let detail = item["detail"].as_str().unwrap();
        assert_eq!(
            detail.contains("missing-bridge.exe"),
            id.starts_with("nvidia-"),
            "{item}"
        );
    }
}

#[test]
fn unrelated_validation_is_independent_of_missing_jxl_override() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("workflow.json"),
        serde_json::to_vec(&imag2_core::Workflow::example()).unwrap(),
    )
    .unwrap();
    let (status, compiled, stderr) = invoke(
        directory.path(),
        &[
            "--jxl-library",
            "missing-jxl.dll",
            "validate",
            "workflow.json",
        ],
    );
    assert!(status.success(), "{stderr}");
    assert!(compiled.is_object());
}

#[test]
#[ignore = "requires bundled libjxl v0.13.0+ or IMAG2_JXL_DLL"]
fn doctor_reports_the_loaded_current_libjxl() {
    let directory = tempfile::tempdir().unwrap();
    let (status, components, stderr) = invoke(directory.path(), &["doctor"]);
    assert!(status.success(), "{stderr}");
    let jxl = components
        .as_array()
        .unwrap()
        .iter()
        .find(|status| status["id"] == "jxl")
        .unwrap();
    assert_eq!(jxl["available"], true, "{jxl}");
    let version = jxl["version"].as_str().unwrap();
    let fields: Vec<u32> = version
        .split('.')
        .map(|field| field.parse().unwrap())
        .collect();
    assert_eq!(fields[0], 0);
    assert!(fields[1] >= 13, "loaded obsolete libjxl: {version}");
    assert!(
        jxl["detail"]
            .as_str()
            .unwrap()
            .contains("JPEG byte reconstruction")
    );
}
