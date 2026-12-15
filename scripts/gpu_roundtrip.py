"""Exercise real direct hardware encoders/decoders with the M5 acceptance corpus."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SOURCES = [ROOT / '5k_jxl/03439_sunsetofthegods_5120x2880.jxl',
           ROOT / 'out/m3-accept/synthetic-500/image-00-00.jpg']


def digest(path):
    with path.open('rb') as src:
        return hashlib.file_digest(src, 'sha256').hexdigest()


def run(exe, preset, inputs, dst, stage):
    report = dst / f'{stage}.json'
    args = [exe, 'run', '--workflow', ROOT / f'examples/{preset}.json', '--workers', '1',
            '--memory-mb', '2048', '--output', dst / stage, '--report', report, *inputs]
    child = subprocess.run(args, timeout=120, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    jobs = json.loads(report.read_text(encoding='utf-8'))['jobs']
    if child.returncode or len(jobs) != len(inputs) or any(job['state'] != 'succeeded' for job in jobs):
        raise RuntimeError([job['error'] for job in jobs])
    return jobs


def psnr(ref, image):
    with Image.open(ref) as a, Image.open(image) as b:
        if a.size != b.size:
            raise ValueError('mismatched image dimensions')
        total = 0
        for y in range(0, a.height, 128):
            box = (0, y, a.width, min(a.height, y + 128))
            delta = np.asarray(a.crop(box).convert('RGB'), dtype=np.int32) - np.asarray(b.crop(box).convert('RGB'))
            total += int(np.sum(delta * delta, dtype=np.int64))
        return 10 * math.log10(255 ** 2 * 3 * a.width * a.height / total) if total else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('out', type=Path, help='new directory')
    parser.add_argument('--exe', type=Path, default=ROOT / 'target/debug/imag2.exe')
    args = parser.parse_args()
    if 'IMAG2_FFMPEG' in os.environ:
        parser.error('unset IMAG2_FFMPEG first')
    args.out.mkdir(parents=True, exist_ok=False)
    with (args.out / 'doctor.json').open('xb') as report:
        subprocess.run([args.exe, 'doctor', '--gpu'], stdout=report, timeout=120, check=True)
    statuses = json.loads((args.out / 'doctor.json').read_text(encoding='utf-8'))
    for backend in ['nvidia-avif', 'nvidia-heic', 'intel-avif', 'intel-heic']:
        status = next(item for item in statuses if item['id'] == backend)
        if not status['available'] or status['detail'].count(': verified') != 4:
            raise RuntimeError(status)
    hashes = {src.stem: digest(src) for src in SOURCES}
    print('Preparing sRGB references', flush=True)
    refs = run(args.exe, 'srgb-png', SOURCES, args.out, 'reference')
    reference = {job['source_hash']: job['output'] for job in refs}
    rows, failures = [], []
    for vendor in ['nvidia', 'intel']:
        for codec in ['avif', 'heic']:
            for suffix in ['', '-10']:
                preset = f'{vendor}-{codec}{suffix}'
                dst = args.out / preset
                dst.mkdir()
                print(preset, flush=True)
                try:
                    encoded = run(args.exe, preset, SOURCES, dst, 'encode')
                    decoded = run(args.exe, vendor + '-decode', [job['output'] for job in encoded], dst, 'decode')
                    other = 'intel' if vendor == 'nvidia' else 'nvidia'
                    cross = run(args.exe, other + '-decode', [job['output'] for job in encoded], dst, 'cross')
                    for job in encoded:
                        back = next(d for d in decoded if d['source_hash'] == job['hash'])
                        alternate = next(d for d in cross if d['source_hash'] == job['hash'])
                        if alternate['backend'] != f'{other}-{codec}' or 'FFmpeg' in alternate['backend_version']:
                            raise ValueError('unexpected cross-decoder')
                        with Image.open(back['output']) as a, Image.open(alternate['output']) as b:
                            identical = a.size == b.size and a.convert('RGB').tobytes() == b.convert('RGB').tobytes()
                        if not identical:
                            failures.append([preset, job['source'], 'cross-decoded pixels differ'])
                        source = Path(job['source']).stem
                        for task in [job, back]:
                            if task['backend'] != f'{vendor}-{codec}' or 'FFmpeg' in task['backend_version']:
                                raise ValueError('unexpected transport')
                        if job['source_hash'] != hashes[source]:
                            raise ValueError('input changed')
                        value = psnr(reference[job['source_hash']], back['output'])
                        row = dict(preset=preset, source=source, bytes=Path(job['output']).stat().st_size,
                                   encode_ms=job['timings']['execute_ms'], decode_ms=back['timings']['execute_ms'],
                                   rgb_psnr_db=round(value, 3) if value is not None else None,
                                   cross_decoder=other, identical_rgb=identical)
                        print(row, flush=True)
                        rows.append(row)
                except (OSError, RuntimeError, ValueError, StopIteration, subprocess.TimeoutExpired) as exc:
                    print(preset, str(exc), flush=True)
                    failures.append([preset, str(exc)])
    if hashes != {src.stem: digest(src) for src in SOURCES}:
        failures.append(['inputs', 'source changed'])
    result = dict(executable_sha256=digest(args.exe), sources=hashes, rows=rows, failures=failures)
    (args.out / 'results.json').write_text(json.dumps(result, indent=2), encoding='utf-8')
    return int(bool(failures) or len(rows) != 16)


if __name__ == '__main__':
    raise SystemExit(main())
