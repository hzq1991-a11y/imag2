//! Checkpoint recovery against actual local files and the same app used by the CLI.
use imag2_app::*;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn fixture(root: &Path) -> BatchRequest {
    let inputs = (0..4)
        .map(|id| {
            let path = root.join(format!("图片-{id}.png"));
            image::RgbImage::new(24, 16).save(&path).unwrap();
            path
        })
        .collect();
    BatchRequest {
        workflow: Workflow::example(),
        inputs,
        output_dir: root.join("output"),
        scheduler: Default::default(),
        collision: CollisionPolicy::Number,
    }
}

#[test]
fn exclusive_lease_and_no_clobber() {
    let dir = tempfile::tempdir().unwrap();
    let mut request = fixture(dir.path());
    let app = AppService::new(AdapterConfig::default());
    let path = dir.path().join("journal/任务.jsonl");
    let batch = app.create_batch_manifest(&path, &request, true).unwrap();
    assert!(RecoverableBatch::open(&path).is_err());
    assert!(app.create_batch_manifest(&path, &request, true).is_err());
    drop(batch);
    assert!(RecoverableBatch::open(&path).is_ok());
    let wrong = &request.inputs[0];
    assert!(app.create_batch_manifest(wrong, &request, true).is_err());
    let mut bytes = fs::read(&path).unwrap();
    bytes[18] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(RecoverableBatch::open(&path).is_err());
    assert_eq!(fs::read(path).unwrap(), bytes);
    request.inputs.push(dir.path().join("missing.png"));
    assert!(
        app.create_batch_manifest(&dir.path().join("missing.jsonl"), &request, true)
            .is_err()
    );
}

#[test]
fn changed_input_or_new_destination_blocks_entire_resume() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let request = fixture(dir.path());
    let path = dir.path().join("test.jsonl");
    drop(app.create_batch_manifest(&path, &request, false).unwrap());
    let resume = || {
        app.execute_manifest(
            RecoverableBatch::open(&path).unwrap(),
            &CancellationToken::default(),
            |_| {},
        )
    };
    let source = &request.inputs[3];
    let bytes = fs::read(source).unwrap();
    fs::write(source, b"external edit").unwrap();
    assert_eq!(resume().unwrap_err().kind(), ErrorKind::SourceChanged);
    assert!(!request.output_dir.exists());
    fs::write(source, bytes).unwrap();
    let target = &app.plan(&request).unwrap().jobs[3].output;
    fs::create_dir(&request.output_dir).unwrap();
    fs::write(target, b"reserved").unwrap();
    assert_eq!(resume().unwrap_err().kind(), ErrorKind::OutputConflict);
    assert_eq!(fs::read(target).unwrap(), b"reserved");
    assert_eq!(fs::read_dir(&request.output_dir).unwrap().count(), 1);
}

#[test]
#[ignore = "requires libvips"]
fn cancel_resume_and_repeat_beside_sources() {
    exercise_resume(false);
}

#[test]
#[ignore = "requires libvips"]
fn resume_v3_with_committed_and_cancelled_jobs_preserves_existing_records() {
    exercise_resume(true);
}

// Reproduce an interrupted batch from before workflow v4. Hash each exact
// payload again since all event checksums depend on the original header.
fn make_v3_manifest(path: &Path) {
    let mut previous = [0_u8; 32];
    let mut manifest = String::new();
    for (index, line) in fs::read_to_string(path).unwrap().lines().enumerate() {
        let envelope: serde_json::Value = serde_json::from_str(line).unwrap();
        let mut record = envelope["record"].clone();
        if index == 0 {
            assert_eq!(
                record["request"]["workflow"]["schema_version"],
                SCHEMA_VERSION
            );
            record["request"]["workflow"]["schema_version"] = serde_json::json!(3);
        }
        let payload = serde_json::to_string(&record).unwrap();
        let hash = Sha256::new()
            .chain_update(previous)
            .chain_update(payload.as_bytes())
            .finalize();
        manifest.push_str(&format!(
            "{{\"sha256\":\"{hash:x}\",\"record\":{payload}}}\n"
        ));
        previous = hash.into();
    }
    fs::write(path, manifest).unwrap();
}

fn exercise_resume(legacy: bool) {
    let dir = tempfile::tempdir().unwrap();
    let app = AppService::new(AdapterConfig::default());
    let mut request = fixture(dir.path());
    request.scheduler.file_workers = 1;
    let path = dir.path().join("test.jsonl");
    let batch = app.create_batch_manifest(&path, &request, true).unwrap();
    let token = CancellationToken::default();
    let first = app
        .execute_manifest(batch, &token, |event| {
            if matches!(
                event,
                BatchEvent::JobStateChanged {
                    state: imag2_engine::JobState::Succeeded,
                    ..
                }
            ) {
                token.cancel();
            }
        })
        .unwrap();
    assert_eq!((first.summary.succeeded, first.summary.cancelled), (1, 3));
    if legacy {
        make_v3_manifest(&path);
    }
    let original = fs::read(&path).unwrap();
    let resume = || {
        app.execute_manifest(
            RecoverableBatch::open(&path).unwrap(),
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap()
    };
    let second = resume();
    assert_eq!((second.summary.succeeded, second.summary.skipped), (3, 1));
    assert!(
        first
            .jobs
            .iter()
            .zip(&second.jobs)
            .all(|(a, b)| a.job_id == b.job_id && a.output == b.output)
    );
    let extended = fs::read(&path).unwrap();
    assert!(extended.starts_with(&original));
    assert!(extended.len() > original.len());
    assert_eq!(resume().summary.skipped, 4);
    assert_eq!(fs::read(&path).unwrap(), extended);
}
