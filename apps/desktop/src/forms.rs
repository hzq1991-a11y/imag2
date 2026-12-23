//! Desktop form metadata. Core types and their validators remain the protocol authority.
use imag2_app::{
    Axis, Chroma, EncoderConfig, Fit, Operation, PngCompression, Quantization,
    vips::{self, Arg, Spec},
};
use std::collections::BTreeMap;

/// Catalog keys are borrowed from the static, filtered list, never from preset text.
fn lookup(name: &str, kinds: &[&str]) -> Result<&'static Spec, String> {
    vips::find(name)
        .filter(|spec| kinds.contains(&spec.kind.as_str()))
        .ok_or_else(|| format!("当前版本不支持此 libvips 项目：{name}"))
}

fn vips_values(spec: &Spec, args: &BTreeMap<String, String>) -> Vec<String> {
    spec.fields()
        .map(|arg| args.get(&arg.name).cloned().unwrap_or_default())
        .collect()
}

fn vips_args(spec: &Spec, values: &[String]) -> Result<BTreeMap<String, String>, String> {
    if spec.fields().count() != values.len() {
        return Err(format!("{}：参数表单不完整。", spec.label));
    }
    let mut args = BTreeMap::new();
    for (arg, value) in spec.fields().zip(values) {
        if value.is_empty() {
            if arg.required {
                return Err(format!(
                    "{}：请填写{}（{}）。",
                    spec.label, arg.label, arg.name
                ));
            }
        } else {
            args.insert(arg.name.clone(), value.clone());
        }
    }
    Ok(args)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationCategory {
    Geometry,
    Color,
    Detail,
    Vips(&'static str),
}
impl OperationCategory {
    pub const ALL: [Self; 3] = [Self::Geometry, Self::Color, Self::Detail];
    pub fn key(self) -> &'static str {
        match self {
            Self::Geometry => "geometry",
            Self::Color => "color",
            Self::Detail => "detail",
            Self::Vips(category) => category,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Geometry => "几何与尺寸",
            Self::Color => "颜色与明暗",
            Self::Detail => "细节与滤镜",
            Self::Vips(category) => category,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationKind {
    Resize,
    Crop,
    Rotate,
    Flip,
    Brightness,
    Contrast,
    Gamma,
    Grayscale,
    Blur,
    Sharpen,
    Vips(&'static str),
}
impl OperationKind {
    pub const ALL: [Self; 10] = [
        Self::Resize,
        Self::Crop,
        Self::Rotate,
        Self::Flip,
        Self::Brightness,
        Self::Contrast,
        Self::Gamma,
        Self::Grayscale,
        Self::Blur,
        Self::Sharpen,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Resize => "resize",
            Self::Crop => "crop",
            Self::Rotate => "rotate",
            Self::Flip => "flip",
            Self::Brightness => "brightness",
            Self::Contrast => "contrast",
            Self::Gamma => "gamma",
            Self::Grayscale => "grayscale",
            Self::Blur => "blur",
            Self::Sharpen => "sharpen",
            Self::Vips(name) => name,
        }
    }
    pub fn category(self) -> OperationCategory {
        match self {
            Self::Resize | Self::Crop | Self::Rotate | Self::Flip => OperationCategory::Geometry,
            Self::Brightness | Self::Contrast | Self::Gamma | Self::Grayscale => {
                OperationCategory::Color
            }
            Self::Blur | Self::Sharpen => OperationCategory::Detail,
            Self::Vips(name) => OperationCategory::Vips(&vips::find(name).unwrap().category),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Resize => "缩放",
            Self::Crop => "裁切",
            Self::Rotate => "旋转",
            Self::Flip => "翻转",
            Self::Brightness => "亮度",
            Self::Contrast => "对比度",
            Self::Gamma => "Gamma",
            Self::Grayscale => "灰度",
            Self::Blur => "高斯模糊",
            Self::Sharpen => "锐化",
            Self::Vips(name) => &vips::find(name).unwrap().label,
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::Resize => "按边界缩放、指定精确尺寸，或填满后居中裁切。尺寸单位为像素。",
            Self::Crop => "以当前图像左上角为原点；裁切区域必须完整位于图像内，预检逐图检查。",
            Self::Rotate => "顺时针旋转，保持原始像素。",
            Self::Flip => "水平镜像或垂直翻转。",
            Self::Brightness => "为颜色通道增加或减少亮度，保留透明度。",
            Self::Contrast => "0 保持原样；负值降低对比度，正值增强对比度。",
            Self::Gamma => "1 保持原样；调整中间调，保留透明度。",
            Self::Grayscale => "转换为灰度；无需额外参数。",
            Self::Blur => "Sigma 控制模糊半径；保留原始透明度。",
            Self::Sharpen => "Sigma 控制细节尺度，阈值抑制低对比度区域的锐化；保留透明度。",
            Self::Vips("pdfload") => {
                "将 PDF 页面渲染为像素图。第一页的编号为 0。提高分辨率会增加内存用量。"
            }
            Self::Vips("jp2kload") => "按分辨率层级读取 JPEG 2000，层级 0 为原图。",
            Self::Vips("ppmload") => "根据文件内容读取 PPM、PGM、PBM 或浮点 PFM。",
            Self::Vips("rawload") => "按指定宽度、高度和通道数解释无文件头的原始像素数据。",
            Self::Vips("fwfft") => "将像素图转换到频域，结果为复数。可接傅里叶逆变换返回空间域。",
            Self::Vips("invfft") => "将频域数据变换回空间域。需要普通像素图时，可选择仅输出实部。",
            Self::Vips("spectrum") => "生成可查看的频谱图，用于观察方向和周期性纹理。",
            Self::Vips("freqmult") => "在频域应用掩模。请确认掩模与输入尺寸匹配。",
            Self::Vips("phasecor") => "比较两幅图的相位，相关峰的位置反映图像之间的平移。",
            Self::Vips(name) => &vips::find(name).unwrap().description,
        }
    }
    pub fn default_operation(self) -> Operation {
        match self {
            Self::Resize => Operation::Resize {
                width: 2048,
                height: 2048,
                fit: Fit::Inside,
                upscale: false,
            },
            Self::Crop => Operation::Crop {
                x: 0,
                y: 0,
                width: 512,
                height: 512,
            },
            Self::Rotate => Operation::Rotate { degrees: 90 },
            Self::Flip => Operation::Flip {
                axis: Axis::Horizontal,
            },
            Self::Brightness => Operation::Brightness { value: 0 },
            Self::Contrast => Operation::Contrast { value: 0.0 },
            Self::Gamma => Operation::Gamma { value: 1.0 },
            Self::Grayscale => Operation::Grayscale,
            Self::Blur => Operation::Blur { sigma: 1.0 },
            Self::Sharpen => Operation::Sharpen {
                sigma: 1.0,
                threshold: 2,
            },
            Self::Vips(name) => Operation::Vips {
                name: name.into(),
                args: vips::find(name).unwrap().defaults(),
            },
        }
    }
    pub fn of(operation: &Operation) -> Result<Self, String> {
        Ok(match operation {
            Operation::Resize { .. } => Self::Resize,
            Operation::Crop { .. } => Self::Crop,
            Operation::Rotate { .. } => Self::Rotate,
            Operation::Flip { .. } => Self::Flip,
            Operation::Brightness { .. } => Self::Brightness,
            Operation::Contrast { .. } => Self::Contrast,
            Operation::Gamma { .. } => Self::Gamma,
            Operation::Grayscale => Self::Grayscale,
            Operation::Blur { .. } => Self::Blur,
            Operation::Sharpen { .. } => Self::Sharpen,
            Operation::Vips { name, .. } => Self::Vips(&lookup(name, &["load", "action"])?.name),
        })
    }
    pub fn fields(self) -> Vec<FieldSpec> {
        const RESIZE: &[FieldSpec] = &[
            FieldSpec::number("宽", "1–100000 px"),
            FieldSpec::number("高", "1–100000 px"),
            FieldSpec::choice("缩放方式", FIT_CHOICES),
            FieldSpec::choice("允许放大", UPSCALE_CHOICES),
        ];
        const CROP: &[FieldSpec] = &[
            FieldSpec::number("X 偏移", "≥ 0 px"),
            FieldSpec::number("Y 偏移", "≥ 0 px"),
            FieldSpec::number("宽", "1–100000 px"),
            FieldSpec::number("高", "1–100000 px"),
        ];
        const ROTATE: &[FieldSpec] = &[FieldSpec::choice("顺时针角度", ROTATE_CHOICES)];
        const FLIP: &[FieldSpec] = &[FieldSpec::choice("方向", AXIS_CHOICES)];
        const BRIGHTNESS: &[FieldSpec] = &[FieldSpec::number("亮度增量", "整数 −255–255")];
        const CONTRAST: &[FieldSpec] = &[FieldSpec::number("对比度", "−100–100")];
        const GAMMA: &[FieldSpec] = &[FieldSpec::number("Gamma", "0.01–10")];
        const BLUR: &[FieldSpec] = &[FieldSpec::number("Sigma", "0.01–100")];
        const SHARPEN: &[FieldSpec] = &[
            FieldSpec::number("Sigma", "0.01–100"),
            FieldSpec::number("阈值", "整数 0–255"),
        ];
        match self {
            Self::Resize => RESIZE,
            Self::Crop => CROP,
            Self::Rotate => ROTATE,
            Self::Flip => FLIP,
            Self::Brightness => BRIGHTNESS,
            Self::Contrast => CONTRAST,
            Self::Gamma => GAMMA,
            Self::Grayscale => &[],
            Self::Blur => BLUR,
            Self::Sharpen => SHARPEN,
            Self::Vips(name) => return vips_fields(name),
        }
        .to_vec()
    }
    pub fn read(self, values: &[String]) -> Result<Operation, String> {
        check_fields(&self.fields(), values)?;
        let value = |index: usize| values[index].trim();
        let operation = match self {
            Self::Resize => Operation::Resize {
                width: number(value(0), "宽")?,
                height: number(value(1), "高")?,
                fit: match value(2) {
                    "inside" => Fit::Inside,
                    "exact" => Fit::Exact,
                    "cover" => Fit::Cover,
                    _ => return Err("请选择缩放方式。".into()),
                },
                upscale: value(3) == "true",
            },
            Self::Crop => Operation::Crop {
                x: number(value(0), "X 偏移")?,
                y: number(value(1), "Y 偏移")?,
                width: number(value(2), "宽")?,
                height: number(value(3), "高")?,
            },
            Self::Rotate => Operation::Rotate {
                degrees: number(value(0), "角度")?,
            },
            Self::Flip => Operation::Flip {
                axis: if value(0) == "horizontal" {
                    Axis::Horizontal
                } else {
                    Axis::Vertical
                },
            },
            Self::Brightness => Operation::Brightness {
                value: number(value(0), "亮度增量")?,
            },
            Self::Contrast => Operation::Contrast {
                value: number(value(0), "对比度")?,
            },
            Self::Gamma => Operation::Gamma {
                value: number(value(0), "Gamma")?,
            },
            Self::Grayscale => Operation::Grayscale,
            Self::Blur => Operation::Blur {
                sigma: number(value(0), "Sigma")?,
            },
            Self::Sharpen => Operation::Sharpen {
                sigma: number(value(0), "Sigma")?,
                threshold: number(value(1), "阈值")?,
            },
            Self::Vips(name) => Operation::Vips {
                name: name.into(),
                args: vips_args(lookup(name, &["load", "action"])?, values)?,
            },
        };
        operation
            .validate()
            .map_err(|e| format!("{}：{}", self.label(), e))?;
        Ok(operation)
    }
}

pub fn operation_values(operation: &Operation) -> Vec<String> {
    match operation {
        Operation::Resize {
            width,
            height,
            fit,
            upscale,
        } => vec![
            width.to_string(),
            height.to_string(),
            match fit {
                Fit::Inside => "inside",
                Fit::Exact => "exact",
                Fit::Cover => "cover",
            }
            .into(),
            upscale.to_string(),
        ],
        Operation::Crop {
            x,
            y,
            width,
            height,
        } => vec![
            x.to_string(),
            y.to_string(),
            width.to_string(),
            height.to_string(),
        ],
        Operation::Rotate { degrees } => vec![degrees.to_string()],
        Operation::Flip { axis } => vec![
            if *axis == Axis::Horizontal {
                "horizontal"
            } else {
                "vertical"
            }
            .into(),
        ],
        Operation::Brightness { value } => vec![value.to_string()],
        Operation::Contrast { value } | Operation::Gamma { value } => vec![value.to_string()],
        Operation::Grayscale => vec![],
        Operation::Blur { sigma } => vec![sigma.to_string()],
        Operation::Sharpen { sigma, threshold } => vec![sigma.to_string(), threshold.to_string()],
        Operation::Vips { name, args } => {
            vips_values(vips::find(name).expect("validated operation"), args)
        }
    }
}

fn vips_fields(name: &'static str) -> Vec<FieldSpec> {
    let spec = vips::find(name).expect("catalog key");
    // Only change presentation. Reading values must still follow Spec::fields order,
    // and visible optional fields stay unset until the user supplies a value.
    let primary = |arg: &Arg| match spec.kind.as_str() {
        "save" => matches!(
            arg.name.as_str(),
            "Q" | "lossless"
                | "compression"
                | "effort"
                | "bitdepth"
                | "distance"
                | "ascii"
                | "separator"
                | "tile-size"
                | "layout"
                | "pyramid"
                | "dither"
        ),
        "load" => matches!(
            arg.name.as_str(),
            "page"
                | "n"
                | "dpi"
                | "scale"
                | "shrink"
                | "autorotate"
                | "half-size"
                | "bitdepth"
                | "separator"
                | "offset"
        ),
        _ => matches!(
            arg.name.as_str(),
            "kernel"
                | "background"
                | "interpolate"
                | "angle"
                | "direction"
                | "sigma"
                | "real"
                | "output-index"
        ),
    };
    let compact = spec.fields().count() <= 3;
    spec.fields()
        .map(|arg| FieldSpec {
            label: &arg.name,
            hint: if arg.required {
                "必填"
            } else {
                "留空使用默认值"
            },
            choices: &[],
            arg: Some(arg),
            advanced: !arg.required && !compact && !primary(arg),
        })
        .collect()
}

#[derive(Clone, Copy)]
pub struct Choice {
    pub value: &'static str,
    pub label: &'static str,
}
#[derive(Clone, Copy)]
pub struct FieldSpec {
    pub label: &'static str,
    pub hint: &'static str,
    pub choices: &'static [Choice],
    pub arg: Option<&'static Arg>,
    pub advanced: bool,
}
impl FieldSpec {
    const fn number(label: &'static str, hint: &'static str) -> Self {
        Self {
            label,
            hint,
            choices: &[],
            arg: None,
            advanced: false,
        }
    }
    const fn choice(label: &'static str, choices: &'static [Choice]) -> Self {
        Self {
            label,
            hint: "",
            choices,
            arg: None,
            advanced: false,
        }
    }
}
const FIT_CHOICES: &[Choice] = &[
    Choice {
        value: "inside",
        label: "保持比例 · 限定边界",
    },
    Choice {
        value: "exact",
        label: "精确尺寸 · 拉伸",
    },
    Choice {
        value: "cover",
        label: "填满边界 · 居中裁切",
    },
];
const UPSCALE_CHOICES: &[Choice] = &[
    Choice {
        value: "false",
        label: "不放大",
    },
    Choice {
        value: "true",
        label: "允许放大",
    },
];
const ROTATE_CHOICES: &[Choice] = &[
    Choice {
        value: "90",
        label: "90°",
    },
    Choice {
        value: "180",
        label: "180°",
    },
    Choice {
        value: "270",
        label: "270°",
    },
];
const AXIS_CHOICES: &[Choice] = &[
    Choice {
        value: "horizontal",
        label: "水平镜像 ↔",
    },
    Choice {
        value: "vertical",
        label: "垂直翻转 ↕",
    },
];
const PNG_CHOICES: &[Choice] = &[
    Choice {
        value: "fast",
        label: "快速 · 较大文件",
    },
    Choice {
        value: "default",
        label: "均衡",
    },
    Choice {
        value: "best",
        label: "高压缩 · 较慢",
    },
];

const LOSSLESS_CHOICES: &[Choice] = &[
    Choice {
        value: "false",
        label: "有损 · 按质量编码",
    },
    Choice {
        value: "true",
        label: "无损 · 保留输出像素",
    },
];

const GPU_BIT_DEPTH: &[Choice] = &[
    Choice {
        value: "8",
        label: "8 位",
    },
    Choice {
        value: "10",
        label: "10 位",
    },
];

const GPU_CHROMA: &[Choice] = &[
    Choice {
        value: "cs420",
        label: "标准 · 4:2:0",
    },
    Choice {
        value: "cs420_hq",
        label: "高质量 · 4:2:0",
    },
];

const GPU_QUANTIZATION: &[Choice] = &[
    Choice {
        value: "standard",
        label: "标准",
    },
    Choice {
        value: "iq",
        label: "IQ 空间自适应",
    },
    Choice {
        value: "iq_plus",
        label: "IQ+ 分区量化",
    },
];

const GPU_SPEED: &[Choice] = &[
    Choice {
        value: "fast",
        label: "快速",
    },
    Choice {
        value: "balanced",
        label: "均衡",
    },
    Choice {
        value: "quality",
        label: "质量优先",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OutputFormat {
    Jpeg,
    Jpegli,
    Png,
    Webp,
    Tiff,
    Jxl,
    Avif,
    Heic,
    JpegToJxl,
    JxlToJpeg,
    DngJxl,
    DngCfaJxl,
    DngCfaRestore,
    Vips(&'static str),
}
impl OutputFormat {
    pub const ALL: [Self; 13] = [
        Self::Jpeg,
        Self::Jpegli,
        Self::Png,
        Self::Webp,
        Self::Tiff,
        Self::Jxl,
        Self::Avif,
        Self::Heic,
        Self::JpegToJxl,
        Self::JxlToJpeg,
        Self::DngJxl,
        Self::DngCfaJxl,
        Self::DngCfaRestore,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Jpeg => "jpeg",
            Self::Jpegli => "jpegli",
            Self::Png => "png",
            Self::Webp => "webp_lossless",
            Self::Tiff => "tiff",
            Self::Avif => "avif",
            Self::Heic => "heic",
            Self::Jxl => "jxl",
            Self::JpegToJxl => "jpeg_to_jxl",
            Self::JxlToJpeg => "jxl_to_jpeg",
            Self::DngJxl => "dng_jxl",
            Self::DngCfaJxl => "dng_cfa_jxl",
            Self::DngCfaRestore => "dng_cfa_restore",
            Self::Vips(name) => name,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Jpegli => "JPEG · jpegli",
            Self::Png => "PNG",
            Self::Webp => "WebP 无损",
            Self::Tiff => "TIFF",
            Self::Avif => "AVIF · 硬编码",
            Self::Heic => "HEIC · 硬编码",
            Self::Jxl => "JPEG XL · 像素编码",
            Self::JpegToJxl => "JPEG → JXL 字节重构",
            Self::JxlToJpeg => "JXL → JPEG 字节重构",
            Self::DngJxl => "DNG · JPEG XL 无损压缩",
            Self::DngCfaJxl => "DNG CFA · JXL 无损归档（实验）",
            Self::DngCfaRestore => "DNG CFA · 恢复原片（实验）",
            Self::Vips(name) => &vips::find(name).unwrap().label,
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::Jpeg => "有损照片编码。透明区域与指定 RGB 背景合成。",
            Self::Jpegli => {
                "有损照片编码，使用按需加载的 jpegli 编码器（质量 1–100），透明区域与指定 RGB 背景合成。解码、像素操作与验证仍由 libvips 完成。"
            }
            Self::Png => "像素无损，支持透明度。压缩等级只影响速度与文件大小。",
            Self::Webp => "像素无损，支持透明度；当前编码器没有额外参数。",
            Self::Tiff => "单页像素无损输出，支持透明度；当前编码器没有额外参数。",
            Self::Jxl => {
                "JPEG XL 像素编码，支持有损或无损及透明度，可配合像素操作。当前仅支持 Strip 元数据；转换为 sRGB 需可用的 libvips 色彩管理。无损模式仍保留质量设置，供切回有损时使用。"
            }
            Self::Avif | Self::Heic => {
                "自动使用 NVIDIA，也可选 Intel。4:2:0 有损，支持标准、IQ 和 IQ+ 量化。同位深转码满足条件时直传 NV12/P010，不重新采样。可保留 EXIF、XMP 与 RGB ICC，或按策略清除 GPS。输出宽高须为 256–8192 的偶数，输入不能有 Alpha。"
            }
            Self::JpegToJxl => "压缩原始 JPEG 字节。禁止像素操作，保留元数据与 ICC。",
            Self::JxlToJpeg => "恢复原始 JPEG 字节。输入 JXL 必须包含 JPEG reconstruction 数据。",
            Self::Vips("jxlsave") => "JPEG XL 像素编码。无损、质量 Q、感知距离三选一，其余留空。",
            Self::Vips("jp2ksave") => {
                "JPEG 2000 无损模式请留空质量 Q，色度抽样选择关闭或保留默认。"
            }
            Self::Vips("qoisave") => "QOI 使用无损压缩，适合快速读写。",
            Self::Vips("radsave") => "Radiance HDR 用于保存高动态范围的亮度和颜色。",
            Self::Vips("ppmsave") => "PPM 保存彩色像素，可选择文本或二进制编码。",
            Self::Vips("pgmsave") => "PGM 保存灰度值，彩色输入会转为灰度。",
            Self::Vips("pbmsave") => "PBM 只保留黑白两色，灰阶和颜色信息会丢失。",
            Self::Vips("pfmsave") => "PFM 以二进制保存浮点像素。",
            Self::Vips("fitssave") => "FITS 适合保存天文观测和科学图像数据。",
            Self::Vips("niftisave") => "将二维图像保存为单个 NIfTI 文件。",
            Self::Vips("dzsave") => "生成便于分级缩放的图像瓦片，打包为一个 ZIP 文件。",
            Self::Vips("avifsave") => "通过 libheif 进行 AV1 编码，可调整质量、位深和编码耗时。",
            Self::Vips("jpegsave") => "可调节照片质量、色度抽样和渐进式编码。",
            Self::Vips("pngsave") => "可调节压缩级别和位深，启用调色板可能减少颜色数量。",
            Self::Vips("webpsave") => "可选有损、无损或近无损压缩，并单独调节透明通道。",
            Self::Vips("tiffsave") => "可配置压缩方式、分块存储和图像金字塔。",
            Self::Vips("gifsave") => "GIF 使用有限色调色板，抖动可改善渐变效果。",
            Self::Vips("csvsave") => "将像素数值按行写入文本，可选择列分隔符。",
            Self::Vips("matrixsave") => "将像素数值写为 libvips 文本矩阵。",
            Self::Vips("rawsave") => "仅写入原始像素。重新读取时需要指定宽度、高度和通道数。",
            Self::Vips("vipssave") => "保存为 libvips 原生图像，便于继续处理。",
            Self::Vips("uhdrsave") => "Ultra HDR 将标准动态范围图像与增益图组合保存。",
            Self::Vips(name) => &vips::find(name).unwrap().description,
            Self::DngJxl => {
                "LinearRaw RGB 支持 8/12/16 位未压缩条带（12 位限偶数宽）和无损 JPEG 条带或分块。8 位有损 JPEG 可逐块还原原码流，直接解码的 RGB 可能不同。导出不支持 CFA 或像素操作。预览优先使用内嵌 JPEG，也可快速显影 RAW。输出需 DNG 1.7 阅读器。"
            }
            Self::DngCfaJxl => {
                "imag2 专用实验归档，仅接受未压缩的 16 位 2×2 Bayer 条带 DNG。外部软件可能无法打开。请保留原片，勿修改归档或其元数据。重新导入归档后选择「DNG CFA · 恢复原片」可逐字节还原原文件。"
            }
            Self::DngCfaRestore => {
                "仅接受 imag2 专用实验归档。请导入由「DNG CFA · JXL 无损归档」生成的 DNG，逐字节恢复原片及其元数据。恢复后可重新导入原片进行显影。"
            }
        }
    }
    pub fn dng_archive(self) -> bool {
        matches!(self, Self::DngJxl | Self::DngCfaJxl | Self::DngCfaRestore)
    }
    pub fn reconstruction(self) -> bool {
        self.dng_archive() || matches!(self, Self::JpegToJxl | Self::JxlToJpeg)
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg | Self::Jpegli | Self::JxlToJpeg => "jpg",
            Self::DngJxl | Self::DngCfaJxl | Self::DngCfaRestore => "dng",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Tiff => "tiff",
            Self::Avif => "avif",
            Self::Heic => "heic",
            Self::Jxl | Self::JpegToJxl => "jxl",
            Self::Vips(name) => &vips::find(name).unwrap().extension,
        }
    }
    pub fn from_encoder(encoder: &EncoderConfig) -> Result<Self, String> {
        match encoder {
            EncoderConfig::Avif {
                bit_depth: 8 | 10,
                chroma: Chroma::Cs420 | Chroma::Cs420Hq,
                ..
            } => Ok(Self::Avif),
            EncoderConfig::Avif { .. } => Err("AVIF 硬编码当前仅支持 8 位或 10 位 4:2:0。".into()),
            EncoderConfig::Heic {
                bit_depth: 8 | 10,
                chroma: Chroma::Cs420 | Chroma::Cs420Hq,
                ..
            } => Ok(Self::Heic),
            EncoderConfig::Heic { .. } => Err("HEIC 硬编码当前仅支持 8 位或 10 位 4:2:0。".into()),
            EncoderConfig::Jpeg { .. } => Ok(Self::Jpeg),
            EncoderConfig::Jpegli { .. } => Ok(Self::Jpegli),
            EncoderConfig::Png { .. } => Ok(Self::Png),
            EncoderConfig::WebpLossless => Ok(Self::Webp),
            EncoderConfig::Tiff => Ok(Self::Tiff),
            EncoderConfig::Jxl { .. } => Ok(Self::Jxl),
            EncoderConfig::JpegToJxl { .. } => Ok(Self::JpegToJxl),
            EncoderConfig::JxlToJpeg => Ok(Self::JxlToJpeg),
            EncoderConfig::DngJxl { .. } => Ok(Self::DngJxl),
            EncoderConfig::DngCfaJxl { .. } => Ok(Self::DngCfaJxl),
            EncoderConfig::DngCfaRestore => Ok(Self::DngCfaRestore),
            EncoderConfig::Vips { name, .. } => Ok(Self::Vips(&lookup(name, &["save"])?.name)),
        }
    }
    pub fn fields(self) -> Vec<FieldSpec> {
        const JPEG: &[FieldSpec] = &[
            FieldSpec::number("JPEG 质量", "整数 1–100"),
            FieldSpec::number("背景 R", "整数 0–255"),
            FieldSpec::number("背景 G", "整数 0–255"),
            FieldSpec::number("背景 B", "整数 0–255"),
        ];
        const PNG: &[FieldSpec] = &[FieldSpec::choice("PNG 压缩", PNG_CHOICES)];
        const JXL: &[FieldSpec] = &[
            FieldSpec::number("JXL 质量", "整数 1–100 · 有损模式使用"),
            FieldSpec::choice("编码方式", LOSSLESS_CHOICES),
            FieldSpec::number("压缩努力程度", "整数 1–9 · 越高越慢"),
        ];
        const RECONSTRUCTION: &[FieldSpec] =
            &[FieldSpec::number("压缩努力程度", "整数 1–9 · 越高越慢")];
        const GPU: &[FieldSpec] = &[
            FieldSpec::number("编码质量", "整数 1–100 · 有损"),
            FieldSpec::choice("编码速度", GPU_SPEED),
            FieldSpec::choice("编码位深", GPU_BIT_DEPTH),
            FieldSpec::choice("色度采样", GPU_CHROMA),
            FieldSpec {
                hint: "原生 NVIDIA（自动或 NVIDIA）和 Intel 均支持 IQ 和 IQ+。NVIDIA 使用 FFmpeg 时仅支持标准量化。",
                ..FieldSpec::choice("量化", GPU_QUANTIZATION)
            },
        ];
        match self {
            Self::Avif | Self::Heic => GPU,
            Self::Jpeg | Self::Jpegli => JPEG,
            Self::Png => PNG,
            Self::Jxl => JXL,
            Self::JpegToJxl | Self::DngJxl | Self::DngCfaJxl => RECONSTRUCTION,
            Self::Vips(name) => return vips_fields(name),
            _ => &[],
        }
        .to_vec()
    }
    pub fn default_values(self) -> Vec<String> {
        match self {
            Self::Avif | Self::Heic => ["88", "balanced", "8", "cs420", "standard"]
                .map(String::from)
                .to_vec(),
            Self::Jpeg | Self::Jpegli => ["90", "255", "255", "255"].map(String::from).to_vec(),
            Self::Png => vec!["default".into()],
            Self::Jxl => ["90", "false", "7"].map(String::from).to_vec(),
            Self::JpegToJxl | Self::DngJxl | Self::DngCfaJxl => vec!["7".into()],
            Self::Vips(name) => {
                let spec = vips::find(name).unwrap();
                vips_values(spec, &spec.defaults())
            }
            _ => vec![],
        }
    }
    pub fn read(self, values: &[String]) -> Result<EncoderConfig, String> {
        check_fields(&self.fields(), values)?;
        let encoder = match self {
            Self::Jpeg => EncoderConfig::Jpeg {
                quality: number(&values[0], "JPEG 质量")?,
                background: [
                    number(&values[1], "背景 R")?,
                    number(&values[2], "背景 G")?,
                    number(&values[3], "背景 B")?,
                ],
            },
            Self::Jpegli => EncoderConfig::Jpegli {
                quality: number(&values[0], "JPEG 质量")?,
                background: [
                    number(&values[1], "背景 R")?,
                    number(&values[2], "背景 G")?,
                    number(&values[3], "背景 B")?,
                ],
            },
            Self::Png => EncoderConfig::Png {
                compression: match values[0].as_str() {
                    "fast" => PngCompression::Fast,
                    "best" => PngCompression::Best,
                    _ => PngCompression::Default,
                },
            },
            Self::Avif | Self::Heic => {
                let quality = number(&values[0], "编码质量")?;
                let bit_depth = number(&values[2], "编码位深")?;
                let chroma = match values[3].as_str() {
                    "cs420" => Chroma::Cs420,
                    "cs420_hq" => Chroma::Cs420Hq,
                    _ => return Err("不支持此色度采样方式。".into()),
                };
                let speed = match values[1].as_str() {
                    "fast" => imag2_app::Speed::Fast,
                    "quality" => imag2_app::Speed::Quality,
                    _ => imag2_app::Speed::Balanced,
                };
                let quantization = match values[4].as_str() {
                    "standard" => Quantization::Standard,
                    "iq" => Quantization::Iq,
                    "iq_plus" => Quantization::IqPlus,
                    _ => return Err("不支持此量化方式。".into()),
                };
                if self == Self::Avif {
                    EncoderConfig::Avif {
                        quality,
                        bit_depth,
                        chroma,
                        speed,
                        quantization,
                    }
                } else {
                    EncoderConfig::Heic {
                        quality,
                        bit_depth,
                        chroma,
                        speed,
                        quantization,
                    }
                }
            }
            Self::Webp => EncoderConfig::WebpLossless,
            Self::Tiff => EncoderConfig::Tiff,
            Self::Jxl => EncoderConfig::Jxl {
                quality: number(&values[0], "JXL 质量")?,
                lossless: values[1] == "true",
                effort: number(&values[2], "压缩努力程度")?,
            },
            Self::JpegToJxl => EncoderConfig::JpegToJxl {
                effort: number(&values[0], "压缩努力程度")?,
            },
            Self::JxlToJpeg => EncoderConfig::JxlToJpeg,
            Self::DngJxl => EncoderConfig::DngJxl {
                effort: number(&values[0], "压缩努力程度")?,
            },
            Self::DngCfaJxl => EncoderConfig::DngCfaJxl {
                effort: number(&values[0], "压缩努力程度")?,
            },
            Self::DngCfaRestore => EncoderConfig::DngCfaRestore,
            Self::Vips(name) => EncoderConfig::Vips {
                name: name.into(),
                args: vips_args(lookup(name, &["save"])?, values)?,
            },
        };
        encoder.validate().map_err(|e| e.to_string())?;
        Ok(encoder)
    }
}
pub fn encoder_values(encoder: &EncoderConfig) -> Result<Vec<String>, String> {
    let format = OutputFormat::from_encoder(encoder)?;
    let values = match encoder {
        EncoderConfig::Jpeg {
            quality,
            background,
        }
        | EncoderConfig::Jpegli {
            quality,
            background,
        } => vec![
            quality.to_string(),
            background[0].to_string(),
            background[1].to_string(),
            background[2].to_string(),
        ],
        EncoderConfig::Png { compression } => vec![
            match compression {
                PngCompression::Fast => "fast",
                PngCompression::Default => "default",
                PngCompression::Best => "best",
            }
            .into(),
        ],
        EncoderConfig::Jxl {
            quality,
            lossless,
            effort,
        } => vec![
            quality.to_string(),
            lossless.to_string(),
            effort.to_string(),
        ],
        EncoderConfig::Avif {
            quality,
            speed,
            bit_depth,
            chroma,
            quantization,
        }
        | EncoderConfig::Heic {
            quality,
            speed,
            bit_depth,
            chroma,
            quantization,
        } => vec![
            quality.to_string(),
            match speed {
                imag2_app::Speed::Fast => "fast",
                imag2_app::Speed::Balanced => "balanced",
                imag2_app::Speed::Quality => "quality",
            }
            .into(),
            bit_depth.to_string(),
            match chroma {
                Chroma::Cs420 => "cs420",
                Chroma::Cs420Hq => "cs420_hq",
                Chroma::Cs444 => return Err("硬编码不支持 4:4:4。".into()),
            }
            .into(),
            match quantization {
                Quantization::Standard => "standard",
                Quantization::Iq => "iq",
                Quantization::IqPlus => "iq_plus",
            }
            .into(),
        ],
        EncoderConfig::JpegToJxl { effort }
        | EncoderConfig::DngJxl { effort }
        | EncoderConfig::DngCfaJxl { effort } => {
            vec![effort.to_string()]
        }
        EncoderConfig::Vips { name, args } => vips_values(lookup(name, &["save"])?, args),
        _ => format.default_values(),
    };
    Ok(values)
}
fn check_fields(specs: &[FieldSpec], values: &[String]) -> Result<(), String> {
    if specs.len() != values.len() {
        return Err("参数表单不完整。".into());
    }
    for (spec, value) in specs.iter().zip(values) {
        if !spec.choices.is_empty() && !spec.choices.iter().any(|choice| choice.value == value) {
            return Err(format!("{}：请选择有效选项。", spec.label));
        }
    }
    Ok(())
}
fn number<T: std::str::FromStr>(value: &str, label: &str) -> Result<T, String> {
    value
        .trim()
        .parse()
        .map_err(|_| format!("{label}：请输入有效数值。"))
}
