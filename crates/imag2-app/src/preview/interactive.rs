//! Low-latency display preview. Export-verified previews remain PreviewService::render.
use super::{PreviewImage, PreviewRequest, PreviewService};
use imag2_core::*;
use imag2_engine::{BranchPlan, compile_workflow};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::Path,
    sync::Arc,
    time::{Instant, SystemTime},
};

const INTERACTIVE_REVISION: &str = "direct-srgb-rgba-v2-native-color";
const MAX_MEMORY_BYTES: usize = 32 * 1024 * 1024;
const MAX_MEMORY_ENTRIES: usize = 96;

#[derive(Clone, Debug, PartialEq, Eq)]
struct SourceStamp {
    length: u64,
    modified: SystemTime,
}
impl SourceStamp {
    fn read(path: &Path, limits: &SchedulerConfig) -> Result<Self> {
        let metadata = fs::metadata(path)
            .map_err(|error| Error::coded(ErrorKind::SourceUnreadable, error.to_string()))?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(Error::coded(
                ErrorKind::SourceUnreadable,
                "preview input is not a nonempty regular file",
            ));
        }
        if metadata.len() > limits.max_input_bytes {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                "preview input exceeds file byte limit",
            ));
        }
        Ok(Self {
            length: metadata.len(),
            modified: metadata.modified()?,
        })
    }
}
struct Entry {
    image: PreviewImage,
    bytes: usize,
}
#[derive(Default)]
pub(super) struct InteractiveCache {
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
    used: usize,
}
impl InteractiveCache {
    fn get(&mut self, key: &str) -> Option<PreviewImage> {
        let entry = self.entries.get(key)?;
        let mut image = entry.image.clone();
        image.cache_hit = true;
        self.order.retain(|old| old != key);
        self.order.push_back(key.to_owned());
        Some(image)
    }
    fn insert(&mut self, key: String, image: PreviewImage) {
        let bytes = image.rgba.len();
        if bytes > MAX_MEMORY_BYTES {
            return;
        }
        if let Some(old) = self.entries.remove(&key) {
            self.used -= old.bytes;
        }
        self.order.retain(|old| old != &key);
        while self.used.saturating_add(bytes) > MAX_MEMORY_BYTES
            || self.entries.len() >= MAX_MEMORY_ENTRIES
        {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&old) {
                self.used -= entry.bytes;
            }
        }
        self.used += bytes;
        self.order.push_back(key.clone());
        self.entries.insert(key, Entry { image, bytes });
    }
    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.used = 0;
    }
}

