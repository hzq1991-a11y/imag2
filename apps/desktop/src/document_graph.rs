//! Pure extraction and copy-on-write editing of one export in a workflow graph.
use imag2_app::{ExportSpec, Node, NodeKind, Operation, Workflow};
use imag2_engine::{BranchPlan, compile_workflow};
use std::collections::{BTreeMap, BTreeSet};

/// Preserve document order and IDs while exposing only the selected export's chain.
pub(super) fn branch_chain(workflow: &Workflow, branch: &str) -> Result<Workflow, String> {
    let compiled = compile_workflow(workflow).map_err(|error| error.to_string())?;
    let selected = compiled
        .branches
        .iter()
        .find(|candidate| candidate.id == branch)
        .ok_or_else(|| format!("找不到输出分支：{branch}"))?;
    require_editable(selected)?;
    let live = ancestors(workflow, [branch]);
    Ok(Workflow {
        schema_version: workflow.schema_version,
        name: workflow.name.clone(),
        nodes: workflow
            .nodes
            .iter()
            .filter(|node| live.contains(node.id.as_str()))
            .cloned()
            .collect(),
    })
}

/// Replace a branch's operations and output settings without mutating either input.
/// Editor-local IDs and document metadata never replace the original identities.
pub(super) fn merge_branch(
    original: &Workflow,
    branch: &str,
    edited: &Workflow,
) -> Result<Workflow, String> {
    let compiled = compile_workflow(original).map_err(|error| error.to_string())?;
    let selected = compiled
        .branches
        .iter()
        .find(|candidate| candidate.id == branch)
        .ok_or_else(|| format!("找不到输出分支：{branch}"))?;
    let replacement = compile_workflow(edited).map_err(|error| error.to_string())?;
    if replacement.branches.len() != 1 {
        return Err("分支编辑结果必须恰有一个输出。".into());
    }
    let replacement = &replacement.branches[0];
    require_editable(replacement)?;
    if semantics(&selected.operations, &selected.export)?
        == semantics(&replacement.operations, &replacement.export)?
    {
        return Ok(original.clone());
    }

    // Reserve even soon-to-be-deleted IDs: every new operation gets a fresh ID.
    let mut occupied: BTreeSet<_> = original
        .nodes
        .iter()
        .chain(edited.nodes.iter())
        .map(|node| node.id.clone())
        .collect();
    let mut previous = compiled.source_id;
    let mut operations = Vec::with_capacity(replacement.operations.len());
    for (index, operation) in replacement.operations.iter().enumerate() {
        let mut id = format!("action_{}", index + 1);
        while !occupied.insert(id.clone()) {
            id.push('_');
        }
        operations.push(Node {
            id: id.clone(),
            inputs: vec![previous],
            kind: NodeKind::Operation {
                operation: operation.clone(),
            },
        });
        previous = id;
    }

    let mut merged = original.clone();
    let export_index = merged
        .nodes
        .iter()
        .position(|node| node.id == branch)
        .expect("the compiled branch exists in the original document");
    merged.nodes[export_index].inputs = vec![previous];
    merged.nodes[export_index].kind = NodeKind::Export {
        export: replacement.export.clone(),
    };
    // Inserting at the original export leaves every export in its original order.
    merged.nodes.splice(export_index..export_index, operations);
    let exports = merged
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Export { .. }))
        .map(|node| node.id.as_str());
    let live = ancestors(&merged, exports);
    merged.nodes.retain(|node| live.contains(node.id.as_str()));
    compile_workflow(&merged).map_err(|error| error.to_string())?;
    Ok(merged)
}

fn require_editable(branch: &BranchPlan) -> Result<(), String> {
    if branch.export.encoder.is_reconstruction() && !branch.operations.is_empty() {
        Err("当前输出预设禁止像素操作。".into())
    } else {
        Ok(())
    }
}

fn semantics(operations: &[Operation], export: &ExportSpec) -> Result<serde_json::Value, String> {
    serde_json::to_value((operations, export)).map_err(|error| error.to_string())
}

