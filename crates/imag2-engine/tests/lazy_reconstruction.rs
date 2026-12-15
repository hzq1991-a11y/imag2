use imag2_core::*;
use imag2_engine::BackendRegistry;
use std::{path::Path, sync::Arc};

struct RejectedBackend {
    id: &'static str,
    kind: ErrorKind,
}

impl ProcessingBackend for RejectedBackend {
    fn id(&self) -> &str {
        self.id
    }
    fn version(&self) -> String {
        "fake".into()
    }
    fn supports(&self, _: &ImageJob) -> Result<()> {
        Err(Error::coded(self.kind, format!("{} rejection", self.id)))
    }
    fn probe(&self, _: &Path, _: &SchedulerConfig) -> Result<ImageInfo> {
        unreachable!()
    }
    fn estimate_memory(&self, _: &ImageJob, _: &ImageInfo) -> Result<u64> {
        unreachable!()
    }
    fn execute(
        &self,
        _: &ImageJob,
        _: &Path,
        _: &SchedulerConfig,
        _: &CancellationToken,
    ) -> Result<Verification> {
        unreachable!()
    }
}

fn job(encoder: EncoderConfig) -> ImageJob {
    ImageJob {
        source: "source.dat".into(),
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

fn registry(jxl: ErrorKind, vips: ErrorKind, raster: ErrorKind) -> BackendRegistry {
    BackendRegistry::new(vec![
        Arc::new(RejectedBackend {
            id: "jxl",
            kind: jxl,
        }),
        Arc::new(RejectedBackend {
            id: "vips",
            kind: vips,
        }),
        Arc::new(RejectedBackend {
            id: "raster",
            kind: raster,
        }),
    ])
}

#[test]
fn dedicated_reconstruction_errors_survive_unrelated_pixel_rejections() {
    for encoder in [
        EncoderConfig::JpegToJxl { effort: 3 },
        EncoderConfig::JxlToJpeg,
        EncoderConfig::Jxl {
            quality: 90,
            lossless: true,
            effort: 3,
        },
    ] {
        for expected in [
            ErrorKind::BackendUnavailable,
            ErrorKind::UnsupportedFormat,
            ErrorKind::UnsupportedOperation,
            ErrorKind::UnsupportedPolicy,
            ErrorKind::SourceUnreadable,
            ErrorKind::InvalidRequest,
        ] {
            let error = registry(
                expected,
                ErrorKind::UnsupportedPolicy,
                ErrorKind::UnsupportedFormat,
            )
            .select(&job(encoder.clone()))
            .err()
            .unwrap();
            assert_eq!(error.kind(), expected);
            assert!(error.to_string().contains("jxl rejection"));
        }
    }
}

#[test]
fn pixel_explicit_and_dng_error_priorities_remain_unchanged() {
    let registry = registry(
        ErrorKind::BackendUnavailable,
        ErrorKind::UnsupportedPolicy,
        ErrorKind::UnsupportedFormat,
    );
    for encoder in [
        EncoderConfig::WebpLossless,
        EncoderConfig::DngJxl { effort: 3 },
    ] {
        assert_eq!(
            registry.select(&job(encoder)).err().unwrap().kind(),
            ErrorKind::UnsupportedPolicy
        );
    }
    let mut explicit = job(EncoderConfig::JpegToJxl { effort: 3 });
    explicit.export.backend = BackendPreference::Vips;
    assert_eq!(
        registry.select(&explicit).err().unwrap().kind(),
        ErrorKind::UnsupportedPolicy
    );
}
