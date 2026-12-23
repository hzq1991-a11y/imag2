//! Explicit workflow wire-format migration. Current structs stay strict at every level.
use crate::{EncoderConfig, Error, NodeKind, Result, SCHEMA_VERSION, Workflow};
use serde::Deserialize;

#[derive(Deserialize)]
struct WorkflowVersion {
    schema_version: u32,
}

/// Parse a versioned workflow document and migrate supported older contracts.
///
/// Migration preserves parameters and checks feature availability in the
/// declared version: ordinary JXL since v2, native libvips since v3, and
/// explicit CFA archive and restore since v4. Parameter and graph validation
/// remain the caller's responsibility.
pub fn migrate_workflow_json(data: &[u8]) -> Result<Workflow> {
    let version: WorkflowVersion = serde_json::from_slice(data)?;
    let workflow = match version.schema_version {
        1..=3 => migrate_legacy(serde_json::from_slice(data)?)?,
        SCHEMA_VERSION => serde_json::from_slice(data)?,
        version => {
            return Err(Error::Invalid(format!(
                "unsupported workflow schema version {version}; supported versions are 1..={SCHEMA_VERSION}"
            )));
        }
    };
    reject_unit_variant_fields(&serde_json::from_slice(data)?)?;
    Ok(workflow)
}

// Serde's internally tagged unit variants consume extra fields even when the
// enum has deny_unknown_fields. Inspect just those leaves after typed parsing;
// struct variants and all other objects retain the derived strict validation.
fn reject_unit_variant_fields(value: &serde_json::Value) -> Result<()> {
    if let Some(nodes) = value.get("nodes").and_then(serde_json::Value::as_array) {
        for node in nodes {
            if let Some(kind) = node.get("kind") {
                reject_extra_fields(kind, "type", &["source"])?;
                if let Some(operation) = kind.get("operation") {
                    reject_extra_fields(operation, "type", &["grayscale"])?;
                }
                if let Some(encoder) = kind.get("export").and_then(|export| export.get("encoder")) {
                    reject_extra_fields(
                        encoder,
                        "format",
                        &["webp_lossless", "tiff", "jxl_to_jpeg", "dng_cfa_restore"],
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn reject_extra_fields(value: &serde_json::Value, tag: &str, variants: &[&str]) -> Result<()> {
    if let Some(object) = value.as_object()
        && let Some(variant) = object.get(tag).and_then(serde_json::Value::as_str)
        && variants.contains(&variant)
        && let Some(field) = object.keys().find(|field| field.as_str() != tag)
    {
        return Err(Error::Invalid(format!(
            "unknown field `{field}` for {variant}; expected only `{tag}`"
        )));
    }
    Ok(())
}

fn migrate_legacy(mut workflow: Workflow) -> Result<Workflow> {
    for node in &workflow.nodes {
        if workflow.schema_version < 3
            && matches!(
                node.kind,
                NodeKind::Operation {
                    operation: crate::Operation::Vips { .. }
                }
            )
        {
            return Err(Error::Invalid(
                "libvips operations require workflow schema version 3".into(),
            ));
        }
        if let NodeKind::Export { export } = &node.kind {
            // Keep this exhaustive: a new encoder needs an explicit decision
            // about the old contract instead of silently becoming valid in v1.
            match &export.encoder {
                EncoderConfig::Jpeg { .. }
                | EncoderConfig::Png { .. }
                | EncoderConfig::WebpLossless
                | EncoderConfig::Tiff
                | EncoderConfig::JpegToJxl { .. }
                | EncoderConfig::JxlToJpeg
                | EncoderConfig::DngJxl { .. }
                | EncoderConfig::Avif { .. }
                | EncoderConfig::Heic { .. } => {}
                EncoderConfig::DngCfaJxl { .. } | EncoderConfig::DngCfaRestore => {
                    return Err(Error::Invalid(
                        "DNG CFA archive and restore require workflow schema version 4".into(),
                    ));
                }
                EncoderConfig::Vips { .. } if workflow.schema_version >= 3 => {}
                EncoderConfig::Vips { .. } => {
                    return Err(Error::Invalid(
                        "libvips encoders require workflow schema version 3".into(),
                    ));
                }
                EncoderConfig::Jxl { .. } if workflow.schema_version >= 2 => {}
                EncoderConfig::Jxl { .. } => {
                    return Err(Error::Invalid(
                        "encoder format jxl requires workflow schema version 2; version 1 cannot contain it"
                            .into(),
                    ));
                }
                EncoderConfig::Jpegli { .. } if workflow.schema_version >= 4 => {}
                EncoderConfig::Jpegli { .. } => {
                    return Err(Error::Invalid(
                        "encoder format jpegli requires workflow schema version 4".into(),
                    ));
                }
            }
        }
    }
    workflow.schema_version = SCHEMA_VERSION;
    Ok(workflow)
}
