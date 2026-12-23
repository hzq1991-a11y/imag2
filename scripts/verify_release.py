"""Validate a release ZIP using only its extracted runtimes and generated input."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time
import zipfile
from PIL import Image


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive', type=Path)
    parser.add_argument('destination', type=Path)
    args = parser.parse_args()
    archive = args.archive.resolve(strict=True)
    root = args.destination.resolve()
    print(f'Verifying {archive} in {root}', flush=True)
    root.mkdir(parents=True, exist_ok=False)
    package = root / 'package'
    with zipfile.ZipFile(archive) as z:
        names = z.namelist()
        assert len(names) == len(set(names))
        assert z.testzip() is None
        assert not any(Path(n).is_absolute() or '..' in Path(n).parts for n in names)
        assert not any(n.lower().endswith(('.dng', '.raw')) or n.startswith(('out/', 'target/')) for n in names)
        z.extractall(package)
    project = Path(__file__).resolve().parents[1]
    for name in ('imag2.exe', 'imag2-desktop.exe'):
        assert (package / name).read_bytes() == (project / 'target/release' / name).read_bytes()
    env = dict(os.environ, PATH=str(Path(os.environ['SystemRoot']) / 'System32'), LOCALAPPDATA=str(root / 'local'), APPDATA=str(root / 'roaming'))
    for key in list(env):
        if key.startswith('IMAG2_') or key in ('VIPSHOME', 'VIPS_PATH'):
            env.pop(key)
    exe = package / 'imag2.exe'

    def run(label, arguments, expected=0):
        print(label, flush=True)
        with (root / f'{label}.json').open('xb') as out, (root / f'{label}.log').open('xb') as err:
            result = subprocess.run([str(exe), *map(str, arguments)], cwd=package, env=env, stdout=out, stderr=err, timeout=120)
        assert result.returncode == expected, (label, result.returncode)
        return json.loads((root / f'{label}.json').read_text(encoding='utf-8'))

    doctor = run('doctor', ['doctor'])
    dependencies = run('deps', ['deps'])
    missing_required = [item['name'] for item in dependencies['items'] if item.get('required') and not item.get('available')]
    assert not missing_required and not dependencies.get('message'), (missing_required, dependencies.get('message'))
    jpegli_item = next(item for item in dependencies['items'] if item['name'] == 'jpegli')
    assert jpegli_item['available'] and jpegli_item['version'] == '0.12.0', jpegli_item
    source = root / 'input.png'
    Image.new('RGBA', (512, 320), (40, 100, 180, 128)).save(source)
    source_hash = hashlib.sha256(source.read_bytes()).hexdigest()
    software = run('software', ['run', '--workflow', package / 'examples/srgb-png.json', source, '--output', root / 'png'])
    assert software['summary']['succeeded'] == 1
    jpegli = run('jpegli', ['run', '--workflow', package / 'examples/jpegli-photo.json', source, '--output', root / 'jpegli'])
    assert jpegli['summary']['succeeded'] == 1, jpegli
    jpegli_output = Path(jpegli['jobs'][0]['output'])
    assert jpegli_output.is_file() and jpegli_output.suffix.lower() == '.jpg'
    with Image.open(jpegli_output) as image:
        assert image.format == 'JPEG' and image.mode == 'RGB' and image.size == (512, 320)
        image.load()
    rows = []
    for vendor in ('nvidia', 'intel'):
        workflow = json.loads((package / f'examples/{vendor}-heic.json').read_text(encoding='utf-8'))
        path = root / f'{vendor}-workflow.json'
        path.write_text(json.dumps(workflow, indent=2), encoding='utf-8')
        report = run(vendor, ['run', '--workflow', path, source, '--output', root / vendor])
        assert report['summary']['succeeded'] == 1, report
        job = report['jobs'][0]
        assert 'alpha' in job['verification']['method']
        decoded = run(vendor + '-decode', ['run', '--workflow', package / f'examples/{vendor}-decode.json', job['output'], '--output', root / (vendor + '-decoded')])
        assert decoded['summary']['succeeded'] == 1
        with Image.open(decoded['jobs'][0]['output']) as image:
            assert image.mode == 'RGBA' and image.size == (512, 320)
            extrema = image.getchannel('A').getextrema()
            assert max(abs(x - 128) for x in extrema) <= 4
        rows.append({'vendor': vendor, 'verification': job['verification']['method'], 'alpha_extrema': extrema})
    assert hashlib.sha256(source.read_bytes()).hexdigest() == source_hash
    print('desktop startup', flush=True)
    with (root / 'desktop.log').open('xb') as log:
        process = subprocess.Popen([str(package / 'imag2-desktop.exe')], cwd=package, env=env, stdout=log, stderr=log)
        try:
            time.sleep(5)
            assert process.poll() is None, ('desktop exited', process.returncode)
        finally:
            if process.poll() is None:
                process.terminate()
            process.wait(timeout=15)
    result = {'archive': str(archive), 'bytes': archive.stat().st_size, 'entries': len(names), 'sha256': hashlib.sha256(archive.read_bytes()).hexdigest(), 'software_succeeded': 1, 'jpegli_succeeded': 1, 'jpegli_available': jpegli_item['available'], 'dependencies_message': dependencies.get('message'), 'hardware': rows, 'desktop_alive_after_seconds': 5, 'doctor': doctor}
    (root / 'verification.json').write_text(json.dumps(result, indent=2), encoding='utf-8')
    print(json.dumps({k: result[k] for k in ('bytes', 'entries', 'sha256', 'software_succeeded', 'desktop_alive_after_seconds')}), flush=True)


if __name__ == '__main__':
    main()
