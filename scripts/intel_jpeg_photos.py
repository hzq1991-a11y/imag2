"""Compare Intel JPEG release builds on real photos, one/two workers and CPU Auto.

Prepare once with --prepare-only, then pass that directory as --prepared to a
fresh --out directory. All evidence is create-only. Original photos stay intact.
"""
import argparse
import hashlib
import json
import math
import shutil
import statistics
import subprocess
import time
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SIZES = [(2048, 1152), (5120, 2880)]
PHOTO_IDS = ['03378', '03502', '03585']


def digest(path):
    with Path(path).open('rb') as handle:
        return hashlib.file_digest(handle, 'sha256').hexdigest()


def json_new(path, data):
    with Path(path).open('x', encoding='utf-8', newline='\n') as handle:
        json.dump(data, handle, indent=2)
        handle.write('\n')


def percentiles(values):
    ordered = sorted(values)
    return {'p50_ms': statistics.median(ordered),
            'p95_ms': ordered[max(0, math.ceil(len(ordered) * .95) - 1)],
            'min_ms': ordered[0], 'max_ms': ordered[-1], 'count': len(ordered)}


def source_paths(explicit, out, current, vips, timeout):
    parent_sources = []
    if explicit:
        paths = [path.resolve(strict=True) for path in explicit]
    else:
        # Reuse prior PNGs only after checking their actual dimensions. Filenames
        # may retain 5120x2880 even when an earlier workflow resized the image.
        directory = ROOT / 'out/m3-accept/jxl-batch'
        paths = []
        for photo in PHOTO_IDS:
            candidates = sorted(directory.glob(f'{photo}_*_5120x2880_out.png'))
            valid = []
            for candidate in candidates:
                with Image.open(candidate) as image:
                    if image.size == (5120, 2880):
                        valid.append(candidate)
            if valid:
                paths.append(valid[0].resolve(strict=True))
                continue
            if current is None:
                raise ValueError(f'No full-size PNG for {photo}; provide --current for software JXL preparation or --sources')
            source = next(iter(sorted((ROOT / '5k_jxl').glob(f'{photo}_*_5120x2880.jxl'))), None)
            if source is None:
                raise ValueError(f'No original JXL for {photo}')
            original_hash = digest(source)
            parent_sources.append({'path': str(source.resolve()), 'sha256': original_hash, 'size': [5120, 2880]})
            folder = out / 'software-source-decode'
            folder.mkdir(exist_ok=True)
            graph = folder / f'{photo}-workflow.json'
            workflow(graph, {'format': 'png', 'compression': 'fast'}, 'auto')
            target = folder / photo
            report = folder / f'{photo}-report.json'
            print(f'Prepare full-size PNG with software libjxl: {source.name}', flush=True)
            with (folder / f'{photo}.stdout.txt').open('xb') as stdout, (folder / f'{photo}.stderr.txt').open('xb') as stderr:
                subprocess.run([str(current.resolve(strict=True)), '--vips-library', str(vips.resolve(strict=True)),
                                'run', '--workflow', str(graph), str(source), '--output', str(target),
                                '--workers', '1', '--backend-threads', '2', '--memory-mb', '4096',
                                '--report', str(report)], stdout=stdout, stderr=stderr,
                               timeout=timeout, check=True)
            data = json.loads(report.read_text(encoding='utf-8'))
            if data['summary']['succeeded'] != 1 or data['jobs'][0]['backend'] != 'jxl':
                raise ValueError(f'Preparation did not use software libjxl: {report}')
            if digest(source) != original_hash:
                raise ValueError(f'Original JXL changed: {source}')
            paths.append(Path(data['jobs'][0]['output']).resolve(strict=True))
    if len(paths) != 3 or len(set(paths)) != 3:
        raise ValueError('Exactly three different source paths are required')
    hashes = []
    for path in paths:
        with Image.open(path) as image:
            if image.size != (5120, 2880) or image.mode not in ['RGB', 'RGBA'] or image.n_frames != 1:
                raise ValueError(f'Expected single RGB 5120x2880 photo: {path}: {image.size}/{image.mode}')
            if image.mode == 'RGBA' and image.getchannel('A').getextrema() != (255, 255):
                raise ValueError(f'Expected opaque photo: {path}')
        hashes.append(digest(path))
    if len(set(hashes)) != 3:
        raise ValueError('The three photos must have different file content')
    return paths, parent_sources


