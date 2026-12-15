use crate::{
    controls::{field_choices, field_help},
    forms::*,
    move_item, vips_ui,
};
use gpui_kit::component::select::SelectItem;
use imag2_app::{BackendPreference, ColorPolicy, MetadataPolicy, vips};

#[test]
fn category_totals_match_searchable_catalog_and_individual_groups() {
    use std::collections::BTreeSet;
    type Choices = fn(&str) -> Vec<crate::PickerItem>;
    for (kind, choices) in [
        ("load", vips_ui::loaders as Choices),
        ("action", vips_ui::actions),
        ("save", vips_ui::formats),
    ] {
        let all = choices(vips_ui::ALL);
        let keys = all
            .iter()
            .map(|item| item.value.clone())
            .collect::<BTreeSet<_>>();
        assert_eq!(keys.len(), all.len());
        let mut union = BTreeSet::new();
        if kind == "load" {
            union.insert(vips_ui::AUTO.to_string());
        }
        for group in vips_ui::categories(kind) {
            let entries = choices(&group.value);
            assert!(!entries.is_empty());
            assert!(group.title.ends_with(&format!("· {}", entries.len())));
            if group.value != vips_ui::ALL {
                for entry in entries {
                    assert!(union.insert(entry.value));
                }
            }
        }
        assert_eq!(keys, union);
        for spec in vips::catalog().iter().filter(|spec| spec.kind == kind) {
            let key = if kind == "action" {
                format!("vips:{}", spec.name)
            } else {
                spec.name.clone()
            };
            let item = all.iter().find(|item| item.value == key).unwrap();
            assert!(choices(&spec.category).iter().any(|i| i.value == key));
            assert!(item.matches(&spec.name.to_uppercase()));
            assert!(item.matches(&spec.label));
            if kind == "save" {
                assert!(item.matches(&format!(".{}", spec.extension)));
            }
        }
    }
}

#[test]
fn visible_optional_fields_preserve_omission_and_explicit_choices() {
    for spec in vips::catalog().iter().filter(|spec| spec.kind == "save") {
        let format = OutputFormat::Vips(&spec.name);
        let values = format.default_values();
        let EncoderConfig::Vips { args, .. } = format.read(&values).unwrap() else {
            panic!("{}", spec.name)
        };
        assert_eq!(args, spec.defaults());
        for (field, value) in format.fields().iter().zip(&values) {
            let arg = field.arg.unwrap();
            if !arg.required {
                assert!(value.is_empty(), "{}.{}", spec.name, arg.name);
                assert!(!args.contains_key(&arg.name));
            }
            if matches!(
                arg.name.as_str(),
                "Q" | "lossless" | "compression" | "effort" | "distance" | "bitdepth" | "separator"
            ) {
                assert!(!field.advanced, "{}.{}", spec.name, arg.name);
            }
            if arg.name == "separator" {
                for item in field_choices(field, "") {
                    let mut values = values.clone();
                    let pos = spec.fields().position(|a| a.name == arg.name).unwrap();
                    values[pos] = item.value;
                    let encoder = format.read(&values).unwrap();
                    assert_eq!(encoder_values(&encoder).unwrap(), values);
                }
            }
        }
    }
}

