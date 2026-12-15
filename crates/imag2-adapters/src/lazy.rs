//! Deferred libjxl discovery. Registration never loads native code.
use crate::{JxlBackend, VipsBackend, jxl};
use imag2_core::{
    CancellationToken, ComponentStatus, Error, ErrorKind, ImageInfo, ImageJob, ProcessingBackend,
    Result, SchedulerConfig, Verification,
};
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

// Capture overrides at construction, so changing the process environment cannot
// silently replace the library selected for an existing service.
enum LibrarySource {
    Explicit(PathBuf),
    EmptyEnvironment,
    DefaultSearch,
}

struct LoadFailure {
    kind: ErrorKind,
    message: String,
}

/// Registered before libvips, but initialized only
/// after a related request passes strict reconstruction preflight.
pub struct LazyJxlBackend {
    source: LibrarySource,
    backend: OnceLock<std::result::Result<JxlBackend, LoadFailure>>,
    pixels: Option<VipsBackend>,
}

impl LazyJxlBackend {
    pub fn new(path: Option<&Path>) -> Self {
        let source = if let Some(path) = path {
            LibrarySource::Explicit(path.to_owned())
        } else {
            match std::env::var_os("IMAG2_JXL_DLL") {
                Some(path) if path.is_empty() => LibrarySource::EmptyEnvironment,
                Some(path) => LibrarySource::Explicit(path.into()),
                None => LibrarySource::DefaultSearch,
            }
        };
        Self {
            source,
            backend: OnceLock::new(),
            pixels: None,
        }
    }

    pub(crate) fn with_pixels(mut self, pixels: Option<VipsBackend>) -> Self {
        self.pixels = pixels;
        self
    }

    pub(crate) fn loaded(&self) -> Result<&JxlBackend> {
        match self.backend.get_or_init(|| {
            let result = match &self.source {
                LibrarySource::Explicit(path) => JxlBackend::load(Some(path)),
                LibrarySource::EmptyEnvironment => Err(Error::coded(
                    ErrorKind::BackendUnavailable,
                    "IMAG2_JXL_DLL is empty",
                )),
                LibrarySource::DefaultSearch => JxlBackend::load_default(),
            };
            result
                .map(|backend| backend.with_pixel_backend(self.pixels.clone()))
                .map_err(|error| LoadFailure {
                    kind: error.kind(),
                    message: error.to_string(),
                })
        }) {
            Ok(backend) => Ok(backend),
            Err(error) => Err(Error::coded(error.kind, error.message.clone())),
        }
    }

    /// Inspect the cached state without starting discovery or loading a DLL.
    pub fn status(&self) -> ComponentStatus {
        match self.backend.get() {
            Some(Ok(backend)) => ComponentStatus {
                id: "jxl".into(),
                available: backend.pixel_failure().is_none(),
                version: Some(backend.version()),
                detail: match backend.pixel_failure() {
                    Some((_, error)) => format!("strict JPEG reconstruction loaded; ordinary pixel API unavailable: {error}"),
                    None => format!(
                        "strict JPEG byte reconstruction; ordinary single-frame 8-bit JXL pixels with direct memory handoff; metadata=strip; {}",
                        backend.library_path().display()
                    ),
                },
            },
            Some(Err(error)) => ComponentStatus {
                id: "jxl".into(),
                available: false,
                version: None,
                detail: error.message.clone(),
            },
            None => ComponentStatus {
                id: "jxl".into(),
                available: false,
                version: None,
                detail: "not probed; loaded on first JXL pixel or strict JPEG/JXL reconstruction supports/probe/execute or explicit doctor probe".into(),
            },
        }
    }

    /// Doctor explicitly requests native symbol/ABI discovery. Successful and
    /// failed loads are both reused by subsequent requests to this adapter.
    pub fn probe_component(&self) -> ComponentStatus {
        match self.loaded().and_then(JxlBackend::probe_pixel_api) {
            Ok(()) => self.status(),
            Err(error) => ComponentStatus {
                id: "jxl".into(),
                available: false,
                version: self
                    .backend
                    .get()
                    .and_then(|value| value.as_ref().ok())
                    .map(ProcessingBackend::version),
                detail: error.to_string(),
            },
        }
    }
}

impl ProcessingBackend for LazyJxlBackend {
    fn id(&self) -> &str {
        "jxl"
    }

    fn version(&self) -> String {
        self.backend
            .get()
            .and_then(|result| result.as_ref().ok())
            .map_or_else(|| "not probed".into(), ProcessingBackend::version)
    }

    fn status(&self) -> ComponentStatus {
        LazyJxlBackend::status(self)
    }

    fn supports(&self, job: &ImageJob) -> Result<()> {
        jxl::check_support(job)?;
        self.loaded()?.supports(job)
    }

    fn probe(&self, source: &Path, limits: &SchedulerConfig) -> Result<ImageInfo> {
        limits.validate()?;
        if self.backend.get().is_none() {
            jxl::check_probe(source)?;
        }
        self.loaded()?.probe(source, limits)
    }

