//! Typed, uncached calls to validated catalog operations. Never pass user text to
//! libvips' generic argument parser: its image conversions open files.

use super::{Api, Error, ErrorKind, Image, Result, path_cstring};
use imag2_core::vips::Spec;
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString, c_char, c_int, c_void},
    mem::MaybeUninit,
    path::Path,
    ptr,
};

type Ptr = *mut c_void;
type Str = *const c_char;
type GType = usize;

// gobject/gvalue.h: GType and two unions containing gint64, double and pointer.
// Only GLib reads/writes the union fields, which may be partially initialized.
#[repr(C)]
struct GValue {
    ty: GType,
    data: [MaybeUninit<u64>; 2],
}

// vips/object.h VipsArgumentFlags.
const REQUIRED: c_int = 1;
const INPUT: c_int = 16;
const OUTPUT: c_int = 32;
const DEPRECATED: c_int = 64;
const MODIFY: c_int = 128;

// SAFETY: each declaration below mirrors the public C header. Keep all these
// pointers together with a borrow of the process runtime that owns both handles.
macro_rules! bindings {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)+) => {
        struct Native<'a> {
            api: &'a Api,
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
        }
        impl<'a> Native<'a> {
            fn load(api: &'a Api) -> Result<Self> {
                Ok(Self {
                    api,
                    $($name: *unsafe {
                        let key = concat!(stringify!($name), "\0").as_bytes();
                        let lib = if stringify!($name).starts_with("g_") {
                            api._gobject_library.as_ref().unwrap_or(&api._library)
                        } else {
                            &api._library
                        };
                        lib.get(key)
                    }.map_err(|e| Error::coded(ErrorKind::BackendUnavailable,
                        format!("{}: {e}", stringify!($name))))?,)+
                })
            }
        }
    };
}

bindings! {
    vips_operation_new(Str) -> Ptr;
    vips_object_get_args(Ptr, *mut *const Str, *mut *const c_int, *mut c_int) -> c_int;
    vips_object_get_argument(Ptr, Str, *mut Ptr, *mut Ptr, *mut Ptr) -> c_int;
    vips_object_build(Ptr) -> c_int;
    vips_object_unref_outputs(Ptr);
    vips_interpolate_new(Str) -> Ptr;
    vips_image_new_memory() -> Ptr;
    vips_image_write(Ptr, Ptr) -> c_int;
    vips_array_image_new(*mut Ptr, c_int) -> Ptr;
    vips_blob_copy(*const c_void, usize) -> Ptr;
    vips_value_set_array_int(*mut GValue, *const c_int, c_int);
    vips_value_set_array_double(*mut GValue, *const f64, c_int);
    vips_value_get_array_int(*const GValue, *mut c_int) -> *const c_int;
    vips_value_get_array_double(*const GValue, *mut c_int) -> *const f64;
    g_param_spec_get_default_value(Ptr) -> *const GValue;
    g_param_value_validate(Ptr, *mut GValue) -> c_int;
    g_type_name(GType) -> Str;
    g_type_fundamental(GType) -> GType;
    g_type_class_ref(GType) -> Ptr;
    g_type_class_unref(Ptr);
    g_enum_get_value_by_nick(Ptr, Str) -> *const c_int;
    g_flags_get_value_by_nick(Ptr, Str) -> *const u32;
    g_object_set_property(Ptr, Str, *const GValue);
    g_object_get_property(Ptr, Str, *mut GValue);
    g_object_ref(Ptr) -> Ptr;
    g_value_init(*mut GValue, GType) -> *mut GValue;
    g_value_unset(*mut GValue);
    g_value_set_object(*mut GValue, Ptr);
    g_value_take_object(*mut GValue, Ptr);
    g_value_take_boxed(*mut GValue, Ptr);
    g_value_set_int(*mut GValue, c_int);
    g_value_set_uint64(*mut GValue, u64);
    g_value_set_double(*mut GValue, f64);
    g_value_set_boolean(*mut GValue, c_int);
    g_value_set_string(*mut GValue, Str);
    g_value_set_enum(*mut GValue, c_int);
    g_value_set_flags(*mut GValue, u32);
    g_value_dup_object(*const GValue) -> Ptr;
    g_value_get_int(*const GValue) -> c_int;
    g_value_get_uint64(*const GValue) -> u64;
    g_value_get_double(*const GValue) -> f64;
    g_value_get_boolean(*const GValue) -> c_int;
    g_value_get_enum(*const GValue) -> c_int;
    g_value_get_flags(*const GValue) -> u32;
}

