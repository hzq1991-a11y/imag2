"""Print a compact table for a completed JXL restore-memory measurement."""
import argparse
import json
from pathlib import Path

MIB = 1024 * 1024
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('report', type=Path)
args = parser.parse_args()
data = json.loads(args.report.read_text(encoding='utf-8'))
photos = data['photos']
print('label pixels mode progressive subsampling jxl_bytes threads rounds wall_s commit_MiB ws_MiB old_restore_estimate_MiB candidate_MiB candidate_over_median_commit')
for row in data['summary']:
    photo = next(p for p in photos if p['label'] == row['label'])
    old = photo['pixels'] * 96 + photo['jxl_bytes'] * 8 + 64 * MIB
    candidate = photo['pixels'] * 32 + photo['jxl_bytes'] * 8 + 64 * MIB
    commit = row['peak_commit_bytes_median']
    print(row['label'], row['pixels'], row['mode'], row['progressive'], row['subsampling'], row['jxl_bytes'],
          row['threads'], row['rounds'], f'{row["wall_seconds_median"]:.3f}',
          f'{commit / MIB:.1f}', f'{row["peak_working_set_bytes_median"] / MIB:.1f}',
          f'{old / MIB:.1f}', f'{candidate / MIB:.1f}', f'{candidate / commit:.2f}')
for photo in photos:
    candidate = photo['pixels'] * 32 + photo['jxl_bytes'] * 8 + 64 * MIB
    peak = max(case['peak_commit_bytes'] for case in data['cases'] if case['label'] == photo['label'])
    print(photo['label'], 'candidate_over_worst_observed_commit', f'{candidate / peak:.2f}')
print('restores', len(data['cases']), 'photos', len(photos), 'exact', all(c['exact_source_match'] for c in data['cases']))
print('sources_after_are_equal', data.get('sources_after_are_equal'), 'exe_unchanged', data.get('exe_unchanged'))
print('exe_sha256', data['exe_sha256'])
