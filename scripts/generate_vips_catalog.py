"""Run `python scripts/generate_vips_catalog.py [--check]` on Windows x64.

Only the bundled libvips and Python 3.10+ standard library are required.
No operations are built or run. Defaults are GParamSpec values, which can
differ from the values chosen dynamically at operation build time.
"""

import argparse
import importlib.machinery
import json
import math
import os
from collections import Counter
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / 'third_party/libvips-all-8.19.0/vips-dev-8.19/bin'
OUTPUT = ROOT / 'crates/imag2-core/src/vips_catalog.json'

# On Windows, Python's older libffi-8.dll lacks ffi_call_plan_* needed by
# GObject. Preload the bundled ABI-compatible copy before importing ctypes.
# CPython loads the DLL before looking for its Python extension entry point.
loader = importlib.machinery.ExtensionFileLoader('libffi', str(BIN / 'libffi-8.dll'))
try:
    loader.create_module(importlib.machinery.ModuleSpec('libffi', loader, origin=loader.path))
except ImportError as exc:
    if 'PyInit_libffi' not in str(exc):
        raise

import ctypes as c

P, S, T, I, U = c.c_void_p, c.c_char_p, c.c_size_t, c.c_int, c.c_uint
PTR = c.POINTER
ARG_REQUIRED = 1
ARG_CONSTRUCT = 2
ARG_INPUT = 16
ARG_OUTPUT = 32
ARG_DEPRECATED = 64
OP_DEPRECATED = 8


class Param(c.Structure):
    # GParamSpec (gparam.h), followed by the type-specific bounds.
    _fields_ = [('klass', P), ('name', S), ('flags', U), ('value_type', T),
                ('owner', T), ('nick', S), ('blurb', S), ('qdata', P),
                ('ref_count', U), ('param_id', U)]


class Choice(c.Structure):
    _fields_ = [('value', I), ('name', S), ('nick', S)]


class Enum(c.Structure):
    _fields_ = [('type', T), ('minimum', I), ('maximum', I), ('count', U),
                ('values', PTR(Choice))]


class Flags(c.Structure):
    _fields_ = [('type', T), ('mask', U), ('count', U), ('values', PTR(Choice))]


def bind(dll, name, result, *args):
    f = getattr(dll, name)
    f.restype, f.argtypes = result, args
    return f


def init():
    global v, g, modules
    with os.add_dll_directory(str(BIN)):
        v = c.CDLL(str(BIN / 'libvips-42.dll'))
        g = c.CDLL(str(BIN / 'libgobject-2.0-0.dll'))
        # GModule otherwise fails to resolve the plugins' sibling dependencies.
        modules = [c.CDLL(str(BIN / 'vips-modules-8.19' / f'vips-{name}.dll'))
                   for name in ('jxl', 'magick', 'openslide', 'poppler')]
    bind(v, 'vips_init', I, S)
    bind(v, 'vips_version', I, I)
    bind(v, 'vips_operation_get_type', T)
    bind(v, 'vips_interpolate_get_type', T)
    bind(v, 'vips_operation_get_flags', I, P)
    bind(v, 'vips_operation_new', P, S)
    bind(v, 'vips_nickname_find', S, T)
    bind(v, 'vips_object_get_description', S, P)
    bind(v, 'vips_object_get_args', I, P, PTR(PTR(S)), PTR(PTR(I)), PTR(I))
    bind(v, 'vips_object_get_argument', I, P, S, PTR(P), PTR(P), PTR(P))
    bind(g, 'g_type_name', S, T)
    bind(g, 'g_type_parent', T, T)
    bind(g, 'g_type_fundamental', T, T)
    bind(g, 'g_type_test_flags', I, T, U)
    bind(g, 'g_type_class_ref', P, T)
    bind(g, 'g_type_class_unref', None, P)
    bind(g, 'g_object_unref', None, P)
    bind(g, 'g_param_spec_get_blurb', S, P)
    bind(g, 'g_param_spec_get_default_value', P, P)
    for name, typ in [('boolean', I), ('string', S), ('int', I), ('uint64', c.c_uint64),
                      ('double', c.c_double), ('enum', I), ('flags', U)]:
        bind(g, 'g_value_get_' + name, typ, P)
    if v.vips_init(str(BIN / 'vips.exe').encode()) or tuple(v.vips_version(i) for i in range(3)) != (8, 19, 0):
        raise RuntimeError('Expected libvips 8.19.0')


