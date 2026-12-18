//! Exercise each public action through the same job contract as a user workflow.
//! Run with `cargo test --offline -p imag2-adapters --test vips_actions -- --ignored --nocapture`.
use imag2_adapters::VipsBackend;
use imag2_core::{
    BackendPreference, CancellationToken, ColorPolicy, EncoderConfig, ExportSpec, ImageJob,
    MetadataPolicy, Operation, ProcessingBackend, SchedulerConfig,
    vips::{catalog, find},
};
use std::{fs, path::Path};

fn action(name: &str, overrides: &[(&str, &str)]) -> Operation {
    let mut args = find(name).unwrap().defaults();
    for &(field, value) in overrides {
        args.insert(field.into(), value.into());
    }
    Operation::Vips {
        name: name.into(),
        args,
    }
}

fn execute(
    backend: &VipsBackend,
    source: &Path,
    operations: Vec<Operation>,
    saver: &str,
    output: &Path,
) -> Result<(), String> {
    let job = ImageJob {
        source: source.into(),
        operations,
        export: ExportSpec {
            encoder: EncoderConfig::Vips {
                name: saver.into(),
                args: Default::default(),
            },
            metadata: MetadataPolicy::Strip,
            color: ColorPolicy::Unmanaged,
            backend: BackendPreference::Vips,
            naming: "{stem}.{ext}".into(),
        },
    };
    backend
        .supports(&job)
        .map_err(|e| format!("supports: {e}"))?;
    let result = backend
        .execute(
            &job,
            output,
            &SchedulerConfig::default(),
            &CancellationToken::default(),
        )
        .map_err(|e| format!("execute: {e}"))?;
    if result.width.unwrap_or_default() == 0
        || result.height.unwrap_or_default() == 0
        || fs::metadata(output).map_err(|e| e.to_string())?.len() == 0
    {
        return Err("empty output or missing dimensions".into());
    }
    Ok(())
}

fn run(backend: &VipsBackend, dir: &Path, name: &str) -> Result<(), String> {
    let mut source = dir.join("rgb.png");
    let mut steps = Vec::new();
    // Use actual colour encodings, including LabQ/Radiance and the gain map
    // embedded in a freshly encoded Ultra HDR image.
    let space = match name {
        "CMC2LCh" => Some("cmc"),
        "CMYK2XYZ" => Some("cmyk"),
        "HSV2sRGB" => Some("hsv"),
        "LCh2CMC" | "LCh2Lab" => Some("lch"),
        "Lab2LCh" | "Lab2LabQ" | "Lab2LabS" | "Lab2XYZ" | "icc_export" => Some("lab"),
        "LabQ2Lab" | "LabQ2LabS" | "LabQ2sRGB" => Some("labq"),
        "LabS2Lab" | "LabS2LabQ" => Some("labs"),
        "Oklab2Oklch" | "Oklab2XYZ" => Some("oklab"),
        "Oklch2Oklab" => Some("oklch"),
        "XYZ2CMYK" | "XYZ2Lab" | "XYZ2Oklab" | "XYZ2Yxy" | "XYZ2scRGB" => Some("xyz"),
        "Yxy2XYZ" => Some("yxy"),
        "CICP2scRGB" | "float2rad" | "rad2float" | "scRGB2BW" | "scRGB2CICP" | "scRGB2XYZ"
        | "scRGB2sRGB" | "percent_lum" => Some("scrgb"),
        _ => None,
    };
    if let Some(space) = space {
        steps.push(action("colourspace", &[("space", space)]));
    }
    match name {
        "UHDR2scRGB" => {
            let hdr = dir.join("hdr.jpg");
            execute(backend, &source, vec![], "uhdrsave", &hdr)
                .map_err(|e| format!("HDR fixture: {e}"))?;
            source = hdr;
            steps.push(action("uhdrload", &[]));
        }
        "CICP2scRGB" => steps.push(action("scRGB2CICP", &[])),
        "rad2float" => steps.push(action("float2rad", &[])),
        "flatten" | "premultiply" | "unpremultiply" => steps.push(action("addalpha", &[])),
        "complex" | "complexget" => steps.push(action("complexform", &[])),
        "invfft" => steps.push(action("fwfft", &[])),
        "countlines" | "hough_line" | "hough_circle" | "ifthenelse" | "labelregions" | "morph"
        | "profile" | "stdif" => steps.push(action("extract_band", &[])),
        "hist_cum" | "hist_entropy" | "hist_ismonotonic" | "hist_norm" | "hist_plot" => {
            steps.push(action("hist_find", &[]));
        }
        "hist_match" => {
            steps.push(action("hist_find", &[]));
            steps.push(action("hist_cum", &[]));
        }
        "rot45" => steps.push(action("extract_area", &[("width", "7"), ("height", "7")])),
        "buildlut" => source = dir.join("lut.mat"),
        "invertlut" => source = dir.join("inverse.mat"),
        "matrixinvert" | "matrixmultiply" => source = dir.join("matrix.mat"),
        "mapim" => source = dir.join("coordinates.png"),
        "switch" | "draw_mask" | "hist_find_indexed" | "case" => source = dir.join("gray.png"),
        "mosaic" => source = dir.join("tiles.png"),
        "measure" => source = dir.join("solid.png"),
        _ => {}
    }
    let args: &[(&str, &str)] = match name {
        "draw_circle" => &[("cx", "16"), ("cy", "16"), ("radius", "8")],
        "draw_line" => &[("x2", "12"), ("y2", "8")],
        // Native drawing needs an addressable mask even for a lazy PNG source.
        "draw_mask" => &[("mask", "$source")],
        "bandfold" => &[("factor", "2")],
        "transpose3d" => &[("page-height", "32")],
        "draw_rect" | "draw_smudge" | "extract_area" | "hist_local" | "smartcrop" | "stdif" => {
            &[("width", "9"), ("height", "9")]
        }
        "convasep" | "convsep" => &[("mask", "1,2,1")],
        "fastcor" | "spcor" => &[("ref", "1,2,1;2,4,2;1,2,1")],
        "hist_match" => &[("ref", "$in")],
        "icc_import" | "icc_transform" => &[("input-profile", "srgb")],
        "icc_export" => &[("output-profile", "srgb")],
        "maplut" => &[("lut", "0,64,128,255")],
        "match" | "mosaic1" => &[
            ("xr1", "64"),
            ("yr1", "32"),
            ("xs1", "32"),
            ("ys1", "32"),
            ("xr2", "64"),
            ("yr2", "96"),
            ("xs2", "32"),
            ("ys2", "96"),
        ],
        "math2" => &[("math2", "atan2")],
        "merge" => &[("dx", "-32"), ("dy", "0")],
        "mosaic" => &[
            ("xref", "192"),
            ("yref", "128"),
            ("xsec", "64"),
            ("ysec", "128"),
            ("hwindow", "3"),
            ("harea", "8"),
        ],
        "quadratic" => &[("coeff", "0,0;1,0;0,1")],
        "sdf" => &[("a", "128,128"), ("r", "48")],
        _ => &[],
    };
    steps.push(action(name, args));
    // The adapter's native file saver accepts only uncoded samples.
    match name {
        "Lab2LabQ" | "LabS2LabQ" => steps.push(action("LabQ2Lab", &[])),
        "float2rad" => steps.push(action("rad2float", &[])),
        _ => {}
    }
    execute(
        backend,
        &source,
        steps,
        "vipssave",
        &dir.join(format!("{name}.vips")),
    )
}

