use imag2_core::{
    BackendPreference, ComponentStatus, EncoderConfig, Error, ErrorKind, ImageJob,
    ProcessingBackend, Result,
};
use std::{fmt, sync::Arc};

fn rejection_priority(kind: ErrorKind) -> u8 {
    match kind {
        ErrorKind::BackendUnavailable => 0,
        ErrorKind::UnsupportedFormat => 1,
        ErrorKind::UnsupportedOperation => 2,
        ErrorKind::UnsupportedPolicy => 3,
        _ => 4,
    }
}

#[derive(Clone, Default)]
pub struct BackendRegistry {
    backends: Vec<Arc<dyn ProcessingBackend>>,
}

impl fmt::Debug for BackendRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BackendRegistry")
            .field(
                "backends",
                &self
                    .backends
                    .iter()
                    .map(|backend| backend.id())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl BackendRegistry {
    /// Earlier backends have higher priority. Explicit backend preferences are
    /// interpreted by `supports`, so registry selection cannot change semantics.
    pub fn new(backends: Vec<Arc<dyn ProcessingBackend>>) -> Self {
        Self { backends }
    }

    /// Inspect current adapter state without forcing deferred native loads.
    pub fn statuses(&self) -> Vec<ComponentStatus> {
        self.backends
            .iter()
            .map(|backend| backend.status())
            .collect()
    }

    pub fn select(&self, job: &ImageJob) -> Result<Arc<dyn ProcessingBackend>> {
        self.validate_ids()?;
        if job.export.backend == BackendPreference::Raster
            && !self.backends.iter().any(|backend| backend.id() == "raster")
        {
            return Err(Error::Unavailable(
                "Rust raster is unavailable. Change backend to vips or auto and review the preview before exporting.".into(),
            ));
        }
        let dedicated = if job.export.encoder.is_dng_archive() {
            Some("dng-jxl")
        } else {
            job.hardware_backend()
        };
        if let Some(id) = dedicated
            && let Some(backend) = self.backends.iter().find(|b| b.id() == id)
        {
            backend.supports(job)?;
            return Ok(Arc::clone(backend));
        }
        if matches!(
            job.export.encoder,
            EncoderConfig::DngCfaJxl { .. } | EncoderConfig::DngCfaRestore
        ) {
            return Err(Error::Unavailable(
                "DNG CFA archive and restore require the dng-jxl backend".into(),
            ));
        }
        let mut reasons = Vec::new();
        let mut rejection = ErrorKind::BackendUnavailable;
        let mut jxl_rejection = None;
        let dedicated_jxl = job.export.backend == BackendPreference::Auto
            && (matches!(
                job.export.encoder,
                EncoderConfig::JpegToJxl { .. }
                    | EncoderConfig::JxlToJpeg
                    | EncoderConfig::Jxl { .. }
            ) || job
                .source
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jxl")));
        for backend in &self.backends {
            match backend.supports(job) {
                Ok(()) => return Ok(Arc::clone(backend)),
                Err(error) => {
                    // Other pixel adapters cannot diagnose dedicated JXL codec
                    // failures. Retain its rejection, including a missing DLL.
                    if dedicated_jxl && backend.id() == "jxl" {
                        jxl_rejection = Some(error.kind());
                    }
                    // An available backend's concrete rejection is more useful
                    // than adapters declining an explicit backend preference.
                    if rejection_priority(error.kind()) > rejection_priority(rejection) {
                        rejection = error.kind();
                    }
                    reasons.push(format!("{}: {error}", backend.id()));
                }
            }
        }
        let detail = if reasons.is_empty() {
            "no backends registered".into()
        } else {
            reasons.join("; ")
        };
        Err(Error::coded(
            jxl_rejection.unwrap_or(rejection),
            format!("no backend supports the requested job ({detail})"),
        ))
    }

    pub(crate) fn selected(&self, id: &str, job: &ImageJob) -> Result<Arc<dyn ProcessingBackend>> {
        self.validate_ids()?;
        let backend = self
            .backends
            .iter()
            .find(|backend| backend.id() == id)
            .ok_or_else(|| {
                Error::Unavailable(format!("planned backend {id} is no longer registered"))
            })?;
        backend.supports(job).map_err(|error| {
            Error::coded(
                error.kind(),
                format!("planned backend {id} rejected job: {error}"),
            )
        })?;
        Ok(Arc::clone(backend))
    }

    pub(crate) fn validate_ids(&self) -> Result<()> {
        let mut ids = std::collections::HashSet::new();
        for backend in &self.backends {
            if backend.id().trim().is_empty() || !ids.insert(backend.id()) {
                return Err(Error::Invalid(
                    "backend registry IDs must be nonempty and unique".into(),
                ));
            }
        }
        Ok(())
    }
}
