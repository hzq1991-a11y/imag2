"""Validate production NVIDIA JPEG Hybrid on the prepared 2K/5K real photos.

Runs the public example on all 12 source copies at each size with two file
workers, then checks all decoded PNGs and libvips-encoded JPEGs using Pillow.
Evidence is create-only; the v35 prepared corpus and original photos are unchanged.
"""
import argparse
import hashlib
import json
import subprocess
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SIZES = [(2048, 1152), (5120, 2880)]
DECODE_MAE_GATE = 3.0
REENCODE_MAE_GATE = 12.0


def digest(path):
    with Path(path).open('rb') as handle:
        return hashlib.file_digest(handle, 'sha256').hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--prepared', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--workers', type=int, choices=[1, 2], default=2)
    parser.add_argument('--memory-mb', type=int, default=4096)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    prepared = args.prepared.resolve(strict=True)
    out = args.out.resolve()
    print(f'NVIDIA JPEG real photos: {exe}; {prepared}; {out}', flush=True)
    out.mkdir(parents=True, exist_ok=False)
    exe_hash = digest(exe)
    manifest_path = prepared / 'corpus.json'
    manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
    protected = manifest['sources'] + manifest.get('original_jxl_sources', []) + manifest['files']
    for item in protected:
        if digest(item['path']) != item['sha256']:
            raise ValueError(f'Prepared corpus or original changed: {item["path"]}')
    workflow = ROOT / 'examples/nvidia-jpeg.json'
    workflow_hash = digest(workflow)
    results = []
    for width, height in SIZES:
        folder = prepared / f'{width}x{height}' / 'jpeg-inputs'
        inputs = sorted(folder.glob('*.jpg'))
        if len(inputs) != 6:
            raise ValueError(f'Expected six prepared JPEG copies for {width}x{height}')
        report_path = out / f'{width}x{height}-run.json'
        exports = out / f'{width}x{height}-exports'
        print(f'Run {width}x{height}: {len(inputs)} inputs, workers={args.workers}', flush=True)
        with (out / f'{width}x{height}.stdout.txt').open('xb') as stdout, (out / f'{width}x{height}.stderr.txt').open('xb') as stderr:
            run = subprocess.run([
                str(exe), 'run', '--workflow', str(workflow), '--workers', str(args.workers),
                '--memory-mb', str(args.memory_mb), '--output', str(exports),
                '--report', str(report_path), str(folder),
            ], stdout=stdout, stderr=stderr, timeout=240, check=False)
        if run.returncode or not report_path.exists():
            raise RuntimeError(f'CLI failed with return code {run.returncode}: {width}x{height}')
        report = json.loads(report_path.read_text(encoding='utf-8'))
        jobs = report['jobs']
        if len(jobs) != 12 or report['summary']['succeeded'] != 12 or any(job['state'] != 'succeeded' for job in jobs):
            raise ValueError(f'Expected twelve successful branches for {width}x{height}')
        expected_names = {path.name for path in inputs}
        by_source = {}
        for job in jobs:
            if job['backend'] != 'nvidia-jpeg':
                raise ValueError(f'Wrong backend: {job["backend"]}')
            method = job['verification']['method']
            if 'NVIDIA JPEG Hybrid (CUDA+CPU) decode' not in method or 'oneVPL' in method:
                raise ValueError(f'Wrong Hybrid route: {method}')
            source = Path(job['source'])
            by_source.setdefault(source.name, {})[Path(job['output']).suffix.lower()] = job
            if Path(job['output']).suffix.lower() not in ['.png', '.jpg']:
                raise ValueError(f'Unexpected output type: {job["output"]}')
        if set(by_source) != expected_names:
            raise ValueError(f'Unexpected source set for {width}x{height}')
        for name, outputs in sorted(by_source.items()):
            if set(outputs) != {'.png', '.jpg'}:
                raise ValueError(f'Missing PNG or JPEG output for {name}')
            src = folder / name
            with Image.open(src) as reference:
                expected = np.asarray(reference.convert('RGB'), dtype=np.int16)
            if expected.shape != (height, width, 3):
                raise ValueError(f'Source has wrong geometry: {src}')
            records = {}
            for suffix in ['.png', '.jpg']:
                job = outputs[suffix]
                method = job['verification']['method']
                if suffix == '.png' and 'libvips software JPEG encode' in method:
                    raise ValueError(f'PNG output wrongly claims JPEG encode: {job}')
                if suffix == '.jpg' and 'libvips software JPEG encode' not in method:
                    raise ValueError(f'JPEG output does not report software encode: {job}')
                path = Path(job['output'])
                with Image.open(path) as image:
                    actual = np.asarray(image.convert('RGB'), dtype=np.int16)
                if actual.shape != expected.shape:
                    raise ValueError(f'Output geometry mismatch: {path}')
                error = np.abs(actual - expected)
                mae, maximum = float(error.mean()), int(error.max())
                limit = DECODE_MAE_GATE if suffix == '.png' else REENCODE_MAE_GATE
                if mae > limit:
                    raise ValueError(f'Gross color error {mae} > {limit}: {path}')
                records[suffix] = {'output': str(path), 'sha256': digest(path),
                                   'rgb_mae': mae, 'rgb_max': maximum,
                                   'method': method, 'execute_ms': job['timings']['execute_ms']}
            results.append({'size': [width, height], 'source_name': name,
                            'source_sha256': digest(src), 'outputs': records})
            print(f'PASS {width}x{height} {name}: PNG MAE {records[".png"]["rgb_mae"]:.6f}; JPEG MAE {records[".jpg"]["rgb_mae"]:.6f}', flush=True)
    for item in protected:
        if digest(item['path']) != item['sha256']:
            raise ValueError(f'Prepared corpus changed during acceptance: {item["path"]}')
    if digest(exe) != exe_hash or digest(workflow) != workflow_hash:
        raise ValueError('Executable or workflow changed during acceptance')
    summary = {
        'executable_sha256': exe_hash, 'workflow_sha256': workflow_hash,
        'workers': args.workers, 'memory_mb': args.memory_mb,
        'successful_branches': len(results) * 2, 'photos': len(results),
        'prepare_corpus_unmodified': True,
        'decode_rgb_mae_max': max(r['outputs']['.png']['rgb_mae'] for r in results),
        'reencode_rgb_mae_max': max(r['outputs']['.jpg']['rgb_mae'] for r in results),
        'quality_gate': 'Pillow independent RGB comparison against the prepared source JPEG decode; gross color gates only, not equal-quality codec metrics',
        'timing_scope': 'report execute_ms includes the task decode, conversion, software encode and independent verification; overlapping workers are not summed; not a throughput comparison',
        'results': results,
    }
    (out / 'results.json').write_text(json.dumps(summary, indent=2) + '\n', encoding='utf-8')
    print(f'ALL PASS: {summary["successful_branches"]} branches, {summary["photos"]} real photo copies; {out / "results.json"}', flush=True)


if __name__ == '__main__':
    main()
