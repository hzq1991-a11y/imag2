"""Compare direct SDK still transcodes with the previous RGB8 pipeline."""
import argparse
import json
import os
from pathlib import Path
from statistics import median
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from gpu_roundtrip import ROOT, digest, psnr, run


def measure(exe, source_dir, dst, rounds, direct):
    dst.mkdir(parents=True, exist_ok=False)
    rows = []
    for vendor in ('nvidia', 'intel'):
        for codec, target in [('avif', 'heic'), ('heic', 'avif')]:
            for suffix, plane in [('', 'NV12'), ('-10', 'P010')]:
                src = source_dir / f'nvidia-{codec}{suffix}'
                preset = f'{vendor}-{target}{suffix}'
                inputs = sorted((src / 'encode').glob(f'*.{codec}'))
                if len(inputs) != 2:
                    raise ValueError(f'expected the 5K and 24MP inputs in {src}')
                hashes = [digest(p) for p in inputs]
                refs = json.loads((src / 'decode.json').read_text(encoding='utf-8'))['jobs']
                ref = {j['source_hash']: j for j in refs}
                folder = dst / preset
                folder.mkdir()
                print('Measuring', preset, flush=True)
                trials = [run(exe, preset, inputs, folder, f'trial-{i}') for i in range(rounds)]
                decoded = run(exe, vendor + '-decode', [j['output'] for j in trials[0]], folder, 'decode')
                for path, sha in zip(inputs, hashes):
                    jobs = [next(j for j in group if j['source_hash'] == sha) for group in trials]
                    for j in jobs:
                        method = j['verification']['method']
                        if (j['backend'] != f'{vendor}-{target}' or 'FFmpeg' in j['backend_version']
                                or ('direct ' + plane if direct else 'from RGB8') not in method
                                or 'full decode' not in method):
                            raise ValueError(method)
                    output = next(j for j in decoded if j['source_hash'] == jobs[0]['hash'])
                    if digest(path) != sha or digest(Path(ref[sha]['output'])) != ref[sha]['hash']:
                        raise ValueError('source or reference changed')
                    score = psnr(ref[sha]['output'], output['output'])
                    times = [j['timings']['execute_ms'] for j in jobs]
                    row = dict(preset=preset, source=path.name, sha256=sha, execute_ms=times,
                               median_ms=median(times), rgb_psnr_db=round(score, 3) if score else None)
                    rows.append(row)
                    print(row['source'], times, row['rgb_psnr_db'], flush=True)
    result = dict(executable_sha256=digest(exe), rows=rows)
    (dst / 'results.json').write_text(json.dumps(result, indent=2), encoding='utf-8')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('out', type=Path, help='new directory')
    parser.add_argument('--corpus', type=Path, default=ROOT / 'out/m5-direct-final',
                        help='gpu_roundtrip.py output, used by both binaries')
    parser.add_argument('--exe', type=Path, default=ROOT / 'target/debug/imag2.exe')
    parser.add_argument('--rounds', type=int, default=3)
    parser.add_argument('--rgb-baseline', action='store_true', help='expect the older RGB8 transport')
    args = parser.parse_args()
    if 'IMAG2_FFMPEG' in os.environ or args.rounds < 1:
        parser.error('requires the direct SDK and at least one round')
    measure(args.exe, args.corpus, args.out, args.rounds, not args.rgb_baseline)


if __name__ == '__main__':
    main()