struct Operation<'n, 'a> {
    native: &'n Native<'a>,
    raw: Ptr,
}

impl Drop for Operation<'_, '_> {
    fn drop(&mut self) {
        // Even a failed build can leave assigned outputs. Release the caller's
        // original references, including optional outputs we never fetched.
        unsafe {
            (self.native.vips_object_unref_outputs)(self.raw);
            (self.native.api.object_unref)(self.raw);
        }
    }
}

struct Value<'n, 'a> {
    native: &'n Native<'a>,
    raw: GValue,
    param: Ptr,
    kind: &'static str,
}

impl Drop for Value<'_, '_> {
    fn drop(&mut self) {
        unsafe { (self.native.g_value_unset)(&mut self.raw) }
    }
}

impl<'n, 'a> Operation<'n, 'a> {
    fn value(&self, name: &CStr) -> Result<Value<'n, 'a>> {
        let n = self.native;
        let (mut param, mut class, mut instance) =
            (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        // vips_object_get_argument requires all three out-pointers. The default
        // GValue exposes G_PARAM_SPEC_VALUE_TYPE without mirroring GParamSpec.
        unsafe {
            if (n.vips_object_get_argument)(
                self.raw,
                name.as_ptr(),
                &mut param,
                &mut class,
                &mut instance,
            ) != 0
            {
                return Err(n.api.error("query operation property"));
            }
            let default = (n.g_param_spec_get_default_value)(param);
            if default.is_null() {
                return Err(n.api.error("query operation property type"));
            }
            let ty = (*default).ty;
            let kind = match CStr::from_ptr((n.g_type_name)(ty)).to_bytes() {
                b"gint" => "int",
                b"guint64" => "uint64",
                b"gdouble" => "double",
                b"gboolean" => "bool",
                b"gchararray" => "string",
                b"VipsImage" => "image",
                b"VipsBlob" => "blob",
                b"VipsArrayImage" => "images",
                b"VipsArrayInt" => "ints",
                b"VipsArrayDouble" => "doubles",
                b"VipsInterpolate" => "interpolate",
                // gtype.h G_TYPE_ENUM and G_TYPE_FLAGS.
                _ if (n.g_type_fundamental)(ty) == 12 << 2 => "enum",
                _ if (n.g_type_fundamental)(ty) == 13 << 2 => "flags",
                other => {
                    return Err(Error::coded(
                        ErrorKind::UnsupportedOperation,
                        format!(
                            "unsupported property {name:?} of type {}",
                            String::from_utf8_lossy(other)
                        ),
                    ));
                }
            };
            let mut raw = GValue {
                ty: 0,
                data: [MaybeUninit::new(0); 2],
            };
            if (n.g_value_init)(&mut raw, ty).is_null() {
                return Err(n.api.error("initialize operation property"));
            }
            Ok(Value {
                native: n,
                raw,
                param,
                kind,
            })
        }
    }
}

fn cstring(value: &str) -> Result<CString> {
    CString::new(value).map_err(|_| Error::Invalid("NUL in libvips argument".into()))
}

fn count(len: usize) -> Result<c_int> {
    c_int::try_from(len).map_err(|_| Error::Invalid("libvips array too large".into()))
}

fn number<T: std::str::FromStr>(value: &str) -> Result<T> {
    value
        .trim()
        .parse()
        .map_err(|_| Error::Invalid(format!("invalid libvips number {value:?}")))
}

fn real(value: &str) -> Result<f64> {
    let x: f64 = number(value)?;
    if x.is_finite() {
        Ok(x)
    } else {
        Err(Error::Invalid("expected a finite number".into()))
    }
}

fn matrix<'a>(api: &'a Api, values: &[f64], width: usize) -> Result<Image<'a>> {
    if width == 0 || values.is_empty() || !values.len().is_multiple_of(width) {
        return Err(Error::Invalid("invalid libvips matrix dimensions".into()));
    }
    let raw = unsafe {
        (api.matrix)(
            count(width)?,
            count(values.len() / width)?,
            values.as_ptr(),
            count(values.len())?,
        )
    };
    Image::new(api, raw, "create numeric matrix")
}

