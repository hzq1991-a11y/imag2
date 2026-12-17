"""Persist explicit NVIDIA JPEG Hybrid CLI decode/soft-encode evidence (Pillow)."""
import argparse
import hashlib
import json
import subprocess
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    with Path(path).open('rb') as handle:
        return hashlib.file_digest(handle, 'sha256').hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    exe, out = args.exe.resolve(strict=True), args.out.resolve()
    print(f'NVIDIA JPEG acceptance: {exe}; {out}', flush=True)
    out.mkdir(parents=True, exist_ok=False)
    exe_hash = digest(exe)
    y, x = np.indices((320, 512))
    reference = np.stack((x * 255 // 511, y * 255 // 319,
                          (x + y) * 255 // 830), axis=2).astype(np.uint8)
    source_png = out / 'reference.png'
    Image.fromarray(reference).save(source_png)
    source = out / 'source.jpg'
    Image.fromarray(reference).save(source, format='JPEG', quality=95, subsampling=2,
                                   progressive=False, optimize=False)
    source_hash = digest(source)
    with Image.open(source) as image:
        if image.size != (512, 320) or image.info.get('progressive'):
            raise ValueError('source is not baseline 512x320')
        software = np.asarray(image.convert('RGB'), dtype=np.int16)

    report_path = out / 'run.json'
    exports = out / 'exports'
    with (out / 'run.stdout.txt').open('xb') as stdout, (out / 'run.stderr.txt').open('xb') as stderr:
        result = subprocess.run([
            str(exe), 'run', '--workflow', str(ROOT / 'examples/nvidia-jpeg.json'),
            '--workers', '1', '--memory-mb', '512', '--output', str(exports),
            '--report', str(report_path), str(source)],
            stdout=stdout, stderr=stderr, timeout=120, check=False)
    if result.returncode or not report_path.exists():
        raise RuntimeError(f'CLI failed with return code {result.returncode}; inspect {out}')
    report = json.loads(report_path.read_text(encoding='utf-8'))
    jobs = report['jobs']
    if len(jobs) != 2 or report['summary']['succeeded'] != 2 or any(job['state'] != 'succeeded' for job in jobs):
        raise ValueError(f'expected both example outputs to succeed: {jobs}')
    by_suffix = {}
    for job in jobs:
        if job['backend'] != 'nvidia-jpeg':
            raise ValueError(f'wrong backend: {job["backend"]}')
        method = job['verification']['method']
        if 'NVIDIA JPEG Hybrid (CUDA+CPU) decode' not in method or 'oneVPL' in method:
            raise ValueError(f'wrong Hybrid route: {method}')
        path = Path(job['output'])
        by_suffix[path.suffix.lower()] = (path, job)
    if set(by_suffix) != {'.png', '.jpg'}:
        raise ValueError(f'expected PNG and JPEG outputs, got {sorted(by_suffix)}')

    png_path, png_job = by_suffix['.png']
    jpeg_path, jpeg_job = by_suffix['.jpg']
    if 'libvips software JPEG encode' in png_job['verification']['method']:
        raise ValueError('PNG decode should not claim JPEG encoding')
    if 'libvips software JPEG encode' not in jpeg_job['verification']['method']:
        raise ValueError('JPEG output must report libvips software encoding')
    with Image.open(png_path) as image:
        decoded = np.asarray(image.convert('RGB'), dtype=np.int16)
    with Image.open(jpeg_path) as image:
        reencoded = np.asarray(image.convert('RGB'), dtype=np.int16)
    if decoded.shape != software.shape or reencoded.shape != software.shape:
        raise ValueError('dimension mismatch after independent Pillow reopen')
    decode_error = np.abs(decoded - software)
    reencode_error = np.abs(reencoded - software)
    decode_mae, reencode_mae = float(decode_error.mean()), float(reencode_error.mean())
    if decode_mae > 3.0 or reencode_mae > 12.0:
        raise ValueError(f'gross color error: decode MAE={decode_mae}, reencode MAE={reencode_mae}')
    if digest(source) != source_hash or digest(exe) != exe_hash:
        raise ValueError('source or executable changed during acceptance')

    print('Check explicit GPU doctor status', flush=True)
    with (out / 'doctor.json').open('xb') as stdout, (out / 'doctor.stderr.txt').open('xb') as stderr:
        subprocess.run([str(exe), 'doctor', '--gpu'], check=True, timeout=180,
                       stdout=stdout, stderr=stderr)
    statuses = json.loads((out / 'doctor.json').read_text(encoding='utf-8'))
    status = next(item for item in statuses if item['id'] == 'nvidia-jpeg')
    if (not status['available'] or 'decode: verified' not in status['detail']
            or 'encode: unsupported' not in status['detail']):
        raise ValueError(f'NVIDIA JPEG doctor status is not as expected: {status}')
    result = {
        'executable_sha256': exe_hash, 'source_sha256': source_hash,
        'png_sha256': digest(png_path), 'jpeg_sha256': digest(jpeg_path),
        'width': 512, 'height': 320,
        'decode_rgb_mae': decode_mae, 'decode_rgb_max': int(decode_error.max()),
        'reencode_rgb_mae': reencode_mae, 'reencode_rgb_max': int(reencode_error.max()),
        'decode_execute_ms': png_job['timings']['execute_ms'],
        'reencode_execute_ms': jpeg_job['timings']['execute_ms'],
        'decode_method': png_job['verification']['method'],
        'reencode_method': jpeg_job['verification']['method'],
        'doctor': status,
        'quality_gate': 'Pillow independent RGB comparison; gross color gates only, not equal-quality codec metrics',
        'timing_scope': 'single fresh CLI process containing two example branches; exclude preflight probes; not a throughput comparison',
    }
    (out / 'results.json').write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(f'PASS: decode MAE {decode_mae:.6f}, libvips software reencode MAE {reencode_mae:.6f}', flush=True)


if __name__ == '__main__':
    main()
