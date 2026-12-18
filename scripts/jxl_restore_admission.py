"""Acceptance for strict JXL restore admission and memory-limited batch overlap.

Compares the frozen v45 CLI with the candidate on budget boundaries for one
large photo. Restores must reproduce the source JPEG byte-for-byte. The batch
cases hand both big JXL files to one CLI process and compare full-process wall
time with the sum of per-job execute times to expose actual job overlap.
"""
import argparse
import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from jxl_threads_benchmark import digest, process_metrics  # noqa: E402

MIB = 1024 * 1024
MAX_PIXELS = 120_000_000
EXPECTED_JXL = 'c4710f5f153a4b45e7f39b2e9efff38b9a189aa05ba8324b08ef12271c0f8240'


def invoke(exe, workflow, inputs, output, report, workers, threads, budget, max_pixels, directory, timeout):
    directory.mkdir(parents=True, exist_ok=False)
    command = [
        str(exe),
        '--jxl-library', str(ROOT / 'third_party/libjxl-0.13.0/x64-windows/bin/jxl.dll'),
        '--vips-library', str(ROOT / 'third_party/libvips-all-8.19.0/vips-dev-8.19/bin/libvips-42.dll'),
        'run', '--workflow', str(ROOT / 'examples' / workflow),
        *(str(path) for path in inputs), '--output', str(output),
        '--workers', str(workers), '--backend-threads', str(threads),
        '--max-pixels', str(max_pixels), '--report', str(report),
    ]
    if budget is not None:
        command.extend(['--memory-mb', str(budget)])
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
    document = None
    if report.exists():
        document = json.loads(report.read_text(encoding='utf-8'))
    returnproc = {
        'command': command,
        'returncode': proc.returncode,
        'wall_seconds': wall,
        'cpu_seconds': metrics['cpu_seconds'],
        'average_cpu_cores': metrics['cpu_seconds'] / wall,
        'peak_working_set_bytes': metrics['peak_working_set_bytes'],
        'peak_commit_bytes': metrics['peak_commit_bytes'],
        'report': document,
        'stdout': (directory / 'stdout.txt').read_text(encoding='utf-8', errors='replace'),
        'stderr': (directory / 'stderr.txt').read_text(encoding='utf-8', errors='replace'),
    }
    return returnproc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--old-exe', type=Path, required=True)
    parser.add_argument('--new-exe', type=Path, required=True)
    parser.add_argument('--jxl', type=Path, required=True)
    parser.add_argument('--source-jpeg', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--rounds', type=int, default=3)
    parser.add_argument('--timeout', type=int, default=600)
    args = parser.parse_args()
    old_exe, new_exe = args.old_exe.resolve(strict=True), args.new_exe.resolve(strict=True)
    jxl_source, source_jpeg = args.jxl.resolve(strict=True), args.source_jpeg.resolve(strict=True)
    out = args.out.resolve()
    if out.exists():
        raise SystemExit(f'output already exists: {out}')
    out.mkdir(parents=True)
    inputs = out / 'inputs'
    inputs.mkdir()
    a, b = inputs / 'a.jxl', inputs / 'b.jxl'
    shutil.copyfile(jxl_source, a)
    shutil.copyfile(jxl_source, b)
    source_hash = digest(source_jpeg)
    if digest(a) != digest(jxl_source) or digest(a) != digest(b):
        raise SystemExit('copied JXL inputs differ from the measured input')
    results = {
        'old_exe': str(old_exe),
        'old_exe_sha256': digest(old_exe),
        'new_exe': str(new_exe),
        'new_exe_sha256': digest(new_exe),
        'source_jpeg': str(source_jpeg),
        'source_jpeg_sha256': source_hash,
        'jxl_input_sha256': digest(jxl_source),
        'inputs': [str(a), str(b)],
        'scope': 'Whole CLI process wall/CPU/peaks. Each restore is verified byte-for-byte against the original JPEG. Admission estimates are scheduler reservations, not hard process memory limits.',
        'cases': [],
    }
    print(f'JXL restore admission: old={old_exe}; new={new_exe}; output={out}', flush=True)

    def persist():
        (out / 'results.json').write_text(json.dumps(results, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')

    def record(name, call, expect_success, inputs_expected, expected_output_hash):
        report = call['report']
        jobs = report.get('jobs', []) if report else []
        if expect_success:
            if call['returncode'] or not report or any(job['state'] != 'succeeded' for job in jobs):
                raise SystemExit(f'{name}: expected success; rc={call["returncode"]}; stderr={call["stderr"][-2000:]}; report={report}')
            if len(jobs) != len(inputs_expected):
                raise SystemExit(f'{name}: unexpected job count {len(jobs)}')
            for job in jobs:
                output = Path(job['output'].removeprefix('\\\\?\\')).resolve(strict=True)
                if digest(output) != expected_output_hash or job['hash'] != expected_output_hash:
                    raise SystemExit(f'{name}: output hash mismatch: {output}')
                output.unlink()
            call['all_outputs_exact'] = True
        else:
            if call['returncode'] == 0:
                raise SystemExit(f'{name}: expected admission failure but command succeeded')
            call['expected_failure'] = True
        call['name'] = name
        call['jobs'] = [{
            'state': job['state'],
            'error': job.get('error'),
            'execute_seconds': job['timings']['execute_us'] / 1e6,
            'hash': job.get('hash'),
            'verification': job.get('verification'),
        } for job in jobs]
        if report:
            call['scheduler_peak_bytes'] = report.get('peak_memory_bytes')
            call['batch_elapsed_ms'] = report.get('elapsed_ms')
            call['sum_execute_seconds'] = sum(job['timings']['execute_us'] for job in jobs) / 1e6
            if call['sum_execute_seconds'] and '-batch' in name:
                call['execute_overlap_ratio'] = call['sum_execute_seconds'] / (report['elapsed_ms'] / 1000) if report['elapsed_ms'] else None
        print(f'  {name}: rc={call["returncode"]}; wall={call["wall_seconds"]:.3f}s; cores={call["average_cpu_cores"]:.2f}; peakWS={call["peak_working_set_bytes"] / MIB:.1f}MiB; commit={call["peak_commit_bytes"] / MIB:.1f}MiB', flush=True)
        results['cases'].append(call)
        persist()

    # Single-file admission boundary: the old estimate rejects the default
    # 4096 MiB budget; the new restore estimate admits it. The candidate also
    # admits it without an explicit --memory-mb flag.
    single_old = invoke(old_exe, 'jxl-to-jpeg.json', [a], out / 'old-single-4096' / 'exports', out / 'old-single-4096' / 'report.json', 1, 12, 4096, MAX_PIXELS, out / 'old-single-4096', args.timeout)
    record('old-single-4096', single_old, False, [], source_hash)
    single_new = invoke(new_exe, 'jxl-to-jpeg.json', [a], out / 'new-single-4096' / 'exports', out / 'new-single-4096' / 'report.json', 1, 12, 4096, MAX_PIXELS, out / 'new-single-4096', args.timeout)
    record('new-single-4096', single_new, True, [a], source_hash)
    single_default = invoke(new_exe, 'jxl-to-jpeg.json', [a], out / 'new-single-default' / 'exports', out / 'new-single-default' / 'report.json', 1, 12, None, MAX_PIXELS, out / 'new-single-default', args.timeout)
    record('new-single-default-budget', single_default, True, [a], source_hash)

    # Encoding admission must remain unchanged: the candidate rejects the big
    # JPEG at 4096 MiB and still emits the identical JXL at 12288 MiB.
    encode_old_budget = invoke(new_exe, 'jpeg-to-jxl.json', [source_jpeg], out / 'new-encode-4096' / 'exports', out / 'new-encode-4096' / 'report.json', 1, 12, 4096, MAX_PIXELS, out / 'new-encode-4096', args.timeout)
    record('new-encode-4096', encode_old_budget, False, [], EXPECTED_JXL)
    encode_ok = invoke(new_exe, 'jpeg-to-jxl.json', [source_jpeg], out / 'new-encode-12288' / 'exports', out / 'new-encode-12288' / 'report.json', 1, 12, 12288, MAX_PIXELS, out / 'new-encode-12288', args.timeout)
    record('new-encode-12288', encode_ok, True, [source_jpeg], EXPECTED_JXL)

    # Same two-file batch to one CLI process. The old binary can hold only one
    # restore reservation within 12288 MiB; the new one admits both.
    for round_id in range(args.rounds):
        order = [('old', old_exe), ('new', new_exe)] if round_id % 2 == 0 else [('new', new_exe), ('old', old_exe)]
        for label, exe in order:
            name = f'{label}-batch-r{round_id}'
            call = invoke(exe, 'jxl-to-jpeg.json', [a, b], out / name / 'exports', out / name / 'report.json', 2, 12, 12288, MAX_PIXELS, out / name, args.timeout)
            record(name, call, True, [a, b], source_hash)

    results['sources_unchanged'] = digest(source_jpeg) == source_hash and digest(a) == results['jxl_input_sha256'] and digest(b) == results['jxl_input_sha256']
    results['exes_unchanged'] = digest(old_exe) == results['old_exe_sha256'] and digest(new_exe) == results['new_exe_sha256']
    persist()
    if not results['sources_unchanged'] or not results['exes_unchanged']:
        raise SystemExit('source or executable changed during acceptance')
    print('PASS: admission split and memory-limited overlap acceptance complete', flush=True)


if __name__ == '__main__':
    main()
