"""Benchmark NVIDIA AVIF <-> HEIC geometry on the gpu_roundtrip.py corpus."""
import argparse
import json
import math
import os
from pathlib import Path
from statistics import median
import subprocess
import sys

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from gpu_roundtrip import ROOT, digest


CODECS = {'avif': 'AV1', 'heic': 'HEVC'}
SIZES = {(5120, 2880): '5k', (6000, 4000): '24mp'}


def workflow(preset, size, folder):
    data = json.loads((ROOT / f'examples/{preset}.json').read_text(encoding='utf-8'))
    width, height = size
    # Asymmetric margins, even 4:2:0 offsets, and whole 8x8 SSIM windows.
    ops = [dict(type='crop', x=18, y=10, width=width - 32, height=height - 24),
           dict(type='rotate', degrees=90), dict(type='flip', axis='vertical')]
    nodes = data['nodes']
    export = nodes.pop()
    for op in ops:
        nodes.append(dict(id=op['type'], inputs=[nodes[-1]['id']],
                          kind=dict(type='operation', operation=op)))
    export['inputs'] = [nodes[-1]['id']]
    nodes.append(export)
    path = folder / 'workflow.json'
    path.write_text(json.dumps(data, indent=2), encoding='utf-8')
    return path, ops


def run(exe, plan, source, sha, folder, stage):
    report = folder / f'{stage}.json'
    subprocess.run([exe, 'run', '--workflow', plan, '--workers', '1', '--backend-threads', '2',
                    '--memory-mb', '2048', '--output', folder / stage, '--report', report, source],
                    timeout=120, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    job, = json.loads(report.read_text(encoding='utf-8'))['jobs']
    if job['source_hash'] != sha or digest(source) != sha:
        raise ValueError(f'source changed: {source}')
    if job['state'] != 'succeeded' or digest(Path(job['output'])) != job['hash']:
        raise ValueError(f'invalid output in {report}')
    return job


def verify(job, codec, size, markers, vendor='nvidia'):
    check = job['verification']
    if (job['state'] != 'succeeded' or job['backend'] != f'{vendor}-{codec}'
            or 'FFmpeg' in job['backend_version'] or (check['width'], check['height']) != size
            or not all(marker in check['method'] for marker in markers)):
        raise ValueError(f'unexpected backend, dimensions or route: {job}')


def quality(reference, output, crop):
    """Full RGB8 PSNR and mean channel SSIM, non-overlapping uniform 8x8 windows."""
    x, y, w, h = (crop[k] for k in ('x', 'y', 'width', 'height'))
    with Image.open(reference) as src, Image.open(output) as actual:
        # Clockwise 90 degrees then vertical flip = reflection across the anti-diagonal.
        expected = src.crop((x, y, x + w, y + h)).transpose(Image.Transpose.TRANSVERSE)
        if actual.size != (h, w) or expected.size != actual.size or w % 8 or h % 8:
            raise ValueError('mismatched geometry or incomplete SSIM blocks')
        c1, c2 = (0.01 * 255) ** 2, (0.03 * 255) ** 2
        squared_error, ssim = 0, 0.0
        for top in range(0, w, 128):
            box = (0, top, h, min(w, top + 128))
            a, b = (np.asarray(im.crop(box).convert('RGB'), dtype=np.float64)
                    .reshape(-1, 8, h // 8, 8, 3) for im in (expected, actual))
            squared_error += np.square(a - b).sum()
            # Population moments for each spatial block and channel.
            axes = (1, 3)
            ma, mb = a.mean(axis=axes), b.mean(axis=axes)
            var = (a*a + b*b).mean(axis=axes) - ma*ma - mb*mb
            cov = (a*b).mean(axis=axes) - ma*mb
            luminance = (2*ma*mb + c1) / (ma*ma + mb*mb + c1)
            ssim += (luminance * (2*cov + c2) / (var + c2)).sum()
        samples = w * h * 3
        psnr = 10 * math.log10(255**2 * samples / squared_error) if squared_error else None
        return round(psnr, 3) if psnr is not None else None, round(float(ssim * 64 / samples), 6)


def measure(args, src, ref, size, codec, target, depth, preset):
    sha = digest(src)
    reference = Path(ref['output'])
    if ref['source_hash'] != sha or digest(reference) != ref['hash']:
        raise ValueError(f'corpus hashes differ for {src}')
    vendor = args.vendor
    device = {'nvidia': 'CUDA', 'intel': 'VPP geometry'}[vendor]
    decoder = {'nvidia': 'NVDEC SDK', 'intel': 'oneVPL HW decode'}[vendor]
    encoder = {'nvidia': 'NVENC SDK', 'intel': 'oneVPL HW encode'}[vendor]
    closed = 'full decode'
    verify(ref, codec, size, [f'{decoder} {CODECS[codec]} {depth}-bit to RGB8'], vendor)
    folder = args.out / preset / SIZES[size]
    folder.mkdir(parents=True)
    plan, ops = workflow(preset, size, folder)
    output_size = (ops[0]['height'], ops[0]['width'])
    markers = [f'{decoder} {CODECS[codec]}', f'{encoder} {CODECS[target]}',
               f'single {target.upper()} {depth}-bit 4:2:0', 'independent', closed]
    plane = 'NV12' if depth == 8 else 'P010'
    markers.extend(['from RGB8'] if args.baseline else [f'direct {plane}', device])
    print(f'{src.name} -> {preset}', flush=True)
    trials = []
    for i in range(args.rounds):
        job = run(args.exe, plan, src, sha, folder, f'trial-{i}')
        verify(job, target, output_size, markers, vendor)
        trials.append(job)
    first = trials[0]
    encoded = Path(first['output'])
    back = run(args.exe, ROOT / f'examples/{vendor}-decode.json', encoded, first['hash'], folder, 'decode')
    verify(back, target, output_size, [f'{decoder} {CODECS[target]} {depth}-bit to RGB8'], vendor)
    psnr, ssim = quality(reference, back['output'], ops[0])
    # Regression thresholds for these two fixed Q88 fixtures only.
    if (psnr is not None and psnr < 40) or ssim < 0.97:
        raise ValueError(f'geometry quality check failed for {preset} {size}: {psnr} dB / {ssim}')
    if digest(src) != sha or digest(reference) != ref['hash']:
        raise ValueError(f'source or reference changed: {src}')
    times = [j['timings']['execute_ms'] for j in trials]
    print(f'{times} ms, RGB PSNR {psnr} dB, SSIM {ssim}', flush=True)
    return dict(preset=preset, source=src.name, sha256=sha, reference_sha256=ref['hash'],
                input_size=size, output_size=output_size, operations=ops, bit_depth=depth,
                execute_ms=times, median_ms=median(times), decode_ms=back['timings']['execute_ms'],
                bytes=encoded.stat().st_size, output_sha256=first['hash'], rgb_psnr_db=psnr,
                rgb_ssim=ssim, backend_version=first['backend_version'],
                method=first['verification']['method'], decode_method=back['verification']['method'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('out', type=Path, help='new directory')
    parser.add_argument('--corpus', type=Path, default=ROOT / 'out/m5-direct-final')
    parser.add_argument('--exe', type=Path, default=ROOT / 'target/debug/imag2.exe')
    parser.add_argument('--baseline', action='store_true', help='expect v5 RGB8 instead of CUDA geometry')
    parser.add_argument('--vendor', choices=['nvidia', 'intel'], default='nvidia')
    parser.add_argument('--rounds', type=int, default=3, help='time N transcodes, re-decode the first')
    args = parser.parse_args()
    if 'IMAG2_FFMPEG' in os.environ or args.rounds < 1:
        parser.error('unset IMAG2_FFMPEG and use at least one round')
    exe_hash = digest(args.exe)
    args.out.mkdir(parents=True, exist_ok=False)
    rows = []
    for codec, target in [('avif', 'heic'), ('heic', 'avif')]:
        for depth, suffix in [(8, ''), (10, '-10')]:
            root = args.corpus / f'{args.vendor}-{codec}{suffix}'
            jobs = json.loads((root / 'decode.json').read_text(encoding='utf-8'))['jobs']
            refs = {(j['verification']['width'], j['verification']['height']): j for j in jobs}
            if len(jobs) != 2 or refs.keys() != SIZES.keys():
                raise ValueError(f'expected the 5K and 24MP references in {root}')
            for size in SIZES:
                ref = refs[size]
                src = root / 'encode' / Path(ref['source']).name
                rows.append(measure(args, src, ref, size, codec, target, depth, f'{args.vendor}-{target}{suffix}'))
    if digest(args.exe) != exe_hash:
        raise ValueError('executable changed during benchmark')
    result = dict(executable_sha256=exe_hash, vendor=args.vendor, baseline=args.baseline,
                  rounds=args.rounds,
                  quality='first trial, NVDEC RGB8, SSIM 8x8 non-overlapping population moments', rows=rows)
    (args.out / 'results.json').write_text(json.dumps(result, indent=2, allow_nan=False), encoding='utf-8')


if __name__ == '__main__':
    main()
