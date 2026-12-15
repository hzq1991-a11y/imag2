//! Static contract extracted from the bundled libvips. Native handles and paths
//! are supplied by the adapter, never by an imported workflow.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::OnceLock};
#[path = "vips_labels.rs"]
mod labels;

pub type Args = BTreeMap<String, String>;

pub fn automatic(path: &std::path::Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => Some("pdfload"),
        "jp2" | "j2k" | "j2c" | "jpc" | "jpt" => Some("jp2kload"),
        "ppm" | "pgm" | "pbm" | "pfm" | "pnm" => Some("ppmload"),
        "qoi" => Some("qoiload"),
        "exr" => Some("openexrload"),
        "hdr" => Some("radload"),
        "fit" | "fits" | "fts" => Some("fitsload"),
        "nii" => Some("niftiload"),
        "3fr" | "ari" | "arw" | "cap" | "cin" | "cr2" | "cr3" | "crw" | "dcr" | "dng" | "erf"
        | "fff" | "iiq" | "k25" | "kdc" | "mdc" | "mos" | "mrw" | "nef" | "nrw" | "orf" | "ori"
        | "pef" | "pxn" | "raf" | "rw2" | "rwl" | "sr2" | "srf" | "srw" | "x3f" => {
            Some("dcrawload")
        }
        "gif" => Some("gifload"),
        "svg" | "svgz" => Some("svgload"),
        "gz" if path
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".svg.gz") =>
        {
            Some("svgload")
        }
        "mat" => Some("matrixload"),
        "csv" => Some("csvload"),
        "v" | "vips" => Some("vipsload"),
        "raw" => Some("rawload"),
        _ => None,
    }
}
pub fn needs_native_loader(path: &std::path::Path) -> bool {
    automatic(path).is_some()
}

/// Containers with independent, bounded EXIF/XMP/IPTC and ICC readers.
pub fn policy_saver(name: &str) -> bool {
    matches!(name, "jpegsave" | "pngsave" | "webpsave" | "tiffsave")
}

/// File aliases share one native saver. A fixed suffix and pixel layout travel
/// together, including when the engine appends a collision number.
pub fn saver_operation(name: &str) -> &str {
    match name {
        "avifsave" => "heifsave",
        "pgmsave" | "pbmsave" | "pfmsave" => "ppmsave",
        _ => name,
    }
}

