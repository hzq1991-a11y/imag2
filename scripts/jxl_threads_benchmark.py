"""Measure strict JPEG/JXL production threads, process CPU and peak memory on Windows.

Every encode keeps the production full byte reconstruction verification. Restores
are hashed against the source. Process peaks include startup and native libraries;
admission estimates in reports are recorded separately. No subprocess pipes.
"""
import argparse
import ctypes
from ctypes import wintypes
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
import time
import warnings

ROOT = Path(__file__).resolve().parents[1]


class MemoryCounters(ctypes.Structure):
    _fields_ = [('cb', wintypes.DWORD), ('PageFaultCount', wintypes.DWORD)] + [
        (name, ctypes.c_size_t) for name in (
            'PeakWorkingSetSize', 'WorkingSetSize', 'QuotaPeakPagedPoolUsage',
            'QuotaPagedPoolUsage', 'QuotaPeakNonPagedPoolUsage',
            'QuotaNonPagedPoolUsage', 'PagefileUsage', 'PeakPagefileUsage')]


def digest(path):
    with Path(path).open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def process_metrics(proc):
    kernel = ctypes.WinDLL('kernel32', use_last_error=True)
    psapi = ctypes.WinDLL('psapi', use_last_error=True)
    get_times = kernel.GetProcessTimes
    get_times.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4
    get_times.restype = wintypes.BOOL
    get_memory = psapi.GetProcessMemoryInfo
    get_memory.argtypes = [wintypes.HANDLE, ctypes.POINTER(MemoryCounters), wintypes.DWORD]
    get_memory.restype = wintypes.BOOL
    values = [wintypes.FILETIME() for _ in range(4)]
    if not get_times(int(proc._handle), *(ctypes.byref(x) for x in values)):
        raise ctypes.WinError(ctypes.get_last_error())
    cpu = sum((x.dwHighDateTime << 32) | x.dwLowDateTime for x in values[2:]) / 1e7
    memory = MemoryCounters()
    memory.cb = ctypes.sizeof(memory)
    if not get_memory(int(proc._handle), ctypes.byref(memory), memory.cb):
        raise ctypes.WinError(ctypes.get_last_error())
    return {'cpu_seconds': cpu, 'peak_working_set_bytes': memory.PeakWorkingSetSize,
            'peak_commit_bytes': memory.PeakPagefileUsage}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('--exe', type=Path, default=ROOT / 'target/release/imag2.exe')
    parser.add_argument('--baseline', type=Path)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--rounds', type=int, default=3)
    parser.add_argument('--threads', type=int, nargs='+', default=[1, 2, 4, 8, 12, 24])
    parser.add_argument('--batch', action='store_true')
    args = parser.parse_args()
    source, exe = args.source.resolve(strict=True), args.exe.resolve(strict=True)
    out = args.out.resolve()
    print(f'JXL threads benchmark: {ascii(str(source))}; output={out}', flush=True)
    out.mkdir(parents=True, exist_ok=False)
    before = {'source': digest(source), 'exe': digest(exe)}
    if args.baseline:
        args.baseline = args.baseline.resolve(strict=True)
        before['baseline'] = digest(args.baseline)
    results = {'hashes_before': before, 'cases': [], 'summary': [],
               'scope': 'Strict reconstruction; execute includes full production verification. CPU/peaks cover entire CLI process. Admission estimates are separate; no hard RSS limit is claimed.'}

    def persist():
        (out / 'results.json').write_text(json.dumps(results, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')

    def run(label, executable, inputs, workers, threads, round_id, workflow, budget):
        name = f'{label}-w{workers}-t{threads}-r{round_id}'
        directory = out / name
        directory.mkdir()
        report_path = directory / 'report.json'
        command = [str(executable), '--jxl-library', str(ROOT / 'third_party/libjxl-0.13.0/x64-windows/bin/jxl.dll'),
                   '--vips-library', str(ROOT / 'third_party/libvips-all-8.19.0/vips-dev-8.19/bin/libvips-42.dll'),
                   'run', '--workflow', str(ROOT / 'examples' / workflow),
                   *(str(p) for p in inputs), '--output', str(directory / 'exports'),
                   '--workers', str(workers), '--backend-threads', str(threads),
                   '--max-pixels', '120000000', '--memory-mb', str(budget), '--report', str(report_path)]
        print(f'  {name}: start', flush=True)
        start = time.perf_counter()
        with (directory / 'stdout.txt').open('xb') as stdout, (directory / 'stderr.txt').open('xb') as stderr:
            proc = subprocess.Popen(command, cwd=ROOT, stdout=stdout, stderr=stderr)
            try:
                proc.wait(timeout=240)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
            metrics = process_metrics(proc)
        wall = time.perf_counter() - start
        report = json.loads(report_path.read_text(encoding='utf-8'))
        jobs = report['jobs']
        if proc.returncode or any(j['state'] != 'succeeded' or j['backend'] != 'jxl' for j in jobs):
            raise ValueError(f'{name}: failure: {report}')
        case = {'name': name, 'label': label, 'workers': workers, 'threads': threads,
                'round': round_id, 'wall_seconds': wall, **metrics,
                'average_cpu_cores': metrics['cpu_seconds'] / wall,
                'execute_seconds': sum(j['timings']['execute_us'] for j in jobs) / 1e6,
                'admission_peak_bytes': report['peak_memory_bytes'],
                'jobs': [{'output': j['output'], 'hash': j['hash'], 'verification': j['verification']} for j in jobs]}
        for job in case['jobs']:
            if digest(job['output']) != job['hash']:
                raise ValueError(f'{name}: output hash mismatch')
        results['cases'].append(case)
        persist()
        print(f'  {name}: {wall:.3f}s; CPU {case["average_cpu_cores"]:.2f} cores; peak {metrics["peak_working_set_bytes"] / 1048576:.1f} MiB', flush=True)
        return case

    # Alternate thread order each round to reduce warmup/thermal ordering bias.
    for round_id in range(args.rounds):
        order = args.threads if round_id % 2 == 0 else list(reversed(args.threads))
        for threads in order:
            encoded = run('large-encode', exe, [source], 1, threads, round_id, 'jpeg-to-jxl.json', 12288)
            restored = run('large-restore', exe, [Path(encoded['jobs'][0]['output'])], 1, threads, round_id, 'jxl-to-jpeg.json', 12288)
            if restored['jobs'][0]['hash'] != before['source']:
                raise ValueError('restored JPEG differs from source')
    if args.baseline:
        for threads in [1, 12]:
            run('baseline-encode', args.baseline, [source], 1, threads, 0, 'jpeg-to-jxl.json', 12288)
    if args.batch:
        from PIL import Image
        with warnings.catch_warnings():
            warnings.simplefilter('ignore', Image.DecompressionBombWarning)
            with Image.open(source) as image:
                image.thumbnail((5120, 5120))
                image.convert('RGB').save(out / 'sample-5k.jpg', quality=95, icc_profile=image.info.get('icc_profile', b''))
        inputs = []
        for i in range(4):
            path = out / f'input-{i}.jpg'
            path.write_bytes((out / 'sample-5k.jpg').read_bytes())
            inputs.append(path)
        configs = [(1, 1), (1, 4), (1, 8), (1, 12), (2, 2), (2, 4), (2, 8), (2, 12), (4, 2), (4, 4)]
        for round_id in range(args.rounds):
            for workers, threads in configs if round_id % 2 == 0 else reversed(configs):
                run('batch-5k', exe, inputs, workers, threads, round_id, 'jpeg-to-jxl.json', 4096)
    for label, workers, threads in sorted({(c['label'], c['workers'], c['threads']) for c in results['cases']}):
        group = [c for c in results['cases'] if (c['label'], c['workers'], c['threads']) == (label, workers, threads)]
        row = {'label': label, 'workers': workers, 'threads': threads, 'rounds': len(group)}
        for key in ['wall_seconds', 'execute_seconds', 'average_cpu_cores', 'peak_working_set_bytes', 'peak_commit_bytes', 'admission_peak_bytes']:
            row[key + '_median'] = statistics.median(c[key] for c in group)
        results['summary'].append(row)
    results['large_jxl_byte_stable_across_threads'] = len({c['jobs'][0]['hash'] for c in results['cases'] if c['label'] == 'large-encode'}) == 1
    after = {'source': digest(source), 'exe': digest(exe)}
    if args.baseline:
        after['baseline'] = digest(args.baseline)
    results['hashes_after'] = after
    results['inputs_unmodified'] = before == after
    persist()
    if before != after:
        raise ValueError('source or executable modified during benchmark')
    print(f'PASS: {len(results["cases"])} cases; source unchanged; all restores exact', flush=True)


if __name__ == '__main__':
    main()
