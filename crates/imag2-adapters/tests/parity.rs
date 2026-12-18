//! Backend semantics are compared through lossless PNG outputs and an independent
//! Rust decoder. Native tests are explicit opt-in so missing libvips cannot look
//! like a passing parity run: use `cargo test --offline -p imag2-adapters --test
//! parity -- --include-ignored --nocapture` on a machine with libvips >=8.15.
mod fixtures;
use fixtures::{Mode, image as fixture};
use imag2_adapters::{RasterBackend, VipsBackend, raster::apply_operations};
use imag2_core::*;
use image::{DynamicImage, Rgba, RgbaImage};
use std::path::Path;

const FILTER_PSNR_DB: f64 = 35.0;

fn job(source: &Path, operations: Vec<Operation>) -> ImageJob {
    ImageJob {
        source: source.into(),
        operations,
        export: ExportSpec {
            encoder: EncoderConfig::Png {
                compression: PngCompression::Fast,
            },
            metadata: MetadataPolicy::Strip,
            color: ColorPolicy::Unmanaged,
            backend: BackendPreference::Auto,
            naming: "{stem}.{ext}".into(),
        },
    }
}
fn run(
    backend: &dyn ProcessingBackend,
    source: &Path,
    output: &Path,
    operations: Vec<Operation>,
) -> RgbaImage {
    let request = job(source, operations);
    backend
        .execute(
            &request,
            output,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .unwrap_or_else(|error| {
            panic!(
                "backend={} operations={:?} source={} {error}",
                backend.id(),
                request.operations,
                source.display()
            )
        });
    image::open(output).unwrap().to_rgba8()
}
fn reference(input: DynamicImage, operations: &[Operation]) -> RgbaImage {
    apply_operations(
        input,
        operations,
        &SchedulerConfig::default(),
        &CancellationToken::default(),
    )
    .unwrap()
    .to_rgba8()
}

#[derive(Debug)]
struct Metrics {
    max: u8,
    psnr: f64,
    location: String,
}
fn metrics(reference: &RgbaImage, actual: &RgbaImage, label: &str) -> Metrics {
    assert_eq!(
        reference.dimensions(),
        actual.dimensions(),
        "{label}: raster/vips dimensions"
    );
    let mut max = 0;
    let mut sum = 0.0;
    let mut location = "no difference".to_string();
    for (x, y, a) in reference.enumerate_pixels() {
        let b = actual.get_pixel(x, y);
        for c in 0..3 {
            let diff = a[c].abs_diff(b[c]);
            sum += f64::from(diff).powi(2);
            if diff > max {
                max = diff;
                location = format!("({x},{y}) channel={c} raster={} vips={}", a[c], b[c]);
            }
        }
    }
    let mse = sum / (f64::from(reference.width()) * f64::from(reference.height()) * 3.0);
    let psnr = if mse == 0.0 {
        f64::INFINITY
    } else {
        10.0 * (255.0f64.powi(2) / mse).log10()
    };
    Metrics {
        max,
        psnr,
        location,
    }
}
fn alpha_eq(reference: &RgbaImage, actual: &RgbaImage, label: &str) {
    assert_eq!(
        reference.dimensions(),
        actual.dimensions(),
        "{label}: alpha dimensions"
    );
    for (x, y, p) in reference.enumerate_pixels() {
        assert_eq!(actual.get_pixel(x, y)[3], p[3], "{label}: alpha ({x},{y})");
    }
}
fn exact(reference: &RgbaImage, actual: &RgbaImage, label: &str) {
    let delta = metrics(reference, actual, label);
    assert_eq!(delta.max, 0, "{label}: raster/vips {delta:?}");
    alpha_eq(reference, actual, label);
}
fn psnr_at_least(reference: &RgbaImage, actual: &RgbaImage, label: &str) -> Metrics {
    let delta = metrics(reference, actual, label);
    assert!(
        delta.psnr >= FILTER_PSNR_DB,
        "{label}: raster/vips require PSNR >= {FILTER_PSNR_DB}dB, got {delta:?}"
    );
    delta
}
fn composite(input: &RgbaImage, background: u8) -> RgbaImage {
    RgbaImage::from_fn(input.width(), input.height(), |x, y| {
        let p = input.get_pixel(x, y);
        let a = u32::from(p[3]);
        Rgba(std::array::from_fn(|c| {
            if c == 3 {
                255
            } else {
                ((u32::from(p[c]) * a + u32::from(background) * (255 - a) + 127) / 255) as u8
            }
        }))
    })
}
fn alpha_image(input: &RgbaImage) -> RgbaImage {
    RgbaImage::from_fn(input.width(), input.height(), |x, y| {
        let a = input.get_pixel(x, y)[3];
        Rgba([a, a, a, 255])
    })
}

#[test]
fn raster_spatial_filters_preserve_alpha_including_zero_and_one() {
    for input in [
        fixture(Mode::Rgba, true),
        fixture(Mode::Rgba, true).grayscale(),
    ] {
        let original = input.to_rgba8();
        for operation in [
            Operation::Blur { sigma: 1.2 },
            Operation::Sharpen {
                sigma: 1.2,
                threshold: 3,
            },
        ] {
            let label = format!("raster {operation:?} {:?}", input.color());
            let result = reference(input.clone(), &[operation]);
            alpha_eq(&original, &result, &label);
            assert_ne!(original, result, "{label}: must change color samples");
        }
    }
}
#[test]
fn raster_tiny_gaussian_and_max_threshold_are_identity() {
    for mode in Mode::ALL {
        let input = fixture(mode, true);
        for sigma in [0.01, 0.1, 0.2] {
            for operation in [
                Operation::Blur { sigma },
                Operation::Sharpen {
                    sigma,
                    threshold: 0,
                },
            ] {
                exact(
                    &input.to_rgba8(),
                    &reference(input.clone(), std::slice::from_ref(&operation)),
                    &format!("{} {operation:?}", mode.name()),
                );
            }
        }
        exact(
            &input.to_rgba8(),
            &reference(
                input.clone(),
                &[Operation::Sharpen {
                    sigma: 1.2,
                    threshold: 255,
                }],
            ),
            "threshold=255",
        );
    }
}
#[test]
fn raster_resize_premultiplies_transparent_edges_and_preserves_identity() {
    let input = DynamicImage::ImageRgba8(RgbaImage::from_fn(32, 8, |x, _| {
        if x < 16 {
            Rgba([0, 255, 0, 0])
        } else {
            Rgba([255, 0, 0, 255])
        }
    }));
    let operation = Operation::Resize {
        width: 13,
        height: 5,
        fit: Fit::Exact,
        upscale: false,
    };
    let resized = reference(input.clone(), &[operation]);
    assert!(resized.pixels().any(|p| p[3] > 0 && p[3] < 255));
    assert!(
        resized.pixels().all(|p| p[1] == 0 && p[2] == 0),
        "transparent green must not bleed into visible red"
    );
    for fit in [Fit::Exact, Fit::Inside, Fit::Cover] {
        exact(
            &input.to_rgba8(),
            &reference(
                input.clone(),
                &[Operation::Resize {
                    width: 32,
                    height: 8,
                    fit,
                    upscale: false,
                }],
            ),
            "identity resize must retain transparent RGB",
        );
    }
}
fn invalid_operations() -> Vec<Operation> {
    let mut operations = Vec::new();
    for sigma in [0.0, -0.1, 100.1, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        operations.push(Operation::Blur { sigma });
        operations.push(Operation::Sharpen {
            sigma,
            threshold: 0,
        });
    }
    for threshold in [-1, 256, i32::MIN, i32::MAX] {
        operations.push(Operation::Sharpen {
            sigma: 1.0,
            threshold,
        });
    }
    operations
}
#[test]
fn raster_preflight_rejects_invalid_filter_parameters() {
    for operation in invalid_operations() {
        let error = RasterBackend
            .supports(&job(Path::new("source.png"), vec![operation.clone()]))
            .unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::InvalidRequest,
            "{operation:?}: {error}"
        );
    }
}

