use imag2_core::{Error, ExportSpec, NodeKind, Operation, Result, SCHEMA_VERSION, Workflow};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, Serialize)]
pub struct BranchPlan {
    /// Export node ID, also used by the `{branch}` naming placeholder.
    pub id: String,
    pub operations: Vec<Operation>,
    pub export: ExportSpec,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompiledWorkflow {
    pub schema_version: u32,
    pub name: String,
    pub source_id: String,
    /// Stable export order: the order of export nodes in the source document.
    pub branches: Vec<BranchPlan>,
}

/// Validate the complete graph, including nodes outside any export branch.
/// Every operation/export has exactly one input; merges are intentionally absent
/// from schema v1. Compilation duplicates shared prefixes into independent jobs.
pub fn compile_workflow(workflow: &Workflow) -> Result<CompiledWorkflow> {
    if workflow.schema_version != SCHEMA_VERSION {
        return Err(Error::Invalid(format!(
            "unsupported workflow schema version {}; expected {SCHEMA_VERSION}",
            workflow.schema_version
        )));
    }
    let nodes = &workflow.nodes;
    let mut ids = HashMap::with_capacity(nodes.len());
    let mut sources = Vec::new();
    let mut exports = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if node.id.trim().is_empty() || node.id.chars().any(char::is_control) {
            return Err(Error::Invalid(
                "node IDs must be nonempty and contain no control characters".into(),
            ));
        }
        if ids.insert(node.id.as_str(), index).is_some() {
            return Err(Error::Invalid(format!("duplicate node ID: {}", node.id)));
        }
        match &node.kind {
            NodeKind::Source => {
                sources.push(index);
                if !node.inputs.is_empty() {
                    return Err(Error::Invalid(format!(
                        "source {} must have zero inputs",
                        node.id
                    )));
                }
            }
            NodeKind::Operation { operation } => {
                require_one_input(&node.id, node.inputs.len())?;
                operation.validate()?;
            }
            NodeKind::Export { export } => {
                require_one_input(&node.id, node.inputs.len())?;
                export.encoder.validate()?;
                crate::paths::validate_template(&export.naming)?;
                exports.push(index);
            }
        }
    }
    if sources.len() != 1 {
        return Err(Error::Invalid(format!(
            "workflow must contain exactly one source; found {}",
            sources.len()
        )));
    }
    if exports.is_empty() {
        return Err(Error::Invalid(
            "workflow must contain at least one export".into(),
        ));
    }

    let mut incoming = vec![0usize; nodes.len()];
    let mut outgoing = vec![Vec::new(); nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        for input in &node.inputs {
            let &parent = ids.get(input.as_str()).ok_or_else(|| {
                Error::Invalid(format!(
                    "node {} references nonexistent input {input}",
                    node.id
                ))
            })?;
            if matches!(nodes[parent].kind, NodeKind::Export { .. }) {
                return Err(Error::Invalid(format!(
                    "export {} cannot be used as an input",
                    nodes[parent].id
                )));
            }
            incoming[index] += 1;
            outgoing[parent].push(index);
        }
    }
    let mut ready: VecDeque<_> = incoming
        .iter()
        .enumerate()
        .filter_map(|(index, &degree)| (degree == 0).then_some(index))
        .collect();
    let mut visited = 0;
    while let Some(index) = ready.pop_front() {
        visited += 1;
        for &child in &outgoing[index] {
            incoming[child] -= 1;
            if incoming[child] == 0 {
                ready.push_back(child);
            }
        }
    }
    if visited != nodes.len() {
        return Err(Error::Invalid("workflow contains a cycle".into()));
    }

    let mut live = vec![false; nodes.len()];
    let mut pending = exports.clone();
    while let Some(index) = pending.pop() {
        if live[index] {
            continue;
        }
        live[index] = true;
        for input in &nodes[index].inputs {
            pending.push(ids[input.as_str()]);
        }
    }
    if let Some(index) = live.iter().position(|&value| !value) {
        return Err(Error::Invalid(format!(
            "dead node {} does not contribute to any export",
            nodes[index].id
        )));
    }
    let mut branches = Vec::with_capacity(exports.len());
    for index in exports {
        let NodeKind::Export { export } = &nodes[index].kind else {
            unreachable!()
        };
        let mut operations = Vec::new();
        let mut cursor = ids[nodes[index].inputs[0].as_str()];
        loop {
            match &nodes[cursor].kind {
                NodeKind::Source => break,
                NodeKind::Operation { operation } => {
                    operations.push(operation.clone());
                    cursor = ids[nodes[cursor].inputs[0].as_str()];
                }
                NodeKind::Export { .. } => unreachable!("export inputs were rejected"),
            }
        }
        operations.reverse();
        for op in operations.iter().skip(1) {
            if let Operation::Vips { name, .. } = op
                && imag2_core::vips::find(name).is_some_and(|s| s.kind == "load")
            {
                return Err(Error::Invalid(
                    "libvips input must be the first operation on its branch".into(),
                ));
            }
        }
        branches.push(BranchPlan {
            id: nodes[index].id.clone(),
            operations,
            export: export.clone(),
        });
    }
    Ok(CompiledWorkflow {
        schema_version: workflow.schema_version,
        name: workflow.name.clone(),
        source_id: nodes[sources[0]].id.clone(),
        branches,
    })
}

fn require_one_input(id: &str, count: usize) -> Result<()> {
    if count == 1 {
        Ok(())
    } else {
        Err(Error::Invalid(format!(
            "operation/export {id} must have exactly one input; found {count}"
        )))
    }
}