def types(base):
    ids = []
    callback = c.CFUNCTYPE(P, T, P)
    visit = callback(lambda t, _: ids.append(t))
    bind(v, 'vips_type_map_all', P, T, callback, P)(base, visit, None)
    return [t for t in ids if not g.g_type_test_flags(t, 16)]  # G_TYPE_FLAG_ABSTRACT


def argument(op, name, required):
    ptr, cls_out, instance_out = P(), P(), P()
    if v.vips_object_get_argument(op, name, c.byref(ptr), c.byref(cls_out), c.byref(instance_out)):
        raise ValueError(name)
    t = Param.from_address(ptr.value).value_type
    native = g.g_type_name(t).decode()
    fundamental = g.g_type_name(g.g_type_fundamental(t)).decode()
    ty = {'gint': 'int', 'guint64': 'uint64', 'gdouble': 'double', 'gboolean': 'bool',
          'gchararray': 'string', 'VipsImage': 'image', 'VipsArrayImage': 'images',
          'VipsArrayInt': 'ints', 'VipsArrayDouble': 'doubles',
          'VipsInterpolate': 'interpolate'}.get(native, native)
    val = g.g_param_spec_get_default_value(ptr)
    low = high = None
    default, choices = '', []
    if fundamental in ('GEnum', 'GFlags'):
        ty = 'enum' if fundamental == 'GEnum' else 'flags'
        cls = g.g_type_class_ref(t)
        try:
            table = (Enum if ty == 'enum' else Flags).from_address(cls)
            entries = [(e.value, e.nick.decode()) for e in table.values[:table.count]
                       if not e.name.endswith(b'_LAST')]
            choices = [nick for _, nick in entries]
            number = getattr(g, 'g_value_get_' + ty)(val)
            default = dict(entries)[number]
        finally:
            g.g_type_class_unref(cls)
    elif ty in ('int', 'uint64', 'double'):
        number = {'int': I, 'uint64': c.c_uint64, 'double': c.c_double}[ty]
        low, high = (number * 2).from_address(ptr.value + c.sizeof(Param))
        low = low if math.isfinite(low) else None
        high = high if math.isfinite(high) else None
        default = str(getattr(g, 'g_value_get_' + ty)(val))
    elif ty == 'bool':
        default = 'true' if g.g_value_get_boolean(val) else 'false'
    elif ty == 'string':
        default = (g.g_value_get_string(val) or b'').decode()
    elif ty == 'interpolate':
        choices = [v.vips_nickname_find(t).decode() for t in types(v.vips_interpolate_get_type())]
    return dict(name=name.decode(), description=(g.g_param_spec_get_blurb(ptr) or b'').decode(),
                ty=ty, required=required, default=default, min=low, max=high, choices=choices)


GROUPS = {
    '色彩管理': ('Colour', 'Icc'), '图像生成': ('Create', 'Point'),
    '几何变换': ('Resample', 'Similarity', 'Embed', 'Thumbnail'),
    '图像转换': ('Conversion',), '波段处理': ('Bandary',), '图层合成': ('Composite',),
    '算术运算': ('Binary', 'Unary', 'Nary'), '统计分析': ('Statistic', 'Correlation'),
    '卷积滤波': ('Convolution',), '边缘检测': ('Edge', 'Hough'),
    '绘图': ('Draw',), '频域处理': ('Freqfilt', 'Mask'), '形态学': ('Morphology',),
    '直方图': ('Hist',),
}

