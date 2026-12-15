use imag2_app::{
    ErrorKind, NodeKind, PresetLibrary, SCHEMA_VERSION, Workflow, load_workflow, save_workflow,
};
use serde_json::{Value, json};
use std::{fs, path::Path, sync::Arc};

fn workflow() -> Workflow {
    let mut workflow = Workflow::example();
    workflow.name = "内部工作流 · 原样保留".into();
    workflow.nodes[2].id = "web-preview_01".into();
    let mut second = workflow.nodes[2].clone();
    second.id = "archive_JPEG".into();
    second.inputs = vec![workflow.nodes[0].id.clone()];
    workflow.nodes.push(second);
    workflow
}

fn value(workflow: &Workflow) -> Value {
    serde_json::to_value(workflow).unwrap()
}

fn branch_ids(workflow: &Workflow) -> Vec<String> {
    imag2_engine::compile_workflow(workflow)
        .unwrap()
        .branches
        .into_iter()
        .map(|branch| branch.id)
        .collect()
}

#[test]
fn roots_are_explicit_lazy_and_default_to_roaming_app_data() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("custom").join("presets");
    let library = PresetLibrary::new(&root);
    assert_eq!(library.root(), root);
    assert!(library.list().unwrap().is_empty());
    assert!(!root.exists(), "listing must not create a missing root");

    match std::env::var_os("APPDATA").filter(|value| !value.is_empty()) {
        Some(app_data) => assert_eq!(
            PresetLibrary::from_app_data().unwrap().root(),
            Path::new(&app_data).join("imag2").join("presets")
        ),
        None => assert_eq!(
            PresetLibrary::from_app_data().unwrap_err().kind(),
            ErrorKind::InvalidRequest
        ),
    }
    assert_eq!(
        PresetLibrary::new("").list().unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
    let file_root = directory.path().join("file-root");
    fs::write(&file_root, b"not a directory").unwrap();
    assert_eq!(
        PresetLibrary::new(file_root).list().unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
}

#[test]
fn unicode_lifecycle_keeps_workflow_name_graph_and_branch_ids() {
    let directory = tempfile::tempdir().unwrap();
    let library = PresetLibrary::new(directory.path().join("library"));
    let original = workflow();
    let created = library.create("网页 · 质量90", &original).unwrap();
    assert_eq!(created.name, "网页 · 质量90");
    assert_eq!(
        created.workflow_name.as_deref(),
        Some(original.name.as_str())
    );
    assert!(created.diagnostic.is_none());
    assert_eq!(
        value(&library.load(&created.name).unwrap()),
        value(&original)
    );
    let before = fs::read(&created.path).unwrap();

    let renamed = library.rename(&created.name, "归档.v2").unwrap();
    assert_eq!(renamed.name, "归档.v2");
    assert!(!created.path.exists());
    assert_eq!(fs::read(&renamed.path).unwrap(), before);
    let loaded = library.load(&renamed.name).unwrap();
    assert_eq!(value(&loaded), value(&original));
    assert_eq!(branch_ids(&loaded), ["web-preview_01", "archive_JPEG"]);
    let no_op = library.rename(&renamed.name, &renamed.name).unwrap();
    assert_eq!(no_op.path, renamed.path);

    let exported = directory.path().join("exported").join("共享预设.json");
    library.export(&renamed.name, &exported).unwrap();
    assert_eq!(value(&load_workflow(&exported).unwrap()), value(&original));
    let imported = library.import("导入副本", &exported).unwrap();
    assert_eq!(
        value(&library.load(&imported.name).unwrap()),
        value(&original)
    );
    let listed = library.list().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|entry| entry.diagnostic.is_none()));
    library.delete(&renamed.name).unwrap();
    library.delete(&imported.name).unwrap();
    assert!(library.list().unwrap().is_empty());
    assert!(exported.exists());
}

#[test]
fn create_import_rename_and_export_never_clobber_even_damaged_files() {
    let directory = tempfile::tempdir().unwrap();
    let library = PresetLibrary::new(directory.path());
    library.create("original", &workflow()).unwrap();
    let source = directory.path().join("original.json");
    let original_bytes = fs::read(&source).unwrap();
    let damaged = directory.path().join("occupied.json");
    fs::write(&damaged, b"keep this damaged preset").unwrap();
    let export = directory.path().join("existing-export.json");
    fs::write(&export, b"keep this user file").unwrap();

    for result in [
        library.create("occupied", &workflow()),
        library.create("ORIGINAL", &workflow()),
        library.import("occupied", &source),
        library.rename("original", "occupied"),
        library.rename("original", "ORIGINAL"),
    ] {
        assert_eq!(result.unwrap_err().kind(), ErrorKind::OutputConflict);
    }
    assert_eq!(
        library.export("original", &export).unwrap_err().kind(),
        ErrorKind::OutputConflict
    );
    assert_eq!(fs::read(source).unwrap(), original_bytes);
    assert_eq!(fs::read(damaged).unwrap(), b"keep this damaged preset");
    assert_eq!(fs::read(export).unwrap(), b"keep this user file");
}

