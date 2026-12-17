"""Compare JPEG production batches: baseline/current NVIDIA, Intel and Auto.

Create-only evidence; prepared real photos are hashed before and after. Whole
process wall time and per-job execute time remain separate. All outputs are
reopened by Pillow; this is a gross color gate, not an equal-quality benchmark.
"""
import argparse
import hashlib
import json
import statistics
import subprocess
import time
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    with Path(path).open('rb') as handle:
        return hashlib.file_digest(handle, 'sha256').hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', type=Path, required=True)
    parser.add_argument('--baseline-intel', type=Path,
                        help='optional prior Intel executable for same-corpus Intel pool comparison')
    parser.add_argument('--allow-intel-byte-change', action='store_true',
                        help='accept different baseline/current Intel output bytes (for an intentional pixel-pipeline change); each build must still be byte-stable between batches')
    parser.add_argument('--current', type=Path, required=True)
    parser.add_argument('--prepared', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--vips', type=Path, default=ROOT / 'third_party/libvips-all-8.19.0/vips-dev-8.19/bin/libvips-42.dll')
    parser.add_argument('--rounds', type=int, choices=range(1, 6), default=3)
    args = parser.parse_args()
    baseline = args.baseline.resolve(strict=True)
    current = args.current.resolve(strict=True)
    baseline_intel = args.baseline_intel.resolve(strict=True) if args.baseline_intel else None
    prepared = args.prepared.resolve(strict=True)
    vips = args.vips.resolve(strict=True)
    out = args.out.resolve()
    print(f'JPEG production comparison: {out}', flush=True)
    out.mkdir(parents=True, exist_ok=False)
    manifest = json.loads((prepared / 'corpus.json').read_text(encoding='utf-8'))
    protected = manifest['sources'] + manifest.get('original_jxl_sources', []) + manifest['files']
    for item in protected:
        if digest(item['path']) != item['sha256']:
            raise ValueError(f'Corpus changed: {item["path"]}')
    executable_hashes = {str(path): digest(path) for path in [baseline, baseline_intel, current] if path is not None}
    routes = {'baseline_nvidia': (baseline, 'nvidia', 'nvidia-jpeg'),
              'nvidia': (current, 'nvidia', 'nvidia-jpeg'),
              'intel': (current, 'intel', 'intel-jpeg'),
              'auto': (current, 'auto', 'vips')}
    if baseline_intel:
        routes = {'baseline_nvidia': routes['baseline_nvidia'],
                  'baseline_intel': (baseline_intel, 'intel', 'intel-jpeg'),
                  'nvidia': routes['nvidia'], 'intel': routes['intel'], 'auto': routes['auto']}
    graphs = {}
    for suffix, encoder in [('png', {'format': 'png', 'compression': 'fast'}),
                            ('jpg', {'format': 'jpeg', 'quality': 88, 'background': [255, 255, 255]})]:
        for route, (_, backend, _) in routes.items():
            path = out / f'{route}-{suffix}.json'
            path.write_text(json.dumps({'schema_version': 4, 'name': 'JPEG production comparison',
                'nodes': [{'id': 'source', 'inputs': [], 'kind': {'type': 'source'}},
                          {'id': 'out', 'inputs': ['source'], 'kind': {'type': 'export', 'export': {
                              'encoder': encoder, 'metadata': 'strip', 'color': 'unmanaged',
                              'backend': backend, 'naming': '{stem}.{ext}'}}}]}, indent=2) + '\n', encoding='utf-8')
            graphs[(route, suffix)] = path
    results = []
    successful = 0
    for size in ['2048x1152', '5120x2880']:
        source = prepared / size / 'jpeg-inputs'
        inputs = sorted(source.glob('*.jpg'))
        if len(inputs) != 6:
            raise ValueError('Expected six JPEG copies per size')
        references = {}
        for path in inputs:
            with Image.open(path) as image:
                references[path.name] = np.asarray(image.convert('RGB'), dtype=np.int16)
        for suffix in ['png', 'jpg']:
            for workers in [1, 2]:
                runs = {route: [] for route in routes}
                stable_hashes = {}
                for round_index in range(args.rounds):
                    order = list(routes)
                    order = order[round_index % len(order):] + order[:round_index % len(order)]
                    for route in order:
                        exe, _, expected_backend = routes[route]
                        tag = f'{size}-{suffix}-w{workers}-r{round_index}-{route}'
                        print(f'Run {tag}', flush=True)
                        report_path = out / f'{tag}-report.json'
                        exports = out / tag
                        start = time.perf_counter()
                        with (out / f'{tag}.stdout.txt').open('xb') as stdout, (out / f'{tag}.stderr.txt').open('xb') as stderr:
                            run = subprocess.run([str(exe), '--vips-library', str(vips), 'run', '--workflow', str(graphs[(route, suffix)]),
                                str(source), '--output', str(exports), '--workers', str(workers),
                                '--backend-threads', '2', '--memory-mb', '4096', '--report', str(report_path)],
                                stdout=stdout, stderr=stderr, timeout=240, check=False)
                        wall_ms = (time.perf_counter() - start) * 1000
                        if run.returncode:
                            raise RuntimeError(f'{tag} failed: exit {run.returncode}')
                        report = json.loads(report_path.read_text(encoding='utf-8'))
                        jobs = report['jobs']
                        if len(jobs) != 6 or report['summary']['succeeded'] != 6:
                            raise ValueError(f'{tag}: incomplete batch')
                        hashes = {}
                        quality = []
                        for job in jobs:
                            if job['state'] != 'succeeded' or job['backend'] != expected_backend:
                                raise ValueError(f'{tag}: unexpected route {job["backend"]}')
                            method = job['verification']['method']
                            if route.endswith('nvidia') or route == 'nvidia':
                                if 'NVIDIA JPEG Hybrid (CUDA+CPU) decode' not in method:
                                    raise ValueError('Hybrid decode not reported')
                                if suffix == 'jpg' and 'libvips software JPEG encode' not in method:
                                    raise ValueError('Software JPEG encode not reported')
                            output = Path(job['output'])
                            hashes[output.name] = digest(output)
                            with Image.open(output) as image:
                                actual = np.asarray(image.convert('RGB'), dtype=np.int16)
                            expected = references[Path(job['source']).name]
                            if actual.shape != expected.shape:
                                raise ValueError('Output dimensions changed')
                            error = np.abs(actual - expected)
                            mae = float(error.mean())
                            if mae > (3 if suffix == 'png' else 12):
                                raise ValueError(f'Gross color error: {mae}')
                            quality.append({'rgb_mae': mae, 'rgb_max': int(error.max())})
                        if route in stable_hashes and stable_hashes[route] != hashes:
                            raise ValueError(f'{route}: bytes changed between batches')
                        stable_hashes[route] = hashes
                        times = [job['timings']['execute_us'] / 1000 for job in jobs]
                        runs[route].append({'wall_ms': wall_ms, 'execute_ms': times,
                            'report': str(report_path), 'quality': quality, 'output_hashes': hashes})
                        successful += 6
                if stable_hashes['baseline_nvidia'] != stable_hashes['nvidia']:
                    raise ValueError('NVIDIA output bytes changed after context reuse')
                if (baseline_intel and not args.allow_intel_byte_change
                        and stable_hashes['baseline_intel'] != stable_hashes['intel']):
                    raise ValueError('Intel output bytes changed; pass --allow-intel-byte-change only for an intentional pipeline change')
                summary = {route: {'wall_median_ms': statistics.median(r['wall_ms'] for r in values),
                    'execute_median_ms': statistics.median(t for r in values for t in r['execute_ms'])}
                    for route, values in runs.items()}
                results.append({'size': size, 'output': suffix, 'workers': workers, 'runs': runs, 'summary': summary})
                print(f'PASS {size} {suffix} w{workers}: wall {summary}', flush=True)
    for item in protected:
        if digest(item['path']) != item['sha256']:
            raise ValueError('Corpus changed during benchmark')
    if any(digest(Path(path)) != value for path, value in executable_hashes.items()):
        raise ValueError('Executable changed during benchmark')
    report = {'build_profile': 'release', 'rounds': args.rounds, 'backend_threads': 2,
        'memory_mb': 4096, 'vips_library': str(vips), 'executable_sha256': executable_hashes,
        'successful_jobs': successful, 'nvidia_baseline_current_byte_equal': True,
        **({'intel_baseline_current_byte_equal':
            stable_hashes['baseline_intel'] == stable_hashes['intel']} if baseline_intel else {}),
        **({'intel_byte_change_allowed': True} if args.allow_intel_byte_change else {}),
        'corpus_unmodified': True,
        'timing_scope': 'wall includes CLI startup, preflight, execution, independent verification, commit and exit; execute_us is per-job, overlapping workers must not be summed',
        'quality_scope': 'Pillow full RGB gross color gate, source JPEG software decode reference; not equal-quality comparison',
        'results': results}
    (out / 'results.json').write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
    print(f'ALL PASS: {successful} jobs; {out / "results.json"}', flush=True)


if __name__ == '__main__':
    main()
