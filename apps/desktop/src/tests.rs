use super::{
    AMBER, COLOR_OPTIONS, ColorPolicy, Command, ExternalPaths, Fit, InputFilter, InputListView,
    InputPreviewState, JobState, METADATA_OPTIONS, MetadataPolicy, NodeKind, Operation,
    OutputFormat, PathBuf, Phase, PreviewQuality, RED, Tab, Workflow, color_key, color_policy,
    editable_chain, editable_output, import_command, merge_input_paths, metadata_key,
    metadata_policy, output_metadata_options, output_policies, parse_args_from, parse_unsigned,
    preview, remove_input_path, selected_preview_quality, state_label, terminal,
    validate_output_policies,
};
use imag2_app::{BackendPreference, EncoderConfig};
use std::ffi::OsString;

fn arguments(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

#[test]
fn dropped_paths_use_the_same_import_command_and_keep_recursion_and_file_limit() {
    let mut dropped = ExternalPaths::default();
    dropped
        .0
        .extend([PathBuf::from("相册"), PathBuf::from("照片 甲.png")]);
    for recursive in [false, true] {
        let command = import_command(dropped.paths().to_vec(), recursive, 731);
        let Command::Import {
            paths,
            recursive: actual,
            max_files,
        } = command
        else {
            panic!("drop must create an import command");
        };
        assert_eq!(paths, dropped.paths());
        assert_eq!(actual, recursive);
        assert_eq!(max_files, 731);
    }
}

#[test]
fn input_filter_options_describe_thumbnail_outcomes_without_claiming_batch_success() {
    assert_eq!(InputFilter::default(), InputFilter::All);
    assert_eq!(
        InputFilter::ALL.map(InputFilter::label),
        ["全部", "预览就绪", "预览失败", "待处理"]
    );
    for filter in InputFilter::ALL {
        assert_eq!(InputFilter::from_key(filter.key()), Some(filter));
    }
    for key in ["", "available", "succeeded", "Ready"] {
        assert_eq!(InputFilter::from_key(key), None);
    }
    let ready = Ok::<(), &str>(());
    let failed = Err::<(), &str>("unsupported preview");
    assert_eq!(
        InputPreviewState::from_outcome(Some(&ready)),
        InputPreviewState::Ready
    );
    assert_eq!(
        InputPreviewState::from_outcome(Some(&failed)),
        InputPreviewState::Failed
    );
    assert_eq!(
        InputPreviewState::from_outcome::<(), &str>(None),
        InputPreviewState::Pending
    );
}

#[test]
fn input_filters_keep_original_indices_and_handle_empty_results() {
    use InputPreviewState::{Failed, Pending, Ready};
    let states = [Pending, Failed, Ready, Pending, Ready, Failed];
    for (filter, expected) in [
        (InputFilter::All, vec![0, 1, 2, 3, 4, 5]),
        (InputFilter::Ready, vec![2, 4]),
        (InputFilter::Failed, vec![1, 5]),
        (InputFilter::Pending, vec![0, 3]),
    ] {
        let view = InputListView::new(states, filter);
        assert_eq!(view.indices, expected);
        assert!(InputListView::new([], filter).indices.is_empty());
    }
    assert!(
        InputListView::new([Pending; 4], InputFilter::Ready)
            .indices
            .is_empty()
    );
    assert!(
        InputListView::new([Ready; 4], InputFilter::Failed)
            .indices
            .is_empty()
    );
}

#[test]
fn filtered_selection_and_visible_ranges_resolve_to_inputs_instead_of_row_numbers() {
    use InputPreviewState::{Failed, Pending, Ready};
    let states = [Pending, Failed, Ready, Pending, Ready, Failed];
    let view = InputListView::new(states, InputFilter::Failed);
    assert_eq!(view.input_index(0), Some(1));
    assert_eq!(view.input_index(1), Some(5));
    assert_eq!(view.input_index(2), None);
    assert_eq!(view.row_index(5), Some(1));
    assert_eq!(
        view.row_index(2),
        None,
        "a hidden selection remains an input index"
    );
    assert_eq!(view.input_indices(0..2), [1, 5]);
    assert_eq!(view.input_indices(1..10), [5]);
    assert!(view.input_indices(2..10).is_empty());
    assert!(view.input_indices(4..4).is_empty());
    // Changing the filter must not reinterpret selected input 5 as filtered row 5.
    assert_eq!(
        InputListView::new(states, InputFilter::All).row_index(5),
        Some(5)
    );
    assert_eq!(
        InputListView::new(states, InputFilter::Ready).row_index(5),
        None
    );
    assert_eq!(
        InputListView::new(states, InputFilter::Failed).row_index(5),
        Some(1)
    );
}

#[test]
fn thumbnail_completion_and_eviction_change_the_next_view_without_rewriting_frame_indices() {
    use InputPreviewState::{Failed, Pending, Ready};
    let before = InputListView::new([Pending, Failed, Pending, Ready], InputFilter::Pending);
    let after = InputListView::new([Ready, Failed, Pending, Pending], InputFilter::Pending);
    assert_eq!(before.input_indices(0..2), [0, 2]);
    assert_eq!(after.input_indices(0..2), [2, 3]);
    assert_eq!(
        before.input_index(1),
        Some(2),
        "an existing frame keeps its original mapping"
    );
    // Only the current thumbnail cache is observed. Eviction moves ready input 3 to pending.
    assert_eq!(
        InputListView::new([Ready, Failed, Pending, Pending], InputFilter::Ready).indices,
        [0]
    );
    assert_eq!(
        InputListView::new([Ready, Failed, Pending, Pending], InputFilter::Failed).indices,
        [1]
    );
}

#[test]
fn appended_imports_preserve_selected_path_and_filter_membership_after_sorted_deduplication() {
    use InputPreviewState::{Failed, Pending, Ready};
    let initial = vec![PathBuf::from("中.png"), PathBuf::from("末.jpg")];
    let selected_path = initial[1].clone();
    let known = std::collections::BTreeMap::from([
        (initial[0].clone(), Failed),
        (initial[1].clone(), Ready),
    ]);
    let (inputs, selected) = merge_input_paths(
        initial,
        Some(1),
        vec![PathBuf::from("a.png"), selected_path.clone()],
    );
    assert_eq!(inputs.len(), 3);
    assert_eq!(selected, Some(2));
    assert_eq!(inputs[selected.unwrap()], selected_path);
    let states = inputs
        .iter()
        .map(|path| known.get(path).copied().unwrap_or(Pending))
        .collect::<Vec<_>>();
    let ready = InputListView::new(states.iter().copied(), InputFilter::Ready);
    assert_eq!(ready.indices, [2]);
    assert_eq!(ready.row_index(selected.unwrap()), Some(0));
    assert_eq!(
        InputListView::new(states.iter().copied(), InputFilter::Failed).indices,
        [1]
    );
    assert_eq!(
        InputListView::new(states, InputFilter::Pending).indices,
        [0]
    );
    let (inputs, selected) = merge_input_paths(inputs, selected, vec![PathBuf::from("a.png")]);
    assert_eq!(inputs.len(), 3);
    assert_eq!(inputs[selected.unwrap()], selected_path);
    assert_eq!(merge_input_paths(vec![], None, vec![]), (vec![], None));
    assert_eq!(
        merge_input_paths(vec![], None, vec![PathBuf::from("new.png")]).1,
        Some(0)
    );
}

#[test]
fn removing_a_filtered_row_uses_its_original_index_and_rebuilds_shifted_indices() {
    use InputPreviewState::{Failed, Pending, Ready};
    let mut inputs = ["a", "b", "c", "d", "e"].map(PathBuf::from).to_vec();
    let mut states = vec![Pending, Failed, Ready, Failed, Ready];
    let failed = InputListView::new(states.iter().copied(), InputFilter::Failed);
    let selected = failed.input_index(1);
    assert_eq!(selected, Some(3));
    assert_eq!(inputs[selected.unwrap()], PathBuf::from("d"));
    let selected = remove_input_path(&mut inputs, selected);
    states.remove(3);
    assert_eq!(inputs, ["a", "b", "c", "e"].map(PathBuf::from));
    assert_eq!(selected, Some(3));
    assert_eq!(inputs[selected.unwrap()], PathBuf::from("e"));
    assert_eq!(
        InputListView::new(states.iter().copied(), InputFilter::Failed).indices,
        [1]
    );
    let ready = InputListView::new(states, InputFilter::Ready);
    assert_eq!(ready.indices, [2, 3]);
    assert_eq!(ready.row_index(selected.unwrap()), Some(1));
    assert_eq!(remove_input_path(&mut inputs, Some(3)), Some(2));
    let unchanged = inputs.clone();
    assert_eq!(remove_input_path(&mut inputs, Some(99)), None);
    assert_eq!(remove_input_path(&mut inputs, None), None);
    assert_eq!(inputs, unchanged);
    let mut only = vec![PathBuf::from("only")];
    assert_eq!(remove_input_path(&mut only, Some(0)), None);
    assert!(only.is_empty());
}

#[test]
fn command_line_preserves_unicode_paths_and_options() {
    let options = parse_args_from(arguments(&[
        "--output-dir",
        "目标目录",
        "--preset",
        "预设.json",
        "--no-recursive",
        "--jxl-library",
        "C:\\codecs\\jxl.dll",
        "--jpegli-library",
        "C:\\codecs\\jpegli.dll",
        "照片 甲.jpg",
        "相册",
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(options.output, Some(PathBuf::from("目标目录")));
    assert_eq!(options.preset, Some(PathBuf::from("预设.json")));
    assert_eq!(
        options.paths,
        vec![PathBuf::from("照片 甲.jpg"), PathBuf::from("相册")]
    );
    assert!(options.no_recursive);
    assert_eq!(
        options.adapters.backend_threads,
        imag2_app::SchedulerConfig::default().backend_threads
    );
    assert_eq!(options.adapters.backend_threads, 4);
    assert_eq!(
        options.adapters.jxl_library,
        Some(PathBuf::from("C:\\codecs\\jxl.dll"))
    );
    assert_eq!(
        options.adapters.jpegli_library,
        Some(PathBuf::from("C:\\codecs\\jpegli.dll"))
    );
}

#[cfg(windows)]
#[test]
fn native_paths_in_desktop_startup() {
    let options = parse_args_from(arguments(&[
        "--output-dir",
        r"C:\图库/结果",
        "--preset",
        r".\示例/工作流.json",
        "--vips-library",
        r"C:/libs\vips.dll",
        r".\图集/甲.jpg",
        "--",
        r"//server/share\乙.png",
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(options.output.unwrap().as_os_str(), r"C:\图库\结果");
    assert_eq!(options.preset.unwrap().as_os_str(), r".\示例\工作流.json");
    assert_eq!(
        options.adapters.vips_library.unwrap().as_os_str(),
        r"C:\libs\vips.dll"
    );
    assert_eq!(options.paths[0].as_os_str(), r".\图集\甲.jpg");
    assert_eq!(options.paths[1].as_os_str(), r"\\server\share\乙.png");
}

#[test]
fn help_and_invalid_arguments_finish_without_a_window() {
    assert!(parse_args_from(arguments(&["--help"])).unwrap().is_none());
    assert!(parse_args_from(arguments(&["--preset"])).is_err());
    assert!(parse_args_from(arguments(&["--unknown"])).is_err());
    let options = parse_args_from(arguments(&["--", "-photo.png"]))
        .unwrap()
        .unwrap();
    assert_eq!(options.paths, vec![PathBuf::from("-photo.png")]);
}

#[test]
fn preset_editor_follows_edges_instead_of_document_order() {
    let mut workflow = Workflow::example();
    workflow.nodes.reverse();
    let (operations, export) = editable_chain(&workflow).unwrap();
    assert_eq!(operations.len(), 1);
    assert!(matches!(
        operations[0],
        Operation::Resize {
            width: 2048,
            height: 2048,
            fit: Fit::Inside,
            upscale: false
        }
    ));
    assert!(matches!(
        export.encoder,
        EncoderConfig::Jpeg {
            quality: 90,
            background: [255, 255, 255]
        }
    ));
    assert_eq!(export.naming, "{stem}_{branch}.{ext}");
}

#[test]
fn branching_presets_are_rejected_without_discarding_an_output() {
    let mut workflow = Workflow::example();
    let mut other = workflow.nodes.last().unwrap().clone();
    other.id = "second_output".into();
    workflow.nodes.push(other);
    let error = editable_chain(&workflow).err().unwrap();
    assert!(error.contains("一个输出分支"));
}

#[test]
fn cycles_and_missing_edges_fail_with_editor_diagnostics() {
    let mut workflow = Workflow::example();
    workflow.nodes[1].inputs = vec!["resize".into()];
    assert!(editable_chain(&workflow).err().unwrap().contains("循环"));
    workflow.nodes[1].inputs = vec!["missing".into()];
    assert!(
        editable_chain(&workflow)
            .err()
            .unwrap()
            .contains("缺失节点")
    );
}

#[test]
fn reconstruction_never_accepts_a_pixel_operation() {
    let mut workflow = Workflow::example();
    if let NodeKind::Export { export } = &mut workflow.nodes[2].kind {
        export.encoder = EncoderConfig::JpegToJxl { effort: 7 };
        export.metadata = MetadataPolicy::Preserve;
        export.color = ColorPolicy::PreserveIcc;
    }
    assert!(
        editable_chain(&workflow)
            .err()
            .unwrap()
            .contains("禁止像素操作")
    );
    workflow.nodes.remove(1);
    workflow.nodes[1].inputs = vec!["input".into()];
    let (operations, export) = editable_chain(&workflow).unwrap();
    assert!(operations.is_empty());
    assert_eq!(export.metadata, MetadataPolicy::Preserve);
    assert_eq!(export.color, ColorPolicy::PreserveIcc);
    assert_eq!(
        OutputFormat::from_encoder(&export.encoder).unwrap(),
        OutputFormat::JpegToJxl
    );
}

#[test]
fn dng_jxl_presets_require_an_empty_chain_and_round_trip_with_fixed_policies() {
    let mut workflow = Workflow::example();
    let NodeKind::Export { export } = &mut workflow.nodes[2].kind else {
        unreachable!()
    };
    export.encoder = EncoderConfig::DngJxl { effort: 3 };
    (export.metadata, export.color) = output_policies(
        OutputFormat::DngJxl,
        MetadataPolicy::Strip,
        ColorPolicy::Unmanaged,
    );
    export.backend = BackendPreference::Auto;
    assert_eq!(editable_output(export).unwrap(), OutputFormat::DngJxl);
    assert_eq!(OutputFormat::DngJxl.extension(), "dng");
    assert_eq!(
        output_metadata_options(OutputFormat::DngJxl)
            .iter()
            .map(|item| item.value.as_str())
            .collect::<Vec<_>>(),
        ["preserve"]
    );
    assert!(
        editable_chain(&workflow)
            .unwrap_err()
            .contains("禁止像素操作")
    );
    workflow.nodes.remove(1);
    workflow.nodes[1].inputs = vec!["input".into()];
    let json = serde_json::to_vec(&workflow).unwrap();
    let loaded = imag2_app::migrate_workflow_json(&json).unwrap();
    let chain = super::document_graph::branch_chain(&loaded, &loaded.nodes[1].id).unwrap();
    let (operations, export) = editable_chain(&chain).unwrap();
    assert!(operations.is_empty());
    assert_eq!(export.backend, BackendPreference::Auto);
    assert_eq!(export.metadata, MetadataPolicy::Preserve);
    assert_eq!(export.color, ColorPolicy::PreserveIcc);
    assert_eq!(
        crate::forms::encoder_values(&export.encoder).unwrap(),
        ["3"]
    );
    assert_eq!(serde_json::to_vec(&chain).unwrap(), json);
}

#[test]
fn cfa_workflows_round_trip_as_schema_four_and_forbid_edits() {
    for (format, values, expected) in [
        (
            OutputFormat::DngCfaJxl,
            vec!["9".to_string()],
            serde_json::json!({"format":"dng_cfa_jxl", "effort":9}),
        ),
        (
            OutputFormat::DngCfaRestore,
            vec![],
            serde_json::json!({"format":"dng_cfa_restore"}),
        ),
    ] {
        let mut workflow = Workflow::example();
        let NodeKind::Export { export } = &mut workflow.nodes[2].kind else {
            unreachable!()
        };
        export.encoder = format.read(&values).unwrap();
        export.backend = BackendPreference::Auto;
        (export.metadata, export.color) =
            output_policies(format, MetadataPolicy::Strip, ColorPolicy::Unmanaged);
        assert_eq!(serde_json::to_value(&export.encoder).unwrap(), expected);
        assert!(
            editable_chain(&workflow)
                .unwrap_err()
                .contains("禁止像素操作")
        );
        workflow.nodes.remove(1);
        workflow.nodes[1].inputs = vec!["input".into()];
        assert_eq!(workflow.schema_version, 4);
        let json = serde_json::to_vec(&workflow).unwrap();
        let loaded = imag2_app::migrate_workflow_json(&json).unwrap();
        let branch = super::document_graph::branch_chain(&loaded, &loaded.nodes[1].id).unwrap();
        let (ops, export) = editable_chain(&branch).unwrap();
        assert!(ops.is_empty());
        assert_eq!(editable_output(&export).unwrap(), format);
        assert_eq!(
            crate::forms::encoder_values(&export.encoder).unwrap(),
            values
        );
        assert_eq!(serde_json::to_vec(&branch).unwrap(), json);
        workflow.schema_version = 3;
        assert!(imag2_app::migrate_workflow_json(&serde_json::to_vec(&workflow).unwrap()).is_err());
    }
}

#[test]
fn dng_input_is_source_only_but_pixel_edits_support_exact_preview() {
    use std::path::Path;
    let (workflow, id) = preview::dng_source_workflow();
    let compiled = imag2_engine::compile_workflow(&workflow).unwrap();
    let branch = &compiled.branches[0];
    assert_eq!(branch.id, id);
    assert!(branch.operations.is_empty());
    assert!(matches!(
        branch.export.encoder,
        EncoderConfig::DngJxl { .. }
    ));
    for format in OutputFormat::ALL {
        assert_eq!(
            selected_preview_quality(
                Tab::Input,
                format,
                Path::new("sample.dNg"),
                PreviewQuality::Exact
            ),
            Some(PreviewQuality::Interactive)
        );
        for tab in [Tab::Actions, Tab::Output] {
            assert_eq!(
                selected_preview_quality(
                    tab,
                    format,
                    Path::new("sample.dNg"),
                    PreviewQuality::Exact
                ),
                Some(if format.reconstruction() {
                    PreviewQuality::Interactive
                } else {
                    PreviewQuality::Exact
                })
            );
        }
        assert_eq!(
            selected_preview_quality(
                Tab::Input,
                format,
                Path::new("sample.tif"),
                PreviewQuality::Exact
            ),
            (!format.reconstruction()).then_some(PreviewQuality::Exact)
        );
    }
}

#[test]
fn color_picker_maps_all_policies_without_a_window_or_silent_default() {
    for (policy, key, title) in COLOR_OPTIONS {
        assert_eq!(color_key(policy), key);
        assert_eq!(color_policy(key).unwrap(), policy);
        assert!(!title.is_empty());
    }
    for invalid in ["", "srgb", "preserve", "convert_sRGB"] {
        assert!(color_policy(invalid).is_err());
    }
}

#[test]
fn metadata_picker_maps_all_policies_without_a_window_or_silent_default() {
    assert_eq!(
        METADATA_OPTIONS.map(|(policy, _, _)| policy),
        [
            MetadataPolicy::Strip,
            MetadataPolicy::Preserve,
            MetadataPolicy::RemoveGps,
        ]
    );
    assert_eq!(
        METADATA_OPTIONS.map(|(_, key, _)| key),
        ["strip", "preserve", "remove_gps"]
    );
    assert_eq!(METADATA_OPTIONS[2].2, "RemoveGps · 移除 EXIF GPS");
    for (policy, key, title) in METADATA_OPTIONS {
        assert_eq!(metadata_key(policy), key);
        assert_eq!(metadata_policy(key).unwrap(), policy);
        assert!(!title.is_empty());
    }
    for invalid in [
        "",
        "RemoveGps",
        "remove_GPS",
        "Strip",
        "keep",
        "preserve_icc",
    ] {
        assert!(metadata_policy(invalid).is_err());
    }
}

#[test]
fn every_pixel_format_and_preset_round_trip_preserves_metadata_including_remove_gps_and_color() {
    let pixel_formats = OutputFormat::ALL
        .into_iter()
        .filter(|format| !format.reconstruction())
        .collect::<Vec<_>>();
    for &format in &pixel_formats {
        for metadata in [
            MetadataPolicy::Strip,
            MetadataPolicy::Preserve,
            MetadataPolicy::RemoveGps,
        ] {
            for (color, _, _) in COLOR_OPTIONS {
                let mut workflow = Workflow::example();
                if let NodeKind::Export { export } = &mut workflow.nodes[2].kind {
                    export.encoder = format.read(&format.default_values()).unwrap();
                    export.metadata = metadata;
                    export.color = color;
                }
                let json = serde_json::to_vec(&workflow).unwrap();
                let loaded: Workflow = serde_json::from_slice(&json).unwrap();
                let (_, export) = editable_chain(&loaded).unwrap();
                if format == OutputFormat::Jxl && metadata != MetadataPolicy::Strip {
                    assert!(
                        editable_output(&export)
                            .unwrap_err()
                            .contains("仅支持 Strip")
                    );
                    assert_eq!(output_policies(format, metadata, color), (metadata, color));
                    continue;
                }
                assert_eq!(editable_output(&export).unwrap(), format);
                assert_eq!((export.metadata, export.color), (metadata, color));
                let pixel_metadata = metadata_policy(metadata_key(export.metadata)).unwrap();
                let pixel_color = color_policy(color_key(export.color)).unwrap();
                // Rebuilding the export after loading must retain both policies.
                let mut saved = loaded.clone();
                for node in &mut saved.nodes {
                    if let NodeKind::Export { export } = &mut node.kind {
                        (export.metadata, export.color) =
                            output_policies(format, pixel_metadata, pixel_color);
                    }
                }
                assert_eq!(serde_json::to_vec(&saved).unwrap(), json);
                // Pixel choices outlive format switches, including either strict mode.
                for strict in [OutputFormat::JpegToJxl, OutputFormat::JxlToJpeg] {
                    assert_eq!(
                        output_policies(strict, pixel_metadata, pixel_color),
                        (MetadataPolicy::Preserve, ColorPolicy::PreserveIcc)
                    );
                    for &next in &pixel_formats {
                        assert_eq!(
                            output_policies(next, pixel_metadata, pixel_color),
                            (metadata, color)
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn hardware_presets_round_trip_vendor_codec_depth_quality_speed_chroma_and_quantization() {
    assert_eq!(
        OutputFormat::Avif.default_values(),
        ["88", "balanced", "8", "cs420", "standard"]
    );
    assert_eq!(
        OutputFormat::Heic.default_values(),
        ["88", "balanced", "8", "cs420", "standard"]
    );
    for format in [OutputFormat::Avif, OutputFormat::Heic] {
        for vendor in [
            BackendPreference::Nvidia,
            BackendPreference::Intel,
            BackendPreference::Auto,
        ] {
            for chroma in ["cs420", "cs420_hq"] {
                check_hardware_preset(format, vendor, chroma, "standard");
                for mode in ["iq", "iq_plus"] {
                    check_hardware_preset(format, vendor, chroma, mode);
                }
            }
        }
    }
}
fn check_hardware_preset(
    format: OutputFormat,
    vendor: BackendPreference,
    chroma: &str,
    mode: &str,
) {
    for depth in ["8", "10"] {
        let mut values = ["73", "quality", depth, chroma].map(String::from).to_vec();
        values.push(mode.into());
        let mut workflow = Workflow::example();
        let NodeKind::Export { export } = &mut workflow.nodes[2].kind else {
            panic!("expected example export");
        };
        export.encoder = format.read(&values).unwrap();
        let encoded = serde_json::to_value(&export.encoder).unwrap();
        assert_eq!(encoded["chroma"], chroma);
        if mode == "standard" {
            assert!(encoded.get("quantization").is_none());
        } else {
            assert_eq!(encoded["quantization"], mode);
        }
        export.backend = vendor;
        export.metadata = MetadataPolicy::Strip;
        export.color = ColorPolicy::ConvertSrgb;
        let json = serde_json::to_vec(&workflow).unwrap();
        let loaded = imag2_app::migrate_workflow_json(&json).unwrap();
        let (_, export) = editable_chain(&loaded).unwrap();
        assert_eq!(export.backend, vendor);
        super::validate_quantization(&export.encoder, vendor, false).unwrap();
        if mode != "standard"
            && matches!(vendor, BackendPreference::Nvidia | BackendPreference::Auto)
            && super::nvidia_uses_ffmpeg()
        {
            assert!(editable_output(&export).unwrap_err().contains("FFmpeg"));
        } else {
            assert_eq!(editable_output(&export).unwrap(), format);
        }
        let restored = crate::forms::encoder_values(&export.encoder).unwrap();
        assert_eq!(restored, values);
        let rebuilt = format.read(&restored).unwrap();
        assert_eq!(
            serde_json::to_vec(&rebuilt).unwrap(),
            serde_json::to_vec(&export.encoder).unwrap()
        );
        imag2_engine::compile_workflow(&loaded).unwrap();
    }
}

#[test]
fn hardware_iq_requires_native_backend_and_never_replaces_an_invalid_mode() {
    for format in [OutputFormat::Avif, OutputFormat::Heic] {
        let mut values = format.default_values();
        for mode in ["standard", "iq", "iq_plus"] {
            values[4] = mode.into();
            let encoder = format.read(&values).unwrap();
            for backend in [
                BackendPreference::Auto,
                BackendPreference::Nvidia,
                BackendPreference::Intel,
            ] {
                super::validate_quantization(&encoder, backend, false).unwrap();
                let bridge = super::validate_quantization(&encoder, backend, true);
                if mode == "standard" || backend == BackendPreference::Intel {
                    bridge.unwrap();
                } else {
                    assert!(bridge.unwrap_err().contains("FFmpeg"));
                }
            }
            let export = imag2_app::ExportSpec {
                encoder,
                backend: BackendPreference::Intel,
                metadata: MetadataPolicy::Preserve,
                color: ColorPolicy::PreserveIcc,
                naming: "{stem}.{ext}".into(),
            };
            assert_eq!(editable_output(&export).unwrap(), format);
            assert_eq!(
                crate::forms::encoder_values(&export.encoder).unwrap(),
                values
            );
        }
        for invalid in ["", "IQ", "iq+", "adaptive"] {
            values[4] = invalid.into();
            assert!(format.read(&values).is_err());
        }
    }
}

#[test]
fn avif_rejects_unsupported_depth_or_chroma_without_downgrading() {
    use imag2_app::Chroma::{Cs420, Cs444};
    for format in [OutputFormat::Avif, OutputFormat::Heic] {
        for (depth, chroma) in [("12", "cs420"), ("12", "cs420_hq"), ("8", "cs444")] {
            let mut values = format.default_values();
            values[2] = depth.into();
            values[3] = chroma.into();
            assert!(format.read(&values).is_err());
            for mode in ["iq", "iq_plus"] {
                values[4] = mode.into();
                assert!(format.read(&values).is_err());
            }
        }
    }
    for (bit_depth, chroma) in [(12, Cs420), (8, Cs444), (10, Cs444)] {
        let encoder = EncoderConfig::Avif {
            quality: 88,
            bit_depth,
            chroma,
            speed: imag2_app::Speed::Balanced,
            quantization: imag2_app::Quantization::Standard,
        };
        assert!(crate::forms::encoder_values(&encoder).is_err());
    }
}

#[test]
fn ordinary_jxl_presets_keep_pixel_operations_parameters_and_each_color_policy() {
    for lossless in [false, true] {
        for (color, _, _) in COLOR_OPTIONS {
            let mut workflow = Workflow::example();
            if let NodeKind::Export { export } = &mut workflow.nodes[2].kind {
                export.encoder = EncoderConfig::Jxl {
                    quality: 67,
                    lossless,
                    effort: 2,
                };
                export.metadata = MetadataPolicy::Strip;
                export.color = color;
            }
            let json = serde_json::to_vec(&workflow).unwrap();
            let loaded = imag2_app::migrate_workflow_json(&json).unwrap();
            let (operations, mut export) = editable_chain(&loaded).unwrap();
            assert_eq!(
                operations.len(),
                1,
                "ordinary JXL must allow pixel operations"
            );
            let format = editable_output(&export).unwrap();
            assert_eq!(format, OutputFormat::Jxl);
            assert!(!format.reconstruction());
            let values = crate::forms::encoder_values(&export.encoder).unwrap();
            export.encoder = format.read(&values).unwrap();
            (export.metadata, export.color) =
                output_policies(format, export.metadata, export.color);
            let mut rebuilt = loaded.clone();
            if let NodeKind::Export { export: saved } = &mut rebuilt.nodes[2].kind {
                *saved = export;
            }
            assert_eq!(serde_json::to_vec(&rebuilt).unwrap(), json);
            imag2_engine::compile_workflow(&rebuilt).unwrap();
        }
    }
}

#[test]
fn ordinary_jxl_metadata_options_restrict_capability_without_mutating_pixel_policies() {
    assert_eq!(
        output_metadata_options(OutputFormat::Jxl)
            .iter()
            .map(|item| item.value.as_str())
            .collect::<Vec<_>>(),
        ["strip"]
    );
    for format in [
        OutputFormat::Jpeg,
        OutputFormat::Png,
        OutputFormat::Webp,
        OutputFormat::Tiff,
    ] {
        assert_eq!(
            output_metadata_options(format)
                .iter()
                .map(|item| item.value.as_str())
                .collect::<Vec<_>>(),
            ["strip", "preserve", "remove_gps"]
        );
    }
    let workflow = Workflow::example();
    let NodeKind::Export { export } = &workflow.nodes[2].kind else {
        unreachable!()
    };
    for metadata in [
        MetadataPolicy::Strip,
        MetadataPolicy::Preserve,
        MetadataPolicy::RemoveGps,
    ] {
        for (color, _, _) in COLOR_OPTIONS {
            let mut ordinary = export.clone();
            ordinary.encoder = EncoderConfig::Jxl {
                quality: 72,
                lossless: true,
                effort: 5,
            };
            ordinary.metadata = metadata;
            ordinary.color = color;
            assert_eq!(
                editable_output(&ordinary).is_ok(),
                metadata == MetadataPolicy::Strip
            );
            assert_eq!(
                validate_output_policies(OutputFormat::Jxl, metadata).is_ok(),
                metadata == MetadataPolicy::Strip
            );
            assert_eq!(
                output_policies(OutputFormat::Jxl, metadata, color),
                (metadata, color)
            );
            for strict in [
                OutputFormat::JpegToJxl,
                OutputFormat::JxlToJpeg,
                OutputFormat::DngJxl,
                OutputFormat::DngCfaJxl,
                OutputFormat::DngCfaRestore,
            ] {
                assert_eq!(
                    output_policies(strict, metadata, color),
                    (MetadataPolicy::Preserve, ColorPolicy::PreserveIcc)
                );
                assert_eq!(
                    output_policies(OutputFormat::Jxl, metadata, color),
                    (metadata, color)
                );
            }
        }
    }
}

#[test]
fn preset_validation_rejects_strict_reconstruction_policy_changes() {
    let workflow = Workflow::example();
    let NodeKind::Export { export } = &workflow.nodes[2].kind else {
        unreachable!()
    };
    for encoder in [
        EncoderConfig::JpegToJxl { effort: 3 },
        EncoderConfig::JxlToJpeg,
        EncoderConfig::DngJxl { effort: 6 },
        EncoderConfig::DngCfaJxl { effort: 7 },
        EncoderConfig::DngCfaRestore,
    ] {
        let mut strict = export.clone();
        strict.encoder = encoder;
        strict.metadata = MetadataPolicy::Preserve;
        strict.color = ColorPolicy::PreserveIcc;
        assert!(editable_output(&strict).is_ok());
        for color in [ColorPolicy::Unmanaged, ColorPolicy::ConvertSrgb] {
            let mut invalid = strict.clone();
            invalid.color = color;
            assert!(editable_output(&invalid).is_err());
        }
        for metadata in [MetadataPolicy::Strip, MetadataPolicy::RemoveGps] {
            let mut invalid = strict.clone();
            invalid.metadata = metadata;
            assert!(editable_output(&invalid).is_err());
        }
        for backend in [
            BackendPreference::Raster,
            BackendPreference::Vips,
            BackendPreference::Intel,
            BackendPreference::Nvidia,
        ] {
            let mut invalid = strict.clone();
            invalid.backend = backend;
            assert!(editable_output(&invalid).is_err());
        }
    }
}

#[test]
fn six_tabs_follow_the_batch_workflow_without_advancing_empty_input() {
    assert_eq!(
        Tab::ALL.map(Tab::label),
        ["输入", "动作", "输出", "状态", "设置", "关于"]
    );
    assert_eq!(Tab::default(), Tab::Input);
    assert!(!Tab::Input.can_advance(0));
    assert!(Tab::Input.can_advance(1));
    let mut tab = Tab::Input;
    for expected in [Tab::Actions, Tab::Output, Tab::Status] {
        assert!(tab.can_advance(1));
        let previous = tab;
        tab = tab.next().unwrap();
        assert_eq!(tab, expected);
        assert_eq!(tab.previous(), Some(previous));
    }
    for tab in [Tab::Status, Tab::Settings, Tab::About] {
        assert!(!tab.can_advance(1));
        assert_eq!(tab.next(), None);
    }
}

#[test]
fn processing_opens_status_while_background_editing_tasks_preserve_navigation() {
    for tab in Tab::ALL {
        for phase in [Phase::Planning, Phase::Running, Phase::Failed] {
            assert_eq!(tab.after_submit(phase), Tab::Status);
        }
        for phase in [
            Phase::Starting,
            Phase::Idle,
            Phase::Importing,
            Phase::Loading,
            Phase::Saving,
        ] {
            assert_eq!(tab.after_submit(phase), tab);
        }
    }
}

#[test]
fn backend_thread_startup_setting_accepts_only_supported_limits() {
    for value in ["1", "24", "64"] {
        let options = parse_args_from(arguments(&["--backend-threads", value]))
            .unwrap()
            .unwrap();
        assert_eq!(
            options.adapters.backend_threads,
            value.parse::<usize>().unwrap()
        );
    }
    for value in ["0", "65", "-1", "abc", "1.5"] {
        assert!(parse_args_from(arguments(&["--backend-threads", value])).is_err());
    }
    assert!(parse_args_from(arguments(&["--backend-threads"])).is_err());
}

#[test]
fn resource_settings_reject_zero_overflow_and_fractional_limits() {
    assert_eq!(parse_unsigned(" 24 ", "并发", 1, 64).unwrap(), 24);
    assert_eq!(
        parse_unsigned("1048576", "内存", 1, 1_048_576).unwrap(),
        1_048_576
    );
    for value in ["", "0", "65", "-1", "1.5", "18446744073709551616"] {
        assert!(parse_unsigned(value, "并发", 1, 64).is_err());
    }
    // MiB-to-byte conversion stays in u64 even for the largest accepted input limit.
    let limit = u64::MAX / 1_048_576;
    assert!(
        parse_unsigned(&limit.to_string(), "输入", 1, limit)
            .unwrap()
            .checked_mul(1_048_576)
            .is_some()
    );
    assert!(parse_unsigned(&(limit + 1).to_string(), "输入", 1, limit).is_err());
}

#[test]
fn completion_progress_counts_only_terminal_states() {
    assert!(!terminal(&JobState::Planned));
    assert!(!terminal(&JobState::Running));
    for state in [
        JobState::Succeeded,
        JobState::Failed,
        JobState::Skipped,
        JobState::Cancelled,
    ] {
        assert!(terminal(&state));
    }
    assert_eq!(state_label(&JobState::Failed), ("失败", RED));
    assert_eq!(state_label(&JobState::Cancelled), ("已取消", AMBER));
}