def prepare(out, paths, parent_sources):
    records = []
    originals = []
    for path in paths:
        originals.append({'path': str(path), 'sha256': digest(path), 'size': [5120, 2880]})
    for width, height in SIZES:
        group = out / f'{width}x{height}'
        pngs, jpegs = group / 'png-inputs', group / 'jpeg-inputs'
        pngs.mkdir(parents=True)
        jpegs.mkdir()
        for index, path in enumerate(paths):
            print(f'Prepare photo {index + 1}/3 at {width}x{height}: {path.name}', flush=True)
            with Image.open(path) as original:
                # Make a clean RGB image without copying any source metadata.
                image = Image.fromarray(np.asarray(original.convert('RGB')))
            if image.size != (width, height):
                image = image.resize((width, height), Image.Resampling.LANCZOS)
            stem = f'{index:02}-{path.stem.split("_")[0]}'
            png = pngs / f'{stem}-a.png'
            jpeg = jpegs / f'{stem}-a.jpg'
            with png.open('xb') as handle:
                image.save(handle, format='PNG', compress_level=3)
            with jpeg.open('xb') as handle:
                image.save(handle, format='JPEG', quality=88, subsampling=2,
                           progressive=False, optimize=False)
            with Image.open(jpeg) as encoded:
                if encoded.size != (width, height) or encoded.info.get('progressive'):
                    raise ValueError('Prepared JPEG did not meet baseline geometry/profile')
            for first, folder, suffix in [(png, pngs, '.png'), (jpeg, jpegs, '.jpg')]:
                second = folder / f'{stem}-b{suffix}'
                with first.open('rb') as source, second.open('xb') as target:
                    shutil.copyfileobj(source, target)
                for generated in [first, second]:
                    records.append({'path': str(generated.resolve()), 'sha256': digest(generated),
                                    'size': [width, height], 'photo': str(path),
                                    'kind': 'png' if suffix == '.png' else 'jpeg'})
    manifest = {'format': 'imag2-jpeg-photo-corpus-v1', 'sources': originals, 'files': records,
                'original_jxl_sources': parent_sources,
                'preparation': 'three prior full-size RGB PNG photographs, 2 identical copies each; metadata stripped; smaller images Pillow Lanczos; JPEG Pillow Q88 baseline420'}
    json_new(out / 'corpus.json', manifest)
    check_corpus(manifest)
    return manifest


def check_corpus(manifest):
    if manifest.get('format') != 'imag2-jpeg-photo-corpus-v1':
        raise ValueError('Unrecognized photo corpus manifest')
    if len(manifest['sources']) != 3 or len(manifest['files']) != 24:
        raise ValueError('Incomplete photo corpus')
    for record in manifest['sources'] + manifest['files'] + manifest.get('original_jxl_sources', []):
        path = Path(record['path'])
        if digest(path) != record['sha256']:
            raise ValueError(f'Source changed: {path}')
    for size in SIZES:
        for kind in ['png', 'jpeg']:
            entries = [record for record in manifest['files'] if record['size'] == list(size) and record['kind'] == kind]
            if len(entries) != 6 or len({Path(record['path']).parent for record in entries}) != 1:
                raise ValueError(f'Invalid six-file {size}/{kind} batch')


def workflow(path, encoder, backend):
    json_new(path, {'schema_version': 4, 'name': 'Intel JPEG real photo comparison', 'nodes': [
        {'id': 'source', 'inputs': [], 'kind': {'type': 'source'}},
        {'id': 'output', 'inputs': ['source'], 'kind': {'type': 'export', 'export': {
            'encoder': encoder, 'metadata': 'strip', 'color': 'unmanaged',
            'backend': backend, 'naming': '{stem}.{ext}'}}}]})


