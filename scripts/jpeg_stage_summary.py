"""Summarize create-only JPEG stage reports without printing raw arrays."""
import argparse
import json
import statistics
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('report', type=Path)
    args = parser.parse_args()
    report = json.loads(args.report.read_text(encoding='utf-8'))
    print(f"{report['build_profile']}; {report['rounds']} rounds; threads={report['backend_threads']}")
    for row in report['results']:
        print(f"{Path(row['source']).name} {row['size']}")
        for backend in ['nvidia', 'intel', 'auto_vips']:
            attempts = [a for a in row['attempts'] if a['backend'] == backend]
            med = statistics.median(a['timing']['total_ms'] for a in attempts)
            print(f'  {backend}: total median {med:.3f} ms')
            if backend == 'nvidia':
                timing = attempts[0]['timing']
                for key in timing:
                    if key != 'native_stages_ms':
                        value = statistics.median(a['timing'][key] for a in attempts)
                        print(f'    {key}: {value:.3f}')
                for key in timing['native_stages_ms']:
                    value = statistics.median(a['timing']['native_stages_ms'][key] for a in attempts)
                    print(f'      {key}: {value:.3f}')


if __name__ == '__main__':
    main()
