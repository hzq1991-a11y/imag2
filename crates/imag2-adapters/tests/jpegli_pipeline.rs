//! jpegli output through both libvips execution routes.
//! Run with `cargo test --offline -p imag2-adapters --test jpegli_pipeline -- --ignored --test-threads=1`.
use imag2_adapters::{AdapterConfig, VipsBackend, discover, icc};
use imag2_core::{
    BackendPreference, CancellationToken, Chroma, ColorPolicy, EncoderConfig, ExportSpec, ImageJob,
    MetadataPolicy, Operation, ProcessingBackend, Quantization, SchedulerConfig, Speed, vips::find,
};
use image::{GenericImageView, ImageEncoder, ImageReader, Rgb, RgbImage};
use std::{fs, path::Path};

const P3: &[u8] = include_bytes!("fixtures/icc/DisplayP3.icc");

fn source(directory: &Path) -> std::path::PathBuf {
    let path = directory.join("source.png");
    RgbImage::from_fn(96, 64, |x, y| {
        Rgb([(x * 3 + y) as u8, (y * 4) as u8, ((x + y) * 2) as u8])
    })
    .save(&path)
    .unwrap();
    path
}

fn job(path: &Path, operations: Vec<Operation>) -> ImageJob {
    ImageJob {
        source: path.to_path_buf(),
        operations,
        export: ExportSpec {
            encoder: EncoderConfig::Jpegli {
                quality: 88,
                background: [255, 255, 255],
            },
            metadata: MetadataPolicy::Strip,
            color: ColorPolicy::Unmanaged,
            backend: BackendPreference::Vips,
            naming: "{stem}.{ext}".into(),
        },
    }
}

fn assert_decodable(output: &Path, expected: (u32, u32)) {
    let bytes = fs::read(output).unwrap();
    assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
    assert_eq!(&bytes[bytes.len() - 2..], &[0xFF, 0xD9]);
    let decoded = ImageReader::open(output)
        .unwrap()
        .with_guessed_format()
        .unwrap()
        .decode()
        .unwrap();
    assert_eq!(decoded.dimensions(), expected);
    assert_eq!(decoded.color(), image::ColorType::Rgb8);
}

fn source_with_profile(directory: &Path) -> std::path::PathBuf {
    let path = directory.join("display-p3.png");
    let pixels = RgbImage::from_fn(64, 48, |x, y| {
        Rgb([(x * 4) as u8, (y * 5) as u8, ((x + y) * 3) as u8])
    });
    let mut encoder = image::codecs::png::PngEncoder::new(fs::File::create(&path).unwrap());
    encoder.set_icc_profile(P3.to_vec()).unwrap();
    encoder
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    path
}

#[test]
#[ignore = "requires libvips >=8.19 and the vendored jpegli bridge DLL"]
fn jpegli_standard_pipeline_emits_verified_jpeg() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let input = source(directory.path());
    let output = directory.path().join("standard.jpg");
    let job = job(&input, vec![]);
    backend.supports(&job).unwrap();
    let verification = backend
        .execute(
            &job,
            &output,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap();
    assert_eq!(
        (verification.width, verification.height),
        (Some(96), Some(64))
    );
    assert_decodable(&output, (96, 64));
}

#[test]
#[ignore = "requires libvips >=8.19 and the vendored jpegli bridge DLL"]
fn jpegli_native_graph_handoff_emits_verified_jpeg() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let input = source(directory.path());
    let output = directory.path().join("native.jpg");
    // A libvips action selects the extended native-file route; the encoder is
    // still jpegli via the RGB8 bridge.
    let operation = Operation::Vips {
        name: "flip".into(),
        args: find("flip").unwrap().defaults(),
    };
    let job = job(&input, vec![operation]);
    backend.supports(&job).unwrap();
    let verification = backend
        .execute(
            &job,
            &output,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap();
    assert_eq!(
        (verification.width, verification.height),
        (Some(96), Some(64))
    );
    assert_decodable(&output, (96, 64));
}

#[test]
#[ignore = "requires libvips >=8.19, the vendored jpegli bridge DLL and ICC fixture"]
fn jpegli_embeds_preserved_and_converted_icc_profiles() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let input = source_with_profile(directory.path());
    let limits = SchedulerConfig::default();
    let cancel = CancellationToken::default();
    for (policy, name) in [
        (ColorPolicy::PreserveIcc, "preserve.jpg"),
        (ColorPolicy::ConvertSrgb, "convert.jpg"),
    ] {
        let mut export_job = job(&input, vec![]);
        export_job.export.color = policy;
        let output = directory.path().join(name);
        backend.supports(&export_job).unwrap();
        let verification = backend
            .execute(&export_job, &output, &limits, &cancel)
            .unwrap();
        assert_eq!(
            (verification.width, verification.height),
            (Some(64), Some(48))
        );
        assert_decodable(&output, (64, 48));
        let actual = icc::read_profile(&output, &limits)
            .unwrap()
            .expect("jpegli output must contain the planned ICC profile");
        if policy == ColorPolicy::PreserveIcc {
            assert_eq!(actual, P3);
        } else {
            assert_ne!(actual, P3);
            assert_eq!(&actual[36..40], b"acsp");
        }
    }
}

