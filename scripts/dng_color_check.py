"""Check the post-LibRaw display transform on local, trusted DNG samples.

From imag2: python -B scripts/dng_color_check.py --exe out/v25-portable/imag2.exe
Needs Python 3.11+, NumPy, Pillow and tifffile (local out/m4-tools supported).
Uses the same LibRaw engine on both paths. This cannot establish scene accuracy.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'out/m4-tools'))
import tifffile

SOURCES = {
    'vivo': 'IMG_20250412_122548.dng',
    'sigma': 'out/m4/camera/sigma-sd-quattro.dng',
    'canon': 'out/m4-ljpeg/camera/5G4A9395-compressed-lossy.DNG',
    'iphone': 'out/m4-ljpeg/camera/IMG_1361.DNG',
}


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def rgb_xyz(primaries):
    # Derive linear RGB -> XYZ from primary xy chromaticities and D65 white.
    x, y = np.array(primaries).T
    basis = np.array([x / y, np.ones(3), (1 - x - y) / y])
    white = np.array([0.3127, 0.3290, 1 - 0.3127 - 0.3290]) / 0.3290
    return basis * np.linalg.solve(basis, white)


REC2020 = rgb_xyz([(0.708, 0.292), (0.170, 0.797), (0.131, 0.046)])
SRGB = rgb_xyz([(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)])
MATRIX = np.linalg.solve(SRGB, REC2020)


def workflow(srgb):
    actions = [('dcrawload', {'bitdepth': '16', 'half-size': 'false', 'auto-brightness': 'true'})]
    if srgb:
        actions += [('CICP2scRGB', {}), ('scRGB2sRGB', {'depth': '16'})]
    nodes = [{'id': 'source', 'inputs': [], 'kind': {'type': 'source'}}]
    for name, args in actions:
        nodes.append({'id': name, 'inputs': [nodes[-1]['id']], 'kind': {'type': 'operation',
                      'operation': {'type': 'vips', 'name': name, 'args': args}}})
    nodes.append({'id': 'tiff', 'inputs': [nodes[-1]['id']], 'kind': {'type': 'export', 'export': {
        'encoder': {'format': 'vips', 'name': 'tiffsave', 'args': {'compression': 'none'}},
        'metadata': 'strip', 'color': 'unmanaged', 'backend': 'auto', 'naming': '{stem}_{branch}.{ext}'}}})
    return {'schema_version': 3, 'name': 'sRGB16' if srgb else 'linear16', 'nodes': nodes}


def export(exe, env, folder, flow, source, sha):
    folder.mkdir()
    report = folder / 'report.json'
    with (folder / 'cli.log').open('wb') as log:
        result = subprocess.run([exe, 'run', '--workflow', flow, '--output', folder, '--report', report,
                                 source], cwd=exe.parent, env=env, stdout=log, stderr=log, timeout=120)
    job, = json.loads(report.read_text(encoding='utf-8'))['jobs']
    if result.returncode == 1 and job['state'] == 'failed':
        return {'export_error': job['error']}
    if result.returncode or job['state'] != 'succeeded' or job['source_hash'] != sha:
        raise RuntimeError(f'Unexpected result in {report}')
    path = Path(job['output'])
    if digest(path) != job['hash']:
        raise ValueError(f'Output digest mismatch in {report}')
    return {'file': str(path), 'sha256': job['hash'], 'backend_version': job['backend_version']}


def read16(entry):
    with tifffile.TiffFile(entry['file']) as tiff:
        page, = tiff.pages
        array = page.asarray()
        if array.ndim != 3 or array.shape[-1] != 3 or array.dtype != np.uint16 or page.photometric != 2:
            raise ValueError(f'Expected RGB16 TIFF, got {array.dtype} {array.shape}')
        entry['has_icc'] = 34675 in page.tags
        entry['shape'] = list(array.shape)
        counts = np.bincount(array.ravel(), minlength=65536)
        entry['distinct_codes'] = int(np.count_nonzero(counts))
        entry['non_replicated_8bit_samples'] = int(array.size - counts[::257].sum())
        return array


def check_colors(row):
    linear = read16(row['linear16'])
    srgb16 = read16(row['srgb16'])
    with Image.open(row['auto8']['file']) as png:
        if png.format != 'PNG' or png.mode != 'RGB' or not png.info.get('icc_profile'):
            raise ValueError('Automatic output must be RGB PNG with an ICC profile')
        srgb8 = np.asarray(png)
        row['auto8']['shape'] = list(srgb8.shape)
        row['auto8']['icc_sha256'] = hashlib.sha256(png.info['icc_profile']).hexdigest()
    if linear.shape != srgb8.shape or linear.shape != srgb16.shape:
        raise ValueError('Explicit and automatic frame geometry mismatch')
    outputs = [(srgb8, 255, 'auto8'), (srgb16, 65535, 'srgb16')]
    hist = {name: np.zeros(scale + 1, dtype=np.int64) for _, scale, name in outputs}
    clipped = 0
    for first in range(0, len(linear), 64):
        rows = slice(first, first + 64)
        rgb = (linear[rows].astype(np.float64) / 65535.0) @ MATRIX.T
        clipped += int(np.count_nonzero((rgb < 0) | (rgb > 1)))
        rgb = rgb.clip(0, 1)
        display = np.where(rgb <= .0031308, 12.92 * rgb, 1.055 * rgb ** (1 / 2.4) - .055)
        for actual, scale, name in outputs:
            error = np.abs(np.rint(display * scale).astype(np.int32) - actual[rows])
            hist[name] += np.bincount(error.ravel(), minlength=scale + 1)
    row['samples'] = linear.size
    row['clipped_samples'] = clipped
    for _, scale, name in outputs:
        counts = hist[name]
        row[name]['error'] = {
            'mae': float(np.dot(counts, np.arange(scale + 1)) / linear.size),
            'max': int(np.flatnonzero(counts)[-1]),
            'p99': int(np.searchsorted(np.cumsum(counts), 0.99 * linear.size)),
            'exact': int(counts[0]), 'above_1': int(counts[2:].sum()),
        }
    return (all(row[k]['error']['max'] <= 1 for k in ('auto8', 'srgb16'))
            and all(row[k]['distinct_codes'] > 256 and row[k]['non_replicated_8bit_samples'] > 0
                    for k in ('linear16', 'srgb16')))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, default=ROOT / 'out/v23-portable/imag2.exe')
    parser.add_argument('--srgb16', type=Path, help='Use an existing explicit sRGB16 TIFF workflow')
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    work = Path(tempfile.mkdtemp(dir=ROOT / 'out', prefix='v25-color-'))
    print(f'Checking {exe} in {work}', flush=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith('IMAG2_')}
    env['PATH'] = str(Path(env['SYSTEMROOT']) / 'System32')
    for name in ('APPDATA', 'LOCALAPPDATA'):
        (work / name).mkdir()
        env[name] = str(work / name)
    flows = {'auto8': exe.parent / 'examples/srgb-png.json'}
    packaged = exe.parent / 'examples/dng-srgb16-tiff.json'
    for kind in ('linear16', 'srgb16'):
        if kind == 'srgb16' and (args.srgb16 or packaged.is_file()):
            flows[kind] = (args.srgb16 or packaged).resolve(strict=True)
            continue
        flows[kind] = work / f'{kind}.json'
        flows[kind].write_text(json.dumps(workflow(kind == 'srgb16'), indent=2), encoding='utf-8')
    summary = {'exe': str(exe), 'sha256': digest(exe), 'script_sha256': digest(Path(__file__)),
               'numpy': np.__version__, 'tifffile': tifffile.__version__, 'matrix': MATRIX.tolist(),
               'scope': 'Same LibRaw development, independent RGB matrix and sRGB transfer only.',
               'workflows': {k: {'file': str(p), 'sha256': digest(p)} for k, p in flows.items()},
               'results': {}, 'complete': False, 'ok': False}
    try:
        for camera, relative in SOURCES.items():
            source = ROOT / relative
            sha = digest(source)
            row = summary['results'][camera] = {'source': relative, 'sha256': sha, 'ok': False}
            try:
                for kind, flow in flows.items():
                    row[kind] = export(exe, env, work / f'{camera}-{kind}', flow, source, sha)
                    print(camera, kind, row[kind].get('export_error', 'ok'), flush=True)
                if all('file' in row[kind] for kind in flows):
                    row['ok'] = check_colors(row)
                    print(camera, 'errors', row['auto8']['error'], row['srgb16']['error'], flush=True)
            finally:
                row['source_unchanged'] = digest(source) == sha
                if not row['source_unchanged']:
                    raise ValueError(f'Source changed for {camera}')
        summary['complete'] = True
        summary['ok'] = all(item['ok'] for item in summary['results'].values())
    finally:
        (work / 'summary.json').write_text(json.dumps(summary, indent=2), encoding='utf-8')
    if not summary['ok']:
        raise SystemExit(f'Failed export, precision or color check in {work}')


if __name__ == '__main__':
    main()