/// Call only after graph validation (or after constructing a valid replacement).
fn ancestors<'a>(
    workflow: &Workflow,
    roots: impl IntoIterator<Item = &'a str>,
) -> BTreeSet<String> {
    let nodes: BTreeMap<_, _> = workflow
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut pending: Vec<_> = roots.into_iter().map(str::to_string).collect();
    let mut live = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if live.insert(id.clone()) {
            pending.extend(nodes[id.as_str()].inputs.iter().cloned());
        }
    }
    live
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_app::{
        BackendPreference, ColorPolicy, EncoderConfig, MetadataPolicy, PngCompression,
        SCHEMA_VERSION,
    };

    fn export(naming: &str) -> ExportSpec {
        ExportSpec {
            encoder: EncoderConfig::Png {
                compression: PngCompression::Default,
            },
            metadata: MetadataPolicy::Strip,
            color: ColorPolicy::PreserveIcc,
            backend: BackendPreference::Auto,
            naming: naming.into(),
        }
    }

    fn operation(id: &str, input: &str, operation: Operation) -> Node {
        Node {
            id: id.into(),
            inputs: vec![input.into()],
            kind: NodeKind::Operation { operation },
        }
    }

    fn output(id: &str, input: &str) -> Node {
        Node {
            id: id.into(),
            inputs: vec![input.into()],
            kind: NodeKind::Export {
                export: export("{stem}_{branch}.{ext}"),
            },
        }
    }

    fn workflow() -> Workflow {
        // Intentionally non-topological, with exports in a different order from IDs.
        Workflow {
            schema_version: SCHEMA_VERSION,
            name: "Shared prefix".into(),
            nodes: vec![
                output("right", "right_tail"),
                operation("shared", "source", Operation::Grayscale),
                Node {
                    id: "source".into(),
                    inputs: Vec::new(),
                    kind: NodeKind::Source,
                },
                output("left", "left_tail"),
                operation("left_tail", "shared", Operation::Rotate { degrees: 90 }),
                operation("right_tail", "shared", Operation::Brightness { value: 12 }),
            ],
        }
    }

    fn snapshot(workflow: &Workflow) -> String {
        serde_json::to_string(workflow).unwrap()
    }

    fn node_snapshot(workflow: &Workflow, id: &str) -> serde_json::Value {
        serde_json::to_value(workflow.nodes.iter().find(|node| node.id == id).unwrap()).unwrap()
    }

    fn edit_operation(workflow: &mut Workflow, id: &str, operation: Operation) {
        workflow
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .unwrap()
            .kind = NodeKind::Operation { operation };
    }

    #[test]
    fn extraction_is_editable_and_unchanged_round_trip_preserves_every_byte() {
        let original = workflow();
        let original_snapshot = snapshot(&original);
        for id in ["left", "right"] {
            let mut chain = branch_chain(&original, id).unwrap();
            let (operations, _) = super::super::editable_chain(&chain).unwrap();
            assert_eq!(operations.len(), 2);
            assert_eq!(chain.name, original.name);
            for node in &chain.nodes {
                assert_eq!(
                    node_snapshot(&chain, &node.id),
                    node_snapshot(&original, &node.id)
                );
            }
            // IDs, ordering and document name are editor implementation details.
            chain.name = "Editor-local name".into();
            for node in &mut chain.nodes {
                node.id = format!("editor_{}", node.id);
                for input in &mut node.inputs {
                    *input = format!("editor_{input}");
                }
            }
            chain.nodes.reverse();
            assert_eq!(
                snapshot(&merge_branch(&original, id, &chain).unwrap()),
                original_snapshot
            );
        }
        assert_eq!(snapshot(&original), original_snapshot);
    }

    #[test]
    fn changing_a_shared_prefix_is_private_to_the_selected_branch() {
        let original = workflow();
        let before = snapshot(&original);
        let mut edited = branch_chain(&original, "left").unwrap();
        edit_operation(&mut edited, "shared", Operation::Blur { sigma: 2.0 });
        let merged = merge_branch(&original, "left", &edited).unwrap();
        for id in ["source", "shared", "right_tail", "right"] {
            assert_eq!(node_snapshot(&merged, id), node_snapshot(&original, id));
        }
        assert!(!merged.nodes.iter().any(|node| node.id == "left_tail"));
        let plans = compile_workflow(&merged).unwrap();
        assert_eq!(
            plans
                .branches
                .iter()
                .map(|branch| branch.id.as_str())
                .collect::<Vec<_>>(),
            ["right", "left"]
        );
        assert_eq!(
            semantics(&plans.branches[0].operations, &plans.branches[0].export).unwrap(),
            semantics(
                &compile_workflow(&original).unwrap().branches[0].operations,
                &plans.branches[0].export
            )
            .unwrap()
        );
        assert!(matches!(
            plans.branches[1].operations[0],
            Operation::Blur { sigma: 2.0 }
        ));
        assert_eq!(snapshot(&original), before);
    }

    #[test]
    fn fresh_ids_avoid_all_original_and_editor_node_collisions() {
        let mut original = workflow();
        // Reserve both generated bases and suffixes with source/export/operation IDs.
        for node in &mut original.nodes {
            for (old, new) in [
                ("source", "action_1"),
                ("right", "action_1_"),
                ("shared", "action_2"),
            ] {
                if node.id == old {
                    node.id = new.into();
                }
                for input in &mut node.inputs {
                    if input == old {
                        *input = new.into();
                    }
                }
            }
        }
        let mut edited = branch_chain(&original, "left").unwrap();
        edit_operation(&mut edited, "left_tail", Operation::Rotate { degrees: 180 });
        let reserved: BTreeSet<_> = original
            .nodes
            .iter()
            .chain(edited.nodes.iter())
            .map(|node| node.id.clone())
            .collect();
        let merged = merge_branch(&original, "left", &edited).unwrap();
        let selected = branch_chain(&merged, "left").unwrap();
        for node in &selected.nodes {
            if matches!(node.kind, NodeKind::Operation { .. }) {
                assert!(!reserved.contains(&node.id));
            }
        }
        assert_eq!(
            merged.nodes.len(),
            merged
                .nodes
                .iter()
                .map(|node| &node.id)
                .collect::<BTreeSet<_>>()
                .len()
        );
        assert_eq!(compile_workflow(&merged).unwrap().source_id, "action_1");
        assert_eq!(
            node_snapshot(&merged, "action_1_"),
            node_snapshot(&original, "action_1_")
        );
    }

    #[test]
    fn removing_all_operations_prunes_only_unused_ancestors_and_copies_export_settings() {
        let original = workflow();
        let mut edited = branch_chain(&original, "left").unwrap();
        edited
            .nodes
            .retain(|node| !matches!(node.kind, NodeKind::Operation { .. }));
        let output = edited
            .nodes
            .iter_mut()
            .find(|node| node.id == "left")
            .unwrap();
        output.inputs = vec!["source".into()];
        let NodeKind::Export { export } = &mut output.kind else {
            unreachable!()
        };
        export.naming = "changed_{stem}.{ext}".into();
        export.metadata = MetadataPolicy::RemoveGps;
        export.color = ColorPolicy::Unmanaged;
        let merged = merge_branch(&original, "left", &edited).unwrap();
        let selected = branch_chain(&merged, "left").unwrap();
        assert_eq!(selected.nodes.len(), 2);
        assert_eq!(
            node_snapshot(&merged, "left"),
            node_snapshot(&edited, "left")
        );
        for id in ["source", "shared", "right_tail", "right"] {
            assert_eq!(node_snapshot(&merged, id), node_snapshot(&original, id));
        }
    }

    #[test]
    fn invalid_edits_and_missing_branches_leave_both_inputs_unchanged() {
        let original = workflow();
        let valid = branch_chain(&original, "left").unwrap();
        let mut cases = Vec::new();
        let mut invalid = valid.clone();
        edit_operation(&mut invalid, "shared", Operation::Rotate { degrees: 0 });
        cases.push(invalid);
        let mut invalid = valid.clone();
        invalid.nodes[0].inputs = vec!["missing".into()];
        cases.push(invalid);
        let mut invalid = valid.clone();
        invalid.nodes.push(invalid.nodes[0].clone());
        cases.push(invalid);
        cases.push(original.clone());
        let before = snapshot(&original);
        for edited in cases {
            let edited_before = snapshot(&edited);
            assert!(merge_branch(&original, "left", &edited).is_err());
            assert_eq!(snapshot(&original), before);
            assert_eq!(snapshot(&edited), edited_before);
        }
        assert!(branch_chain(&original, "missing").is_err());
        assert!(merge_branch(&original, "source", &valid).is_err());
        let mut malformed = original.clone();
        malformed.nodes[1].inputs = vec!["left_tail".into()];
        let malformed_before = snapshot(&malformed);
        assert!(branch_chain(&malformed, "left").is_err());
        assert!(merge_branch(&malformed, "left", &valid).is_err());
        assert_eq!(snapshot(&malformed), malformed_before);
        assert_eq!(snapshot(&original), before);
    }
}