struct Inputs<'i, 'a> {
    image: Option<&'i Image<'a>>,
    source: Option<&'i Image<'a>>,
}

impl<'a> Native<'a> {
    fn image(&self, inputs: &Inputs<'_, 'a>, token: &str) -> Result<Image<'a>> {
        let token = token.trim();
        let existing = match token {
            "$in" => inputs.image,
            "$source" => inputs.source,
            _ => {
                let mut values = Vec::new();
                let mut width = None;
                for row in token.split(';') {
                    let start = values.len();
                    for element in row.split(',') {
                        values.push(real(element)?);
                    }
                    let len = values.len() - start;
                    if *width.get_or_insert(len) != len {
                        return Err(Error::Invalid("ragged libvips matrix".into()));
                    }
                }
                return matrix(self.api, &values, width.unwrap_or(0));
            }
        }
        .ok_or_else(|| Error::Invalid(format!("missing image {token}")))?;
        Image::new(
            self.api,
            unsafe { (self.g_object_ref)(existing.raw()) },
            "reference input",
        )
    }

    fn writable(&self, image: &Image<'a>) -> Result<Image<'a>> {
        // vips_image_copy_memory may alias an existing memory image. Drawing
        // must preserve it for later $source and for any shared input graphs.
        let copy = Image::new(
            self.api,
            unsafe { (self.vips_image_new_memory)() },
            "allocate draw canvas",
        )?;
        if unsafe { (self.vips_image_write)(image.raw(), copy.raw()) } != 0 {
            return Err(self.api.error("render draw canvas"));
        }
        Ok(copy)
    }
}

fn check_string(name: &str, text: &str) -> Result<()> {
    // Some string properties accept filenames or parse further embedded
    // operations. Only pass data fields, and known built-in ICC names.
    let allowed = match name {
        "text" | "font" | "separator" | "whitespace" | "id" => true,
        "imagename" => text == "image",
        "input-profile" | "output-profile" | "import-profile" | "export-profile" | "profile" => {
            matches!(
                text.to_ascii_lowercase().as_str(),
                "srgb" | "cmyk" | "p3" | "sgrey" | "linear-rec2020"
            )
        }
        _ => false,
    };
    if !allowed {
        return Err(Error::Invalid(format!(
            "unsupported libvips string property {name}"
        )));
    }
    Ok(())
}