#[test]
fn catalog_controls_cover_all_public_libvips_items_without_aliasing_builtins() {
    let mut actions = std::collections::BTreeSet::new();
    for group in vips_ui::categories("action")
        .into_iter()
        .filter(|group| group.value != vips_ui::ALL)
    {
        let items = vips_ui::actions(&group.value);
        assert!(!items.is_empty());
        for item in items {
            assert!(vips_ui::action(&item.value).is_some());
            assert!(actions.insert(item.value));
        }
    }
    let mut outputs = std::collections::BTreeSet::new();
    for group in vips_ui::categories("save")
        .into_iter()
        .filter(|group| group.value != vips_ui::ALL)
    {
        let items = vips_ui::formats(&group.value);
        assert!(!items.is_empty());
        for item in items {
            let format = vips_ui::output(&item.value).unwrap();
            assert_eq!(vips_ui::output_group(format), group.value);
            assert!(outputs.insert(item.value));
        }
    }
    let loaders = vips_ui::loaders(vips_ui::ALL);
    assert_eq!(loaders[0].value, vips_ui::AUTO);
    assert_eq!(vips_ui::action("resize"), Some(OperationKind::Resize));
    assert_eq!(
        vips_ui::action("vips:resize"),
        Some(OperationKind::Vips("resize"))
    );
    assert_eq!(vips_ui::output("avif"), Some(OutputFormat::Avif));
    assert_eq!(
        vips_ui::output("avifsave"),
        Some(OutputFormat::Vips("avifsave"))
    );
    for spec in vips::catalog() {
        let fields = match spec.kind.as_str() {
            "action" | "load" => {
                if spec.kind == "action" {
                    assert!(actions.contains(&format!("vips:{}", spec.name)));
                } else {
                    assert!(loaders.iter().any(|item| item.value == spec.name));
                }
                let kind = OperationKind::Vips(&spec.name);
                let op = kind.default_operation();
                assert_eq!(OperationKind::of(&op).unwrap(), kind);
                let edited = kind
                    .read(&operation_values(&op))
                    .unwrap_or_else(|e| panic!("{}: {e}", spec.name));
                assert_eq!(
                    serde_json::to_value(op).unwrap(),
                    serde_json::to_value(edited).unwrap()
                );
                kind.fields()
            }
            "save" => {
                assert!(outputs.contains(&spec.name));
                let format = OutputFormat::Vips(&spec.name);
                let encoder = format.read(&format.default_values()).unwrap();
                assert_eq!(encoder.extension(), format.extension());
                assert_eq!(OutputFormat::from_encoder(&encoder).unwrap(), format);
                assert_eq!(encoder_values(&encoder).unwrap(), format.default_values());
                format.fields()
            }
            _ => panic!("unexpected catalog entry {}", spec.name),
        };
        assert_eq!(fields.len(), spec.fields().count());
        for (field, arg) in fields.iter().zip(spec.fields()) {
            assert_eq!(field.label, arg.name);
            assert!(!field.advanced || !arg.required);
            let choices = field_choices(field, "");
            if matches!(arg.ty.as_str(), "bool" | "enum" | "interpolate")
                || (matches!(arg.ty.as_str(), "string" | "int") && !arg.choices.is_empty())
            {
                assert!(!choices.is_empty(), "{}.{}", spec.name, arg.name);
                assert_eq!(
                    choices.iter().any(|item| item.value.is_empty()),
                    !arg.required
                );
            }
            if matches!(arg.ty.as_str(), "image" | "images") {
                assert!(field_help(arg).contains("$in"));
                assert!(field_help(arg).contains("$source"));
            }
        }
    }
}