# Direct VipsOperation subclasses have no more specific parent class.
DIRECT = {
    '统计分析': {'measure', 'getpoint', 'find_trim', 'percent', 'percent_lum'},
    '图像转换': {'switch', 'case', 'maplut'},
    '色彩管理': {'colourspace', 'CMYK2XYZ', 'XYZ2CMYK'},
    '直方图': {'hist_norm', 'hist_equal', 'hist_plot', 'hist_local', 'hist_ismonotonic', 'hist_entropy'},
    '卷积滤波': {'stdif', 'sharpen', 'gaussblur'}, '边缘检测': {'canny'},
    '图像拼接': {'merge', 'mosaic', 'mosaic1', 'match', 'globalbalance', 'remosaic'},
    '矩阵运算': {'matrixinvert', 'matrixmultiply'},
}


def classify(name, parent, deprecated, args):
    if deprecated or name.endswith(('_source', '_target', '_buffer', '_mime')) or name in {
            'crop', 'system', 'sequential', 'tilecache', 'linecache', 'profile_load'}:
        return '内部操作', 'internal'
    if parent.startswith('VipsForeign'):
        if not any(a['name'] == 'filename' and a['required'] for a in args):
            return '内部操作', 'internal'
        if parent.startswith('VipsForeignLoad'):
            return '文件读取', 'load'
        if parent.startswith('VipsForeignSave'):
            return '文件保存', 'save'
    if parent == 'VipsOperation':
        for category, names in DIRECT.items():
            if name in names:
                return category, 'action'
    for category, prefixes in GROUPS.items():
        if parent.removeprefix('Vips').startswith(prefixes):
            return category, 'action'
    raise ValueError(parent)


def operation(t):
    name = v.vips_nickname_find(t)
    # The legacy type 'crop' inherits extract_area's nickname.
    if g.g_type_name(t) == b'crop':
        name = b'crop'
    op = v.vips_operation_new(name)
    if not op:
        raise ValueError(name)
    try:
        names, flags, count = PTR(S)(), PTR(I)(), I()
        if v.vips_object_get_args(op, c.byref(names), c.byref(flags), c.byref(count)):
            raise ValueError(name)
        args, outputs = [], []
        for i in range(count.value):
            f = flags[i]
            if f & ARG_DEPRECATED or not f & ARG_CONSTRUCT:
                continue
            if f & ARG_INPUT:
                args.append(argument(op, names[i], bool(f & ARG_REQUIRED)))
            if f & ARG_OUTPUT and f & ARG_REQUIRED:
                outputs.append(argument(op, names[i], True)['ty'])
        parent = g.g_type_name(g.g_type_parent(t)).decode()
        deprecated = v.vips_operation_get_flags(op) & OP_DEPRECATED
        category, kind = classify(name.decode(), parent, deprecated, args)
        return dict(name=name.decode(), description=v.vips_object_get_description(op).decode(),
                    category=category, kind=kind, args=args, outputs=outputs)
    finally:
        g.g_object_unref(op)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true', help='fail on stale catalog without writing')
    options = parser.parse_args()
    init()
    rows = sorted(map(operation, types(v.vips_operation_get_type())), key=lambda row: row['name'])
    if len(rows) != 352 or len({row['name'] for row in rows}) != len(rows):
        raise ValueError('Expected 352 distinct operations from the Windows x64 All build')
    for row in rows:
        args = row['args']
        if len({a['name'] for a in args}) != len(args):
            raise ValueError(f"Duplicate input in {row['name']}")
        for a in args:
            if a['ty'] in ('double', 'int', 'uint64'):
                value = float(a['default'])
                if (not math.isfinite(value) or (a['min'] is not None and value < a['min'])
                        or (a['max'] is not None and value > a['max'])):
                    raise ValueError(f"Invalid default for {row['name']}.{a['name']}")
    print(len(rows), 'operations', dict(Counter(row['kind'] for row in rows)))
    print('Input types', dict(Counter(a['ty'] for row in rows for a in row['args'])))
    print('Required outputs', dict(Counter(tuple(row['outputs']) for row in rows)))
    data = json.dumps(rows, ensure_ascii=False, allow_nan=False, indent=2) + '\n'
    if options.check:
        if OUTPUT.read_bytes() != data.encode('utf-8'):
            raise SystemExit('Stale catalog. Rerun without --check to regenerate.')
    else:
        OUTPUT.write_text(data, encoding='utf-8', newline='\n')


if __name__ == '__main__':
    main()
