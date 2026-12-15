use imag2_core::{
    EncoderConfig, ErrorKind, NodeKind, SCHEMA_VERSION, Workflow, migrate_workflow_json,
    workflow_schema,
};
use serde_json::{Value, json};

fn document(version: u32, encoder: Value) -> Value {
    let mut value = serde_json::to_value(Workflow::example()).unwrap();
    value["schema_version"] = json!(version);
    value["name"] = json!("预设往返 · 参数保持");
    value["nodes"][2]["kind"]["export"]["encoder"] = encoder;
    value
}

fn migrate(value: &Value) -> imag2_core::Result<Workflow> {
    migrate_workflow_json(&serde_json::to_vec(value).unwrap())
}

#[test]
fn v1_migration_changes_only_the_version_for_every_legacy_encoder() {
    for encoder in [
        json!({"format": "jpeg", "quality": 73, "background": [17, 91, 203]}),
        json!({"format": "png", "compression": "best"}),
        json!({"format": "webp_lossless"}),
        json!({"format": "tiff"}),
        json!({"format": "jpeg_to_jxl", "effort": 9}),
        json!({"format": "jxl_to_jpeg"}),
        json!({"format": "dng_jxl", "effort": 3}),
        json!({"format": "avif", "quality": 81, "bit_depth": 10, "chroma": "cs444", "speed": "quality"}),
        json!({"format": "heic", "quality": 62, "bit_depth": 8, "chroma": "cs420", "speed": "fast"}),
    ] {
        let mut legacy = document(1, encoder);
        legacy["nodes"][2]["kind"]["export"]["metadata"] = json!("remove_gps");
        legacy["nodes"][2]["kind"]["export"]["color"] = json!("preserve_icc");
        legacy["nodes"][2]["kind"]["export"]["backend"] = json!("vips");
        legacy["nodes"][2]["kind"]["export"]["naming"] = json!("{index}-{stem}.{ext}");
        let migrated = migrate(&legacy).unwrap();
        assert_eq!(migrated.schema_version, SCHEMA_VERSION);
        legacy["schema_version"] = json!(SCHEMA_VERSION);
        assert_eq!(serde_json::to_value(migrated).unwrap(), legacy);
    }
}

#[test]
fn v2_migration_preserves_jxl_and_operation_parameters() {
    let mut legacy = document(
        2,
        json!({"format": "jxl", "quality": 74, "lossless": false, "effort": 4}),
    );
    legacy["nodes"][1]["kind"]["operation"] = json!({
        "type": "resize", "width": 711, "height": 483, "fit": "inside", "upscale": true
    });
    legacy["nodes"][2]["kind"]["export"]["backend"] = json!("vips");
    let migrated = migrate(&legacy).unwrap();
    legacy["schema_version"] = json!(SCHEMA_VERSION);
    assert_eq!(serde_json::to_value(migrated).unwrap(), legacy);
}

#[test]
fn native_vips_operations_and_encoders_require_v3() {
    let mut operation = document(3, json!({"format": "tiff"}));
    operation["nodes"][1]["kind"]["operation"] = json!({
        "type": "vips", "name": "smartcrop", "args": {"width": "128", "height": "128"}
    });
    let encoder = document(
        3,
        json!({"format": "vips", "name": "webpsave", "args": {"Q": "85"}}),
    );
    for mut value in [operation, encoder] {
        let migrated = migrate(&value).unwrap();
        value["schema_version"] = json!(SCHEMA_VERSION);
        assert_eq!(serde_json::to_value(migrated).unwrap(), value);
        for version in [1, 2] {
            value["schema_version"] = json!(version);
            let error = migrate(&value).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidRequest);
            assert!(error.to_string().contains("workflow schema version 3"));
        }
    }
}

#[test]
fn cfa_archive_and_restore_require_v4_and_round_trip_exactly() {
    assert_eq!(SCHEMA_VERSION, 4);
    for (encoder, wire) in [
        (
            EncoderConfig::DngCfaJxl { effort: 9 },
            json!({"format": "dng_cfa_jxl", "effort": 9}),
        ),
        (
            EncoderConfig::DngCfaRestore,
            json!({"format": "dng_cfa_restore"}),
        ),
    ] {
        assert_eq!(encoder.extension(), "dng");
        assert!(encoder.is_dng_archive() && encoder.is_reconstruction());
        encoder.validate().unwrap();
        assert_eq!(serde_json::to_value(encoder).unwrap(), wire);
        let value = document(4, wire.clone());
        assert_eq!(
            serde_json::to_value(migrate(&value).unwrap()).unwrap(),
            value
        );
        for version in 1..=3 {
            let mut legacy = document(version, json!({"format": "dng_jxl", "effort": 7}));
            let mut extra = value["nodes"][2].clone();
            extra["id"] = json!("cfa");
            legacy["nodes"].as_array_mut().unwrap().push(extra);
            let error = migrate(&legacy).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidRequest);
            assert!(error.to_string().contains("workflow schema version 4"));
        }
    }
}

#[test]
fn cfa_effort_is_required_only_for_encoding_and_bounded() {
    for effort in [0, 1, 9, 10, 255] {
        let encoder = EncoderConfig::DngCfaJxl { effort };
        assert_eq!(encoder.validate().is_ok(), (1..=9).contains(&effort));
    }
    for invalid in [
        json!({"format": "dng_cfa_jxl"}),
        json!({"format": "dng_cfa_jxl", "effort": 1, "lossless": false}),
        json!({"format": "dng_cfa_restore", "effort": 1}),
    ] {
        assert!(migrate(&document(4, invalid)).is_err());
    }
}