#[test]
fn raster_resize_budget_accounts_for_vertical_float_temporary() {
    use imag2_adapters::raster::output_dimensions;
    let operation = Operation::Resize {
        width: 1,
        height: 10_000,
        fit: Fit::Exact,
        upscale: true,
    };
    assert_eq!(
        output_dimensions(10_000, 1, std::slice::from_ref(&operation), 1_000_000)
            .unwrap_err()
            .kind(),
        ErrorKind::BudgetExceeded
    );
    let (_, _, peak) = output_dimensions(10_000, 1, &[operation], u64::MAX).unwrap();
    assert_eq!(peak, 100_000_000);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("budget.png");
    fixture(Mode::Rgba, true).save(&source).unwrap();
    let info = RasterBackend
        .probe(&source, &SchedulerConfig::default())
        .unwrap();
    let estimate = RasterBackend
        .estimate_memory(&job(&source, vec![]), &info)
        .unwrap();
    assert!(estimate >= 96 * 64 * 64 + 16 * 1024 * 1024);
}

#[test]
#[ignore = "requires installed libvips >=8.15; set IMAG2_VIPS_DLL or VIPSHOME"]
fn native_operation_matrix() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    println!("libvips={}", backend.version());
    let dir = tempfile::tempdir().unwrap();
    for stress in [false, true] {
        for mode in Mode::ALL {
            let source = dir.path().join(format!("{}-{stress}.png", mode.name()));
            let input = fixture(mode, stress);
            input.save(&source).unwrap();
            for (name, operation) in [
                (
                    "resize_identity",
                    Operation::Resize {
                        width: 96,
                        height: 64,
                        fit: Fit::Exact,
                        upscale: false,
                    },
                ),
                (
                    "crop",
                    Operation::Crop {
                        x: 7,
                        y: 3,
                        width: 61,
                        height: 43,
                    },
                ),
                ("rotate", Operation::Rotate { degrees: 90 }),
                (
                    "flip",
                    Operation::Flip {
                        axis: Axis::Horizontal,
                    },
                ),
                ("brightness", Operation::Brightness { value: 23 }),
                ("contrast", Operation::Contrast { value: -13.5 }),
                ("gamma", Operation::Gamma { value: 1.7 }),
                ("grayscale", Operation::Grayscale),
                ("blur", Operation::Blur { sigma: 1.2 }),
                (
                    "sharpen",
                    Operation::Sharpen {
                        sigma: 1.2,
                        threshold: 3,
                    },
                ),
            ] {
                let label = format!("stress={stress} {} {name}", mode.name());
                let a = run(
                    &RasterBackend,
                    &source,
                    &dir.path().join("raster.png"),
                    vec![operation.clone()],
                );
                let b = run(
                    &backend,
                    &source,
                    &dir.path().join("vips.png"),
                    vec![operation],
                );
                let delta = metrics(&a, &b, &label);
                println!(
                    "{label} max={} PSNR={:.3} {}",
                    delta.max, delta.psnr, delta.location
                );
                match name {
                    "resize_identity" | "crop" | "rotate" | "flip" => exact(&a, &b, &label),
                    "blur" | "sharpen" => {
                        psnr_at_least(&a, &b, &label);
                    }
                    _ => assert!(delta.max <= 1, "{label}: <=1LSB required, got {delta:?}"),
                }
                if !matches!(name, "crop" | "rotate" | "flip") {
                    alpha_eq(&input.to_rgba8(), &a, &format!("{label} raster"));
                    alpha_eq(&input.to_rgba8(), &b, &format!("{label} vips"));
                }
            }
        }
    }
}

