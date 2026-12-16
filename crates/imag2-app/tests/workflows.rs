use imag2_app::{ErrorKind, Workflow, WorkflowFileStore, load_workflow};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, sync::Arc};

fn workflow() -> Workflow {
    let mut workflow = Workflow::example();
    workflow.name = "完整图 · 原始分支 🌅".into();
    workflow.nodes[2].id = "网页_预览".into();
    let mut second = workflow.nodes[2].clone();
    second.id = "archive-original".into();
    second.inputs = vec![workflow.nodes[0].id.clone()];
    workflow.nodes.push(second);
    workflow
}

fn value(workflow: &Workflow) -> Value {
    serde_json::to_value(workflow).unwrap()
}

fn hash(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

#[test]
fn default_and_injected_recent_paths_are_lazy() {
    let directory = tempfile::tempdir().unwrap();
    let recent = directory.path().join("未创建").join("recent.json");
    let store = WorkflowFileStore::new(&recent);
    assert_eq!(store.recent_path(), recent);
    assert!(store.recent().is_empty());
    assert!(store.recent_with_diagnostic().1.is_none());
    assert!(!recent.parent().unwrap().exists());
    match std::env::var_os("APPDATA").filter(|value| !value.is_empty()) {
        Some(app_data) => assert_eq!(
            WorkflowFileStore::from_app_data().unwrap().recent_path(),
            Path::new(&app_data)
                .join("imag2")
                .join("recent-workflows.json")
        ),
        None => assert_eq!(
            WorkflowFileStore::from_app_data().unwrap_err().kind(),
            ErrorKind::InvalidRequest
        ),
    }
}

#[test]
fn unicode_complete_workflow_round_trip_updates_revision_and_keeps_branch_ids() {
    let directory = tempfile::tempdir().unwrap();
    let store = WorkflowFileStore::new(directory.path().join("配置/最近.json"));
    let path = directory.path().join("工作流/🌅 · 多分支.json");
    let mut original = workflow();
    let saved = store.save(&path, &original, None).unwrap();
    assert_eq!(saved.path, path.canonicalize().unwrap());
    assert_eq!(saved.revision, hash(&path));
    assert_eq!(saved.revision.len(), 64);
    assert_eq!(value(&saved.workflow), value(&original));
    let opened = store.open(&path).unwrap();
    assert_eq!(opened.path, saved.path);
    assert_eq!(opened.revision, saved.revision);
    assert_eq!(value(&opened.workflow), value(&original));
    let ids = imag2_engine::compile_workflow(&opened.workflow)
        .unwrap()
        .branches
        .into_iter()
        .map(|branch| branch.id)
        .collect::<Vec<_>>();
    assert_eq!(ids, ["网页_预览", "archive-original"]);

    original.name = "更新的工作流".into();
    let updated = store
        .save(&path, &original, Some(&opened.revision))
        .unwrap();
    assert_ne!(updated.revision, opened.revision);
    assert_eq!(updated.revision, hash(&path));
    assert_eq!(value(&load_workflow(&path).unwrap()), value(&original));
    original.name = "再更新".into();
    let final_save = store
        .save(&path, &original, Some(&updated.revision))
        .unwrap();
    assert_eq!(value(&final_save.workflow), value(&original));
    assert_eq!(
        value(&store.open(&path).unwrap().workflow),
        value(&original)
    );
    assert_eq!(store.recent(), [saved.path]);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn bom_migration_and_raw_byte_revision_are_reused_from_application_loading() {
    let directory = tempfile::tempdir().unwrap();
    let store = WorkflowFileStore::new(directory.path().join("recent.json"));
    let path = directory.path().join("legacy.json");
    let mut legacy = value(&workflow());
    legacy["schema_version"] = json!(1);
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend(serde_json::to_vec(&legacy).unwrap());
    fs::write(&path, &bytes).unwrap();
    let opened = store.open(&path).unwrap();
    assert_eq!(opened.workflow.schema_version, imag2_app::SCHEMA_VERSION);
    assert_eq!(opened.revision, hash(&path));
    let saved = store
        .save(&path, &opened.workflow, Some(&opened.revision))
        .unwrap();
    assert_ne!(saved.revision, opened.revision);
    assert!(!fs::read(&path).unwrap().starts_with(b"\xEF\xBB\xBF"));
    assert_eq!(value(&saved.workflow), value(&workflow()));
}

#[test]
fn invalid_documents_never_create_mutate_or_enter_recents() {
    let directory = tempfile::tempdir().unwrap();
    let store = WorkflowFileStore::new(directory.path().join("recent.json"));
    let existing = directory.path().join("kept.json");
    let saved = store.save(&existing, &workflow(), None).unwrap();
    let before = fs::read(&existing).unwrap();
    let recent_before = fs::read(store.recent_path()).unwrap();
    let destination = directory.path().join("not-created/new.json");
    let mut invalid = workflow();
    invalid.nodes[2].inputs = vec!["nonexistent".into()];
    for (path, revision) in [
        (&destination, None),
        (&existing, Some(saved.revision.as_str())),
    ] {
        assert_eq!(
            store.save(path, &invalid, revision).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }
    assert!(!destination.parent().unwrap().exists());
    assert_eq!(fs::read(&existing).unwrap(), before);
    let invalid_path = directory.path().join("invalid.json");
    let base = value(&workflow());
    let mut unknown = base.clone();
    unknown["surprise"] = json!(true);
    let mut graph = base.clone();
    graph["nodes"][2]["inputs"] = json!(["missing"]);
    let mut version = base;
    version["schema_version"] = json!(999);
    for bytes in [
        b"invalid json".to_vec(),
        serde_json::to_vec(&unknown).unwrap(),
        serde_json::to_vec(&graph).unwrap(),
        serde_json::to_vec(&version).unwrap(),
        vec![b' '; 4 * 1024 * 1024 + 1],
    ] {
        fs::write(&invalid_path, &bytes).unwrap();
        assert_eq!(
            store.open(&invalid_path).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
        assert_eq!(fs::read(&invalid_path).unwrap(), bytes);
    }
    assert!(store.open(&directory.path().join("missing.json")).is_err());
    assert_eq!(fs::read(store.recent_path()).unwrap(), recent_before);
}

#[test]
fn save_size_limit_includes_pretty_formatting_and_final_newline() {
    const LIMIT: usize = 4 * 1024 * 1024;
    let directory = tempfile::tempdir().unwrap();
    let store = WorkflowFileStore::new(directory.path().join("recent.json"));
    let path = directory.path().join("boundary.json");
    let mut document = workflow();
    document.name.clear();
    let overhead = serde_json::to_vec_pretty(&document).unwrap().len() + 1;
    document.name = "a".repeat(LIMIT - overhead);
    let saved = store.save(&path, &document, None).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), LIMIT as u64);
    assert_eq!(store.open(&path).unwrap().revision, saved.revision);
    document.name.push('a');
    assert_eq!(
        store
            .save(&path, &document, Some(&saved.revision))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidRequest
    );
    let new_path = directory.path().join("missing/new.json");
    assert_eq!(
        store.save(&new_path, &document, None).unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
    assert!(!new_path.parent().unwrap().exists());
    assert_eq!(hash(&path), saved.revision);
}

#[test]
fn existing_files_external_edits_stale_tokens_and_deletion_reject_overwrite() {
    let directory = tempfile::tempdir().unwrap();
    let store = WorkflowFileStore::new(directory.path().join("recent.json"));
    let path = directory.path().join("document.json");
    fs::write(&path, b"user file, even invalid").unwrap();
    assert_eq!(
        store.save(&path, &workflow(), None).unwrap_err().kind(),
        ErrorKind::OutputConflict
    );
    assert_eq!(fs::read(&path).unwrap(), b"user file, even invalid");
    fs::remove_file(&path).unwrap();
    let saved = store.save(&path, &workflow(), None).unwrap();
    let mut whitespace_edit = fs::read(&path).unwrap();
    whitespace_edit.push(b' ');
    fs::write(&path, &whitespace_edit).unwrap();
    assert_eq!(
        store
            .save(&path, &workflow(), Some(&saved.revision))
            .unwrap_err()
            .kind(),
        ErrorKind::OutputConflict
    );
    assert_eq!(fs::read(&path).unwrap(), whitespace_edit);
    let reopened = store.open(&path).unwrap();
    let mut changed = workflow();
    changed.name = "legitimate update".into();
    let updated = store
        .save(&path, &changed, Some(&reopened.revision))
        .unwrap();
    for token in [
        saved.revision.as_str(),
        reopened.revision.as_str(),
        "",
        "forged",
    ] {
        assert_eq!(
            store
                .save(&path, &workflow(), Some(token))
                .unwrap_err()
                .kind(),
            ErrorKind::OutputConflict
        );
        assert_eq!(hash(&path), updated.revision);
    }
    for bytes in [
        b"external invalid".to_vec(),
        vec![b' '; 4 * 1024 * 1024 + 1],
    ] {
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            store
                .save(&path, &workflow(), Some(&updated.revision))
                .unwrap_err()
                .kind(),
            ErrorKind::OutputConflict
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    fs::remove_file(&path).unwrap();
    assert_eq!(
        store
            .save(&path, &workflow(), Some(&updated.revision))
            .unwrap_err()
            .kind(),
        ErrorKind::OutputConflict
    );
    assert!(!path.exists());
    assert_eq!(
        fs::read_dir(directory.path()).unwrap().count(),
        1,
        "no failed staging files remain"
    );
}

#[test]
fn concurrent_creates_and_updates_have_one_winner_and_complete_json() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("same.json");
    let recent = directory.path().join("recent.json");
    let mut token: Option<String> = None;
    for round in 0..2 {
        let barrier = Arc::new(std::sync::Barrier::new(6));
        let results = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for index in 0..6 {
                let barrier = Arc::clone(&barrier);
                let store = WorkflowFileStore::new(&recent);
                let path = &path;
                let token = token.clone();
                workers.push(scope.spawn(move || {
                    let mut document = workflow();
                    document.name = format!("round-{round}-writer-{index}");
                    barrier.wait();
                    store.save(path, &document, token.as_deref())
                }));
            }
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        let winners = results
            .iter()
            .filter_map(|result| result.as_ref().ok())
            .collect::<Vec<_>>();
        assert_eq!(winners.len(), 1);
        for error in results.iter().filter_map(|result| result.as_ref().err()) {
            assert_eq!(error.kind(), ErrorKind::OutputConflict);
        }
        assert_eq!(
            value(&load_workflow(&path).unwrap()),
            value(&winners[0].workflow)
        );
        assert_eq!(hash(&path), winners[0].revision);
        token = Some(winners[0].revision.clone());
    }
}

#[test]
fn recent_ten_are_canonical_deduplicated_and_persist_across_restart() {
    let directory = tempfile::tempdir().unwrap();
    let recent = directory.path().join("设置/最近记录.json");
    let store = WorkflowFileStore::new(&recent);
    let mut paths = Vec::new();
    for index in 0..12 {
        let path = directory.path().join(format!("文档_{index}.json"));
        let saved = store.save(&path, &workflow(), None).unwrap();
        paths.push(saved.path);
    }
    let expected = paths.iter().rev().take(10).cloned().collect::<Vec<_>>();
    assert_eq!(store.recent(), expected);
    let restarted = WorkflowFileStore::new(&recent);
    assert_eq!(restarted.recent(), expected);
    fs::create_dir(directory.path().join("subdir")).unwrap();
    let alias = directory.path().join("subdir/../文档_5.json");
    restarted.open(&alias).unwrap();
    let mut expected = expected;
    expected.retain(|path| path != &paths[5]);
    expected.insert(0, paths[5].clone());
    assert_eq!(WorkflowFileStore::new(&recent).recent(), expected);
    let persisted: Vec<std::path::PathBuf> =
        serde_json::from_slice(&fs::read(&recent).unwrap()).unwrap();
    assert_eq!(persisted, expected);
    assert!(persisted.iter().all(|path| path.is_absolute()));
}

#[test]
fn broken_recent_records_and_unwritable_recent_destination_do_not_block_files() {
    let directory = tempfile::tempdir().unwrap();
    let recent = directory.path().join("recent.json");
    let store = WorkflowFileStore::new(&recent);
    let path = directory.path().join("kept.json");
    let saved = store.save(&path, &workflow(), None).unwrap();
    for bytes in [
        b"broken json".to_vec(),
        b"{}".to_vec(),
        vec![b' '; 4 * 1024 * 1024 + 1],
    ] {
        fs::write(&recent, bytes).unwrap();
        assert!(store.recent().is_empty());
        assert!(store.recent_with_diagnostic().1.is_some());
        let opened = store.open(&path).unwrap();
        assert_eq!(opened.revision, saved.revision);
        assert!(opened.diagnostic.is_some());
        assert!(store.recent_with_diagnostic().1.is_none());
        assert_eq!(store.recent().as_slice(), std::slice::from_ref(&saved.path));
        fs::write(&recent, b"not json").unwrap();
        assert!(
            store
                .save(&path, &workflow(), Some(&saved.revision))
                .unwrap()
                .diagnostic
                .is_some()
        );
        assert_eq!(store.recent().as_slice(), std::slice::from_ref(&saved.path));
    }
    fs::write(
        &recent,
        serde_json::to_vec(&json!([
            null,
            123,
            "relative.json",
            directory.path(),
            directory.path().join("missing.json"),
            saved.path,
            saved.path
        ]))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(store.recent().as_slice(), std::slice::from_ref(&saved.path));
    assert!(store.recent_with_diagnostic().1.is_some());
    let file_parent = directory.path().join("not-directory");
    fs::write(&file_parent, b"keep").unwrap();
    let blocked = WorkflowFileStore::new(file_parent.join("recent.json"));
    let opened = blocked.open(&path).unwrap();
    assert_eq!(opened.revision, saved.revision);
    assert!(opened.diagnostic.is_some());
    let created = blocked
        .save(&directory.path().join("new.json"), &workflow(), None)
        .unwrap();
    assert!(created.diagnostic.is_some());
    assert!(
        blocked
            .save(&created.path, &workflow(), Some(&created.revision))
            .unwrap()
            .diagnostic
            .is_some()
    );
    assert!(blocked.recent().is_empty());
    assert_eq!(fs::read(file_parent).unwrap(), b"keep");
    let collision = WorkflowFileStore::new(&path);
    assert_eq!(
        collision.open(&path).unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(
        collision
            .save(&path, &workflow(), Some(&saved.revision))
            .unwrap_err()
            .kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(value(&load_workflow(&path).unwrap()), value(&workflow()));
}

#[test]
fn recent_bookkeeping_path_cannot_be_saved_as_a_document_even_through_aliases() {
    let directory = tempfile::tempdir().unwrap();
    let recent = directory.path().join("missing/recent.json");
    let store = WorkflowFileStore::new(&recent);
    assert_eq!(
        store.save(&recent, &workflow(), None).unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert!(!recent.parent().unwrap().exists());
    fs::create_dir_all(recent.parent().unwrap()).unwrap();
    fs::create_dir(directory.path().join("alias")).unwrap();
    let alias = directory.path().join("alias/../missing/recent.json");
    assert_eq!(
        store.save(&alias, &workflow(), None).unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert!(!recent.exists());
    #[cfg(windows)]
    assert_eq!(
        store
            .save(&recent.with_file_name("RECENT.JSON"), &workflow(), None)
            .unwrap_err()
            .kind(),
        ErrorKind::SourceProtected
    );
}

#[test]
fn legacy_document_at_recent_path_survives_opening_and_saving_other_documents() {
    let directory = tempfile::tempdir().unwrap();
    let recent = directory.path().join("recent.json");
    let store = WorkflowFileStore::new(&recent);
    // Simulate a document accepted at this path by an older version, including
    // its UTF-8 BOM. A subsequent operation must preserve every original byte.
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend(serde_json::to_vec_pretty(&workflow()).unwrap());
    fs::write(&recent, &bytes).unwrap();
    assert_eq!(
        store.open(&recent).unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    let other = directory.path().join("other.json");
    let created = store.save(&other, &workflow(), None).unwrap();
    assert!(
        created
            .diagnostic
            .as_deref()
            .unwrap()
            .contains("valid workflow")
    );
    let opened = store.open(&other).unwrap();
    assert!(
        opened
            .diagnostic
            .as_deref()
            .unwrap()
            .contains("valid workflow")
    );
    let mut updated = workflow();
    updated.name.push('!');
    let saved = store
        .save(&other, &updated, Some(&opened.revision))
        .unwrap();
    assert!(
        saved
            .diagnostic
            .as_deref()
            .unwrap()
            .contains("valid workflow")
    );
    assert_eq!(fs::read(&recent).unwrap(), bytes);
    assert_eq!(value(&load_workflow(&other).unwrap()), value(&updated));
}

#[test]
fn directories_cannot_be_opened_or_updated_as_workflow_files() {
    let directory = tempfile::tempdir().unwrap();
    let store = WorkflowFileStore::new(directory.path().join("recent.json"));
    assert_eq!(
        store.open(directory.path()).unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(
        store
            .save(directory.path(), &workflow(), Some("revision"))
            .unwrap_err()
            .kind(),
        ErrorKind::SourceProtected
    );
    assert!(store.recent().is_empty());
}

#[cfg(any(unix, windows))]
#[test]
fn symlink_replacement_is_rejected_before_resolving_its_matching_revision_target() {
    let directory = tempfile::tempdir().unwrap();
    let store = WorkflowFileStore::new(directory.path().join("recent.json"));
    let path = directory.path().join("opened.json");
    let saved = store.save(&path, &workflow(), None).unwrap();
    let target = directory.path().join("external.json");
    let before = fs::read(&path).unwrap();
    fs::write(&target, &before).unwrap();
    fs::remove_file(&path).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &path).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_file(&target, &path) {
        if error.kind() == std::io::ErrorKind::PermissionDenied
            || error.raw_os_error() == Some(1314)
        {
            eprintln!(
                "SKIP file-symlink regression: Windows symlink privilege unavailable: {error}"
            );
            return;
        }
        panic!("cannot create test file symlink: {error}");
    }
    assert_eq!(
        hash(&target),
        saved.revision,
        "target matches the old token"
    );
    let mut changed = workflow();
    changed.name = "must not overwrite external target".into();
    assert_eq!(
        store.open(&path).unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(
        store
            .save(&path, &changed, Some(&saved.revision))
            .unwrap_err()
            .kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(
        store.save(&path, &changed, None).unwrap_err().kind(),
        ErrorKind::OutputConflict
    );
    assert!(
        fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(&target).unwrap(), before);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 3);
}

#[cfg(windows)]
#[test]
fn windows_reparse_entry_is_rejected_without_symlink_privilege() {
    let directory = tempfile::tempdir().unwrap();
    let store = WorkflowFileStore::new(directory.path().join("recent.json"));
    let outside = directory.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let target = outside.join("external.json");
    imag2_app::save_workflow(&target, &workflow()).unwrap();
    let before = fs::read(&target).unwrap();
    let link = directory.path().join("junction.json");
    let status = std::process::Command::new("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&outside)
        .status()
        .unwrap();
    assert!(status.success(), "cannot create test junction");
    assert_eq!(
        store.open(&link).unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(
        store
            .save(&link, &workflow(), Some(&hash(&target)))
            .unwrap_err()
            .kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(fs::read(&target).unwrap(), before);
    assert!(store.recent().is_empty());
}