#[test]
#[ignore = "requires the bundled libvips 8.19 runtime"]
fn all_catalog_actions_execute() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    image::RgbImage::from_fn(128, 128, |x, y| {
        image::Rgb([
            ((x * 61 + y * 17 + x * y * 7) % 254 + 1) as u8,
            (x + 1) as u8,
            (y + 1) as u8,
        ])
    })
    .save(dir.join("rgb.png"))
    .unwrap();
    // Two identical textured halves provide a known 128-pixel overlap.
    image::GrayImage::from_fn(256, 256, |x, y| {
        let x = x % 128;
        image::Luma([((x * 67 + y * 19 + x * y * 7) % 251) as u8])
    })
    .save(dir.join("tiles.png"))
    .unwrap();
    image::GrayImage::from_pixel(64, 64, image::Luma([128]))
        .save(dir.join("solid.png"))
        .unwrap();
    image::GrayImage::from_fn(128, 128, |x, y| image::Luma([((x + y) % 2) as u8]))
        .save(dir.join("gray.png"))
        .unwrap();
    image::GrayAlphaImage::from_fn(16, 16, |x, y| image::LumaA([x as u8, y as u8]))
        .save(dir.join("coordinates.png"))
        .unwrap();
    fs::write(dir.join("matrix.mat"), "2 2\n2 1\n1 2\n").unwrap();
    fs::write(dir.join("lut.mat"), "2 3\n0 0\n128 90\n255 255\n").unwrap();
    fs::write(dir.join("inverse.mat"), "2 3\n0 0\n0.5 0.4\n1 1\n").unwrap();

    let mut failures = Vec::new();
    let mut count = 0;
    for spec in catalog().iter().filter(|s| s.kind == "action") {
        count += 1;
        if let Err(error) = run(&backend, dir, &spec.name) {
            failures.push(format!("{}: {error}", spec.name));
        }
    }
    assert!(count > 0, "empty action catalog");
    eprintln!(
        "libvips {}: {}/{} actions passed",
        backend.version(),
        count - failures.len(),
        count
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