#[test]
#[ignore = "requires installed libvips >=8.15; set IMAG2_VIPS_DLL or VIPSHOME"]
fn native_filter_parameter_matrix() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for mode in Mode::ALL {
        let source = dir.path().join(format!("sweep-{}.png", mode.name()));
        let input = fixture(mode, true);
        input.save(&source).unwrap();
        let mut worst = Metrics {
            max: 0,
            psnr: f64::INFINITY,
            location: String::new(),
        };
        let mut worst_label = String::new();
        for sigma in [
            0.01, 0.2, 0.21, 0.26, 0.27, 0.3, 0.5, 0.8, 1.2, 3.0, 10.0, 100.0,
        ] {
            for threshold in [-1, 0, 1, 3, 16, 64, 127, 254, 255] {
                let operation = if threshold == -1 {
                    Operation::Blur { sigma }
                } else {
                    Operation::Sharpen { sigma, threshold }
                };
                let label = format!("{} {operation:?}", mode.name());
                let a = run(
                    &RasterBackend,
                    &source,
                    &dir.path().join("sweep-raster.png"),
                    vec![operation.clone()],
                );
                let b = run(
                    &backend,
                    &source,
                    &dir.path().join("sweep-vips.png"),
                    vec![operation],
                );
                let delta = psnr_at_least(&a, &b, &label);
                alpha_eq(&input.to_rgba8(), &a, &format!("raster {label}"));
                alpha_eq(&input.to_rgba8(), &b, &format!("vips {label}"));
                if delta.psnr < worst.psnr {
                    worst = delta;
                    worst_label = label;
                }
            }
        }
        println!(
            "{} 108 filter parameters: worst={worst:?} {worst_label}",
            mode.name()
        );
    }
}