/// The verifier and exact preview must interpret each file the same way.
pub fn readback(name: &str) -> Option<&'static str> {
    Some(match saver_operation(name) {
        "jpegsave" => "jpegload",
        "pngsave" => "pngload",
        "webpsave" => "webpload",
        "tiffsave" => "tiffload",
        "csvsave" => "csvload",
        "matrixsave" => "matrixload",
        "rawsave" => "rawload",
        "gifsave" => "gifload",
        "vipssave" => "vipsload",
        "uhdrsave" => "uhdrload",
        "heifsave" => "heifload",
        "ppmsave" => "ppmload",
        "qoisave" => "qoiload",
        "radsave" => "radload",
        "jp2ksave" => "jp2kload",
        "jxlsave" => "jxlload",
        "fitssave" => "fitsload",
        "niftisave" => "niftiload",
        _ => return None,
    })
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Spec {
    pub name: String,
    #[serde(default)]
    pub label: String,
    pub description: String,
    pub category: String,
    pub kind: String,
    pub args: Vec<Arg>,
    pub outputs: Vec<String>,
    #[serde(default)]
    pub extension: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Arg {
    pub name: String,
    #[serde(default)]
    pub label: String,
    pub description: String,
    pub ty: String,
    pub required: bool,
    pub default: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub choices: Vec<String>,
}
const PROFILES: &[&str] = &["srgb", "p3", "cmyk", "sgrey", "linear-rec2020"];
const INTERPOLATORS: &[&str] = &["nearest", "bilinear", "bicubic", "lbb", "nohalo", "vsqbs"];
fn inventory() -> &'static Vec<Spec> {
    static ALL: OnceLock<Vec<Spec>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut specs: Vec<Spec> = serde_json::from_str(include_str!("vips_catalog.json"))
            .expect("bundled libvips catalog");
        for (name, description) in [
            ("avifsave", "AVIF · libheif / AV1"),
            ("pgmsave", "PGM · 灰度图，支持 8 / 16 位"),
            ("pbmsave", "PBM · 1 位黑白图"),
            ("pfmsave", "PFM · 二进制浮点图"),
        ] {
            let mut alias = specs
                .iter()
                .find(|s| s.name == saver_operation(name))
                .unwrap()
                .clone();
            alias.name = name.into();
            alias.description = description.into();
            specs.push(alias);
        }
        for spec in &mut specs {
            spec.label = labels::label(&spec.name).into();
            if spec.kind == "save" {
                spec.category = match spec.name.as_str() {
                    "matrixsave" | "csvsave" | "rawsave" | "vipssave" => "像素与矩阵",
                    "fitssave" | "niftisave" => "科学图像",
                    "ppmsave" | "pgmsave" | "pbmsave" | "pfmsave" => "Netpbm 与浮点图",
                    "dzsave" | "tiffsave" => "大图与金字塔",
                    "avifsave" | "jxlsave" | "jp2ksave" => "高效压缩与归档",
                    "radsave" | "uhdrsave" => "HDR 高动态范围",
                    _ => "网页与通用图像",
                }
                .into();
            } else if spec.kind == "load" {
                spec.category = match spec.name.as_str() {
                    "svgload" | "pdfload" => "文档与矢量图",
                    "dcrawload" | "openexrload" | "radload" | "uhdrload" => "相机与 HDR",
                    "csvload" | "rawload" | "matrixload" | "vipsload" | "ppmload" => "像素与矩阵",
                    "matload" | "fitsload" | "niftiload" => "科学图像",
                    "jp2kload" | "jxlload" | "heifload" | "tiffload" => "高效压缩与归档",
                    _ => "网页与通用图像",
                }
                .into();
            }
            if matches!(spec.name.as_str(), "profile" | "project") {
                spec.args.push(Arg {
                    name: "output-index".into(),
                    label: "输出方向".into(),
                    description: "0 · 按列 / 1 · 按行".into(),
                    ty: "int".into(),
                    required: false,
                    default: "0".into(),
                    min: Some(0.),
                    max: Some(1.),
                    choices: vec!["0".into(), "1".into()],
                });
            }
            spec.extension = match spec.name.as_str() {
                "jpegsave" | "uhdrsave" => "jpg",
                "jp2ksave" => "jp2",
                "radsave" => "hdr",
                "niftisave" => "nii",
                "matrixsave" => "mat",
                "dzsave" => "zip",
                _ => spec.name.strip_suffix("save").unwrap_or(""),
            }
            .into();
            for arg in &mut spec.args {
                if arg.label.is_empty() {
                    arg.label = labels::field(&arg.name).into();
                }
                // Bound settings that can allocate native workspaces before the
                // graph has produced a header for our per-stage budget check.
                let cap = match (spec.name.as_str(), arg.name.as_str()) {
                    (_, "bands") => Some(255.),
                    ("hist_find_ndim", "bins") => Some(128.),
                    ("gaussmat" | "logmat", "sigma") => Some(256.),
                    ("text" | "svgload" | "pdfload", "dpi") => Some(4800.),
                    ("pdfload", "scale") => Some(100.),
                    ("hough_circle", "max-radius" | "min-radius") => Some(255.),
                    ("mosaic" | "mosaic1" | "match", "hwindow" | "harea") => Some(512.),
                    ("tiffsave" | "jp2ksave", "tile-width" | "tile-height") => Some(4096.),
                    ("rank" | "hist_local" | "stdif", "width" | "height") => Some(4096.),
                    _ => None,
                };
                if let Some(cap) = cap {
                    arg.max = Some(arg.max.unwrap_or(cap).min(cap));
                }
                if (spec.name == "rawload"
                    && matches!(arg.name.as_str(), "width" | "height" | "bands"))
                    || (spec.name == "transpose3d" && arg.name == "page-height")
                {
                    arg.min = Some(1.);
                }
                if spec.kind == "load" && arg.name == "fail-on" {
                    arg.default = "error".into();
                }
                if spec.kind == "load" && arg.name == "n" {
                    arg.label = "读取页数（-1 为全部）".into();
                }
                if spec.name == "jp2kload" && arg.name == "page" {
                    arg.label = "分辨率层级（0 为原图）".into();
                }
                let choices = match arg.name.as_str() {
                    "bitdepth" if spec.name == "dcrawload" => &["8", "16"][..],
                    "input-profile" | "output-profile" => PROFILES,
                    "shrink" if spec.name == "jpegload" => &["1", "2", "4", "8"],
                    "bitdepth" if spec.name == "avifsave" => &["8", "10", "12"],
                    "bitdepth" if spec.name == "pngsave" => &["1", "2", "4", "8", "16"],
                    _ if arg.ty == "interpolate" => INTERPOLATORS,
                    _ => continue,
                };
                arg.choices = choices.iter().map(|s| s.to_string()).collect();
            }
        }
        specs
    })
}