    fn probe_job(&self, job: &ImageJob, limits: &SchedulerConfig) -> Result<ImageInfo> {
        limits.validate()?;
        jxl::check_support(job)?;
        self.loaded()?.probe_job(job, limits)
    }

    fn estimate_memory(&self, job: &ImageJob, info: &ImageInfo) -> Result<u64> {
        jxl::check_job(job)?;
        self.loaded()?.estimate_memory(job, info)
    }

    fn execute(
        &self,
        job: &ImageJob,
        temporary_output: &Path,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<Verification> {
        cancel.check()?;
        limits.validate()?;
        jxl::check_support(job)?;
        self.loaded()?
            .execute(job, temporary_output, limits, cancel)
    }

    fn preview_pixels(
        &self,
        job: &ImageJob,
        maximum_edge: u32,
        limits: &SchedulerConfig,
        cancel: &CancellationToken,
    ) -> Result<imag2_core::PreviewPixels> {
        cancel.check()?;
        limits.validate()?;
        jxl::check_support(job)?;
        self.loaded()?
            .preview_pixels(job, maximum_edge, limits, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imag2_core::{
        BackendPreference, ColorPolicy, EncoderConfig, ExportSpec, MetadataPolicy, Operation,
    };

    fn job(source: &Path, encoder: EncoderConfig) -> ImageJob {
        ImageJob {
            source: source.into(),
            operations: vec![],
            export: ExportSpec {
                encoder,
                metadata: MetadataPolicy::Preserve,
                color: ColorPolicy::PreserveIcc,
                backend: BackendPreference::Auto,
                naming: "{stem}.{ext}".into(),
            },
        }
    }

    fn assert_not_probed(backend: &LazyJxlBackend) {
        let status = backend.status();
        assert!(!status.available);
        assert!(status.version.is_none());
        assert!(status.detail.starts_with("not probed; loaded on first "));
        assert!(backend.backend.get().is_none());
    }

    #[test]
    fn unrelated_pixels_and_status_queries_never_try_the_library() {
        let directory = tempfile::tempdir().unwrap();
        let backend = LazyJxlBackend::new(Some(&directory.path().join("missing-jxl.dll")));
        assert_not_probed(&backend);
        assert_eq!(backend.id(), "jxl");
        assert_eq!(backend.version(), "not probed");
        let trait_status = ProcessingBackend::status(&backend);
        assert!(!trait_status.available);
        assert!(trait_status.version.is_none());
        assert_eq!(trait_status.detail, backend.status().detail);
        let mut pixel = job(Path::new("unopened.png"), EncoderConfig::WebpLossless);
        pixel.export.metadata = MetadataPolicy::Strip;
        pixel.export.color = ColorPolicy::Unmanaged;
        assert_eq!(
            backend.supports(&pixel).unwrap_err().kind(),
            ErrorKind::UnsupportedFormat
        );
        assert_eq!(
            backend
                .execute(
                    &pixel,
                    &directory.path().join("output.webp"),
                    &SchedulerConfig::default(),
                    &CancellationToken::default(),
                )
                .unwrap_err()
                .kind(),
            ErrorKind::UnsupportedFormat
        );
        let unrelated = directory.path().join("unrelated.png");
        std::fs::write(&unrelated, b"\x89PNG\r\n\x1a\n").unwrap();
        assert_eq!(
            backend
                .probe(&unrelated, &SchedulerConfig::default())
                .unwrap_err()
                .kind(),
            ErrorKind::UnsupportedFormat
        );
        assert_not_probed(&backend);
    }

    #[test]
    fn native_jxl_policy_and_loader_errors_precede_codec_discovery() {
        let directory = tempfile::tempdir().unwrap();
        let backend = LazyJxlBackend::new(Some(&directory.path().join("missing-jxl.dll")));
        let source = directory.path().join("pixel-source.bin");
        std::fs::write(&source, [0xff, 0x0a]).unwrap();
        let mut pixel = job(
            &source,
            EncoderConfig::Vips {
                name: "pngsave".into(),
                args: Default::default(),
            },
        );
        let limits = SchedulerConfig::default();
        let rejected = |job: &ImageJob, kind| {
            assert_eq!(backend.supports(job).unwrap_err().kind(), kind);
            assert_eq!(backend.probe_job(job, &limits).unwrap_err().kind(), kind);
            assert_not_probed(&backend);
        };
        rejected(&pixel, ErrorKind::UnsupportedPolicy);
        pixel.export.metadata = MetadataPolicy::Strip;
        pixel.export.color = ColorPolicy::Unmanaged;
        pixel.export.backend = BackendPreference::Vips;
        rejected(&pixel, ErrorKind::BackendUnavailable);
        pixel.export.backend = BackendPreference::Auto;
        pixel.operations.push(Operation::Vips {
            name: "pngload".into(),
            args: Default::default(),
        });
        rejected(&pixel, ErrorKind::UnsupportedOperation);
    }

    #[test]
    fn missing_override_is_authoritative_and_failure_is_cached() {
        let directory = tempfile::tempdir().unwrap();
        let library = directory.path().join("missing-jxl.dll");
        let backend = LazyJxlBackend::new(Some(&library));
        let source = directory.path().join("source.jpg");
        std::fs::write(&source, b"\xff\xd8\xff").unwrap();
        let request = job(&source, EncoderConfig::JpegToJxl { effort: 3 });
        let first = backend.supports(&request).unwrap_err();
        assert_eq!(first.kind(), ErrorKind::BackendUnavailable);
        assert!(first.to_string().contains("missing-jxl.dll"));
        let status = backend.status();
        assert!(!status.available);
        assert!(!status.detail.contains("not probed"));
        // A fresh load would now reject invalid native bytes instead of the
        // original missing path. The original error proves no retry occurred.
        std::fs::write(library, b"invalid native library").unwrap();
        let second = backend.supports(&request).unwrap_err();
        assert_eq!(second.kind(), ErrorKind::BackendUnavailable);
        assert_eq!(first.to_string(), second.to_string());
        assert_eq!(backend.probe_component().detail, status.detail);
    }

    #[test]
    fn invalid_reconstruction_and_signature_keep_strict_preflight_without_loading() {
        let directory = tempfile::tempdir().unwrap();
        let backend = LazyJxlBackend::new(Some(&directory.path().join("missing-jxl.dll")));
        for encoder in [
            EncoderConfig::JpegToJxl { effort: 3 },
            EncoderConfig::JxlToJpeg,
        ] {
            let base = job(Path::new("unopened.dat"), encoder);
            let mut changed = base.clone();
            changed.operations.push(Operation::Grayscale);
            assert_eq!(
                backend.supports(&changed).unwrap_err().kind(),
                ErrorKind::UnsupportedOperation
            );
            for policy in [MetadataPolicy::Strip, MetadataPolicy::RemoveGps] {
                let mut changed = base.clone();
                changed.export.metadata = policy;
                assert_eq!(
                    backend.supports(&changed).unwrap_err().kind(),
                    ErrorKind::UnsupportedPolicy
                );
            }
            for policy in [ColorPolicy::Unmanaged, ColorPolicy::ConvertSrgb] {
                let mut changed = base.clone();
                changed.export.color = policy;
                assert_eq!(
                    backend.supports(&changed).unwrap_err().kind(),
                    ErrorKind::UnsupportedPolicy
                );
            }
            let mut changed = base.clone();
            changed.export.backend = BackendPreference::Raster;
            assert_eq!(
                backend.supports(&changed).unwrap_err().kind(),
                ErrorKind::BackendUnavailable
            );
        }
        let source = directory.path().join("fake.jpg");
        std::fs::write(&source, b"not a JPEG").unwrap();
        assert_eq!(
            backend
                .supports(&job(&source, EncoderConfig::JpegToJxl { effort: 3 }))
                .unwrap_err()
                .kind(),
            ErrorKind::UnsupportedFormat
        );
        assert_not_probed(&backend);
    }

    #[test]
    fn doctor_probes_even_without_related_jobs() {
        let directory = tempfile::tempdir().unwrap();
        let backend = LazyJxlBackend::new(Some(&directory.path().join("doctor-missing.dll")));
        assert_not_probed(&backend);
        let status = backend.probe_component();
        assert!(!status.available);
        assert!(status.version.is_none());
        assert!(status.detail.contains("doctor-missing.dll"));
        assert!(backend.backend.get().is_some());
    }

    #[test]
    #[ignore = "requires libjxl v0.13.0+ via IMAG2_JXL_DLL or third_party/bin"]
    fn first_related_request_loads_once_and_reuses_the_native_backend() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.dat");
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&[128; 18], 3, 2, image::ExtendedColorType::Rgb8)
            .unwrap();
        std::fs::write(&source, &jpeg).unwrap();
        let backend = LazyJxlBackend::new(None);
        assert_not_probed(&backend);
        let request = job(&source, EncoderConfig::JpegToJxl { effort: 3 });
        backend.supports(&request).unwrap();
        let first = backend.loaded().unwrap() as *const JxlBackend;
        assert!(backend.status().available);
        let limits = SchedulerConfig::default();
        backend.probe(&source, &limits).unwrap();
        let encoded = directory.path().join("encoded.jxl");
        backend
            .execute(&request, &encoded, &limits, &CancellationToken::default())
            .unwrap();
        let restored = directory.path().join("restored.jpg");
        backend
            .execute(
                &job(&encoded, EncoderConfig::JxlToJpeg),
                &restored,
                &limits,
                &CancellationToken::default(),
            )
            .unwrap();
        assert_eq!(std::fs::read(restored).unwrap(), jpeg);
        assert!(std::ptr::eq(first, backend.loaded().unwrap()));
    }
}