#[test]
fn concurrent_create_has_one_winner_and_preserves_the_winners_complete_document() {
    let directory = tempfile::tempdir().unwrap();
    let library = PresetLibrary::new(directory.path().join("new-library"));
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let results = std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for index in 0..8 {
            let library = library.clone();
            let barrier = Arc::clone(&barrier);
            workers.push(scope.spawn(move || {
                let mut document = workflow();
                document.name = format!("writer-{index}");
                barrier.wait();
                library.create("one-slot", &document).map(|_| document.name)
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
    let loaded = library.load("one-slot").unwrap();
    assert_eq!(&loaded.name, winners[0]);
    assert_eq!(branch_ids(&loaded), ["web-preview_01", "archive_JPEG"]);
    assert_eq!(fs::read_dir(library.root()).unwrap().count(), 1);
}

#[test]
fn every_name_action_rejects_traversal_controls_and_windows_devices_without_mutation() {
    let directory = tempfile::tempdir().unwrap();
    let library = PresetLibrary::new(directory.path().join("library"));
    let source = directory.path().join("source.json");
    save_workflow(&source, &workflow()).unwrap();
    let kept = library.create("kept", &workflow()).unwrap();
    let before = fs::read(&kept.path).unwrap();
    let destination = directory.path().join("should-not-export.json");
    let long = "a".repeat(251);
    let unicode_long = "界".repeat(84);
    for name in [
        "",
        ".",
        "..",
        "../escape",
        "..\\escape",
        "a/b",
        "a\\b",
        "/absolute",
        "C:\\absolute",
        "C:relative",
        "\\\\server\\share",
        "a:stream",
        " leading",
        "trailing ",
        "trailing.",
        "line\nbreak",
        "nul\0byte",
        "tab\tname",
        "a<b",
        "a>b",
        "a\"b",
        "a|b",
        "a?b",
        "a*b",
        "CON",
        "con.txt",
        "CON .txt",
        "PRN",
        "AUX",
        "NUL",
        "COM1",
        "com9.txt",
        "LPT1",
        "lpt9.other",
        "COM¹",
        "com².log",
        "COM³",
        "LPT¹",
        "LPT².txt",
        "lpt³",
        "CLOCK$",
        "CONIN$",
        "CONOUT$",
        &long,
        &unicode_long,
    ] {
        assert_eq!(
            library.create(name, &workflow()).unwrap_err().kind(),
            ErrorKind::InvalidRequest,
            "create {name:?}"
        );
        assert_eq!(
            library.load(name).unwrap_err().kind(),
            ErrorKind::InvalidRequest,
            "load {name:?}"
        );
        assert_eq!(
            library.rename("kept", name).unwrap_err().kind(),
            ErrorKind::InvalidRequest,
            "rename to {name:?}"
        );
        assert_eq!(
            library.rename(name, "renamed").unwrap_err().kind(),
            ErrorKind::InvalidRequest,
            "rename from {name:?}"
        );
        assert_eq!(
            library.delete(name).unwrap_err().kind(),
            ErrorKind::InvalidRequest,
            "delete {name:?}"
        );
        assert_eq!(
            library.import(name, &source).unwrap_err().kind(),
            ErrorKind::InvalidRequest,
            "import {name:?}"
        );
        assert_eq!(
            library.export(name, &destination).unwrap_err().kind(),
            ErrorKind::InvalidRequest,
            "export {name:?}"
        );
    }
    assert_eq!(fs::read(&kept.path).unwrap(), before);
    assert_eq!(library.list().unwrap().len(), 1);
    assert!(!destination.exists());
    assert!(!directory.path().join("escape.json").exists());
}

#[test]
fn safe_unicode_dotted_and_device_like_names_remain_usable() {
    let directory = tempfile::tempdir().unwrap();
    let library = PresetLibrary::new(directory.path());
    for name in [
        "中文 · 预设",
        "web.v2",
        "console",
        "auxiliary",
        "nul-safe",
        "COM10",
        "LPT0",
    ] {
        let entry = library.create(name, &workflow()).unwrap();
        assert_eq!(entry.name, name);
        assert_eq!(value(&library.load(name).unwrap()), value(&workflow()));
    }
}

#[test]
fn bad_presets_are_diagnosed_individually_and_do_not_hide_valid_or_legacy_items() {
    let directory = tempfile::tempdir().unwrap();
    let library = PresetLibrary::new(directory.path());
    library.create("a-valid", &workflow()).unwrap();
    fs::write(directory.path().join("b-malformed.json"), b"{ broken JSON").unwrap();
    let mut future = value(&workflow());
    future["schema_version"] = json!(SCHEMA_VERSION + 1);
    fs::write(
        directory.path().join("c-future.json"),
        serde_json::to_vec(&future).unwrap(),
    )
    .unwrap();
    let mut graph = value(&workflow());
    graph["nodes"][2]["inputs"] = json!(["missing-node"]);
    fs::write(
        directory.path().join("d-graph.json"),
        serde_json::to_vec(&graph).unwrap(),
    )
    .unwrap();
    let mut parameter = value(&workflow());
    parameter["nodes"][1]["kind"]["operation"]["width"] = json!(0);
    fs::write(
        directory.path().join("e-parameter.json"),
        serde_json::to_vec(&parameter).unwrap(),
    )
    .unwrap();
    let oversized = fs::File::create(directory.path().join("f-oversized.json")).unwrap();
    oversized.set_len(4 * 1024 * 1024 + 1).unwrap();
    fs::create_dir(directory.path().join("g-directory.json")).unwrap();
    let mut legacy = value(&workflow());
    legacy["schema_version"] = json!(1);
    fs::write(
        directory.path().join("h-legacy.JSON"),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    fs::write(directory.path().join("ignored.txt"), b"not a preset").unwrap();
    fs::create_dir(directory.path().join("nested")).unwrap();
    save_workflow(
        &directory.path().join("nested").join("hidden.json"),
        &workflow(),
    )
    .unwrap();

    let entries = library.list().unwrap();
    assert_eq!(entries.len(), 8);
    assert_eq!(entries[0].name, "a-valid");
    for entry in &entries[1..7] {
        let diagnostic = entry
            .diagnostic
            .as_ref()
            .expect("bad entry needs a diagnostic");
        assert!(!diagnostic.message.is_empty());
        assert!(
            diagnostic
                .message
                .contains(&entry.path.display().to_string())
        );
        assert!(entry.workflow_name.is_none());
    }
    assert!(entries[7].diagnostic.is_none());
    assert_eq!(
        library.load("h-legacy").unwrap().schema_version,
        SCHEMA_VERSION
    );
    assert_eq!(value(&library.load("a-valid").unwrap()), value(&workflow()));
    let renamed = library.rename("b-malformed", "recovered-name").unwrap();
    assert!(renamed.diagnostic.is_some());
    assert_eq!(fs::read(&renamed.path).unwrap(), b"{ broken JSON");
    library.delete("recovered-name").unwrap();
    assert!(!renamed.path.exists());
    assert!(library.load("a-valid").is_ok());
}

#[test]
fn bom_v1_import_and_export_migrate_without_changing_any_node_branch_or_policy() {
    let directory = tempfile::tempdir().unwrap();
    let original = workflow();
    let mut legacy = value(&original);
    legacy["schema_version"] = json!(1);
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend(serde_json::to_vec_pretty(&legacy).unwrap());
    let source = directory.path().join("legacy-source.json");
    fs::write(&source, &bytes).unwrap();
    let library = PresetLibrary::new(directory.path().join("library"));
    let imported = library.import("旧版预设", &source).unwrap();
    let loaded = library.load(&imported.name).unwrap();
    assert_eq!(value(&loaded), value(&original));
    assert_eq!(branch_ids(&loaded), ["web-preview_01", "archive_JPEG"]);
    assert_eq!(fs::read(&source).unwrap(), bytes);
    let persisted: Value = serde_json::from_slice(&fs::read(&imported.path).unwrap()).unwrap();
    assert_eq!(persisted, value(&original));
    let destination = directory.path().join("upgraded.json");
    library.export(&imported.name, &destination).unwrap();
    assert_eq!(
        value(&load_workflow(&destination).unwrap()),
        value(&original)
    );
    let NodeKind::Export { export } = &loaded.nodes[2].kind else {
        panic!("export")
    };
    assert_eq!(export.naming, "{stem}_{branch}.{ext}");
}

#[test]
fn invalid_import_and_create_leave_a_missing_library_uncreated() {
    let directory = tempfile::tempdir().unwrap();
    let library = PresetLibrary::new(directory.path().join("library"));
    let mut invalid = workflow();
    invalid.nodes[2].inputs = vec!["missing".into()];
    assert_eq!(
        library.create("invalid", &invalid).unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
    let source = directory.path().join("invalid.json");
    fs::write(&source, serde_json::to_vec(&invalid).unwrap()).unwrap();
    assert_eq!(
        library.import("invalid", &source).unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
    let mut oversized = workflow();
    oversized.name = "x".repeat(4 * 1024 * 1024);
    let error = library.create("oversized", &oversized).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    assert!(error.to_string().contains("preset exceeds 4 MiB"));
    assert!(!library.root().exists());
}

#[test]
fn workflow_read_limit_accepts_exactly_four_mib_and_rejects_one_extra_byte() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("boundary.json");
    let mut bytes = serde_json::to_vec(&workflow()).unwrap();
    bytes.resize(4 * 1024 * 1024, b' ');
    fs::write(&path, &bytes).unwrap();
    assert_eq!(value(&load_workflow(&path).unwrap()), value(&workflow()));
    bytes.push(b' ');
    fs::write(&path, &bytes).unwrap();
    let error = load_workflow(&path).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    assert!(error.to_string().contains("preset exceeds 4 MiB"));
}

#[test]
fn export_size_checks_the_pretty_document_and_final_newline_before_writing() {
    const LIMIT: usize = 4 * 1024 * 1024;
    let directory = tempfile::tempdir().unwrap();
    let library = PresetLibrary::new(directory.path().join("library"));
    fs::create_dir(library.root()).unwrap();
    // Grow one ASCII string to put pretty output, including its saved newline,
    // exactly on the limit while its compact library input stays below it.
    let mut document = workflow();
    document.name.clear();
    let overhead = serde_json::to_vec_pretty(&document).unwrap().len() + 1;
    document.name = "x".repeat(LIMIT - overhead);
    let source = library.root().join("boundary.json");
    let compact = serde_json::to_vec(&document).unwrap();
    assert!(compact.len() < LIMIT);
    fs::write(&source, compact).unwrap();
    let destination = directory.path().join("exact-limit.json");
    library.export("boundary", &destination).unwrap();
    assert_eq!(fs::metadata(&destination).unwrap().len(), LIMIT as u64);
    let reloaded = load_workflow(&destination).unwrap();
    assert_eq!(value(&reloaded), value(&document));
    assert_eq!(branch_ids(&reloaded), ["web-preview_01", "archive_JPEG"]);

    document.name.push('x');
    let compact = serde_json::to_vec(&document).unwrap();
    assert!(compact.len() < LIMIT, "input must remain loadable");
    fs::write(&source, &compact).unwrap();
    assert!(library.load("boundary").is_ok());
    let rejected = directory.path().join("uncreated").join("oversized.json");
    let error = library.export("boundary", &rejected).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    assert!(error.to_string().contains("preset exceeds 4 MiB"));
    assert!(!rejected.exists());
    assert!(!rejected.parent().unwrap().exists());
    assert_eq!(fs::read(&source).unwrap(), compact);

    let existing = directory.path().join("occupied.json");
    fs::write(&existing, b"keep existing user file").unwrap();
    assert!(library.export("boundary", &existing).is_err());
    assert_eq!(fs::read(existing).unwrap(), b"keep existing user file");
}

#[cfg(unix)]
#[test]
fn links_in_entries_roots_and_root_ancestors_are_not_followed() {
    use std::os::unix::fs::symlink;
    let directory = tempfile::tempdir().unwrap();
    let outside = directory.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let source = outside.join("external.json");
    save_workflow(&source, &workflow()).unwrap();
    let original = fs::read(&source).unwrap();
    let root = directory.path().join("library");
    fs::create_dir(&root).unwrap();
    symlink(&source, root.join("linked.json")).unwrap();
    let library = PresetLibrary::new(&root);
    assert_eq!(
        library.list().unwrap()[0].diagnostic.as_ref().unwrap().kind,
        ErrorKind::SourceProtected
    );
    assert_eq!(
        library.load("linked").unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(
        library.rename("linked", "renamed").unwrap_err().kind(),
        ErrorKind::SourceProtected
    );
    assert_eq!(
        library.create("linked", &workflow()).unwrap_err().kind(),
        ErrorKind::OutputConflict
    );
    library.delete("linked").unwrap();
    assert_eq!(fs::read(&source).unwrap(), original);

    let alias = directory.path().join("root-alias");
    symlink(&outside, &alias).unwrap();
    for unsafe_root in [alias.clone(), alias.join("nested")] {
        let library = PresetLibrary::new(unsafe_root);
        assert_eq!(
            library.list().unwrap_err().kind(),
            ErrorKind::SourceProtected
        );
        assert_eq!(
            library.create("escape", &workflow()).unwrap_err().kind(),
            ErrorKind::SourceProtected
        );
    }
    assert!(!outside.join("escape.json").exists());
    assert!(!outside.join("nested").exists());
}
