"""Measure hardware AVIF/HEIC grayscale-surrogate coding for a future alpha item."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]


def make_reference(path):
    # 512x320: smooth ramp, long constant runs and sharp alpha edges.
    image = Image.new('RGB', (512, 320))
    pixels = image.load()
    for y in range(image.height):
        for x in range(image.width):
            if x < 64:
                value = 0
            elif x < 128:
                value = 255
            elif x < 384:
                value = round((x - 128) * 255 / 255)
            else:
                value = ((x // 8 + y // 8) % 2) * 255
            pixels[x, y] = (value, value, value)
    image.save(path)


def workflow(vendor, codec, depth):
    encoder = {'format': codec, 'quality': 95, 'bit_depth': depth,
               'chroma': 'cs420', 'speed': 'balanced'}
    return {'schema_version': 3, 'name': 'Alpha grayscale probe', 'nodes': [
        {'id': 'source', 'inputs': [], 'kind': {'type': 'source'}},
        {'id': 'export', 'inputs': ['source'], 'kind': {'type': 'export', 'export': {
            'encoder': encoder, 'metadata': 'strip', 'color': 'convert_srgb',
            'backend': vendor, 'naming': '{stem}_encoded.' + ('avif' if codec == 'avif' else 'heic')}}}
    ]}


def run(exe, workflow_path, source, output, report):
    args = [str(exe), 'run', '--workflow', str(workflow_path), '--workers', '1',
            '--memory-mb', '512', '--output', str(output), '--report', str(report), str(source)]
    result = subprocess.run(args, timeout=90, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if not report.exists():
        raise RuntimeError(f'CLI returned {result.returncode} without report')
    data = json.loads(report.read_text(encoding='utf-8'))
    jobs = data.get('jobs', [])
    if result.returncode or len(jobs) != 1 or jobs[0]['state'] != 'succeeded':
        raise RuntimeError({'returncode': result.returncode, 'jobs': jobs})
    return jobs[0]


def measure(reference, decoded):
    with Image.open(reference) as original, Image.open(decoded) as result:
        a = np.asarray(original.convert('RGB'), dtype=np.int16)[:, :, 0]
        b = np.asarray(result.convert('RGB'), dtype=np.int16)
        if a.shape != b.shape[:2]:
            raise ValueError(f'dimension mismatch: {a.shape} vs {b.shape}')
        # Repeated grayscale input should decode to neutral RGB. Mean RGB is
        # used only as a proxy for recovered luma, not a normative alpha oracle.
        proxy = np.rint(b.mean(axis=2)).astype(np.int16)
        delta = np.abs(a - proxy)
        return {'mean_abs_error': float(delta.mean()),
                'max_abs_error': int(delta.max()),
                'exact_percent': float(np.mean(delta == 0) * 100),
                'p95_abs_error': float(np.percentile(delta, 95)),
                'neutral_rgb_max_spread': int((b.max(axis=2) - b.min(axis=2)).max())}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, default=ROOT / 'target/debug/imag2.exe')
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--vendors', nargs='+', choices=['nvidia', 'intel'], default=['nvidia', 'intel'])
    parser.add_argument('--codecs', nargs='+', choices=['avif', 'heic'], default=['avif', 'heic'])
    parser.add_argument('--depths', nargs='+', type=int, choices=[8, 10], default=[8, 10])
    args = parser.parse_args()
    if 'IMAG2_FFMPEG' in os.environ:
        parser.error('unset IMAG2_FFMPEG: this experiment requires the native SDK path')
    args.exe = args.exe.resolve(strict=True)
    args.out = args.out.resolve()
    print(f'CLI: {args.exe}; outputs: {args.out}', flush=True)
    args.out.mkdir(parents=True, exist_ok=False)
    source = args.out / 'alpha-grayscale-proxy.png'
    make_reference(source)
    source_hash = hashlib.sha256(source.read_bytes()).hexdigest()
    rows, failures = [], []
    for vendor in args.vendors:
        for codec in args.codecs:
            for depth in args.depths:
                case = f'{vendor}-{codec}-{depth}'
                print(f'probing {case}', flush=True)
                work = args.out / case
                work.mkdir()
                preset = work / 'workflow.json'
                preset.write_text(json.dumps(workflow(vendor, codec, depth), indent=2), encoding='utf-8')
                try:
                    encoded = run(args.exe, preset, source, work / 'encoded', work / 'encode.json')
                    decode_workflow = ROOT / f'examples/{vendor}-decode.json'
                    decoded = run(args.exe, decode_workflow, Path(encoded['output']),
                                  work / 'decoded', work / 'decode.json')
                    for job in (encoded, decoded):
                        if job['backend'] != f'{vendor}-{codec}' or 'FFmpeg' in job['backend_version']:
                            raise RuntimeError('unexpected backend or transport')
                    metrics = measure(source, decoded['output'])
                    row = {'case': case, 'output_bytes': Path(encoded['output']).stat().st_size,
                           'encode_ms': encoded['timings']['execute_ms'],
                           'decode_ms': decoded['timings']['execute_ms'], **metrics}
                    rows.append(row)
                    print(json.dumps(row), flush=True)
                except (OSError, RuntimeError, ValueError, subprocess.TimeoutExpired) as exc:
                    failures.append({'case': case, 'error': str(exc)})
                    print(f'failed {case}: {exc}', flush=True)
    if source_hash != hashlib.sha256(source.read_bytes()).hexdigest():
        failures.append({'case': 'source', 'error': 'source changed'})
    with (args.out / 'results.json').open('x', encoding='utf-8') as report:
        json.dump({'purpose': 'grayscale RGB surrogate experiment; not native monochrome alpha proof',
                   'executable_sha256': hashlib.sha256(args.exe.read_bytes()).hexdigest(),
                   'source_sha256': source_hash,
                   'rows': rows, 'failures': failures}, report, indent=2)
    return int(bool(failures) or len(rows) != len(args.vendors) * len(args.codecs) * len(args.depths))


if __name__ == '__main__':
    raise SystemExit(main())
