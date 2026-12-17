"""Compare v33/current Intel JPEG batches using release executables and fresh evidence."""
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
    return hashlib.sha256(path.read_bytes()).hexdigest()


def workflow(path, encoder, backend):
    path.write_text(json.dumps({
        'schema_version': 4, 'name': 'Intel JPEG session comparison',
        'nodes': [
            {'id': 'source', 'inputs': [], 'kind': {'type': 'source'}},
            {'id': 'output', 'inputs': ['source'], 'kind': {'type': 'export', 'export': {
                'encoder': encoder, 'metadata': 'strip', 'color': 'unmanaged',
                'backend': backend, 'naming': '{stem}.{ext}'}}}
        ]}, indent=2) + '\n', encoding='utf-8')


def batch(exe, graph, source, output, prefix, vips):
    report = prefix.with_suffix('.json')
    print(f'Batch: {exe.name}, {source.name}, {output.name}', flush=True)
    started = time.perf_counter()
    with prefix.with_suffix('.stdout.txt').open('xb') as stdout, prefix.with_suffix('.stderr.txt').open('xb') as stderr:
        subprocess.run([str(exe), '--vips-library', str(vips), 'run', '--workflow', str(graph), str(source),
                        '--output', str(output), '--workers', '1', '--backend-threads', '2',
                        '--memory-mb', '2048', '--report', str(report)],
                       stdout=stdout, stderr=stderr, timeout=120, check=True)
    elapsed = (time.perf_counter() - started) * 1000
    data = json.loads(report.read_text(encoding='utf-8'))
    jobs = data['jobs']
    if data['summary']['failed'] or data['summary']['succeeded'] != len(jobs):
        raise ValueError('batch failed')
    if graph.stem.startswith('intel'):
        if any(job['backend'] != 'intel-jpeg' or 'oneVPL HW JPEG' not in job['verification']['method'] for job in jobs):
            raise ValueError('wrong hardware route')
    times = [job['timings']['execute_us'] / 1000 for job in jobs]
    return {'wall_ms': elapsed, 'first_execute_ms': times[0], 'warm_execute_ms': times[1:],
            'output_hashes': {Path(job['output']).name: digest(Path(job['output'])) for job in jobs}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', type=Path, required=True)
    parser.add_argument('--current', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--vips', type=Path, default=ROOT / 'third_party/libvips-all-8.19.0/vips-dev-8.19/bin/libvips-42.dll')
    args = parser.parse_args()
    executables = {'baseline': args.baseline.resolve(strict=True), 'current': args.current.resolve(strict=True)}
    vips = args.vips.resolve(strict=True)
    out = args.out.resolve()
    print(f'JPEG release session benchmark: {out}', flush=True)
    out.mkdir(parents=True, exist_ok=False)
    graphs = {}
    for name, backend, encoder in [
        ('intel-encode', 'intel', {'format': 'jpeg', 'quality': 88, 'background': [255, 255, 255]}),
        ('intel-decode', 'intel', {'format': 'png', 'compression': 'fast'}),
        ('auto-encode', 'auto', {'format': 'jpeg', 'quality': 88, 'background': [255, 255, 255]}),
        ('auto-decode', 'auto', {'format': 'png', 'compression': 'fast'}),
    ]:
        graphs[name] = out / f'{name}.json'
        workflow(graphs[name], encoder, backend)
    all_results = []
    for width, height in [(512, 320), (2048, 1152)]:
        group = out / f'{width}x{height}'
        group.mkdir()
        pngs, jpegs = group / 'png-inputs', group / 'jpeg-inputs'
        pngs.mkdir()
        jpegs.mkdir()
        y, x = np.indices((height, width))
        reference = np.stack((x * 255 // (width - 1), y * 255 // (height - 1),
                              (x + y) * 255 // (width + height - 2)), axis=2).astype(np.uint8)
        image = Image.fromarray(reference)
        for index in range(7):
            image.save(pngs / f'{index:02}.png')
            image.save(jpegs / f'{index:02}.jpg', quality=88, subsampling=2, progressive=False)
        original = {str(p): digest(p) for folder in (pngs, jpegs) for p in sorted(folder.iterdir())}
        for direction, source in [('encode', pngs), ('decode', jpegs)]:
            runs = {'baseline': [], 'current': [], 'auto': []}
            for round_index in range(3):
                order = ['baseline', 'current'] if round_index % 2 == 0 else ['current', 'baseline']
                for version in order + ['auto']:
                    exe = executables['current' if version == 'auto' else version]
                    graph = graphs[f'{"auto" if version == "auto" else "intel"}-{direction}']
                    name = f'{direction}-{round_index}-{version}'
                    runs[version].append(batch(exe, graph, source, group / name, group / f'{name}-report', vips))
            for old, new in zip(runs['baseline'], runs['current']):
                if old['output_hashes'] != new['output_hashes']:
                    raise ValueError('Intel JPEG output bytes changed after session reuse')
            if any(digest(Path(p)) != value for p, value in original.items()):
                raise ValueError('source input changed')
            medians = {version: statistics.median([t for run in values for t in run['warm_execute_ms']]) for version, values in runs.items()}
            result = {'size': [width, height], 'direction': direction, 'runs': runs,
                      'warm_execute_median_ms': medians,
                      'baseline_over_current': medians['baseline'] / max(medians['current'], 0.001)}
            all_results.append(result)
            print(f'PASS {width}x{height} {direction}: old/new/CPU {medians}; ratio {result["baseline_over_current"]:.2f}', flush=True)
    result = {'build_profile': 'release', 'executables': {name: {'path': str(path), 'sha256': digest(path)} for name, path in executables.items()},
              'workers': 1, 'backend_threads': 2, 'memory_mb': 2048, 'vips_library': str(vips),
              'timing_scope': 'full execute including pixel conversion, encoding and independent readback; first item excluded from warm median; wall includes process startup, preflight, execution, commit and exit',
              'corpus': 'synthetic RGB gradient; 7 identical files per batch, 3 fresh processes per version/direction/size; versions alternate; CPU Auto is a separate software path',
              'output_contract': 'baseline/current Intel output SHA256 identical for every job; sources unchanged',
              'results': all_results}
    (out / 'results.json').write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
