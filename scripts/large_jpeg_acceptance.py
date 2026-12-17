"""Reproduce large JPEG admission failures and verify budgeted JXL/8K AVIF routes.

Uses the user's original only as read-only input. Outputs/logs require a new directory.
Pillow independently reads the source header and fully decodes each AVIF output.
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import warnings

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    with Path(path).open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('--exe', type=Path, default=ROOT / 'target/release/imag2.exe')
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    source, exe = args.source.resolve(strict=True), args.exe.resolve(strict=True)
    out = args.out.resolve()
    print(f'Large JPEG acceptance: {ascii(str(source))}; {exe}; {out}', flush=True)
    out.mkdir(parents=True, exist_ok=False)
    before = {'source': digest(source), 'executable': digest(exe)}
    with warnings.catch_warnings():
        warnings.simplefilter('ignore', Image.DecompressionBombWarning)
        with Image.open(source) as image:
            size, mode = image.size, image.mode
            profile = image.info.get('icc_profile', b'')
            source_info = {
                'width': size[0], 'height': size[1], 'pixels': size[0] * size[1],
                'mode': mode, 'progressive': bool(image.info.get('progressive')),
                'icc_bytes': len(profile), 'icc_sha256': hashlib.sha256(profile).hexdigest(),
                'bytes': source.stat().st_size,
            }
    if size != (8742, 11656):
        raise ValueError('This acceptance matrix expects the original 8742x11656 sample')
    results = {'source': source_info, 'hashes_before': before, 'cases': []}

    def persist():
        (out / 'results.json').write_text(
            json.dumps(results, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')

    def run(name, workflow, expected, extra=(), input_path=source):
        print(f'  {name}: expect {expected}', flush=True)
        directory = out / name
        directory.mkdir()
        report_path = directory / 'report.json'
        command = [str(exe), 'run', '--workflow', str(ROOT / 'examples' / workflow),
                   str(input_path), '--output', str(directory / 'exports'),
                   '--workers', '1', '--backend-threads', '2', '--report', str(report_path), *extra]
        with (directory / 'stdout.txt').open('xb') as stdout, (directory / 'stderr.txt').open('xb') as stderr:
            proc = subprocess.run(command, cwd=ROOT, stdout=stdout, stderr=stderr, timeout=300, check=False)
        report = json.loads(report_path.read_text(encoding='utf-8'))
        job, = report['jobs']
        case = {'name': name, 'command': command, 'exit_code': proc.returncode,
                'state': job['state'], 'error': job['error'], 'backend': job['backend'],
                'verification': job['verification'], 'timings': job['timings'],
                'output': job['output'], 'sha256': job['hash']}
        results['cases'].append(case)
        persist()
        if expected == 'succeeded':
            if proc.returncode != 0 or job['state'] != expected:
                raise ValueError(f'{name}: unexpected failure: {job["error"]}')
            if digest(job['output']) != job['hash']:
                raise ValueError(f'{name}: committed output hash differs from report')
        elif proc.returncode != 1 or job['error']['code'] != expected:
            raise ValueError(f'{name}: expected {expected}, got {job["error"]}')
        elif Path(job['output']).exists():
            raise ValueError(f'{name}: failed job left a committed output')
        return case

    raised = ('--max-pixels', '120000000')
    budgeted = (*raised, '--memory-mb', '12288')
    for workflow in ['jpeg-to-jxl.json', 'nvidia-avif.json', 'intel-avif.json', 'nvidia-avif-8k.json']:
        case = run('default-' + Path(workflow).stem, workflow, 'budget_exceeded')
        if '101896752' not in case['error']['message'] or '--max-pixels' not in case['error']['message']:
            raise ValueError('pixel error lacks actual source count and setting hint')
    run('jxl-pixels-only', 'jpeg-to-jxl.json', 'budget_exceeded', raised)
    for vendor in ['nvidia', 'intel']:
        case = run(vendor + '-original-size', vendor + '-avif.json', 'unsupported_format', raised)
        if '8742×11656' not in case['error']['message']:
            raise ValueError('hardware error lacks actual dimensions')
    encoded = run('jxl-budgeted', 'jpeg-to-jxl.json', 'succeeded', budgeted)
    restored = run('jpeg-restored', 'jxl-to-jpeg.json', 'succeeded', budgeted, Path(encoded['output']))
    results['jpeg_restored_byte_equal'] = digest(restored['output']) == before['source']
    if not results['jpeg_restored_byte_equal']:
        raise ValueError('JPEG restoration differs from original bytes')
    for vendor in ['nvidia', 'intel']:
        case = run(vendor + '-fit-8k', vendor + '-avif-8k.json', 'succeeded', budgeted)
        if case['backend'] != vendor + '-avif':
            raise ValueError('AVIF did not use the explicitly selected hardware backend')
        with Image.open(case['output']) as image:
            image.load()
            case['pillow_output'] = {'width': image.width, 'height': image.height, 'mode': image.mode}
            if image.size != (6144, 8192):
                raise ValueError('AVIF dimensions differ from explicit resize')
        case['output_bytes'] = Path(case['output']).stat().st_size
        persist()
    results['hashes_after'] = {'source': digest(source), 'executable': digest(exe)}
    results['inputs_unmodified'] = results['hashes_after'] == before
    results['jxl_output_bytes'] = Path(encoded['output']).stat().st_size
    results['scope'] = ('One real 101.9MP progressive JPEG; JXL byte restoration; explicit CPU RGB/sRGB resize '
                        'then hardware AVIF, independent production full decode and Pillow full decode. '
                        'Single-run timings are diagnostic, not a benchmark. Admission peak_memory_bytes '
                        'in CLI reports is a reservation estimate, not measured process memory.')
    persist()
    if not results['inputs_unmodified']:
        raise ValueError('source or executable changed during acceptance')
    print(f'PASS: {len(results["cases"])} cases; JPEG bytes restored; both 8K AVIF outputs decoded', flush=True)


if __name__ == '__main__':
    main()
