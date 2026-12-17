"""Summarize the create-only v37 JPEG production benchmark results."""
import json
import statistics
import sys
from pathlib import Path


def main(path):
    report = json.loads(Path(path).read_text(encoding='utf-8'))
    print(f"{report['build_profile']}, rounds={report['rounds']}, threads={report['backend_threads']}, jobs={report['successful_jobs']}")
    print('size  output w | baseline wall  nvidia wall  speedup | first_job new(old)  jobs2..6_new  auto | maxMAE')
    for group in report['results']:
        s = group['summary']
        b, n, a = s['baseline_nvidia'], s['nvidia'], s['auto']
        runs = group['runs']
        first = statistics.median(r['execute_ms'][0] for r in runs['baseline_nvidia'])
        first_new = statistics.median(r['execute_ms'][0] for r in runs['nvidia'])
        warm = statistics.median(t for r in runs['nvidia'] for t in r['execute_ms'][1:])
        warm_auto = statistics.median(t for r in runs['auto'] for t in r['execute_ms'][1:])
        mae = max(q['rgb_mae'] for r in runs['nvidia'] for q in r['quality'])
        print(f"{group['size']:>10} {group['output']:>3} {group['workers']} | {b['wall_median_ms']:9.2f} {n['wall_median_ms']:10.2f} {b['wall_median_ms']/n['wall_median_ms']:7.3f} | {first_new:10.2f} (old {first:.2f}) {warm:9.2f} {warm_auto:8.2f} | {mae:.6f}")
    if 'baseline_intel' in report['results'][0]['summary']:
        print('Intel old/current same corpus: size output w | old wall new wall speedup | old exec new exec')
        for group in report['results']:
            old = group['summary']['baseline_intel']
            new = group['summary']['intel']
            print(f"{group['size']:>10} {group['output']:>3} {group['workers']} | {old['wall_median_ms']:8.2f} {new['wall_median_ms']:8.2f} {old['wall_median_ms']/new['wall_median_ms']:7.3f} | {old['execute_median_ms']:8.2f} {new['execute_median_ms']:8.2f}")


if __name__ == '__main__':
    main(sys.argv[1])