def sample_quality(output, reference, direction):
    with Image.open(output) as decoded, Image.open(reference) as source:
        if decoded.size != source.size or getattr(decoded, 'n_frames', 1) != 1:
            raise ValueError(f'Independent Pillow dimensions/frames mismatch: {output}')
        width, height = decoded.size
        # Decode the file independently, then sample the same regular grid.
        # Real JPEG chroma interpolation may differ greatly at individual edges.
        step = max(1, max(width, height) // 512)
        actual = np.asarray(decoded.convert('RGB'))[::step, ::step].astype(np.int16)
        expected = np.asarray(source.convert('RGB'))[::step, ::step].astype(np.int16)
    difference = np.abs(actual - expected)
    mae = float(difference.mean())
    limit = 30.0 if direction == 'encode' else 12.0
    if mae > limit:
        raise ValueError(f'Gross independent color mismatch: {output}: sample RGB MAE={mae}')
    return {'width': width, 'height': height, 'sample_step': step,
            'sample_rgb_mae': mae, 'sample_rgb_max': int(difference.max()),
            'sample_rgb_p99': float(np.percentile(difference, 99)),
            'gross_error_mae_gate': limit,
            'scope': 'sampled RGB vs source PNG for encode or independent Pillow JPEG decode for decode; gross-error gate only, not an equal-quality codec metric'}


def path_key(path):
    # CLI native paths may carry the Win32 extended-length prefix.
    return str(Path(path).resolve()).removeprefix('\\\\?\\').casefold()


def batch(exe, graph, entries, output, prefix, vips, workers, memory_mb, timeout, direction, quality):
    source = Path(entries[0]['path']).parent
    if output.exists():
        raise ValueError(f'Output must not exist: {output}')
    report = prefix.with_suffix('.json')
    print(f'Batch {prefix.name}: workers={workers}, {exe.name}', flush=True)
    started = time.perf_counter()
    with prefix.with_suffix('.stdout.txt').open('xb') as stdout, prefix.with_suffix('.stderr.txt').open('xb') as stderr:
        result = subprocess.run([
            str(exe), '--vips-library', str(vips), 'run', '--workflow', str(graph), str(source),
            '--output', str(output), '--workers', str(workers), '--backend-threads', '2',
            '--memory-mb', str(memory_mb), '--report', str(report)],
            stdout=stdout, stderr=stderr, timeout=timeout, check=False)
    wall_ms = (time.perf_counter() - started) * 1000
    if result.returncode:
        raise RuntimeError(f'CLI exit {result.returncode}; inspect {report} and {prefix.with_suffix(".stderr.txt")}')
    data = json.loads(report.read_text(encoding='utf-8'))
    jobs = data['jobs']
    if len(jobs) != 6 or data['summary']['succeeded'] != 6 or any(job['state'] != 'succeeded' for job in jobs):
        raise ValueError(f'Incomplete six-photo batch: {report}')
    expected_sources = {path_key(record['path']) for record in entries}
    if {path_key(job['source']) for job in jobs} != expected_sources:
        raise ValueError(f'Unexpected task sources: {report}')
    if graph.stem.startswith('intel'):
        required = 'oneVPL HW JPEG encode' if direction == 'encode' else 'oneVPL HW JPEG decode'
        if any(job['backend'] != 'intel-jpeg' or required not in job['verification']['method'] for job in jobs):
            raise ValueError(f'Wrong Intel route: {report}')
    outputs, checks = {}, {}
    for job in jobs:
        path = Path(job['output'])
        outputs[path.name] = digest(path)
        if quality:
            checks[path.name] = sample_quality(path, Path(job['source']), direction)
    times = [job['timings']['execute_us'] / 1000 for job in jobs]
    record = {'process_wall_ms': wall_ms, 'report_elapsed_ms': data.get('elapsed_ms'),
              'execute_ms_by_source': {Path(job['source']).name: job['timings']['execute_us'] / 1000 for job in jobs},
              'execute': percentiles(times), 'output_hashes': outputs, 'pillow_checks': checks,
              'report': str(report), 'job_count': len(jobs)}
    print(f'PASS {prefix.name}: wall {wall_ms:.1f} ms; execute p50 {record["execute"]["p50_ms"]:.3f}, p95 {record["execute"]["p95_ms"]:.3f} ms', flush=True)
    return record


def benchmark(args, out, manifest):
    executables = {'baseline': args.baseline.resolve(strict=True), 'current': args.current.resolve(strict=True)}
    vips = args.vips.resolve(strict=True)
    graphs = {}
    for backend in ['intel', 'auto']:
        for direction, encoder in [
            ('encode', {'format': 'jpeg', 'quality': 88, 'background': [255, 255, 255]}),
            ('decode', {'format': 'png', 'compression': 'fast'}),
        ]:
            path = out / f'{backend}-{direction}.json'
            workflow(path, encoder, backend)
            graphs[f'{backend}-{direction}'] = path
    config = {'build_profile': 'release (caller responsibility)', 'backend_threads': 2,
              'workers': args.workers,
              'memory_mb': args.memory_mb, 'rounds': args.rounds, 'quality': 88,
              'executables': {name: {'path': str(path), 'sha256': digest(path)} for name, path in executables.items()},
              'vips_library': {'path': str(vips), 'sha256': digest(vips)},
              'timing_scope': 'process wall includes startup/preflight/execute/commit/exit; report_elapsed_ms covers engine run; execute includes conversion, codec, independent readback; all six jobs retained, no warm-only claim',
              'statistics': 'p95 uses nearest rank; worker execution overlaps and must not be summed as wall time; OS caches retained; first round quality checks run after timing',
              'corpus': manifest, 'results': []}
    json_new(out / 'configuration.json', config)
    hashes_across_workers = {}
    for size in SIZES:
        for workers in args.workers:
            group = out / f'{size[0]}x{size[1]}-w{workers}'
            group.mkdir()
            for direction, kind in [('encode', 'png'), ('decode', 'jpeg')]:
                entries = [entry for entry in manifest['files'] if entry['size'] == list(size) and entry['kind'] == kind]
                runs = {'baseline': [], 'current': [], 'auto': []}
                for round_index in range(args.rounds):
                    orders = [['baseline', 'current', 'auto'], ['current', 'auto', 'baseline'], ['auto', 'baseline', 'current']]
                    for version in orders[round_index % 3]:
                        name = f'{direction}-r{round_index}-{version}'
                        exe = executables['current' if version == 'auto' else version]
                        graph = graphs[f'{"auto" if version == "auto" else "intel"}-{direction}']
                        runs[version].append(batch(exe, graph, entries, group / name,
                                                   group / f'{name}-report', vips, workers,
                                                   args.memory_mb, args.timeout, direction, round_index == 0))
                expected = runs['baseline'][0]['output_hashes']
                key = f'{size[0]}x{size[1]}-{direction}'
                if hashes_across_workers.setdefault(key, expected) != expected:
                    raise ValueError(f'Intel output changed with worker count: {key}')
                for version in ['baseline', 'current']:
                    if any(run['output_hashes'] != expected for run in runs[version]):
                        raise ValueError(f'Intel output SHA256 changed across versions/rounds: {group}/{direction}')
                check_corpus(manifest)
                summary = {version: {
                    'process_wall_median_ms': statistics.median(run['process_wall_ms'] for run in values),
                    'report_elapsed_median_ms': statistics.median(run['report_elapsed_ms'] for run in values) if all(run['report_elapsed_ms'] is not None for run in values) else None,
                    'execute': percentiles([value for run in values for value in run['execute_ms_by_source'].values()]),
                } for version, values in runs.items()}
                result = {'size': list(size), 'workers': workers, 'direction': direction,
                          'summary': summary, 'runs': runs, 'intel_outputs_identical': True}
                config['results'].append(result)
                json_new(group / f'{direction}-summary.json', result)
                print(f'GROUP PASS {size}, w{workers}, {direction}: wall old/new/auto = ' + '/'.join(f'{summary[v]["process_wall_median_ms"]:.1f}' for v in ['baseline', 'current', 'auto']), flush=True)
    for name, path in executables.items():
        if digest(path) != config['executables'][name]['sha256']:
            raise ValueError(f'Executable changed during benchmark: {path}')
    check_corpus(manifest)
    config['success'] = True
    config['total_successful_jobs'] = len(config['results']) * args.rounds * 3 * 6
    json_new(out / 'results.json', config)
    print(f'ALL PASS: {config["total_successful_jobs"]} jobs; {out / "results.json"}', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', type=Path)
    parser.add_argument('--current', type=Path)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--prepared', type=Path, help='Existing create-only prepared corpus directory')
    parser.add_argument('--prepare-only', action='store_true')
    parser.add_argument('--sources', nargs=3, type=Path)
    parser.add_argument('--rounds', type=int, default=3)
    parser.add_argument('--workers', type=int, nargs='+', choices=[1, 2, 4], default=[1, 2])
    parser.add_argument('--memory-mb', type=int, choices=[2048, 4096], default=4096)
    parser.add_argument('--timeout', type=int, default=180)
    parser.add_argument('--vips', type=Path, default=ROOT / 'third_party/libvips-all-8.19.0/vips-dev-8.19/bin/libvips-42.dll')
    args = parser.parse_args()
    print(f'Intel JPEG real-photo benchmark: {args.out.resolve()}', flush=True)
    if not args.prepare_only and (args.baseline is None or args.current is None):
        parser.error('--baseline and --current are required unless --prepare-only')
    if args.rounds < 1 or args.timeout < 1:
        parser.error('--rounds and --timeout must be positive')
    if len(set(args.workers)) != len(args.workers):
        parser.error('--workers must not contain duplicate counts')
    if args.prepared and (args.sources or args.prepare_only):
        parser.error('--prepared cannot be combined with --sources or --prepare-only')
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    if args.prepared:
        manifest = json.loads((args.prepared.resolve(strict=True) / 'corpus.json').read_text(encoding='utf-8'))
        check_corpus(manifest)
    else:
        paths, parent_sources = source_paths(args.sources, out, args.current, args.vips, args.timeout)
        manifest = prepare(out, paths, parent_sources)
    if args.prepare_only:
        print(f'PREPARE PASS: 3 distinct full-size photos, 24 prepared files; {out / "corpus.json"}', flush=True)
    else:
        benchmark(args, out, manifest)


if __name__ == '__main__':
    main()