#[test]
fn dng_srgb16_example_keeps_native_depth_and_loader_in_desktop_forms() {
    let workflow = imag2_app::load_workflow(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/dng-srgb16-tiff.json"),
    )
    .unwrap();
    let (operations, export) = crate::editable_chain(&workflow).unwrap();
    let (loader, edits) = vips_ui::split_loader(operations.clone()).unwrap();
    let restored = loader
        .iter()
        .chain(&edits)
        .map(|op| {
            OperationKind::of(op)
                .unwrap()
                .read(&operation_values(op))
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        serde_json::to_value(&operations).unwrap(),
        serde_json::to_value(&restored).unwrap()
    );
    assert!(
        matches!(&restored[0], Operation::Vips { name, args } if name == "dcrawload" && args["bitdepth"] == "16")
    );
    assert!(
        matches!(&restored[2], Operation::Vips { name, args } if name == "scRGB2sRGB" && args["depth"] == "16")
    );
    let format = crate::editable_output(&export).unwrap();
    assert_eq!(format, OutputFormat::Vips("tiffsave"));
    let saved = format
        .read(&encoder_values(&export.encoder).unwrap())
        .unwrap();
    assert_eq!(
        serde_json::to_value(saved).unwrap(),
        serde_json::to_value(&export.encoder).unwrap()
    );
}

#[test]
fn vips_loader_stays_first_when_actions_move_and_can_be_removed_independently() {
    let loader = Operation::Vips {
        name: "jpegload".into(),
        args: [("shrink".into(), "2".into())].into(),
    };
    let action = Operation::Vips {
        name: "resize".into(),
        args: [
            ("scale".into(), "0.625".into()),
            ("kernel".into(), "linear".into()),
        ]
        .into(),
    };
    let original = vec![loader.clone(), action.clone(), Operation::Grayscale];
    let (head, mut tail) = vips_ui::split_loader(original.clone()).unwrap();
    let restored = head
        .iter()
        .chain(&tail)
        .map(|op| {
            OperationKind::of(op)
                .unwrap()
                .read(&operation_values(op))
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        serde_json::to_value(restored).unwrap(),
        serde_json::to_value(original).unwrap()
    );
    assert!(move_item(&mut tail, 0, 1));
    assert!(vips_ui::is_loader(head.as_ref().unwrap()));
    assert!(vips_ui::split_loader(tail).unwrap().0.is_none());
    assert!(vips_ui::split_loader(vec![action, loader.clone()]).is_err());
    assert!(vips_ui::split_loader(vec![loader.clone(), loader]).is_err());
}

#[test]
fn vips_saver_omits_native_defaults_and_preserves_explicit_false() {
    let encoder = EncoderConfig::Vips {
        name: "webpsave".into(),
        args: [
            ("Q".into(), "71".into()),
            ("lossless".into(), "false".into()),
        ]
        .into(),
    };
    let format = OutputFormat::from_encoder(&encoder).unwrap();
    let mut values = encoder_values(&encoder).unwrap();
    assert_eq!(values.iter().filter(|value| !value.is_empty()).count(), 2);
    let edited = format.read(&values).unwrap();
    assert_eq!(
        serde_json::to_value(edited).unwrap(),
        serde_json::to_value(encoder).unwrap()
    );
    let pos = format
        .fields()
        .iter()
        .position(|field| field.label == "lossless")
        .unwrap();
    values[pos] = "unknown".into();
    assert!(format.read(&values).is_err());
    values.pop();
    assert!(format.read(&values).is_err());
    assert!(vips_ui::action("vips:jpegload").is_none());
    assert!(vips_ui::output("resize").is_none());
}

#[test]
fn vips_policy_conflicts_are_reported_without_changing_workflow_values() {
    for backend in [
        BackendPreference::Auto,
        BackendPreference::Vips,
        BackendPreference::Raster,
        BackendPreference::Nvidia,
        BackendPreference::Intel,
    ] {
        for (color, _, _) in crate::COLOR_OPTIONS {
            for (metadata, _, _) in crate::METADATA_OPTIONS {
                let valid = matches!(backend, BackendPreference::Auto | BackendPreference::Vips);
                for name in ["jpegsave", "pngsave", "webpsave", "tiffsave"] {
                    assert_eq!(
                        vips_ui::validate_policy(
                            OutputFormat::Vips(name),
                            metadata,
                            color,
                            backend
                        )
                        .is_ok(),
                        valid
                    );
                }
                assert_eq!(
                    vips_ui::validate_policy(
                        OutputFormat::Vips("rawsave"),
                        metadata,
                        color,
                        backend
                    )
                    .is_ok(),
                    valid && color == ColorPolicy::Unmanaged && metadata == MetadataPolicy::Strip
                );
                assert_eq!(
                    crate::output_policies(OutputFormat::Vips("pngsave"), metadata, color),
                    (metadata, color)
                );
            }
        }
    }
}
use imag2_app::{Axis, EncoderConfig, Fit, Operation, PngCompression};

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn operation_forms_round_trip_nondefault_protocol_parameters() {
    let operations = [
        Operation::Resize {
            width: 731,
            height: 499,
            fit: Fit::Cover,
            upscale: true,
        },
        Operation::Crop {
            x: 13,
            y: 29,
            width: 113,
            height: 71,
        },
        Operation::Rotate { degrees: 270 },
        Operation::Flip {
            axis: Axis::Vertical,
        },
        Operation::Brightness { value: -71 },
        Operation::Contrast { value: -12.5 },
        Operation::Gamma { value: 2.2 },
        Operation::Grayscale,
        Operation::Blur { sigma: 3.25 },
        Operation::Sharpen {
            sigma: 2.75,
            threshold: 19,
        },
    ];
    for operation in operations {
        let kind = OperationKind::of(&operation).unwrap();
        let values = operation_values(&operation);
        let edited = kind.read(&values).unwrap();
        assert_eq!(
            serde_json::to_value(&edited).unwrap(),
            serde_json::to_value(&operation).unwrap(),
            "{} dropped a parameter",
            kind.key()
        );
    }
}

#[test]
fn operation_catalog_has_valid_defaults_and_stable_unique_keys() {
    let mut keys = std::collections::BTreeSet::new();
    for kind in OperationKind::ALL {
        assert!(keys.insert(kind.key()));
        let operation = kind.default_operation();
        assert_eq!(OperationKind::of(&operation).unwrap(), kind);
        assert!(OperationCategory::ALL.contains(&kind.category()));
        kind.read(&operation_values(&operation)).unwrap();
    }
}

#[test]
fn operation_forms_reject_overflows_nonfinite_numbers_and_core_range_errors() {
    let invalid = [
        (
            OperationKind::Resize,
            strings(&["0", "10", "inside", "false"]),
        ),
        (
            OperationKind::Resize,
            strings(&["100001", "10", "inside", "false"]),
        ),
        (
            OperationKind::Crop,
            strings(&["4294967296", "0", "10", "10"]),
        ),
        (OperationKind::Crop, strings(&["-1", "0", "10", "10"])),
        (OperationKind::Brightness, strings(&["256"])),
        (OperationKind::Brightness, strings(&["-256"])),
        (OperationKind::Contrast, strings(&["NaN"])),
        (OperationKind::Gamma, strings(&["inf"])),
        (OperationKind::Gamma, strings(&["0"])),
        (OperationKind::Blur, strings(&["100.01"])),
        (OperationKind::Sharpen, strings(&["1", "-1"])),
        (OperationKind::Sharpen, strings(&["1", "256"])),
        (OperationKind::Sharpen, strings(&["NaN", "2"])),
    ];
    for (kind, values) in invalid {
        assert!(
            kind.read(&values).is_err(),
            "{} accepted {values:?}",
            kind.key()
        );
    }
}

#[test]
fn choice_forms_never_silently_replace_an_unknown_selection() {
    for (kind, values) in [
        (
            OperationKind::Resize,
            strings(&["10", "10", "stretch", "false"]),
        ),
        (
            OperationKind::Resize,
            strings(&["10", "10", "inside", "maybe"]),
        ),
        (OperationKind::Rotate, strings(&["45"])),
        (OperationKind::Flip, strings(&["diagonal"])),
        (OperationKind::Crop, strings(&["1", "2"])),
    ] {
        assert!(kind.read(&values).is_err());
    }
    assert!(OutputFormat::Png.read(&strings(&["unknown"])).is_err());
}

#[test]
fn output_forms_round_trip_background_compression_and_effort() {
    let encoders = [
        EncoderConfig::Jpeg {
            quality: 73,
            background: [17, 91, 203],
        },
        EncoderConfig::Png {
            compression: PngCompression::Best,
        },
        EncoderConfig::WebpLossless,
        EncoderConfig::Tiff,
        EncoderConfig::Jxl {
            quality: 63,
            lossless: false,
            effort: 2,
        },
        EncoderConfig::Jxl {
            quality: 81,
            lossless: true,
            effort: 9,
        },
        EncoderConfig::JpegToJxl { effort: 9 },
        EncoderConfig::JxlToJpeg,
        EncoderConfig::DngJxl { effort: 6 },
        EncoderConfig::DngCfaJxl { effort: 8 },
        EncoderConfig::DngCfaRestore,
    ];
    for encoder in encoders {
        let format = OutputFormat::from_encoder(&encoder).unwrap();
        let edited = format.read(&encoder_values(&encoder).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(&edited).unwrap(),
            serde_json::to_value(&encoder).unwrap()
        );
        assert_eq!(format.extension(), edited.extension());
    }
}

#[test]
fn output_forms_reject_bad_quality_background_and_effort() {
    for values in [
        strings(&["0", "255", "255", "255"]),
        strings(&["101", "255", "255", "255"]),
        strings(&["90", "256", "0", "0"]),
        strings(&["90", "-1", "0", "0"]),
    ] {
        assert!(OutputFormat::Jpeg.read(&values).is_err());
    }
    for value in ["0", "10", "2.5", "", "NaN"] {
        assert!(OutputFormat::JpegToJxl.read(&strings(&[value])).is_err());
    }
    for values in [
        strings(&["0", "false", "7"]),
        strings(&["101", "true", "7"]),
        strings(&["90", "false", "0"]),
        strings(&["90", "true", "10"]),
        strings(&["90", "lossless", "7"]),
        strings(&["90", "true"]),
        strings(&["NaN", "false", "7"]),
    ] {
        assert!(OutputFormat::Jxl.read(&values).is_err(), "{values:?}");
    }
    for format in OutputFormat::ALL {
        format.read(&format.default_values()).unwrap();
    }
    for value in ["0", "10", "2.5", ""] {
        assert!(OutputFormat::DngJxl.read(&strings(&[value])).is_err());
        assert!(OutputFormat::DngCfaJxl.read(&strings(&[value])).is_err());
    }
    assert!(OutputFormat::DngCfaRestore.read(&strings(&["7"])).is_err());
}

#[test]
fn cfa_archive_and_restore_have_distinct_controls_in_the_archive_category() {
    let group = vips_ui::output_group(OutputFormat::DngJxl);
    let choices = vips_ui::formats(group);
    for (format, key) in [
        (OutputFormat::DngCfaJxl, "dng_cfa_jxl"),
        (OutputFormat::DngCfaRestore, "dng_cfa_restore"),
    ] {
        assert_eq!(format.key(), key);
        assert_eq!(vips_ui::output(key), Some(format));
        assert!(choices.iter().any(|item| item.value == key));
        assert!(format.dng_archive() && format.reconstruction());
        assert_eq!(format.extension(), "dng");
        assert!(format.label().contains("实验"));
        assert!(format.description().contains("imag2 专用"));
    }
    assert_eq!(OutputFormat::DngCfaJxl.fields().len(), 1);
    assert_eq!(OutputFormat::DngCfaJxl.default_values(), ["7"]);
    assert!(OutputFormat::DngCfaRestore.fields().is_empty());
    assert!(OutputFormat::DngCfaRestore.default_values().is_empty());
    assert!(OutputFormat::DngCfaJxl.description().contains("2×2 Bayer"));
    assert!(OutputFormat::DngCfaJxl.description().contains("外部软件"));
}

#[test]
fn ordinary_jxl_catalog_is_distinct_from_strict_reconstruction() {
    let mut keys = std::collections::BTreeSet::new();
    for format in OutputFormat::ALL {
        assert!(keys.insert(format.key()));
        let encoder = format.read(&format.default_values()).unwrap();
        assert_eq!(OutputFormat::from_encoder(&encoder).unwrap(), format);
        assert_eq!(format.reconstruction(), encoder.is_reconstruction());
    }
    assert_eq!(OutputFormat::Jxl.key(), "jxl");
    assert_eq!(OutputFormat::Jxl.fields().len(), 3);
    assert_eq!(OutputFormat::JpegToJxl.fields().len(), 1);
    assert_eq!(OutputFormat::DngJxl.key(), "dng_jxl");
    assert_eq!(OutputFormat::DngJxl.extension(), "dng");
    assert_eq!(OutputFormat::DngJxl.fields().len(), 1);
    assert!(OutputFormat::DngJxl.reconstruction());
    assert!(OutputFormat::DngJxl.description().contains("LinearRaw RGB"));
    assert!(OutputFormat::DngJxl.description().contains("8/12/16 位"));
    assert!(OutputFormat::DngJxl.description().contains("12 位限偶数宽"));
    assert!(OutputFormat::DngJxl.description().contains("内嵌 JPEG"));
    assert!(!OutputFormat::Jxl.reconstruction());
    assert!(OutputFormat::JpegToJxl.reconstruction());
}

#[test]
fn jxl_mode_and_format_switches_preserve_quality_lossless_and_independent_effort() {
    let jxl_values = strings(&["67", "false", "2"]);
    // Desktop holds one form per OutputFormat; switching only chooses its key.
    let mut forms = OutputFormat::ALL
        .into_iter()
        .map(|format| (format, format.default_values()))
        .collect::<std::collections::BTreeMap<_, _>>();
    forms.insert(OutputFormat::Jxl, jxl_values.clone());
    forms.insert(OutputFormat::JpegToJxl, strings(&["9"]));
    forms.get_mut(&OutputFormat::Jxl).unwrap()[1] = "true".into();
    for format in [
        OutputFormat::JpegToJxl,
        OutputFormat::Png,
        OutputFormat::JxlToJpeg,
        OutputFormat::Jxl,
    ] {
        let encoder = format.read(&forms[&format]).unwrap();
        assert_eq!(encoder_values(&encoder).unwrap(), forms[&format]);
    }
    assert!(matches!(
        OutputFormat::Jxl.read(&forms[&OutputFormat::Jxl]).unwrap(),
        EncoderConfig::Jxl {
            quality: 67,
            lossless: true,
            effort: 2
        }
    ));
    assert!(matches!(
        OutputFormat::JpegToJxl
            .read(&forms[&OutputFormat::JpegToJxl])
            .unwrap(),
        EncoderConfig::JpegToJxl { effort: 9 }
    ));
    forms.get_mut(&OutputFormat::Jxl).unwrap()[1] = "false".into();
    assert_eq!(forms[&OutputFormat::Jxl], jxl_values);
}

#[test]
fn moving_actions_preserves_parameters_and_matches_the_drop_position() {
    let mut chain = vec![
        ("crop", "13,29,113,71"),
        ("gamma", "2.2"),
        ("sharpen", "2.75,19"),
    ];
    assert!(move_item(&mut chain, 0, 2));
    assert_eq!(
        chain,
        [
            ("gamma", "2.2"),
            ("sharpen", "2.75,19"),
            ("crop", "13,29,113,71")
        ]
    );
    assert!(move_item(&mut chain, 2, 0));
    let previous = chain.clone();
    for (from, to) in [(0, 0), (3, 0), (0, 3), (usize::MAX, 0)] {
        assert!(!move_item(&mut chain, from, to));
    }
    assert_eq!(chain, previous);
}

#[test]
fn naming_preview_uses_engine_rules_with_unicode_and_literal_placeholders() {
    for (template, stem, branch, expected) in [
        ("{stem}_{branch}.{ext}", "照片甲", "web", "照片甲_web.png"),
        ("{index}-{stem}.{ext}", "holiday", "out", "1-holiday.png"),
        ("{stem}.{ext}", "literal{ext}", "out", "literal{ext}.png"),
    ] {
        assert_eq!(
            imag2_engine::render_name(template, stem, branch, 1, OutputFormat::Png.extension())
                .unwrap(),
            expected
        );
    }
    for template in [
        "{unknown}.png",
        "{stem/}.png",
        "../{stem}.png",
        "CON.png",
        "{stem}.",
    ] {
        assert!(imag2_engine::render_name(template, "photo", "out", 1, "png").is_err());
    }
}
