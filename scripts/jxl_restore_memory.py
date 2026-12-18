"""Measure strict JXL-to-JPEG process peaks across distinct real photos.

First produce a strict reconstructed JXL with the current CLI (full production
verification). Then restore it at several internal thread counts and record
whole-process wall time, CPU and peak working set/commit. Restores are checked
byte-for-byte against the original JPEG. No subprocess pipes are used.
"""
import argparse
import json
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from jxl_threads_benchmark import digest, process_metrics  # noqa: E402

MIB = 1024 * 1024
MAX_PIXELS = 120_000_000
ENCODE_BUDGET_MIB = 12288


def source_shape(path):
    from PIL import Image, JpegImagePlugin
    import warnings

    with warnings.catch_warnings():
        warnings.simplefilter('ignore', Image.DecompressionBombWarning)
        with Image.open(path) as image:
            return {
                'width': image.width,
                'height': image.height,
                'mode': image.mode,
                'progressive': bool(image.info.get('progressive')),
                'subsampling': JpegImagePlugin.get_sampling(image),
            }


def run_cli(exe, workflow, sources, output, report, workers, threads, budget, directory, timeout):
    directory.mkdir(parents=True, exist_ok=False)
    command = [
        str(exe),
        '--jxl-library', str(ROOT / 'third_party/libjxl-0.13.0/x64-windows/bin/jxl.dll'),
        '--vips-library', str(ROOT / 'third_party/libvips-all-8.19.0/vips-dev-8.19/bin/libvips-42.dll'),
        'run', '--workflow', str(ROOT / 'examples' / workflow),
        *(str(path) for path in sources), '--output', str(output),
        '--workers', str(workers), '--backend-threads', str(threads),
        '--max-pixels', str(MAX_PIXELS), '--memory-mb', str(budget),
        '--report', str(report),
    ]
    started = time.perf_counter()
    with (directory / 'stdout.txt').open('xb') as stdout, (directory / 'stderr.txt').open('xb') as stderr:
        proc = subprocess.Popen(command, cwd=ROOT, stdout=stdout, stderr=stderr)
        try:
            proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise
        metrics = process_metrics(proc)
    wall = time.perf_counter() - started
    document = json.loads(report.read_text(encoding='utf-8'))
    return proc.returncode, wall, metrics, document


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sources', type=Path, nargs='+')
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--exe', type=Path, default=ROOT / 'target/release/imag2.exe')
    parser.add_argument('--threads', type=int, nargs='+', default=[1, 8, 12])
    parser.add_argument('--rounds', type=int, default=3)
    parser.add_argument('--timeout', type=int, default=600)
    args = parser.parse_args()
    sources = [path.resolve(strict=True) for path in args.sources]
    exe = args.exe.resolve(strict=True)
    out = args.out.resolve()
    if out.exists():
        raise SystemExit(f'output already exists: {out}')
    print(f'JXL restore memory: {len(sources)} photos; exe={exe}; output={out}', flush=True)
    out.mkdir(parents=True)
    sources_before = {str(path): digest(path) for path in sources}
    exe_before = digest(exe)
    results = {
        'exe': str(exe),
        'exe_sha256': exe_before,
        'sources': {str(path): digest(path) for path in sources},
        'scope': 'Whole CLI process, full production execute including bounded read/write verification. Peaks are Windows PeakWorkingSetSize and PeakPagefileUsage; admission estimates are separate. Any admission refusal is explicit.',
        'cases': [],
    }
    manifest = []

    def persist():
        (out / 'results.json').write_text(json.dumps(results, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
        (out / 'cases.jsonl').write_text(''.join(json.dumps(case, ensure_ascii=False) + '\n' for case in results['cases']), encoding='utf-8')

    persist()
    for source_index, source in enumerate(sources):
        label = f'photo-{source_index}'
        shape = source_shape(source)
        encoded_dir = out / f'{label}-encode'
        jxl_dir = encoded_dir / 'exports'
        report_path = encoded_dir / 'report.json'
        returncode, wall, metrics, document = run_cli(
            exe, 'jpeg-to-jxl.json', [source], jxl_dir, report_path,
            1, 12, ENCODE_BUDGET_MIB, encoded_dir, args.timeout)
        jobs = document.get('jobs', [])
        if returncode or len(jobs) != 1 or jobs[0]['state'] != 'succeeded':
            raise SystemExit(f'encode failed for {source}: rc={returncode}, report={document}')
        jxl = Path(jobs[0]['output'].removeprefix('\\\\?\\')).resolve(strict=True)
        if digest(jxl) != jobs[0]['hash']:
            raise SystemExit(f'encoded JXL hash mismatch for {source}')
        entry = {
            'label': label,
            'source': str(source),
            'source_sha256': sources_before[str(source)],
            'size_bytes': source.stat().st_size,
            'pixels': shape['width'] * shape['height'],
            **shape,
            'jxl': str(jxl),
            'jxl_sha256': digest(jxl),
            'jxl_bytes': jxl.stat().st_size,
            'encode': {
                'wall_seconds': wall,
                'cpu_seconds': metrics['cpu_seconds'],
                'peak_working_set_bytes': metrics['peak_working_set_bytes'],
                'peak_commit_bytes': metrics['peak_commit_bytes'],
                'execute_seconds': sum(job['timings']['execute_us'] for job in jobs) / 1e6,
                'admission_peak_bytes': document.get('peak_memory_bytes'),
            },
        }
        manifest.append(entry)
        results['photos'] = manifest
        persist()
        print(f'  {label} {shape["width"]}x{shape["height"]} {shape["mode"]} progressive={shape["progressive"]} subsampling={shape["subsampling"]}: encode {wall:.3f}s; JXL {entry["jxl_bytes"]} bytes', flush=True)
        for round_id in range(args.rounds):
            order = args.threads if round_id % 2 == 0 else list(reversed(args.threads))
            for threads in order:
                name = f'{label}-restore-t{threads}-r{round_id}'
                directory = out / name
                returncode, wall, metrics, document = run_cli(
                    exe, 'jxl-to-jpeg.json', [jxl], directory / 'exports', directory / 'report.json',
                    1, threads, ENCODE_BUDGET_MIB, directory, args.timeout)
                jobs = document.get('jobs', [])
                if returncode or len(jobs) != 1 or jobs[0]['state'] != 'succeeded':
                    raise SystemExit(f'restore failed for {source}: rc={returncode}, report={document}')
                restored = Path(jobs[0]['output'].removeprefix('\\\\?\\')).resolve(strict=True)
                if digest(restored) != entry['source_sha256'] or jobs[0]['hash'] != entry['source_sha256']:
                    raise SystemExit(f'restore differs from source for {source}: {restored}')
                restored.unlink()
                case = {
                    'name': name,
                    'label': label,
                    'threads': threads,
                    'round': round_id,
                    'wall_seconds': wall,
                    'cpu_seconds': metrics['cpu_seconds'],
                    'average_cpu_cores': metrics['cpu_seconds'] / wall,
                    'peak_working_set_bytes': metrics['peak_working_set_bytes'],
                    'peak_commit_bytes': metrics['peak_commit_bytes'],
                    'execute_seconds': sum(job['timings']['execute_us'] for job in jobs) / 1e6,
                    'admission_peak_bytes': document.get('peak_memory_bytes'),
                    'exact_source_match': True,
                }
                results['cases'].append(case)
                persist()
                print(f'    {name}: {wall:.3f}s; commit {metrics["peak_commit_bytes"] / MIB:.1f} MiB; WS {metrics["peak_working_set_bytes"] / MIB:.1f} MiB', flush=True)

    summary = []
    for photo in manifest:
        for threads in args.threads:
            cases = [case for case in results['cases']
                     if case['label'] == photo['label'] and case['threads'] == threads]
            if not cases:
                continue
            row = {
                'label': photo['label'],
                'dimensions': f'{photo["width"]}x{photo["height"]}',
                'mode': photo['mode'],
                'progressive': photo['progressive'],
                'subsampling': photo['subsampling'],
                'pixels': photo['pixels'],
                'source_bytes': photo['size_bytes'],
                'jxl_bytes': photo['jxl_bytes'],
                'threads': threads,
                'rounds': len(cases),
            }
            for key in ('wall_seconds', 'execute_seconds', 'cpu_seconds', 'average_cpu_cores',
                        'peak_working_set_bytes', 'peak_commit_bytes', 'admission_peak_bytes'):
                row[key + '_median'] = statistics.median(case[key] for case in cases)
            row['commit_bytes_per_pixel_median'] = row['peak_commit_bytes_median'] / row['pixels']
            summary.append(row)
    results['summary'] = summary
    results['sources_after_are_equal'] = all(digest(Path(path)) == expected for path, expected in sources_before.items())
    results['exe_unchanged'] = digest(exe) == exe_before
    results['photos'] = manifest
    persist()
    if not results['sources_after_are_equal'] or not results['exe_unchanged']:
        raise SystemExit('source or executable changed during measurement')
    print(f'PASS: {len(manifest)} photos, {len(results["cases"])} restores; all exact; source and executable unchanged', flush=True)


if __name__ == '__main__':
    main()
