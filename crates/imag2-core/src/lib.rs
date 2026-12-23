//! Versioned application contracts. This crate never owns a native image handle.
mod native_path;
pub use native_path::native_path;
pub mod vips;
mod workflow_migration;
pub use workflow_migration::migrate_workflow_json;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub const SCHEMA_VERSION: u32 = 4;
pub type Result<T> = std::result::Result<T, Error>;

/// Common JPEG filename spellings. Routing is by name; the decoder still
/// verifies the signature, complete baseline profile and pixel limits.
pub fn is_jpeg_filename(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["jpg", "jpeg", "jpe", "jif", "jfi", "jfif"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

/// Stable public diagnostic codes shared by plans, events, reports and frontends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    InvalidRequest,
    SourceUnreadable,
    UnsupportedOperation,
    UnsupportedPolicy,
    UnsupportedFormat,
    BudgetExceeded,
    OutputConflict,
    BackendUnavailable,
    VerificationFailed,
    ProcessingFailed,
    SourceChanged,
    SourceProtected,
    Cancelled,
    Io,
    Json,
    BackendPanic,
    CollisionSkip,
}

impl ErrorKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::SourceUnreadable => "source_unreadable",
            Self::UnsupportedOperation => "unsupported_operation",
            Self::UnsupportedPolicy => "unsupported_policy",
            Self::UnsupportedFormat => "unsupported_format",
            Self::BudgetExceeded => "budget_exceeded",
            Self::OutputConflict => "output_conflict",
            Self::BackendUnavailable => "backend_unavailable",
            Self::VerificationFailed => "verification_failed",
            Self::ProcessingFailed => "processing_failed",
            Self::SourceChanged => "source_changed",
            Self::SourceProtected => "source_protected",
            Self::Cancelled => "cancelled",
            Self::Io => "io",
            Self::Json => "json",
            Self::BackendPanic => "backend_panic",
            Self::CollisionSkip => "collision_skip",
        }
    }
}

impl std::fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("capability unavailable: {0}")]
    Unavailable(String),
    #[error("processing failed: {0}")]
    Processing(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{message}")]
    Coded { kind: ErrorKind, message: String },
}