impl PreviewService {
    /// Direct display of decoded/processed pixels or a DNG source preview.
    /// It does not encode, transport
    /// metadata, simulate compression artifacts, or establish export eligibility.
    /// Cache identity uses file metadata; use refresh_interactive after external
    /// edits with preserved timestamps. Verified render continues hashing content.
    pub fn render_interactive(
        &self,
        request: &PreviewRequest,
        cancel: &CancellationToken,
    ) -> Result<PreviewImage> {
        let start = Instant::now();
        cancel.check()?;
        request.scheduler.validate()?;
        if !(1..=4096).contains(&request.maximum_edge) {
            return Err(Error::Invalid("preview edge must be 1..4096".into()));
        }
        let workflow = compile_workflow(&request.workflow)?;
        let branch = workflow
            .branches
            .iter()
            .find(|branch| branch.id == request.branch)
            .ok_or_else(|| Error::Invalid(format!("unknown preview branch {}", request.branch)))?;
        if !matches!(
            branch.export.encoder,
            EncoderConfig::Jpeg { .. }
                | EncoderConfig::Jpegli { .. }
                | EncoderConfig::Png { .. }
                | EncoderConfig::WebpLossless
                | EncoderConfig::Tiff
                | EncoderConfig::Jxl { .. }
                | EncoderConfig::Avif { .. }
                | EncoderConfig::Heic { .. }
                | EncoderConfig::DngJxl { .. }
                | EncoderConfig::DngCfaJxl { .. }
                | EncoderConfig::DngCfaRestore
                | EncoderConfig::Vips { .. }
        ) {
            return Err(Error::coded(
                ErrorKind::UnsupportedFormat,
                "interactive preview requires an ordinary pixel export or DNG source preview",
            ));
        }
        let source = request
            .source
            .canonicalize()
            .map_err(|error| Error::coded(ErrorKind::SourceUnreadable, error.to_string()))?;
        let stamp = SourceStamp::read(&source, &request.scheduler)?;
        // Full workflow and scheduler stay in the key even though the display
        // does not simulate compression. No budget/policy edit reuses an old view.
        let key = interactive_key(&source, &stamp, request)?;
        if let Some(mut image) = self
            .0
            .interactive
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key)
        {
            check_stamp(&source, &stamp, &request.scheduler)?;
            cancel.check()?;
            image.elapsed_ms = start.elapsed().as_millis().try_into().unwrap_or(u64::MAX);
            return Ok(image);
        }
        let _permit = self.permit(cancel)?;
        // Another clone may have populated the result while this caller waited.
        if let Some(mut image) = self
            .0
            .interactive
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key)
        {
            check_stamp(&source, &stamp, &request.scheduler)?;
            cancel.check()?;
            image.elapsed_ms = start.elapsed().as_millis().try_into().unwrap_or(u64::MAX);
            return Ok(image);
        }
        let (pixels, info, backend_id, backend_version) =
            self.display_pixels(&source, &stamp, branch, request, cancel)?;
        let expected = (pixels.width as usize)
            .checked_mul(pixels.height as usize)
            .and_then(|n| n.checked_mul(4));
        if pixels.width == 0
            || pixels.height == 0
            || pixels.width.max(pixels.height) > request.maximum_edge
            || expected != Some(pixels.rgba.len())
        {
            return Err(Error::coded(
                ErrorKind::VerificationFailed,
                "interactive backend returned invalid preview dimensions or RGBA length",
            ));
        }
        check_stamp(&source, &stamp, &request.scheduler)?;
        cancel.check()?;
        let image = PreviewImage {
            key: key.clone(),
            width: pixels.width,
            height: pixels.height,
            rgba: Arc::from(pixels.rgba),
            source_info: info,
            backend_id,
            backend_version,
            cache_hit: false,
            elapsed_ms: start.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
        };
        self.0
            .interactive
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key, image.clone());
        Ok(image)
    }
    fn display_pixels(
        &self,
        source: &Path,
        stamp: &SourceStamp,
        branch: &BranchPlan,
        request: &PreviewRequest,
        cancel: &CancellationToken,
    ) -> Result<(PreviewPixels, ImageInfo, String, String)> {
        let mut job = ImageJob {
            source: source.to_owned(),
            operations: branch.operations.clone(),
            export: branch.export.clone(),
        };
        if job.export.encoder.is_dng_archive() {
            return self.dng_display(job, stamp, request, cancel);
        }
        // A hardware source decoder can feed a software encoder at export.
        // Interactive display needs only that decoder, never the target DLL,
        // saver capability or its full encoding workspace.
        let hardware_software_export = job.hardware_backend().is_some()
            && matches!(
                job.export.encoder,
                EncoderConfig::Jxl { .. }
                    | EncoderConfig::Jpegli { .. }
                    | EncoderConfig::Vips { .. }
            );
        let nvidia_jpeg_export = job.hardware_backend() == Some("nvidia-jpeg")
            && matches!(job.export.encoder, EncoderConfig::Jpeg { .. });
        let export = &mut job.export;
        // Policies that alter file metadata belong to export validation. Image
        // geometry/color are interpreted by the existing backend pixel graph.
        export.metadata = MetadataPolicy::Strip;
        // Skip encoder probes, retaining a requested hardware source decoder.
        let hardware_export = nvidia_jpeg_export
            || (matches!(
                export.encoder,
                EncoderConfig::Avif { .. } | EncoderConfig::Heic { .. }
            ) && matches!(
                export.backend,
                BackendPreference::Auto | BackendPreference::Nvidia | BackendPreference::Intel
            ) || (matches!(export.encoder, EncoderConfig::Jpeg { .. })
                && export.backend == BackendPreference::Intel));
        if hardware_export || hardware_software_export {
            export.encoder = EncoderConfig::Png {
                compression: PngCompression::Fast,
            };
        }
        let decoder = job.hardware_backend();
        if hardware_export
            && (decoder.is_none()
                || (decoder == Some("nvidia-jpeg") && !nvidia_jpeg_export)
                || (decoder == Some("intel-jpeg")
                    && !matches!(branch.export.encoder, EncoderConfig::Jpeg { .. })))
            && matches!(
                job.export.backend,
                BackendPreference::Intel | BackendPreference::Nvidia
            )
        {
            job.export.backend = BackendPreference::Auto;
        }
        // Hardware display paths convert tagged frames before operations;
        // libvips paths convert after all operations. Raster cannot convert
        // profiles: retain PreserveIcc so its display finisher accepts untagged
        // pixels and explicitly rejects any unconverted source profile.
        if job.export.color == ColorPolicy::PreserveIcc && job.hardware_backend().is_some() {
            job.export.color = ColorPolicy::ConvertSrgb;
        }
        let backend = self.0.app.registry.select(&job)?;
        let info = backend.probe_job(&job, &request.scheduler)?;
        if !info.format.starts_with("vips:") {
            check_info(&info, &request.scheduler)?;
        }
        let estimate = backend.estimate_memory(&job, &info)?;
        if estimate
            > request
                .scheduler
                .memory_budget_mb
                .saturating_mul(1024 * 1024)
        {
            return Err(Error::coded(
                ErrorKind::BudgetExceeded,
                request.scheduler.memory_shortfall(estimate),
            ));
        }
        cancel.check()?;
        let pixels =
            backend.preview_pixels(&job, request.maximum_edge, &request.scheduler, cancel)?;
        Ok((pixels, info, backend.id().to_owned(), backend.version()))
    }
    fn dng_display(
        &self,
        mut job: ImageJob,
        stamp: &SourceStamp,
        request: &PreviewRequest,
        cancel: &CancellationToken,
    ) -> Result<(PreviewPixels, ImageInfo, String, String)> {
        use imag2_adapters::dng::{SourcePreview, source_preview};
        let edge = request.maximum_edge;
        let limits = &request.scheduler;
        let raw = match source_preview(&job, edge, limits, cancel)? {
            SourcePreview::Embedded(preview) => {
                let (width, height) = preview.jpeg_size;
                return Ok((
                    preview.pixels,
                    preview.source_info,
                    "dng-embedded-jpeg".into(),
                    format!("v1 · {width}×{height}"),
                ));
            }
            SourcePreview::Develop(info) => info,
        };
        cancel.check()?;
        // The desktop schedules the selected source before the list. Reuse
        // only a matching half-size development, after checking the smaller
        // request's own JPEG selection, limits and RAW layout above.
        if edge == 96 && raw.width.max(raw.height) >= 1024 {
            let mut selected = request.clone();
            selected.maximum_edge = 512;
            let key = interactive_key(&job.source, stamp, &selected)?;
            let cached = self
                .0
                .interactive
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&key);
            if let Some(frame) =
                cached.filter(|f| f.backend_id == "dng-dcrawload" && f.width.max(f.height) == 512)
            {
                let source = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
                    frame.width,
                    frame.height,
                    frame.rgba,
                )
                .ok_or_else(|| Error::Processing("invalid cached RAW display frame".into()))?;
                let scale = |n: u32| ((n * edge + 256) / 512).max(1);
                let thumb = image::imageops::resize(
                    &source,
                    scale(frame.width),
                    scale(frame.height),
                    image::imageops::FilterType::Lanczos3,
                );
                let pixels = PreviewPixels {
                    width: thumb.width(),
                    height: thumb.height(),
                    rgba: thumb.into_raw(),
                };
                return Ok((
                    pixels,
                    raw,
                    frame.backend_id,
                    format!("{} · 512px", frame.backend_version),
                ));
            }
        }
        // Only the display copy uses LibRaw. Never submit the display graph to
        // the archival writer or use the developed RGB layout as sensor info.
        job.export.backend = BackendPreference::Vips;
        job.export.encoder = EncoderConfig::Png {
            compression: PngCompression::Fast,
        };
        job.export.metadata = MetadataPolicy::Strip;
        job.export.color = ColorPolicy::Unmanaged;
        job.operations.push(Operation::Vips {
            name: "dcrawload".into(),
            args: [
                ("bitdepth".into(), "16".into()),
                ("auto-brightness".into(), "true".into()),
                (
                    "half-size".into(),
                    (raw.width.max(raw.height) / 2 >= edge).to_string(),
                ),
            ]
            .into(),
        });
        // dcrawload 8.19 emits linear Rec.2020, even at 8 bits. Convert at
        // sensor precision before the shared display resize and RGBA8 handoff.
        for name in ["CICP2scRGB", "scRGB2sRGB"] {
            job.operations.push(Operation::Vips {
                name: name.into(),
                args: Default::default(),
            });
        }
        let backend = self.0.app.registry.select(&job)?;
        let pixels = backend.preview_pixels(&job, edge, limits, cancel)?;
        Ok((pixels, raw, "dng-dcrawload".into(), backend.version()))
    }
    /// Explicit refresh discards all metadata-keyed display images. The next
    /// request decodes again, including edits that preserve file size and mtime.
    pub fn refresh_interactive(&self) {
        self.0
            .interactive
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }
}
fn interactive_key(source: &Path, stamp: &SourceStamp, request: &PreviewRequest) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(INTERACTIVE_REVISION);
    update_path_hash(&mut hash, source);
    hash.update(stamp.length.to_le_bytes());
    hash.update(format!("{:?}", stamp.modified));
    hash.update(serde_json::to_vec(&request.workflow)?);
    hash.update(request.branch.as_bytes());
    hash.update(request.maximum_edge.to_le_bytes());
    hash.update(serde_json::to_vec(&request.scheduler)?);
    Ok(format!("{:x}", hash.finalize()))
}