#[test]
#[ignore = "requires libjxl 0.13, libvips and the vendored jpegli bridge DLL"]
fn jpegli_encodes_decoded_jxl_pixels() {
    let directory = tempfile::tempdir().unwrap();
    let input = source(directory.path());
    let jxl_path = directory.path().join("source.jxl");
    let limits = SchedulerConfig::default();
    let cancel = CancellationToken::default();
    let adapters = discover(&AdapterConfig::default());
    let jxl = adapters
        .backends
        .iter()
        .find(|backend| backend.id() == "jxl")
        .cloned()
        .unwrap();
    let mut encode_job = job(&input, vec![]);
    encode_job.export.encoder = EncoderConfig::Jxl {
        quality: 90,
        lossless: false,
        effort: 4,
    };
    encode_job.export.backend = BackendPreference::Auto;
    jxl.supports(&encode_job).unwrap();
    jxl.execute(&encode_job, &jxl_path, &limits, &cancel)
        .unwrap();

    let mut decode_job = job(&jxl_path, vec![]);
    decode_job.export.backend = BackendPreference::Auto;
    jxl.supports(&decode_job).unwrap();
    let output = directory.path().join("from-jxl.jpg");
    let verification = jxl.execute(&decode_job, &output, &limits, &cancel).unwrap();
    assert_eq!(
        (verification.width, verification.height),
        (Some(96), Some(64))
    );
    assert!(
        verification
            .method
            .starts_with("libjxl decoded pixels; direct memory handoff;")
    );
    assert_decodable(&output, (96, 64));
    // Interactive preview renders the same JXL source without writing JPEG;
    // its display encoder is substituted before pixel processing.
    let preview = jxl
        .preview_pixels(&decode_job, 32, &limits, &cancel)
        .unwrap();
    assert_eq!((preview.width, preview.height), (32, 21));
}

#[test]
#[ignore = "requires a working NVIDIA or Intel AVIF hardware decoder and the vendored jpegli bridge DLL"]
fn jpegli_software_exports_after_hardware_avif_decode() {
    let limits = SchedulerConfig::default();
    let cancel = CancellationToken::default();
    let adapters = discover(&AdapterConfig::default());
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("source.png");
    RgbImage::from_fn(512, 288, |x, y| {
        Rgb([
            (x % 251) as u8,
            (y % 241) as u8,
            ((x * 3 + y * 5) % 253) as u8,
        ])
    })
    .save(&input)
    .unwrap();
    for (id, backend_preference) in [
        ("nvidia-avif", BackendPreference::Nvidia),
        ("intel-avif", BackendPreference::Intel),
    ] {
        let Some(backend) = adapters
            .backends
            .iter()
            .find(|backend| backend.id() == id)
            .cloned()
        else {
            continue;
        };
        let avif = directory.path().join(format!("{id}.avif"));
        let mut encode_job = job(&input, vec![]);
        encode_job.export.encoder = EncoderConfig::Avif {
            quality: 82,
            bit_depth: 8,
            chroma: Chroma::Cs420,
            speed: Speed::Fast,
            quantization: Quantization::Standard,
        };
        encode_job.export.backend = backend_preference;
        if backend.supports(&encode_job).is_err() {
            continue;
        }
        let encoded = backend
            .execute(&encode_job, &avif, &limits, &cancel)
            .unwrap();
        assert_eq!((encoded.width, encoded.height), (Some(512), Some(288)));

        let mut decode_job = job(&avif, vec![]);
        decode_job.export.backend = backend_preference;
        backend.supports(&decode_job).unwrap();
        let output = directory.path().join(format!("{id}-jpegli.jpg"));
        let verification = backend
            .execute(&decode_job, &output, &limits, &cancel)
            .unwrap();
        assert_eq!(
            (verification.width, verification.height),
            (Some(512), Some(288))
        );
        assert!(
            verification
                .method
                .contains("libvips independent JPEG reopen/full decode")
        );
        assert_decodable(&output, (512, 288));
        return;
    }
    panic!("requires a working NVIDIA or Intel AVIF hardware encoder and decoder");
}
