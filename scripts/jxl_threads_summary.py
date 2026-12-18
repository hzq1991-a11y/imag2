"""Print a compact table for a completed JXL thread benchmark."""
import argparse
import json
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('report', type=Path)
args = parser.parse_args()
data = json.loads(args.report.read_text(encoding='utf-8'))
print('label workers threads rounds wall_s execute_s cpu_cores peak_WS_MiB peak_commit_MiB admission_MiB')
for row in data['summary']:
    print(row['label'], row['workers'], row['threads'], row['rounds'],
          *(f'{row[k + "_median"]:.3f}' for k in ['wall_seconds', 'execute_seconds', 'average_cpu_cores']),
          *(f'{row[k + "_median"] / 1048576:.1f}' for k in ['peak_working_set_bytes', 'peak_commit_bytes', 'admission_peak_bytes']))
print('cases', len(data['cases']), 'jobs', sum(len(c['jobs']) for c in data['cases']))
print('source_and_exe_unchanged', data.get('inputs_unmodified'),
      'large_JXL_byte_stable', data.get('large_jxl_byte_stable_across_threads'))
print('hashes', data['hashes_before'])
