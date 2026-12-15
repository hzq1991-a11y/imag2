use super::*;
use crate::{JxlBackend, LazyJxlBackend};
use imag2_core::{
    BackendPreference, CancellationToken, ColorPolicy, ComponentStatus, EncoderConfig, ImageInfo,
    ImageJob, MetadataPolicy, ProcessingBackend, SchedulerConfig, Verification,
};
use std::sync::{Arc, OnceLock};

pub(crate) struct DngBackend {
    jxl: Arc<LazyJxlBackend>,
    tested: OnceLock<std::result::Result<(), String>>,
}
impl DngBackend {
    pub(crate) fn new(jxl: Arc<LazyJxlBackend>) -> Self {
        Self {
            jxl,
            tested: OnceLock::new(),
        }
    }
    fn codec(&self) -> Result<&JxlBackend> {
        let test = self
            .tested
            .get_or_init(|| self.jxl.loaded().and_then(smoke).map_err(|e| e.to_string()));
        if let Err(reason) = test {
            return Err(Error::coded(ErrorKind::BackendUnavailable, reason.clone()));
        }
        self.jxl.loaded()
    }
    pub(crate) fn probe_component(&self) -> ComponentStatus {
        let _ = self.codec();
        self.status()
    }
}
fn smoke(codec: &JxlBackend) -> Result<()> {
    let cancel = CancellationToken::default();
    let mosaic: Vec<u8> = (0..128).map(|i| (i * 31) as u8).collect();
    let encoded = codec.encode_cfa(&mosaic, 8, 8, 3, 1, &cancel)?;
    if codec.decode_cfa(&encoded, 8, 8, 1, &cancel)? != mosaic {
        return Err(Error::Processing("libjxl CFA self-test mismatch".into()));
    }
    for bits in [8u8, 12, 16] {
        let bytes: Vec<u8> = (0..8 * 8 * 3 * (bits as usize).div_ceil(8))
            .map(|i| (i * 31) as u8 & if bits == 12 && i % 2 == 0 { 15 } else { 255 })
            .collect();
        let encoded = codec.encode_strip(&bytes, 8, 8, bits, false, 3, 1, &cancel)?;
        if codec.decode_strip(&encoded, 8, 8, bits, false, 1, &cancel)? != bytes {
            return Err(Error::Processing(
                "libjxl DNG strip self-test mismatch".into(),
            ));
        }
    }
    Ok(())
}
pub(super) fn validate(job: &ImageJob) -> Result<u8> {
    let effort = match job.export.encoder {
        EncoderConfig::DngJxl { effort } | EncoderConfig::DngCfaJxl { effort } => effort,
        EncoderConfig::DngCfaRestore => 0,
        _ => {
            return Err(Error::coded(
                ErrorKind::BackendUnavailable,
                "dng-jxl only handles DNG archives",
            ));
        }
    };
    job.export.encoder.validate()?;
    if job.export.backend != BackendPreference::Auto {
        return Err(Error::Unavailable("dng_jxl requires backend=auto".into()));
    }
    if !job.operations.is_empty() {
        return Err(Error::coded(
            ErrorKind::UnsupportedOperation,
            "DNG RAW recompression forbids pixel operations",
        ));
    }
    if job.export.metadata != MetadataPolicy::Preserve
        || job.export.color != ColorPolicy::PreserveIcc
    {
        return Err(Error::coded(
            ErrorKind::UnsupportedPolicy,
            "DNG RAW requires metadata=preserve and color=preserve_icc",
        ));
    }
    Ok(effort)
}
fn estimate(doc: &DngInspection) -> Result<u64> {
    let raw = doc.raw()?;
    let (w, h) = raw.dimensions(0, writer::split_rows(raw));
    let pixels = w * h;
    let extra = if raw.compression == 1 {
        0
    } else {
        raw.storage()
            .unwrap()
            .ranges
            .iter()
            .map(|r| r.byte_count)
            .max()
            .unwrap()
            * 8
    };
    // One native strip at a time, plus both metadata tables, graph and codec overhead.
    Ok(256 * 1024 * 1024
        + pixels * 160
        + extra
        + 2 * doc
            .ifds
            .iter()
            .flat_map(|i| &i.tags)
            .map(|t| t.byte_length)
            .sum::<u64>())
}
pub(super) fn check_limits(doc: &DngInspection, limits: &SchedulerConfig) -> Result<ImageInfo> {
    limits.validate()?;
    if doc.file_size > limits.max_input_bytes {
        return Err(budget("DNG exceeds max_input_bytes"));
    }
    let raw = doc.raw()?;
    let (width, height) = (raw.width.unwrap(), raw.height.unwrap());
    let (w, h) = raw.dimensions(0, None);
    if width * height > limits.max_pixels || w * h > limits.max_pixels {
        return Err(budget("DNG exceeds max_pixels"));
    }
    let required = estimate(doc)?;
    if required > limits.memory_budget_mb * 1024 * 1024 {
        return Err(budget(format!(
            "DNG strip processing requires an estimated {required} bytes"
        )));
    }
    Ok(ImageInfo {
        width: width as u32,
        height: height as u32,
        bits_per_channel: raw.bits_per_sample[0] as u8,
        channels: 3,
        has_alpha: false,
        frames: 1,
        format: "dng".into(),
    })
}
impl ProcessingBackend for DngBackend {
    fn id(&self) -> &str {
        "dng-jxl"
    }
    fn version(&self) -> String {
        format!("DNG 1.7 v3 + imag2 CFA v1 / libjxl {}", self.jxl.version())
    }
    fn status(&self) -> ComponentStatus {
        let (available, detail) = match self.tested.get() {
            None => (
                false,
                "not probed; DNG 1.7 LinearRaw RGB strip/tile writer".into(),
            ),
            Some(Ok(())) => (
                true,
                concat!(
                    "DNG 1.7 lossless 52546, LinearRaw RGB 8/12/16 uncompressed strips or SOF3 strips/tiles, ",
                    "8-bit lossy JPEG strips/tiles via JPEG reconstruction, imag2 experimental CFA16 archive and restore, libjxl strip self-test passed"
                )
                .into(),
            ),
            Some(Err(e)) => (false, e.clone()),
        };
        ComponentStatus {
            id: self.id().into(),
            available,
            version: available.then(|| self.version()),
            detail,
        }
    }
    fn supports(&self, job: &ImageJob) -> Result<()> {
        validate(job)?;
        Ok(())
    }
    fn probe(&self, source: &Path, limits: &SchedulerConfig) -> Result<ImageInfo> {
        let info = check_limits(&inspect_dng(source)?, limits)?;
        self.codec()?;
        Ok(info)
    }
    fn probe_job(&self, job: &ImageJob, limits: &SchedulerConfig) -> Result<ImageInfo> {
        validate(job)?;
        if let Some(restore) = cfa::mode(job) {
            let plan = cfa::plan(&job.source, restore, Some(limits))?;
            self.codec()?;
            Ok(plan.info)
        } else {
            self.probe(&job.source, limits)
        }
    }
    fn estimate_memory(&self, job: &ImageJob, _: &ImageInfo) -> Result<u64> {
        validate(job)?;
        if let Some(restore) = cfa::mode(job) {
            return Ok(cfa::plan(&job.source, restore, None)?.memory);
        }
        estimate(&inspect_dng(&job.source)?)
    }
    fn execute(
        &self,
        job: &ImageJob,
        temporary_output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        cancel.check()?;
        let effort = validate(job)?;
        if let Some(restore) = cfa::mode(job) {
            let plan = cfa::plan(&job.source, restore, Some(limits))?;
            return plan.execute(
                &job.source,
                temporary_output,
                self.codec()?,
                effort,
                limits,
                cancel,
            );
        }
        let doc = inspect_dng(&job.source)?;
        let info = check_limits(&doc, limits)?;
        let codec = self.codec()?;
        writer::write(
            &job.source,
            temporary_output,
            &doc,
            Some((codec, effort)),
            limits.backend_threads,
            cancel,
        )?;
        let method = verify::compare(
            &job.source,
            temporary_output,
            &doc,
            Some(codec),
            limits.backend_threads,
            cancel,
        )?;
        Ok(Verification {
            width: Some(info.width),
            height: Some(info.height),
            method,
        })
    }
}