#[test]
fn ordinary_jxl_requires_at_least_v2_even_when_hidden_in_an_extra_export() {
    let encoder = json!({"format": "jxl", "quality": 67, "lossless": true, "effort": 9});
    let current = document(SCHEMA_VERSION, encoder.clone());
    assert_eq!(
        serde_json::to_value(migrate(&current).unwrap()).unwrap(),
        current
    );
    let legacy = document(1, encoder);
    let error = migrate(&legacy).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    assert!(
        error
            .to_string()
            .contains("jxl requires workflow schema version 2")
    );

    let mut mixed = document(1, json!({"format": "tiff"}));
    let mut hidden = legacy["nodes"][2].clone();
    hidden["id"] = json!("hidden");
    mixed["nodes"].as_array_mut().unwrap().push(hidden);
    assert!(migrate(&mixed).is_err());
}

#[test]
fn unknown_fields_remain_rejected_at_every_contract_level_in_all_versions() {
    for version in 1..=SCHEMA_VERSION {
        let base = document(version, json!({"format": "png", "compression": "fast"}));
        for path in [
            "",
            "/nodes/0",
            "/nodes/0/kind",
            "/nodes/1/kind/operation",
            "/nodes/2/kind/export",
            "/nodes/2/kind/export/encoder",
        ] {
            let mut value = base.clone();
            value.pointer_mut(path).unwrap()["future_field"] = json!(true);
            let error = migrate(&value).expect_err(path);
            assert!(
                error.to_string().contains("unknown field"),
                "{path}: {error}"
            );
        }
        for encoder in ["webp_lossless", "tiff", "jxl_to_jpeg"] {
            let value = document(version, json!({"format": encoder, "unexpected": true}));
            assert!(
                migrate(&value)
                    .unwrap_err()
                    .to_string()
                    .contains("unknown field")
            );
        }
        let mut grayscale = base.clone();
        grayscale["nodes"][1]["kind"]["operation"] = json!({
            "type": "grayscale", "unexpected": true
        });
        assert!(
            migrate(&grayscale)
                .unwrap_err()
                .to_string()
                .contains("unknown field")
        );
    }
    let mut jxl = document(
        SCHEMA_VERSION,
        json!({"format": "jxl", "quality": 100, "lossless": false, "effort": 1}),
    );
    jxl["nodes"][2]["kind"]["export"]["encoder"]["distance"] = json!(1.0);
    assert!(
        migrate(&jxl)
            .unwrap_err()
            .to_string()
            .contains("unknown field")
    );
}

#[test]
fn missing_invalid_old_and_future_versions_never_default_to_current() {
    let base = document(SCHEMA_VERSION, json!({"format": "tiff"}));
    for version in [json!(0), json!(SCHEMA_VERSION + 1), json!(u32::MAX)] {
        let mut value = base.clone();
        value["schema_version"] = version;
        let error = migrate(&value).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest);
        assert!(
            error
                .to_string()
                .contains("unsupported workflow schema version")
        );
    }
    for version in [json!(-1), json!(1.5), json!("1"), Value::Null] {
        let mut value = base.clone();
        value["schema_version"] = version;
        assert!(migrate(&value).is_err());
    }
    let mut missing = base;
    missing.as_object_mut().unwrap().remove("schema_version");
    assert!(migrate(&missing).is_err());
    assert!(migrate_workflow_json(br#"{"schema_version":1,"schema_version":2}"#).is_err());
}

#[test]
fn jxl_ranges_apply_to_both_lossy_and_lossless_settings() {
    for lossless in [false, true] {
        for quality in [1, 100] {
            for effort in [1, 9] {
                let encoder = EncoderConfig::Jxl {
                    quality,
                    lossless,
                    effort,
                };
                encoder.validate().unwrap();
                assert_eq!(encoder.extension(), "jxl");
                assert!(!encoder.is_reconstruction());
            }
        }
        for quality in [0, 101, 255] {
            let error = EncoderConfig::Jxl {
                quality,
                lossless,
                effort: 7,
            }
            .validate()
            .unwrap_err();
            assert!(error.to_string().contains("quality must be 1..100"));
        }
        for effort in [0, 10, 255] {
            let error = EncoderConfig::Jxl {
                quality: 90,
                lossless,
                effort,
            }
            .validate()
            .unwrap_err();
            assert!(error.to_string().contains("effort must be 1..9"));
        }
    }
}

#[test]
fn jxl_wire_contract_requires_all_three_typed_parameters() {
    let encoder = json!({"format": "jxl", "quality": 81, "lossless": false, "effort": 3});
    for field in ["quality", "lossless", "effort"] {
        let mut missing = encoder.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(migrate(&document(SCHEMA_VERSION, missing)).is_err());
    }
    for (field, value) in [
        ("quality", json!(256)),
        ("quality", json!(1.5)),
        ("effort", json!(-1)),
        ("lossless", json!("true")),
    ] {
        let mut malformed = encoder.clone();
        malformed[field] = value;
        assert!(migrate(&document(SCHEMA_VERSION, malformed)).is_err());
    }
    let loaded = migrate(&document(SCHEMA_VERSION, encoder)).unwrap();
    assert!(matches!(loaded.nodes[2].kind, NodeKind::Export { .. }));
    let schema = workflow_schema();
    let variants = schema["definitions"]["EncoderConfig"]["oneOf"]
        .as_array()
        .unwrap();
    let ordinary = variants
        .iter()
        .find(|variant| variant["properties"]["format"]["enum"] == json!(["jxl"]))
        .unwrap();
    assert_eq!(ordinary["properties"]["quality"]["minimum"], json!(1.0));
    assert_eq!(ordinary["properties"]["quality"]["maximum"], json!(100.0));
    assert_eq!(ordinary["properties"]["effort"]["minimum"], json!(1.0));
    assert_eq!(ordinary["properties"]["effort"]["maximum"], json!(9.0));
}