#[test]
#[ignore = "requires installed libvips >=8.15; set IMAG2_VIPS_DLL or VIPSHOME"]
fn native_geometric_variants_and_comparable_resizes_are_exact() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for mode in Mode::ALL {
        let source = dir.path().join(format!("geometry-{}.png", mode.name()));
        fixture(mode, true).save(&source).unwrap();
        for operation in [
            Operation::Rotate { degrees: 180 },
            Operation::Rotate { degrees: 270 },
            Operation::Flip {
                axis: Axis::Vertical,
            },
            Operation::Resize {
                width: 192,
                height: 128,
                fit: Fit::Inside,
                upscale: false,
            },
            Operation::Resize {
                width: 96,
                height: 64,
                fit: Fit::Cover,
                upscale: false,
            },
            // A cover crop with scale exactly one is also pixel-exact.
            Operation::Resize {
                width: 96,
                height: 40,
                fit: Fit::Cover,
                upscale: false,
            },
        ] {
            let label = format!("{} {operation:?}", mode.name());
            let a = run(
                &RasterBackend,
                &source,
                &dir.path().join("geometry-raster.png"),
                vec![operation.clone()],
            );
            let b = run(
                &backend,
                &source,
                &dir.path().join("geometry-vips.png"),
                vec![operation],
            );
            exact(&a, &b, &label);
        }
        // Nontrivial resizing of constant samples has an exact known answer.
        let constant = match mode {
            Mode::Rgb => DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                24,
                16,
                image::Rgb([255, 0, 0]),
            )),
            Mode::Rgba => {
                DynamicImage::ImageRgba8(RgbaImage::from_pixel(24, 16, Rgba([255, 0, 0, 128])))
            }
            Mode::Gray => {
                DynamicImage::ImageLuma8(image::GrayImage::from_pixel(24, 16, image::Luma([255])))
            }
        };
        constant.save(&source).unwrap();
        for (width, height, fit, upscale) in [
            (12, 8, Fit::Exact, false),
            (18, 18, Fit::Inside, false),
            (12, 12, Fit::Cover, false),
            (48, 32, Fit::Exact, true),
        ] {
            let operation = Operation::Resize {
                width,
                height,
                fit,
                upscale,
            };
            let a = run(
                &RasterBackend,
                &source,
                &dir.path().join("constant-raster.png"),
                vec![operation.clone()],
            );
            let b = run(
                &backend,
                &source,
                &dir.path().join("constant-vips.png"),
                vec![operation],
            );
            let expected =
                RgbaImage::from_pixel(a.width(), a.height(), *constant.to_rgba8().get_pixel(0, 0));
            exact(&expected, &a, "constant resize raster");
            exact(&expected, &b, "constant resize vips");
        }
    }
}