impl<'a> Value<'_, 'a> {
    fn set_nick(&mut self, nick: &str) -> Result<()> {
        let n = self.native;
        let nick = cstring(nick)?;
        // GEnumValue and GFlagsValue begin with gint and guint respectively.
        // Copy that field while the matching type class is still referenced.
        unsafe {
            let class = (n.g_type_class_ref)(self.raw.ty);
            if class.is_null() {
                return Err(n.api.error("get property class"));
            }
            let value = if self.kind == "enum" {
                (n.g_enum_get_value_by_nick)(class, nick.as_ptr())
                    .as_ref()
                    .map(|&x| x as u32)
            } else {
                (n.g_flags_get_value_by_nick)(class, nick.as_ptr())
                    .as_ref()
                    .copied()
            };
            (n.g_type_class_unref)(class);
            let value = value
                .ok_or_else(|| Error::Invalid(format!("invalid libvips {} {nick:?}", self.kind)))?;
            if self.kind == "enum" {
                (n.g_value_set_enum)(&mut self.raw, value as c_int);
            } else {
                let bits = (n.g_value_get_flags)(&self.raw) | value;
                (n.g_value_set_flags)(&mut self.raw, bits);
            }
        }
        Ok(())
    }

    fn set(&mut self, name: &str, text: &str, inputs: &Inputs<'_, 'a>) -> Result<()> {
        let n = self.native;
        // kind comes from the live property's GType, never from user text. All
        // borrowed arrays/strings are copied by their respective setters.
        unsafe {
            match self.kind {
                "int" => (n.g_value_set_int)(&mut self.raw, number(text)?),
                "uint64" => (n.g_value_set_uint64)(&mut self.raw, number(text)?),
                "double" => (n.g_value_set_double)(&mut self.raw, real(text)?),
                "bool" => (n.g_value_set_boolean)(
                    &mut self.raw,
                    match text {
                        "1" | "true" => 1,
                        "0" | "false" => 0,
                        _ => {
                            return Err(Error::Invalid(format!(
                                "invalid libvips boolean {text:?}"
                            )));
                        }
                    },
                ),
                "string" => {
                    check_string(name, text)?;
                    (n.g_value_set_string)(&mut self.raw, cstring(text)?.as_ptr());
                }
                "enum" => self.set_nick(text)?,
                "flags" => {
                    for nick in text.split('|') {
                        self.set_nick(nick.trim())?;
                    }
                }
                "ints" => {
                    let values = text
                        .split(',')
                        .map(number)
                        .collect::<Result<Vec<c_int>>>()?;
                    (n.vips_value_set_array_int)(
                        &mut self.raw,
                        values.as_ptr(),
                        count(values.len())?,
                    );
                }
                "doubles" => {
                    let values = text.split(',').map(real).collect::<Result<Vec<_>>>()?;
                    (n.vips_value_set_array_double)(
                        &mut self.raw,
                        values.as_ptr(),
                        count(values.len())?,
                    );
                }
                "image" => {
                    let image = n.image(inputs, text)?;
                    (n.g_value_set_object)(&mut self.raw, image.raw());
                }
                "images" => {
                    let images = text
                        .split('|')
                        .map(|s| n.image(inputs, s))
                        .collect::<Result<Vec<_>>>()?;
                    let mut pointers: Vec<_> = images.iter().map(Image::raw).collect();
                    // vips_array_image_new refs every item. Transfer the new
                    // boxed array itself to the GValue, including on errors.
                    let array =
                        (n.vips_array_image_new)(pointers.as_mut_ptr(), count(pointers.len())?);
                    if array.is_null() {
                        return Err(n.api.error("create image array"));
                    }
                    (n.g_value_take_boxed)(&mut self.raw, array);
                }
                "interpolate" => {
                    let object = (n.vips_interpolate_new)(cstring(text)?.as_ptr());
                    if object.is_null() {
                        return Err(n.api.error("create interpolator"));
                    }
                    (n.g_value_take_object)(&mut self.raw, object);
                }
                _ => return Err(Error::Invalid(format!("unsupported libvips input {name}"))),
            }
        }
        Ok(())
    }

    fn append_numbers(&self, values: &mut Vec<f64>) -> Result<()> {
        let n = self.native;
        let v = &self.raw;
        let mut len = 0;
        // The array pointers are borrowed until this GValue is unset.
        unsafe {
            match self.kind {
                "int" => values.push((n.g_value_get_int)(v).into()),
                "uint64" => values.push((n.g_value_get_uint64)(v) as f64),
                "double" => values.push((n.g_value_get_double)(v)),
                "bool" => values.push((n.g_value_get_boolean)(v).into()),
                "enum" => values.push((n.g_value_get_enum)(v).into()),
                "flags" => values.push((n.g_value_get_flags)(v).into()),
                "ints" => {
                    let data = (n.vips_value_get_array_int)(v, &mut len);
                    if data.is_null() || len <= 0 {
                        return Err(n.api.error("get integer output array"));
                    }
                    values.extend(
                        std::slice::from_raw_parts(data, len as usize)
                            .iter()
                            .map(|&v| f64::from(v)),
                    );
                }
                "doubles" => {
                    let data = (n.vips_value_get_array_double)(v, &mut len);
                    if data.is_null() || len <= 0 {
                        return Err(n.api.error("get double output array"));
                    }
                    values.extend_from_slice(std::slice::from_raw_parts(data, len as usize));
                }
                other => {
                    return Err(Error::Invalid(format!(
                        "unsupported libvips output {other}"
                    )));
                }
            }
        }
        Ok(())
    }
}

