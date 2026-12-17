use imag2_app::{
    EncoderConfig, ErrorKind, NodeKind, SCHEMA_VERSION, Workflow, load_workflow, save_workflow,
};
use serde_json::{Value, json};

fn document(version: u32, encoder: Value) -> Value {
    let mut value = serde_json::to_value(Workflow::example()).unwrap();
    value["schema_version"] = json!(version);
    value["name"] = json!("旧预设 · 保持参数");
    value["nodes"][2]["kind"]["export"]["encoder"] = encoder;
    value
}

fn load(value: &Value, bom: bool) -> imag2_app::Result<Workflow> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("预设.json");
    let mut data = if bom {
        b"\xEF\xBB\xBF".to_vec()
    } else {
        Vec::new()
    };
    data.extend(serde_json::to_vec(value).unwrap());
    std::fs::write(&path, data).unwrap();
    load_workflow(&path)
}

#[test]
fn load_migrates_v1_with_or_without_bom_and_save_writes_current_schema() {
    let legacy = document(
        1,
        json!({"format": "jpeg", "quality": 73, "background": [17, 91, 203]}),
    );
    for bom in [false, true] {
        let loaded = load(&legacy, bom).unwrap();
        assert_eq!(loaded.schema_version, SCHEMA_VERSION);
        let mut expected = legacy.clone();
        expected["schema_version"] = json!(SCHEMA_VERSION);
        assert_eq!(serde_json::to_value(&loaded).unwrap(), expected);
        let directory = tempfile::tempdir().unwrap();
        let saved = directory.path().join("migrated.json");
        save_workflow(&saved, &loaded).unwrap();
        let saved_json: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
        assert_eq!(saved_json, expected);
        assert_eq!(
            serde_json::to_value(load_workflow(&saved).unwrap()).unwrap(),
            expected
        );
    }
}

#[test]
fn ordinary_jxl_load_round_trips_and_validates_all_parameters() {
    for lossless in [false, true] {
        let current = document(
            SCHEMA_VERSION,
            json!({
                "format": "jxl", "quality": 67, "lossless": lossless, "effort": 9
            }),
        );
        let loaded = load(&current, true).unwrap();
        let NodeKind::Export { export } = &loaded.nodes[2].kind else {
            panic!("export")
        };
        assert!(
            matches!(export.encoder, EncoderConfig::Jxl { quality: 67, lossless: value, effort: 9 } if value == lossless)
        );
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ordinary-jxl.json");
        save_workflow(&path, &loaded).unwrap();
        assert_eq!(
            serde_json::to_value(load_workflow(&path).unwrap()).unwrap(),
            current
        );

        let mut disguised = current.clone();
        disguised["schema_version"] = json!(1);
        let error = load(&disguised, false).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest);
        assert!(
            error
                .to_string()
                .contains("jxl requires workflow schema version 2")
        );

        for (field, value) in [
            ("quality", 0),
            ("quality", 101),
            ("effort", 0),
            ("effort", 10),
        ] {
            let mut invalid = current.clone();
            invalid["nodes"][2]["kind"]["export"]["encoder"][field] = json!(value);
            assert_eq!(
                load(&invalid, false).unwrap_err().kind(),
                ErrorKind::InvalidRequest
            );
        }
    }
}

#[test]
fn load_keeps_strict_unknown_version_and_graph_validation_after_migration() {
    for version in 1..=SCHEMA_VERSION {
        let base = document(version, json!({"format": "tiff"}));
        for pointer in ["", "/nodes/0/kind", "/nodes/2/kind/export/encoder"] {
            let mut unknown = base.clone();
            unknown.pointer_mut(pointer).unwrap()["unknown"] = json!(true);
            let error = load(&unknown, false).unwrap_err();
            assert!(error.to_string().contains("unknown field"));
            assert!(error.to_string().contains("预设.json"));
        }
        let mut invalid_graph = base;
        invalid_graph["nodes"][2]["inputs"] = json!(["missing"]);
        assert!(
            load(&invalid_graph, false)
                .unwrap_err()
                .to_string()
                .contains("nonexistent input")
        );
    }
    let future = document(SCHEMA_VERSION + 1, json!({"format": "tiff"}));
    assert!(
        load(&future, false)
            .unwrap_err()
            .to_string()
            .contains("unsupported workflow schema version")
    );
}

#[test]
fn shipped_v3_and_v4_examples_load_as_current_without_changing_parameters() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut count = 0;
    let mut ordinary_lossless = false;
    for entry in std::fs::read_dir(examples).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let mut expected: Workflow = serde_json::from_slice(&bytes).unwrap();
        let uses_cfa = expected.nodes.iter().any(|node| {
            matches!(
                &node.kind,
                NodeKind::Export { export } if matches!(export.encoder,
                    EncoderConfig::DngCfaJxl { .. } | EncoderConfig::DngCfaRestore)
            )
        });
        assert!(
            expected.schema_version == 4 || (!uses_cfa && expected.schema_version == 3),
            "{}",
            path.display()
        );
        let workflow = load_workflow(&path).unwrap();
        assert_eq!(workflow.schema_version, SCHEMA_VERSION);
        expected.schema_version = SCHEMA_VERSION;
        assert_eq!(
            serde_json::to_value(&workflow).unwrap(),
            serde_json::to_value(expected).unwrap(),
            "{}",
            path.display()
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        ordinary_lossless |= workflow.nodes.iter().any(|node| matches!(
            &node.kind,
            NodeKind::Export { export } if matches!(export.encoder, EncoderConfig::Jxl { lossless: true, .. })
        ));
        count += 1;
    }
    assert!(count >= 7);
    assert!(ordinary_lossless, "missing ordinary lossless JXL example");
}