fn update_path_hash(hash: &mut Sha256, path: &Path) {
    hash.update(path.as_os_str().as_encoded_bytes());
}
fn check_stamp(source: &Path, expected: &SourceStamp, limits: &SchedulerConfig) -> Result<()> {
    if &SourceStamp::read(source, limits)? != expected {
        return Err(Error::coded(
            ErrorKind::SourceChanged,
            "source changed while decoding interactive preview",
        ));
    }
    Ok(())
}
fn check_info(info: &ImageInfo, limits: &SchedulerConfig) -> Result<()> {
    if info.width == 0
        || info.height == 0
        || u64::from(info.width) * u64::from(info.height) > limits.max_pixels
    {
        return Err(Error::coded(
            ErrorKind::BudgetExceeded,
            "interactive preview exceeds source pixel limit",
        ));
    }
    let hardware10 =
        matches!(info.format.as_str(), "avif" | "heic" | "heif") && info.bits_per_channel == 10;
    if info.frames != 1 || (info.bits_per_channel != 8 && !hardware10) {
        return Err(Error::coded(
            ErrorKind::UnsupportedFormat,
            "interactive preview requires one 8-bit frame or a 10-bit AVIF/HEIC",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AdapterConfig, AppService};
    use image::{ImageBuffer, Rgba};

    fn setup() -> (tempfile::TempDir, PreviewService, PreviewRequest) {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.png");
        ImageBuffer::from_fn(12, 8, |x, y| {
            Rgba([x as u8 * 10, y as u8 * 20, 80, if x == 0 { 0 } else { 255 }])
        })
        .save(&source)
        .unwrap();
        let service = PreviewService::new(
            AppService::new(AdapterConfig::default()),
            super::super::PreviewConfig {
                directory: temp.path().join("cache"),
                capacity_bytes: 1024 * 1024,
            },
        )
        .unwrap();
        let mut workflow = Workflow::example();
        workflow.nodes.remove(1);
        workflow.nodes[1].inputs = vec!["input".into()];
        if let NodeKind::Export { export } = &mut workflow.nodes[1].kind {
            export.encoder = EncoderConfig::Png {
                compression: PngCompression::Fast,
            };
            export.backend = BackendPreference::Auto;
            export.color = ColorPolicy::Unmanaged;
        }
        let request = PreviewRequest {
            source,
            workflow,
            branch: "output".into(),
            maximum_edge: 12,
            scheduler: SchedulerConfig::default(),
        };
        (temp, service, request)
    }
    #[test]
    fn direct_preview_has_no_export_files_and_warm_requests_share_pixels() {
        let (temp, service, request) = setup();
        let first = service
            .render_interactive(&request, &CancellationToken::default())
            .unwrap();
        let second = service
            .render_interactive(&request, &CancellationToken::default())
            .unwrap();
        assert!(!first.cache_hit);
        assert!(second.cache_hit);
        assert!(Arc::ptr_eq(&first.rgba, &second.rgba));
        assert_eq!(
            first.rgba.as_ref(),
            image::open(&request.source).unwrap().into_rgba8().as_raw()
        );
        assert_eq!(
            fs::read_dir(temp.path().join("cache")).unwrap().count(),
            1,
            "only OS lock, no encoded intermediates or disk preview"
        );
    }
    #[test]
    fn edits_limits_and_source_stat_changes_invalidate_or_reject_cached_display() {
        let (_temp, service, mut request) = setup();
        let first = service
            .render_interactive(&request, &CancellationToken::default())
            .unwrap();
        request.maximum_edge = 4;
        let smaller = service
            .render_interactive(&request, &CancellationToken::default())
            .unwrap();
        assert_ne!(first.key, smaller.key);
        assert_eq!(smaller.width, 4);
        request.scheduler.max_pixels = 2;
        assert_eq!(
            service
                .render_interactive(&request, &CancellationToken::default())
                .unwrap_err()
                .kind(),
            ErrorKind::BudgetExceeded
        );
        request.scheduler = SchedulerConfig::default();
        let cancelled = CancellationToken::default();
        cancelled.cancel();
        assert_eq!(
            service
                .render_interactive(&request, &cancelled)
                .unwrap_err()
                .kind(),
            ErrorKind::Cancelled
        );
        fs::write(&request.source, b"broken new source").unwrap();
        assert!(
            service
                .render_interactive(&request, &CancellationToken::default())
                .is_err()
        );
    }
    #[test]
    fn explicit_refresh_redecodes_unchanged_stamps_and_cache_is_bounded() {
        let (_temp, service, request) = setup();
        let first = service
            .render_interactive(&request, &CancellationToken::default())
            .unwrap();
        service.refresh_interactive();
        let next = service
            .render_interactive(&request, &CancellationToken::default())
            .unwrap();
        assert!(!next.cache_hit);
        assert!(!Arc::ptr_eq(&first.rgba, &next.rgba));
        let mut cache = InteractiveCache::default();
        for index in 0..1000 {
            cache.insert(index.to_string(), first.clone());
        }
        assert!(cache.entries.len() <= MAX_MEMORY_ENTRIES);
        assert!(cache.used <= MAX_MEMORY_BYTES);
        assert!(cache.get("0").is_none());
    }
    #[cfg(windows)]
    #[test]
    fn path_hash_does_not_merge_distinct_unpaired_surrogates() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
        let path = |unit| PathBuf::from(OsString::from_wide(&[unit]));
        let mut left = Sha256::new();
        let mut right = Sha256::new();
        update_path_hash(&mut left, &path(0xd800));
        update_path_hash(&mut right, &path(0xd801));
        assert_ne!(left.finalize(), right.finalize());
    }
}
