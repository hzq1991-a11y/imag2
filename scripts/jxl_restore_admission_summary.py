"""Print a compact table for the JXL restore admission acceptance."""
import argparse
import json
import statistics
from pathlib import Path

MIB = 1024 * 1024
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('report', type=Path)
args = parser.parse_args()
data = json.loads(args.report.read_text(encoding='utf-8'))
print('name rc wall_s cores peakWS_MiB commit_MiB scheduler_MiB sum_execute_s overlap error_codes')
for case in data['cases']:
    errors = ','.join(sorted({job['error']['code'] for job in case['jobs'] if job.get('error')}))
    print(case['name'], case['returncode'], f'{case["wall_seconds"]:.3f}', f'{case["average_cpu_cores"]:.2f}',
          f'{case["peak_working_set_bytes"] / MIB:.1f}', f'{case["peak_commit_bytes"] / MIB:.1f}',
          f'{case.get("scheduler_peak_bytes", 0) / MIB:.1f}', f'{case.get("sum_execute_seconds", 0):.3f}',
          f'{case.get("execute_overlap_ratio", 0):.2f}', errors or '-')
for label in ('old-batch', 'new-batch'):
    cases = [case for case in data['cases'] if case['name'].startswith(label)]
    if cases:
        print(label, 'rounds', len(cases),
              'wall_median_s', f'{statistics.median(case["wall_seconds"] for case in cases):.3f}',
              'cores_median', f'{statistics.median(case["average_cpu_cores"] for case in cases):.2f}',
              'all_outputs_exact', all(case.get('all_outputs_exact') for case in cases))
print('sources_unchanged', data.get('sources_unchanged'), 'exes_unchanged', data.get('exes_unchanged'))
print('old_exe', data['old_exe_sha256'], 'new_exe', data['new_exe_sha256'])
print('jxl_input', data['jxl_input_sha256'], 'source_jpeg', data['source_jpeg_sha256'])