#[test]
#[ignore = "requires installed libvips >=8.15; set IMAG2_VIPS_DLL or VIPSHOME"]
fn native_resampling_measures_kernel_differences_and_transparent_edges() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for mode in Mode::ALL {
        let source = dir.path().join(format!("resize-{}.png", mode.name()));
        fixture(mode, true).save(&source).unwrap();
        let operation = Operation::Resize {
            width: 48,
            height: 32,
            fit: Fit::Exact,
            upscale: false,
        };
        let a = run(
            &RasterBackend,
            &source,
            &dir.path().join("resize-raster.png"),
            vec![operation.clone()],
        );
        let b = run(
            &backend,
            &source,
            &dir.path().join("resize-vips.png"),
            vec![operation],
        );
        let label = format!("{} Lanczos 96x64->48x32", mode.name());
        let raw = metrics(&a, &b, &label);
        println!("{label}: raw={raw:?}");
        if matches!(mode, Mode::Rgba) {
            // Near-zero alpha makes straight RGB ill-conditioned. Measure raw
            // error above as well as both visible composites and alpha itself.
            for background in [0, 255] {
                let visible = psnr_at_least(
                    &composite(&a, background),
                    &composite(&b, background),
                    &label,
                );
                println!("{label}: background={background} {visible:?}");
            }
            let alpha = psnr_at_least(&alpha_image(&a), &alpha_image(&b), &label);
            println!("{label}: alpha={alpha:?}");
        } else {
            psnr_at_least(&a, &b, &label);
        }
    }
    let source = dir.path().join("edge.png");
    RgbaImage::from_fn(32, 8, |x, _| {
        if x < 16 {
            Rgba([0, 255, 0, 0])
        } else {
            Rgba([255, 0, 0, 255])
        }
    })
    .save(&source)
    .unwrap();
    let operation = Operation::Resize {
        width: 13,
        height: 5,
        fit: Fit::Exact,
        upscale: false,
    };
    for (name, backend) in [
        ("raster", &RasterBackend as &dyn ProcessingBackend),
        ("vips", &backend),
    ] {
        let result = run(
            backend,
            &source,
            &dir.path().join(format!("edge-{name}.png")),
            vec![operation.clone()],
        );
        assert!(
            result.pixels().any(|p| p[3] > 0 && p[3] < 255),
            "{name}: fractional coverage"
        );
        assert!(
            result.pixels().all(|p| p[1] == 0 && p[2] == 0),
            "{name}: transparent green must not bleed into visible red"
        );
    }
}

#[test]
#[ignore = "requires installed libvips >=8.15; set IMAG2_VIPS_DLL or VIPSHOME"]
fn native_mixed_operation_sequence() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let geometry = vec![
        Operation::Crop {
            x: 7,
            y: 3,
            width: 61,
            height: 43,
        },
        Operation::Rotate { degrees: 270 },
        Operation::Flip {
            axis: Axis::Vertical,
        },
    ];
    for mode in Mode::ALL {
        let input = fixture(mode, true);
        let source = dir.path().join(format!("sequence-{}.png", mode.name()));
        input.save(&source).unwrap();
        let mut operations = vec![
            Operation::Brightness { value: -17 },
            Operation::Contrast { value: 28.5 },
            Operation::Gamma { value: 0.7 },
            Operation::Grayscale,
            Operation::Blur { sigma: 0.8 },
            Operation::Sharpen {
                sigma: 1.2,
                threshold: 16,
            },
        ];
        operations.extend(geometry.clone());
        let a = run(
            &RasterBackend,
            &source,
            &dir.path().join("sequence-raster.png"),
            operations.clone(),
        );
        let b = run(
            &backend,
            &source,
            &dir.path().join("sequence-vips.png"),
            operations,
        );
        let label = format!("{} mixed sequence", mode.name());
        let delta = psnr_at_least(&a, &b, &label);
        let expected_alpha = reference(input, &geometry);
        alpha_eq(&expected_alpha, &a, &format!("raster {label}"));
        alpha_eq(&expected_alpha, &b, &format!("vips {label}"));
        println!("{label} {delta:?}");
    }
}

#[test]
#[ignore = "requires installed libvips >=8.15; set IMAG2_VIPS_DLL or VIPSHOME"]
fn native_preflight_rejects_invalid_parameters_before_output_creation() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("valid.png");
    fixture(Mode::Rgba, true).save(&source).unwrap();
    for operation in invalid_operations() {
        let request = job(&source, vec![operation.clone()]);
        assert_eq!(
            backend.supports(&request).unwrap_err().kind(),
            ErrorKind::InvalidRequest,
            "{operation:?}"
        );
        let output = dir.path().join("must-not-exist.png");
        assert_eq!(
            backend
                .execute(
                    &request,
                    &output,
                    &SchedulerConfig::default(),
                    &CancellationToken::default()
                )
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidRequest,
            "{operation:?}"
        );
        assert!(
            !output.exists(),
            "{operation:?}: invalid operation created output"
        );
    }
}