impl Error {
    pub fn coded(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self::Coded {
            kind,
            message: message.into(),
        }
    }

    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Invalid(_) => ErrorKind::InvalidRequest,
            Self::Unavailable(_) => ErrorKind::BackendUnavailable,
            Self::Processing(_) => ErrorKind::ProcessingFailed,
            Self::Cancelled => ErrorKind::Cancelled,
            Self::Io(_) => ErrorKind::Io,
            Self::Json(_) => ErrorKind::Json,
            Self::Coded { kind, .. } => *kind,
        }
    }

    /// Add context to generic failures without hiding an explicit diagnostic.
    pub fn with_kind(self, kind: ErrorKind) -> Self {
        match self {
            Self::Coded { .. } | Self::Cancelled => self,
            _ => Self::coded(kind, self.to_string()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub schema_version: u32,
    pub name: String,
    pub nodes: Vec<Node>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    #[serde(default)]
    pub inputs: Vec<String>,
    pub kind: NodeKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NodeKind {
    Source,
    Operation { operation: Operation },
    Export { export: ExportSpec },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Vips {
        name: String,
        #[serde(default)]
        args: vips::Args,
    },
    Resize {
        width: u32,
        height: u32,
        fit: Fit,
        upscale: bool,
    },
    Crop {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    Rotate {
        degrees: u16,
    },
    Flip {
        axis: Axis,
    },
    Brightness {
        value: i32,
    },
    Contrast {
        value: f32,
    },
    Gamma {
        value: f32,
    },
    Grayscale,
    Blur {
        sigma: f32,
    },
    Sharpen {
        sigma: f32,
        threshold: i32,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    Inside,
    Exact,
    Cover,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Horizontal,
    Vertical,
}

impl Operation {
    pub fn validate(&self) -> Result<()> {
        let ok = match self {
            Self::Vips { name, args } => return vips::validate(name, args, false),
            Self::Resize { width, height, .. } | Self::Crop { width, height, .. } => {
                *width > 0 && *height > 0 && *width <= 100_000 && *height <= 100_000
            }
            Self::Rotate { degrees } => matches!(degrees, 90 | 180 | 270),
            Self::Brightness { value } => (-255..=255).contains(value),
            Self::Contrast { value } => value.is_finite() && (-100.0..=100.0).contains(value),
            Self::Gamma { value } => value.is_finite() && (0.01..=10.0).contains(value),
            Self::Blur { sigma } | Self::Sharpen { sigma, .. } => {
                sigma.is_finite() && (0.01..=100.0).contains(sigma)
            }
            _ => true,
        };
        if !ok {
            return Err(Error::Invalid(format!(
                "operation parameters out of range: {self:?}"
            )));
        }
        if let Self::Sharpen { threshold, .. } = self
            && !(0..=255).contains(threshold)
        {
            return Err(Error::Invalid("sharpen threshold must be 0..255".into()));
        }
        Ok(())
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Vips { name, .. } => vips::find(name).map_or("libvips", |s| &s.label),
            Self::Resize { .. } => "Resize",
            Self::Crop { .. } => "Crop",
            Self::Rotate { .. } => "Rotate",
            Self::Flip { .. } => "Flip",
            Self::Brightness { .. } => "Brightness",
            Self::Contrast { .. } => "Contrast",
            Self::Gamma { .. } => "Gamma",
            Self::Grayscale => "Grayscale",
            Self::Blur { .. } => "Blur",
            Self::Sharpen { .. } => "Sharpen",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportSpec {
    pub encoder: EncoderConfig,
    pub metadata: MetadataPolicy,
    pub color: ColorPolicy,
    pub backend: BackendPreference,
    pub naming: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "format", rename_all = "snake_case", deny_unknown_fields)]
pub enum EncoderConfig {
    Vips {
        name: String,
        #[serde(default)]
        args: vips::Args,
    },
    Jpeg {
        quality: u8,
        background: [u8; 3],
    },
    /// JPEG written by the lazily loaded jpegli encoder. Decoding, pixel
    /// operations and verification stay on libvips; quality uses the usual
    /// JPEG 1–100 scale and alpha is flattened onto `background`.
    Jpegli {
        quality: u8,
        background: [u8; 3],
    },
    Png {
        compression: PngCompression,
    },
    WebpLossless,
    Tiff,
    Jxl {
        #[schemars(range(min = 1, max = 100))]
        quality: u8,
        lossless: bool,
        #[schemars(range(min = 1, max = 9))]
        effort: u8,
    },
    JpegToJxl {
        effort: u8,
    },
    JxlToJpeg,
    DngJxl {
        effort: u8,
    },
    DngCfaJxl {
        #[schemars(range(min = 1, max = 9))]
        effort: u8,
    },
    DngCfaRestore,
    Avif {
        quality: u8,
        bit_depth: u8,
        chroma: Chroma,
        speed: Speed,
        #[serde(default, skip_serializing_if = "Quantization::is_standard")]
        quantization: Quantization,
    },
    Heic {
        quality: u8,
        bit_depth: u8,
        chroma: Chroma,
        speed: Speed,
        #[serde(default, skip_serializing_if = "Quantization::is_standard")]
        quantization: Quantization,
    },
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PngCompression {
    Fast,
    Default,
    Best,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Chroma {
    Cs420,
    // High-quality RGB to 4:2:0 sampling. Native 4:2:0 surfaces stay intact.
    Cs420Hq,
    Cs444,
}
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Quantization {
    #[default]
    Standard,
    Iq,
    IqPlus,
}
impl Quantization {
    fn is_standard(&self) -> bool {
        *self == Self::Standard
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    Fast,
    Balanced,
    Quality,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MetadataPolicy {
    Strip,
    Preserve,
    /// Retain supported ordinary metadata while removing validated EXIF GPS.
    /// Opaque location carriers and unprovable pointer layouts are rejected.
    /// This policy does not promise to anonymize all location information.
    RemoveGps,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ColorPolicy {
    Unmanaged,
    PreserveIcc,
    /// Tag untagged or explicitly converted pixels as standard sRGB without
    /// changing sample values or bit depth. The built-in profile is embedded.
    TagSrgb,
    ConvertSrgb,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BackendPreference {
    Auto,
    Raster,
    Vips,
    Intel,
    Nvidia,
}

impl EncoderConfig {
    pub fn extension(&self) -> &'static str {
        match self {
            Self::Vips { name, .. } => vips::find(name).map_or("invalid", |s| &s.extension),
            Self::Jpeg { .. } | Self::Jpegli { .. } | Self::JxlToJpeg => "jpg",
            Self::Png { .. } => "png",
            Self::WebpLossless => "webp",
            Self::Tiff => "tiff",
            Self::Jxl { .. } | Self::JpegToJxl { .. } => "jxl",
            Self::DngJxl { .. } | Self::DngCfaJxl { .. } | Self::DngCfaRestore => "dng",
            Self::Avif { .. } => "avif",
            Self::Heic { .. } => "heic",
        }
    }
    pub fn is_dng_archive(&self) -> bool {
        matches!(
            self,
            Self::DngJxl { .. } | Self::DngCfaJxl { .. } | Self::DngCfaRestore
        )
    }
    pub fn is_reconstruction(&self) -> bool {
        self.is_dng_archive() || matches!(self, Self::JpegToJxl { .. } | Self::JxlToJpeg)
    }
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Vips { name, args } => return vips::validate(name, args, true),
            Self::Jpeg { quality, .. }
            | Self::Jpegli { quality, .. }
            | Self::Avif { quality, .. }
            | Self::Heic { quality, .. }
            | Self::Jxl { quality, .. }
                if !(1..=100).contains(quality) =>
            {
                return Err(Error::Invalid("quality must be 1..100".into()));
            }
            Self::JpegToJxl { effort }
            | Self::DngJxl { effort }
            | Self::DngCfaJxl { effort }
            | Self::Jxl { effort, .. }
                if !(1..=9).contains(effort) =>
            {
                return Err(Error::Invalid("effort must be 1..9".into()));
            }
            _ => {}
        }
        if let Self::Avif { bit_depth, .. } | Self::Heic { bit_depth, .. } = self
            && !matches!(bit_depth, 8 | 10)
        {
            return Err(Error::Invalid("AVIF/HEIC bit_depth must be 8 or 10".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SchedulerConfig {
    pub file_workers: usize,
    pub backend_threads: usize,
    pub memory_budget_mb: u64,
    pub max_pixels: u64,
    pub max_input_bytes: u64,
    pub max_files: usize,
}
impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            file_workers: 2,
            backend_threads: 4,
            memory_budget_mb: 4096,
            max_pixels: 100_000_000,
            max_input_bytes: 512 * 1024 * 1024,
            max_files: 100_000,
        }
    }
}
impl SchedulerConfig {
    pub fn memory_shortfall(&self, estimate: u64) -> String {
        format!(
            "单项预计需要 {} MiB，当前调度预算 {} MiB。请在设置中调高内存预算（CLI --memory-mb）。",
            estimate.div_ceil(1024 * 1024),
            self.memory_budget_mb
        )
    }

    /// Keep source and intermediate pixel-budget diagnostics consistent across backends.
    pub fn pixel_shortfall(&self, width: u32, height: u32, frames: u32) -> String {
        let pixels = u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(u64::from(frames));
        format!(
            "图像 {width}×{height}，{frames} 帧，共 {pixels} 像素，超过当前像素上限 max_pixels={}。请在设置中调高像素上限（CLI --max-pixels 至少 {pixels}）；缩小输出仍需读取原图，内存预算另行检查。",
            self.max_pixels
        )
    }

    pub fn validate(&self) -> Result<()> {
        if self.file_workers == 0
            || self.file_workers > 64
            || self.backend_threads == 0
            || self.backend_threads > 64
            || self.memory_budget_mb == 0
            || self.max_pixels == 0
            || self.max_input_bytes == 0
            || self.max_files == 0
        {
            return Err(Error::Invalid(
                "scheduler limits must be positive; workers/threads <= 64".into(),
            ));
        }
        if self.memory_budget_mb > 1_048_576 {
            return Err(Error::Invalid("memory budget exceeds 1 TiB".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CollisionPolicy {
    Error,
    Skip,
    Number,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchRequest {
    pub workflow: Workflow,
    pub inputs: Vec<PathBuf>,
    pub output_dir: PathBuf,
    pub collision: CollisionPolicy,
    pub scheduler: SchedulerConfig,
}

#[derive(Debug, Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);
impl CancellationToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub channels: u8,
    pub bits_per_channel: u8,
    pub frames: u32,
    pub format: String,
    pub has_alpha: bool,
}
#[derive(Debug, Clone)]
pub struct ImageJob {
    pub source: PathBuf,
    pub operations: Vec<Operation>,
    pub export: ExportSpec,
}
impl ImageJob {
    pub fn native_vips(&self) -> bool {
        matches!(self.export.encoder, EncoderConfig::Vips { .. })
            || self
                .operations
                .iter()
                .any(|op| matches!(op, Operation::Vips { .. }))
    }

    /// Route a hardware export by target format, otherwise by input format.
    /// Reconstruction stays on its dedicated byte-preserving path.
    pub fn hardware_backend(&self) -> Option<&'static str> {
        // Explicit vendors may decode into a libvips software saver. Auto keeps
        // the existing native libvips route for those explicitly named savers.
        if self.export.encoder.is_reconstruction()
            || (matches!(self.export.encoder, EncoderConfig::Vips { .. })
                && self.export.backend == BackendPreference::Auto)
        {
            return None;
        }
        let (avif, heic) = match self.export.backend {
            BackendPreference::Auto | BackendPreference::Nvidia => ("nvidia-avif", "nvidia-heic"),
            BackendPreference::Intel => ("intel-avif", "intel-heic"),
            _ => return None,
        };
        match self.export.encoder {
            EncoderConfig::Avif { .. } => Some(avif),
            EncoderConfig::Heic { .. } => Some(heic),
            _ => {
                let ext = self.source.extension();
                if ext.is_some_and(|ext| ext.eq_ignore_ascii_case("avif")) {
                    Some(avif)
                } else if ext.is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("heic") || ext.eq_ignore_ascii_case("heif")
                }) {
                    Some(heic)
                } else {
                    let jpeg_extension = is_jpeg_filename(&self.source);
                    let jpeg_outputs = matches!(
                        self.export.encoder,
                        EncoderConfig::Jpeg { .. }
                            | EncoderConfig::Jpegli { .. }
                            | EncoderConfig::Png { .. }
                            | EncoderConfig::Tiff
                            | EncoderConfig::WebpLossless
                            | EncoderConfig::Jxl { .. }
                            | EncoderConfig::Vips { .. }
                    );
                    if self.export.backend == BackendPreference::Intel
                        && (matches!(self.export.encoder, EncoderConfig::Jpeg { .. })
                            || (jpeg_extension && jpeg_outputs))
                    {
                        Some("intel-jpeg")
                    } else if self.export.backend == BackendPreference::Nvidia
                        && jpeg_extension
                        && jpeg_outputs
                    {
                        Some("nvidia-jpeg")
                    } else {
                        None
                    }
                }
            }
        }
    }

    pub fn nvidia_backend(&self) -> Option<&'static str> {
        self.hardware_backend()
            .filter(|id| id.starts_with("nvidia-"))
    }
}

/// Small, display-ready straight-alpha sRGB RGBA8 pixels. No encoded container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Verification {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub method: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentStatus {
    pub id: String,
    pub available: bool,
    pub version: Option<String>,
    pub detail: String,
}

/// An adapter retains ownership of its native graph. No forced raster conversion.
pub trait ProcessingBackend: Send + Sync {
    fn id(&self) -> &str;
    fn version(&self) -> String;
    /// Report capability without triggering optional native library loading.
    /// Immediately initialized backends inherit this default; deferred adapters
    /// override it with their actual discovery state.
    fn status(&self) -> ComponentStatus {
        ComponentStatus {
            id: self.id().to_owned(),
            available: true,
            version: Some(self.version()),
            detail: "registered processing backend; support is checked per job".into(),
        }
    }
    /// Returns a diagnostic on rejection; registry must never silently change semantics.
    fn supports(&self, job: &ImageJob) -> Result<()>;
    fn probe(&self, source: &Path, limits: &SchedulerConfig) -> Result<ImageInfo>;
    /// A configurable decoder (e.g. raw pixels or a selected page) needs the job.
    fn probe_job(&self, job: &ImageJob, limits: &SchedulerConfig) -> Result<ImageInfo> {
        self.probe(&job.source, limits)
    }
    fn estimate_memory(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64>;
    /// Encode and independently verify the temporary output. Never commits final paths.
    fn execute(
        &self,
        job: &ImageJob,
        temporary_output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification>;
    /// Decode and process directly into small display pixels. This never
    /// encodes a container or claims export success; export policy/quality
    /// belong to `execute`. Backends that cannot guarantee display-ready
    /// straight-alpha sRGB RGBA8 reject the job.
    fn preview_pixels(
        &self,
        job: &ImageJob,
        maximum_edge: u32,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<PreviewPixels> {
        let _ = (job, maximum_edge, limits, cancel);
        Err(Error::coded(
            ErrorKind::UnsupportedOperation,
            "backend does not implement direct display previews",
        ))
    }
}

impl Workflow {
    pub fn example() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            name: "Web images".into(),
            nodes: vec![
                Node {
                    id: "input".into(),
                    inputs: vec![],
                    kind: NodeKind::Source,
                },
                Node {
                    id: "resize".into(),
                    inputs: vec!["input".into()],
                    kind: NodeKind::Operation {
                        operation: Operation::Resize {
                            width: 2048,
                            height: 2048,
                            fit: Fit::Inside,
                            upscale: false,
                        },
                    },
                },
                Node {
                    id: "output".into(),
                    inputs: vec!["resize".into()],
                    kind: NodeKind::Export {
                        export: ExportSpec {
                            encoder: EncoderConfig::Jpeg {
                                quality: 90,
                                background: [255, 255, 255],
                            },
                            metadata: MetadataPolicy::Strip,
                            color: ColorPolicy::Unmanaged,
                            backend: BackendPreference::Auto,
                            naming: "{stem}_{branch}.{ext}".into(),
                        },
                    },
                },
            ],
        }
    }
}

pub fn workflow_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(Workflow)).expect("schema serialization")
}

#[cfg(test)]
mod quantization_tests {
    use super::*;

    #[test]
    fn legacy_hardware_encoders_and_explicit_standard_have_the_same_wire_bytes() {
        for legacy in [
            r#"{"format":"avif","quality":88,"bit_depth":8,"chroma":"cs420","speed":"balanced"}"#,
            r#"{"format":"heic","quality":88,"bit_depth":8,"chroma":"cs420","speed":"balanced"}"#,
        ] {
            let mut explicit: serde_json::Value = serde_json::from_str(legacy).unwrap();
            explicit["quantization"] = "standard".into();
            for encoder in [
                serde_json::from_str::<EncoderConfig>(legacy).unwrap(),
                serde_json::from_value(explicit).unwrap(),
            ] {
                assert!(matches!(
                    encoder,
                    EncoderConfig::Avif {
                        quantization: Quantization::Standard,
                        ..
                    } | EncoderConfig::Heic {
                        quantization: Quantization::Standard,
                        ..
                    }
                ));
                assert_eq!(serde_json::to_string(&encoder).unwrap(), legacy);
            }
        }
    }

    #[test]
    fn hardware_encoders_accept_only_known_quantization_modes() {
        for format in ["avif", "heic"] {
            let mut encoder = serde_json::json!({
                "format": format, "quality": 73, "bit_depth": 10,
                "chroma": "cs420_hq", "speed": "quality"
            });
            for (mode, key) in [(Quantization::Iq, "iq"), (Quantization::IqPlus, "iq_plus")] {
                encoder["quantization"] = key.into();
                let parsed: EncoderConfig = serde_json::from_value(encoder.clone()).unwrap();
                assert!(
                    matches!(parsed, EncoderConfig::Avif { quantization, .. } | EncoderConfig::Heic { quantization, .. } if quantization == mode)
                );
                assert_eq!(serde_json::to_value(parsed).unwrap(), encoder);
            }
            for key in ["IQ", "iq+", "unknown"] {
                encoder["quantization"] = key.into();
                assert!(serde_json::from_value::<EncoderConfig>(encoder.clone()).is_err());
            }
        }
    }
}

#[cfg(test)]
mod hardware_route_tests {
    use super::*;

    fn hardware_job(operation: Operation) -> ImageJob {
        ImageJob {
            source: PathBuf::from("alpha.png"),
            operations: vec![operation],
            export: ExportSpec {
                encoder: EncoderConfig::Avif {
                    quality: 75,
                    bit_depth: 8,
                    chroma: Chroma::Cs420,
                    speed: Speed::Balanced,
                    quantization: Quantization::Standard,
                },
                metadata: MetadataPolicy::Strip,
                color: ColorPolicy::ConvertSrgb,
                backend: BackendPreference::Auto,
                naming: "{stem}_out.{ext}".into(),
            },
        }
    }

    #[test]
    fn intel_jpeg_is_explicit_and_does_not_displace_heif_or_reconstruction() {
        let mut job = hardware_job(Operation::Rotate { degrees: 90 });
        job.export.encoder = EncoderConfig::Jpeg {
            quality: 90,
            background: [255, 255, 255],
        };
        assert_eq!(job.hardware_backend(), None);
        job.export.backend = BackendPreference::Intel;
        assert_eq!(job.hardware_backend(), Some("intel-jpeg"));
        job.source = PathBuf::from("extensionless");
        assert_eq!(job.hardware_backend(), Some("intel-jpeg"));
        job.source = PathBuf::from("input.heic");
        assert_eq!(job.hardware_backend(), Some("intel-heic"));
        job.source = PathBuf::from("input.JPEG");
        job.export.encoder = EncoderConfig::Png {
            compression: PngCompression::Fast,
        };
        assert_eq!(job.hardware_backend(), Some("intel-jpeg"));
        job.export.backend = BackendPreference::Nvidia;
        assert_eq!(job.hardware_backend(), Some("nvidia-jpeg"));
        job.export.backend = BackendPreference::Intel;
        job.export.encoder = EncoderConfig::JpegToJxl { effort: 7 };
        assert_eq!(job.hardware_backend(), None);
    }

    #[test]
    fn jpeg_filename_aliases_keep_explicit_routes_but_never_route_auto() {
        for name in ["a.jpg", "a.JPEG", "a.jpe", "a.JIF", "a.jfi", "a.jfif"] {
            assert!(is_jpeg_filename(Path::new(name)), "{name}");
            let mut job = hardware_job(Operation::Rotate { degrees: 90 });
            job.source = name.into();
            job.export.encoder = EncoderConfig::Png {
                compression: PngCompression::Fast,
            };
            job.export.backend = BackendPreference::Nvidia;
            assert_eq!(job.hardware_backend(), Some("nvidia-jpeg"), "{name}");
            job.export.backend = BackendPreference::Intel;
            assert_eq!(job.hardware_backend(), Some("intel-jpeg"), "{name}");
            job.export.backend = BackendPreference::Auto;
            assert_eq!(job.hardware_backend(), None, "{name}");
        }
        for name in ["a.png", "a.jpg.txt", "a", "a.jxl"] {
            assert!(!is_jpeg_filename(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn hardware_route_accepts_libvips_operations_before_encoding() {
        let flatten = Operation::Vips {
            name: "flatten".into(),
            args: Default::default(),
        };
        assert_eq!(
            hardware_job(flatten).hardware_backend(),
            Some("nvidia-avif")
        );
    }

    #[test]
    fn hardware_sources_can_use_software_jxl_and_explicit_native_savers() {
        let mut job = hardware_job(Operation::Rotate { degrees: 90 });
        for encoder in [
            EncoderConfig::Jxl {
                quality: 90,
                lossless: true,
                effort: 3,
            },
            EncoderConfig::Vips {
                name: "webpsave".into(),
                args: Default::default(),
            },
        ] {
            job.export.encoder = encoder;
            for (preference, heic) in [
                (BackendPreference::Nvidia, "nvidia-heic"),
                (BackendPreference::Intel, "intel-heic"),
            ] {
                job.export.backend = preference;
                job.source = "source.HEIC".into();
                assert_eq!(job.hardware_backend(), Some(heic));
                job.source = "source.JPEG".into();
                assert_eq!(
                    job.hardware_backend(),
                    Some(if preference == BackendPreference::Intel {
                        "intel-jpeg"
                    } else {
                        "nvidia-jpeg"
                    })
                );
                job.source = "source.png".into();
                assert_eq!(job.hardware_backend(), None);
            }
        }
        job.export.backend = BackendPreference::Auto;
        job.source = "source.heic".into();
        assert_eq!(job.hardware_backend(), None);
        job.export.encoder = EncoderConfig::Jxl {
            quality: 90,
            lossless: true,
            effort: 3,
        };
        assert_eq!(job.hardware_backend(), Some("nvidia-heic"));
    }

    #[test]
    fn nvidia_jpeg_hybrid_is_explicit_decode_only_and_never_replaces_auto_or_reconstruction() {
        let mut job = hardware_job(Operation::Rotate { degrees: 90 });
        job.source = "source.JPEG".into();
        job.export.encoder = EncoderConfig::Jpeg {
            quality: 90,
            background: [255, 255, 255],
        };
        assert_eq!(job.hardware_backend(), None);
        job.export.backend = BackendPreference::Nvidia;
        assert_eq!(job.hardware_backend(), Some("nvidia-jpeg"));
        job.export.encoder = EncoderConfig::Png {
            compression: PngCompression::Fast,
        };
        assert_eq!(job.hardware_backend(), Some("nvidia-jpeg"));
        job.export.backend = BackendPreference::Auto;
        assert_eq!(job.hardware_backend(), None);
        job.export.backend = BackendPreference::Nvidia;
        job.source = "source.png".into();
        assert_eq!(job.hardware_backend(), None);
        job.source = "source.JPEG".into();
        job.export.encoder = EncoderConfig::JpegToJxl { effort: 7 };
        assert_eq!(job.hardware_backend(), None);
    }
}