pub(super) fn invoke<'a>(
    api: &'a Api,
    spec: &Spec,
    args: &BTreeMap<String, String>,
    image: Option<&Image<'a>>,
    source: Option<&Image<'a>>,
    path: Option<&Path>,
) -> Result<Option<Image<'a>>> {
    invoke_inner(api, spec, args, image, source, path, None)
}

/// LibRaw's narrow file API cannot open all Windows paths. Only the adapter
/// can supply the bytes, and all options still use the file loader's schema.
pub(super) fn dcraw_buffer<'a>(
    api: &'a Api,
    spec: &Spec,
    args: &BTreeMap<String, String>,
    bytes: &[u8],
) -> Result<Option<Image<'a>>> {
    if spec.name != "dcrawload" || bytes.is_empty() {
        return Err(Error::Invalid(
            "expected a nonempty camera RAW buffer".into(),
        ));
    }
    invoke_inner(api, spec, args, None, None, None, Some(bytes))
}

fn invoke_inner<'a>(
    api: &'a Api,
    spec: &Spec,
    args: &BTreeMap<String, String>,
    image: Option<&Image<'a>>,
    source: Option<&Image<'a>>,
    path: Option<&Path>,
    raw_bytes: Option<&[u8]>,
) -> Result<Option<Image<'a>>> {
    if matches!(
        spec.name.as_str(),
        "system" | "globalbalance" | "remosaic" | "profile_load"
    ) {
        return Err(Error::Invalid(format!(
            "unsupported libvips operation {}",
            spec.name
        )));
    }
    let n = Native::load(api)?;
    api.clear_error();
    let operation = if raw_bytes.is_some() {
        "dcrawload_buffer"
    } else {
        &spec.name
    };
    let raw = unsafe { (n.vips_operation_new)(cstring(operation)?.as_ptr()) };
    if raw.is_null() {
        return Err(api.error(&spec.name));
    }
    let op = Operation { native: &n, raw };
    let (mut names, mut flags, mut len) = (ptr::null(), ptr::null(), 0);
    if unsafe { (n.vips_object_get_args)(raw, &mut names, &mut flags, &mut len) } != 0
        || names.is_null()
        || flags.is_null()
        || len <= 0
    {
        return Err(api.error("enumerate libvips arguments"));
    }
    let inputs = Inputs { image, source };
    let first = spec
        .args
        .iter()
        .find(|a| a.required && a.ty == "image")
        .map(|a| a.name.as_str());
    let mut writable = None;
    let mut outputs = Vec::new();
    let mut used = 0;
    let output_index = if let Some(index) = args.get("output-index") {
        if !matches!(spec.name.as_str(), "profile" | "project")
            || !matches!(index.as_str(), "0" | "1")
        {
            return Err(Error::Invalid(format!(
                "{}: invalid output-index",
                spec.name
            )));
        }
        used += 1;
        usize::from(index == "1")
    } else {
        0
    };
    let mut bound_path = false;
    let mut bound_buffer = false;
    for index in 0..len as usize {
        // Both arrays are owned by op, in argument priority order. The names
        // are interned GParamSpec strings, valid until after the build.
        let (key, bits) = unsafe { (CStr::from_ptr(*names.add(index)), *flags.add(index)) };
        if bits & DEPRECATED != 0 {
            continue;
        }
        let name = key
            .to_str()
            .map_err(|_| Error::Processing("invalid libvips parameter name".into()))?;
        if bits & OUTPUT != 0 && bits & REQUIRED != 0 {
            let value = op.value(key)?;
            if spec.outputs.get(outputs.len()).map(String::as_str) != Some(value.kind) {
                return Err(Error::Processing(format!(
                    "{}: unexpected output {name}",
                    spec.name
                )));
            }
            outputs.push((key, value));
            continue;
        }
        if bits & INPUT == 0 {
            continue;
        }
        if name == "buffer"
            && let Some(bytes) = raw_bytes
        {
            let mut value = op.value(key)?;
            if value.kind != "blob" || bits & REQUIRED == 0 {
                return Err(Error::Processing(
                    "unexpected dcrawload_buffer input".into(),
                ));
            }
            // SAFETY: the blob owns a copy throughout lazy evaluation. The
            // property retains a reference after the temporary GValue drops.
            unsafe {
                let blob = (n.vips_blob_copy)(bytes.as_ptr().cast(), bytes.len());
                if blob.is_null() {
                    return Err(api.error("copy camera RAW"));
                }
                (n.g_value_take_boxed)(&mut value.raw, blob);
                (n.g_object_set_property)(raw, key.as_ptr(), &value.raw);
            }
            bound_buffer = true;
            continue;
        }
        let arg = args.get(name);
        if arg.is_none() && name != "filename" && Some(name) != first {
            if bits & REQUIRED != 0 {
                return Err(Error::Invalid(format!(
                    "{}.{} is required",
                    spec.name, name
                )));
            }
            continue;
        }
        let mut value = op.value(key)?;
        let declared = spec.args.iter().find(|a| a.name == name);
        if declared.is_none_or(|a| a.ty != value.kind) {
            return Err(Error::Processing(format!(
                "{}.{}: unexpected property type",
                spec.name, name
            )));
        }
        if name == "filename" {
            if value.kind != "string" || !matches!(spec.kind.as_str(), "load" | "save") {
                return Err(Error::Invalid(
                    "unexpected libvips filename property".into(),
                ));
            }
            let path = path.ok_or_else(|| Error::Invalid("missing libvips path".into()))?;
            unsafe { (n.g_value_set_string)(&mut value.raw, path_cstring(path)?.as_ptr()) };
            bound_path = true;
        } else if Some(name) == first {
            let original =
                image.ok_or_else(|| Error::Invalid(format!("{} requires an image", spec.name)))?;
            let input = if bits & MODIFY != 0 {
                writable.insert(n.writable(original)?)
            } else {
                original
            };
            unsafe { (n.g_value_set_object)(&mut value.raw, input.raw()) };
        } else if let Some(text) = arg {
            if bits & MODIFY != 0 {
                return Err(Error::Invalid(format!(
                    "cannot modify secondary image {name}"
                )));
            }
            if spec.name == "draw_mask" && name == "mask" {
                // draw_mask reads mask pixels directly with VIPS_IMAGE_ADDR.
                // A lazy image has no addressable backing store until rendered.
                let mask = n.image(&inputs, text)?;
                if unsafe { (api.get_bands)(mask.raw()) } != 1 {
                    return Err(Error::Invalid(
                        "draw_mask requires a single-band mask".into(),
                    ));
                }
                let mask = n.writable(&api.cast_u8(&mask)?)?;
                unsafe { (n.g_value_set_object)(&mut value.raw, mask.raw()) };
            } else {
                value.set(name, text, &inputs)?;
            }
            used += 1;
        }
        // GLib's setter can otherwise warn and silently ignore invalid values.
        if unsafe { (n.g_param_value_validate)(value.param, &mut value.raw) } != 0 {
            return Err(Error::Invalid(format!(
                "{}.{} is outside the native range",
                spec.name, name
            )));
        }
        unsafe { (n.g_object_set_property)(raw, key.as_ptr(), &value.raw) };
    }
    if used != args.len()
        || bound_path != path.is_some()
        || bound_buffer != raw_bytes.is_some()
        || outputs.len() != spec.outputs.len()
    {
        return Err(Error::Invalid(format!(
            "{}: arguments do not match the installed libvips operation",
            spec.name
        )));
    }
    // Direct build keeps ownership stable and never reuses stale cached file
    // operations or cached mutable inputs. op cleans up partial outputs too.
    if unsafe { (n.vips_object_build)(raw) } != 0 {
        return Err(api.error(&spec.name));
    }
    let mut numbers = Vec::new();
    let mut selected = None;
    for (index, (key, mut value)) in outputs.into_iter().enumerate() {
        unsafe { (n.g_object_get_property)(raw, key.as_ptr(), &mut value.raw) };
        if value.kind == "image" {
            if index == output_index {
                let out = unsafe { (n.g_value_dup_object)(&value.raw) };
                selected = Some(Image::new(api, out, &spec.name)?);
            }
        } else {
            value.append_numbers(&mut numbers)?;
        }
    }
    if selected.is_some() {
        return Ok(selected);
    }
    if !numbers.is_empty() {
        return matrix(api, &numbers, numbers.len()).map(Some);
    }
    Ok(writable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vips::VipsBackend;
    use imag2_core::vips::find;

    #[test]
    fn string_parameters_cannot_supply_file_or_command_arguments() {
        for key in [
            "filename",
            "cmd-format",
            "fontfile",
            "option-string",
            "suffix",
        ] {
            assert!(check_string(key, "example").is_err());
        }
        assert!(check_string("input-profile", "./srgb").is_err());
        assert!(check_string("input-profile", "srgb").is_ok());
    }

    #[test]
    #[ignore = "requires installed libvips; set IMAG2_VIPS_DLL or VIPSHOME"]
    fn typed_outputs_and_writable_input_isolation() -> Result<()> {
        let backend =
            VipsBackend::load(None, imag2_core::SchedulerConfig::default().backend_threads)?;
        run(&backend.api)
    }

    fn run<'a>(api: &'a Api) -> Result<()> {
        let call = |name: &str,
                    args: &[(&str, &str)],
                    image: Option<&Image<'a>>,
                    source: Option<&Image<'a>>| {
            let args = args
                .iter()
                .map(|&(key, value)| (key.to_owned(), value.to_owned()))
                .collect();
            invoke(api, find(name).unwrap(), &args, image, source, None).map(Option::unwrap)
        };
        let base = call("black", &[("width", "3"), ("height", "2")], None, None)?;
        let draw = |input, ink| {
            call(
                "draw_rect",
                &[
                    ("left", "0"),
                    ("top", "0"),
                    ("width", "3"),
                    ("height", "2"),
                    ("ink", ink),
                    ("fill", "true"),
                ],
                Some(input),
                None,
            )
        };
        let first = draw(&base, "11")?;
        let masked = call(
            "draw_mask",
            &[
                ("mask", "255,0,255;0,255,0"),
                ("ink", "99"),
                ("x", "0"),
                ("y", "0"),
            ],
            Some(&first),
            None,
        )?;
        let mut mean = 0.;
        assert_eq!(
            unsafe { (api.avg)(masked.raw(), &mut mean, super::super::END) },
            0
        );
        assert_eq!(mean, 55.);
        let second = draw(&first, "37")?;
        let joined = call(
            "bandjoin",
            &[("in", "$in|$source")],
            Some(&second),
            Some(&first),
        )?;
        let point = call("getpoint", &[("x", "1"), ("y", "1")], Some(&joined), None)?;
        assert_eq!(point.dimensions()?, (2, 1));
        let mut avg = 0.0;
        assert_eq!(
            unsafe { (api.avg)(point.raw(), &mut avg, super::super::END) },
            0
        );
        assert_eq!(avg, 24.0);
        let turned = call("rot", &[("angle", "d90")], Some(&point), None)?;
        assert_eq!(turned.dimensions()?, (1, 2));
        let reduced = call("recomb", &[("m", "1,-1")], Some(&joined), None)?;
        let scalar = call("avg", &[], Some(&reduced), None)?;
        assert_eq!(scalar.dimensions()?, (1, 1));
        assert_eq!(
            unsafe { (api.avg)(scalar.raw(), &mut avg, super::super::END) },
            0
        );
        assert_eq!(avg, 26.0);
        for name in ["profile", "project"] {
            let columns = call(name, &[], Some(&first), None)?;
            let rows = call(name, &[("output-index", "1")], Some(&first), None)?;
            assert_eq!(columns.dimensions()?, (3, 1));
            assert_eq!(rows.dimensions()?, (1, 2));
            assert!(call(name, &[("output-index", "2")], Some(&first), None).is_err());
        }
        assert!(call("avg", &[("output-index", "0")], Some(&first), None).is_err());
        assert!(call("add", &[("right", "file.png")], Some(&base), None).is_err());
        Ok(())
    }
}