/// Only the workflow surface, including a fixed AV1 alias for the packaged
/// heifsave. The runtime lacks an HEVC encoder. Stream/buffer/mime variants
/// belong to the adapter and are not distinct file formats.
pub fn catalog() -> &'static [Spec] {
    static PUBLIC: OnceLock<Vec<Spec>> = OnceLock::new();
    PUBLIC.get_or_init(|| {
        let mut entries: Vec<_> = inventory()
            .iter()
            .filter(|s| {
                match s.kind.as_str() {
                    "save" => {
                        s.name == "dzsave" || (s.name != "heifsave" && readback(&s.name).is_some())
                    }
                    // Paired files, slide sets and arbitrary ImageMagick coders
                    // do not fit the single fingerprinted source contract.
                    "load" => !matches!(
                        s.name.as_str(),
                        "analyzeload" | "openslideload" | "magickload"
                    ),
                    "action" => {
                        !matches!(s.name.as_str(), "globalbalance" | "remosaic" | "thumbnail")
                            && !s.args.iter().any(|a| {
                                a.name == "filename"
                                    || (a.required
                                        && matches!(
                                            a.ty.as_str(),
                                            "VipsSource" | "VipsTarget" | "VipsBlob" | "gpointer"
                                        ))
                            })
                            && (s.name.starts_with("draw_")
                                || !s.outputs.is_empty()
                                    && !s.outputs.iter().any(|ty| ty == "VipsBlob"))
                    }
                    _ => false,
                }
            })
            .cloned()
            .collect();
        entries
            .sort_by(|a, b| (&a.kind, &a.category, &a.name).cmp(&(&b.kind, &b.category, &b.name)));
        entries
    })
}
pub fn find(name: &str) -> Option<&'static Spec> {
    if name == "heifsave" {
        return inventory().iter().find(|s| s.name == name);
    }
    catalog().iter().find(|s| s.name == name)
}
impl Spec {
    pub fn fields(&self) -> impl Iterator<Item = &Arg> {
        let first = self.args.iter().position(|a| a.ty == "image" && a.required);
        self.args.iter().enumerate().filter_map(move |(index, a)| {
            if Some(index) == first
                || matches!(
                    a.ty.as_str(),
                    "gpointer" | "VipsBlob" | "VipsTarget" | "VipsSource"
                )
                || matches!(
                    a.name.as_str(),
                    "filename"
                        | "password"
                        | "fontfile"
                        | "unlimited"
                        | "memory"
                        | "disc"
                        | "revalidate"
                        | "access"
                        | "keep"
                        | "strip"
                        | "profile"
                        | "options"
                        | "imagename"
                        | "container"
                        | "suffix"
                        | "option-string"
                )
                || (self.name != "transpose3d" && a.name == "page-height")
                || a.name == "stylesheet"
                || (saver_operation(&self.name) == "ppmsave"
                    && matches!(a.name.as_str(), "format" | "bitdepth"))
                || (self.name == "pfmsave" && a.name == "ascii")
                || (self.name == "avifsave"
                    && matches!(a.name.as_str(), "compression" | "encoder" | "tune"))
                || (self.name == "copy"
                    && matches!(
                        a.name.as_str(),
                        "format" | "coding" | "bands" | "width" | "height"
                    ))
            {
                None
            } else {
                Some(a)
            }
        })
    }
    pub fn defaults(&self) -> Args {
        self.fields()
            .filter(|a| a.required)
            .map(|a| {
                let v = match (self.name.as_str(), a.name.as_str()) {
                    ("linear", "a") => "1",
                    ("linear", "b") => "0",
                    ("affine", "matrix") => "1,0,0,1",
                    ("quadratic", "coeff") => "0,0;1,0;0,1",
                    ("convasep" | "convsep", "mask") => "1,2,1",
                    ("draw_mask", "mask") => "0,255,0;255,255,255;0,255,0",
                    ("freqmult", "mask") => "$in",
                    ("maplut", "lut") => "0,64,128,255",
                    ("hist_match", "ref") => "$in",
                    ("recomb", "m") => "1,0,0;0,1,0;0,0,1",
                    ("morph", "mask") => "255,255,255;255,255,255;255,255,255",
                    (_, "mask") => "0,-1,0;-1,5,-1;0,-1,0",
                    (_, "sigma") => "1",
                    ("resize", "scale") => "0.5",
                    ("text", "text") => "imag2",
                    ("rot", "angle") => "d90",
                    ("composite", "mode") => "2",
                    ("rawload", "bands") => "3",
                    ("rank", "index") => "4",
                    ("rank", "width" | "height") => "3",
                    (_, "width" | "height") => "256",
                    (_, "output-profile" | "input-profile") => "srgb",
                    (_, "ink") => "255",
                    (_, "space") => "srgb",
                    _ => match a.ty.as_str() {
                        "image" => "$source",
                        "images" => "$in|$source",
                        "ints" | "doubles" => "1",
                        "enum" if !a.choices.contains(&a.default) => {
                            a.choices.first().map_or("", String::as_str)
                        }
                        _ => &a.default,
                    },
                };
                (a.name.clone(), v.into())
            })
            .collect()
    }
}
fn numeric(x: &str) -> bool {
    x.trim().parse::<f64>().is_ok_and(f64::is_finite)
}
fn image_token(s: &str) -> bool {
    let s = s.trim();
    if matches!(s, "$in" | "$source") {
        return true;
    }
    let width = s.split(';').next().unwrap_or("").split(',').count();
    width <= 256
        && s.split(';').count() <= 256
        && s.split(';')
            .all(|row| row.split(',').count() == width && row.split(',').all(numeric))
}
impl Arg {
    fn accepts(&self, v: &str) -> bool {
        if v.is_empty() || v.len() > 16384 || v.contains('\0') {
            return false;
        }
        let bounded = |x: f64| {
            x.is_finite() && self.min.is_none_or(|m| x >= m) && self.max.is_none_or(|m| x <= m)
        };
        match self.ty.as_str() {
            "int" => {
                v.parse::<i32>().is_ok_and(|x| bounded(x.into()))
                    && (self.choices.is_empty() || self.choices.iter().any(|c| c == v))
            }
            "uint64" => v.parse::<u64>().is_ok_and(|x| bounded(x as f64)),
            "double" => v.parse::<f64>().is_ok_and(bounded),
            "bool" => matches!(v, "true" | "false"),
            "enum" | "interpolate" => self.choices.iter().any(|c| c == v),
            "flags" => v.split('|').all(|k| self.choices.iter().any(|c| c == k)),
            "ints" => v.split(',').all(|s| s.trim().parse::<i32>().is_ok()),
            "doubles" => v.split(',').all(numeric),
            "image" => image_token(v),
            "images" => v.split('|').count() <= 64 && v.split('|').all(image_token),
            "string" => match self.name.as_str() {
                "input-profile" | "output-profile" => PROFILES.contains(&v),
                "separator" => matches!(v, "," | ";" | "\t" | " " | "|"),
                "whitespace" | "text" | "font" | "id" => true,
                _ => false,
            },
            _ => false,
        }
    }
}
pub fn validate(name: &str, args: &Args, save: bool) -> Result<()> {
    let s = catalog()
        .iter()
        .find(|s| s.name == name && (s.kind == "save") == save)
        .ok_or_else(|| Error::Invalid(format!("unknown or misplaced libvips operation {name}")))?;
    for key in args.keys() {
        if !s.fields().any(|a| &a.name == key) {
            return Err(Error::Invalid(format!(
                "{name}: unknown or reserved parameter {key}"
            )));
        }
    }
    for a in s.fields() {
        match args.get(&a.name) {
            Some(v) if !a.accepts(v) => {
                return Err(Error::Invalid(format!(
                    "{name}.{}: invalid {} value",
                    a.name, a.ty
                )));
            }
            None if a.required => {
                return Err(Error::Invalid(format!("{name}.{} is required", a.name)));
            }
            _ => {}
        }
    }
    let count = |key: &str| args.get(key).map_or(0, |text| text.split(',').count());
    if name == "jxlsave"
        && ((args.contains_key("Q") && args.contains_key("distance"))
            || (args.get("lossless").is_some_and(|v| v == "true")
                && (args.contains_key("Q") || args.contains_key("distance"))))
    {
        return Err(Error::Invalid(
            "jxlsave: choose one of lossless, Q or distance".into(),
        ));
    }
    if name == "jp2ksave"
        && args.get("lossless").is_some_and(|v| v == "true")
        && (args.contains_key("Q") || args.get("subsample-mode").is_some_and(|v| v != "off"))
    {
        return Err(Error::Invalid(
            "jp2ksave: lossless requires no Q and subsampling off".into(),
        ));
    }
    if name == "affine" && (count("matrix") != 4 || !matches!(count("oarea"), 0 | 4)) {
        return Err(Error::Invalid(
            "affine requires four numbers per matrix or oarea".into(),
        ));
    }
    if name == "composite" {
        let layers = args["in"].split('|').count() - 1;
        if layers == 0
            || (count("mode") != 1 && count("mode") != layers)
            || ["x", "y"]
                .iter()
                .any(|key| count(key) != 0 && count(key) != layers)
            || args["mode"]
                .split(',')
                .any(|m| !m.trim().parse::<i32>().is_ok_and(|m| (0..=24).contains(&m)))
        {
            return Err(Error::Invalid(
                "composite needs a base and overlays, modes 0..24 and one position per overlay"
                    .into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_is_complete_and_defaults_validate() {
        for (key, total) in [("load", 23), ("action", 214), ("save", 22)] {
            assert_eq!(catalog().iter().filter(|s| s.kind == key).count(), total);
        }
        for spec in catalog() {
            validate(&spec.name, &spec.defaults(), spec.kind == "save").unwrap();
            assert!(!spec.label.is_empty() && !spec.category.is_empty());
            if spec.kind == "save" {
                assert!(!spec.extension.is_empty());
            }
        }
    }

    #[test]
    fn reject_unsupported_arguments_before_loading_the_dll() {
        for name in [
            "system",
            "remosaic",
            "globalbalance",
            "thumbnail",
            "profile_load",
            "magickload",
            "magicksave",
            "analyzeload",
            "heifsave",
        ] {
            assert!(validate(name, &Args::new(), false).is_err());
            assert!(validate(name, &Args::new(), true).is_err());
        }
        for (name, key, value) in [
            ("pngload", "filename", "x"),
            ("rawload", "bands", "0"),
            ("pngsave", "keep", "all"),
            ("pdfload", "password", "example"),
            ("pgmsave", "format", "ppm"),
            ("pfmsave", "ascii", "true"),
            ("avifsave", "bitdepth", "11"),
            ("jpegload", "shrink", "7"),
            ("text", "fontfile", "x"),
            ("conv", "mask", "1,2;3"),
            ("add", "right", "x.jpg"),
            ("linear", "a", "NaN"),
            ("affine", "matrix", "1,1"),
            ("composite", "mode", "999"),
            ("hist_find_ndim", "bins", "65536"),
        ] {
            let mut args = find(name).unwrap().defaults();
            args.insert(key.into(), value.into());
            assert!(
                validate(name, &args, name.ends_with("save")).is_err(),
                "{name}.{key}"
            );
        }
    }
}
