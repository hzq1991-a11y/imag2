"""Check lossless CFA transport and all TIFF orientations against a single sensor capture.

Run from imag2 with python -B scripts/dng_orientation_check.py --exe out/v24-portable/imag2.exe
Needs the known vivo file, numpy, Pillow and the existing out/m4-tools imagecodecs/tifffile.
Only disposable fixture copies are edited. The generated compressed sample is a test fixture.
"""
from pathlib import Path
import argparse
import hashlib
import json
import os
import struct
import subprocess
import sys
import tempfile

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'out/m4-tools'))
import imagecodecs
import tifffile

SOURCE = ROOT / 'IMG_20250412_122548.dng'
ORIGINAL = '327c78e2858cd3e9226fd107c1058914a6bc2e776a120a8efc0b2ffdd0980322'
T = Image.Transpose
TRANSFORMS = [None, T.FLIP_LEFT_RIGHT, T.ROTATE_180, T.FLIP_TOP_BOTTOM,
              T.TRANSPOSE, T.ROTATE_270, T.TRANSVERSE, T.ROTATE_90]


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def fixtures(folder):
    if digest(SOURCE) != ORIGINAL:
        raise ValueError('The fixture generator requires the original vivo capture')
    plain = bytearray(SOURCE.read_bytes())
    with tifffile.TiffFile(SOURCE) as doc:
        page = doc.pages[0]
        raw = page.asarray()
        pos = page.tags[274].valueoffset
        # Keep the sensor rows in a single-channel SOF3 stream.
        encoded = imagecodecs.ljpeg_encode(raw, bitspersample=16)
        unpacked = imagecodecs.ljpeg_decode(encoded).reshape(raw.shape)
        if not np.array_equal(raw, unpacked):
            raise ValueError('LJPEG sample mismatch')
        compressed = plain[:page.dataoffsets[0]]
        for tag, value in [(259, 7), (273, len(compressed)), (278, raw.shape[0]), (279, len(encoded))]:
            field = page.tags[tag]
            # Collapse the LONG strip arrays to single inline LONG values.
            if tag in (273, 279):
                struct.pack_into('<HII', compressed, field.offset + 2, 4, 1, value)
            else:
                struct.pack_into('<H' if field.dtype == 3 else '<I', compressed, field.valueoffset, value)
        compressed.extend(encoded)
    for kind, body in [('raw', plain), ('sof3', compressed)]:
        for orientation in range(1, 9):
            struct.pack_into('<H', body, pos, orientation)
            path = folder / f'{kind}-{orientation}.dng'
            path.write_bytes(body)
            with tifffile.TiffFile(path) as doc:
                page = doc.pages[0]
                if page.tags[274].value != orientation or page.shape != raw.shape:
                    raise ValueError('Invalid fixture header')
                if kind == 'sof3' and orientation == 1:
                    start = page.dataoffsets[0]
                    block = path.read_bytes()[start:start + page.databytecounts[0]]
                    if page.compression != 7 or not np.array_equal(imagecodecs.ljpeg_decode(block).reshape(raw.shape), raw):
                        raise ValueError('Invalid compressed CFA payload')
            yield path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    work = Path(tempfile.mkdtemp(prefix='v24-orientation-', dir=ROOT / 'out'))
    print('DNG orientation test', work, flush=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith('IMAG2_')}
    env['PATH'] = str(Path(env['SYSTEMROOT']) / 'System32')
    for key in ('APPDATA', 'LOCALAPPDATA'):
        (work / key).mkdir()
        env[key] = str(work / key)
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        sources = list(fixtures(Path(tmp)))
        hashes = {p.stem: digest(p) for p in sources}
        report = work / 'run.json'
        with (work / 'log.txt').open('wb') as log:
            result = subprocess.run([exe, 'run', '--workflow', ROOT / 'examples/srgb-png.json',
                                     '--report', report, '--output', Path(tmp) / 'output', *sources],
                                    cwd=exe.parent, env=env, stdout=log, stderr=log, timeout=150)
        rows = json.loads(report.read_text(encoding='utf-8'))['jobs']
        jobs = {Path(row['source']).stem: row for row in rows}
        if len(rows) != 16 or jobs.keys() != hashes.keys():
            raise RuntimeError('Unexpected jobs')
        with Image.open(jobs['raw-1']['output']) as first:
            reference = first.convert('RGB')
        if reference.size != (4096, 3072):
            raise ValueError('Unexpected sensor geometry')
        summary = []
        for key, job in sorted(jobs.items()):
            item = {'key': key, 'error': job['error'], 'match': False}
            if job['state'] == 'succeeded':
                transform = TRANSFORMS[int(key[-1])-1]
                expected = reference if transform is None else reference.transpose(transform)
                path = Path(job['output'])
                with Image.open(path) as im:
                    item['size'] = im.size
                    item['match'] = (im.size == expected.size and bool(im.info.get('icc_profile'))
                                     and im.getexif().get(274, 1) == 1 and digest(path) == job['hash']
                                     and job['source_hash'] == hashes[key]
                                     and im.convert('RGB').tobytes() == expected.tobytes())
            print(key, item.get('size'), item['match'], item['error'], flush=True)
            summary.append(item)
        unchanged = digest(SOURCE) == ORIGINAL and all(digest(p) == hashes[p.stem] for p in sources)
        ok = result.returncode == 0 and unchanged and all(r['match'] for r in summary)
        evidence = dict(exe_sha256=digest(exe), source_sha256=ORIGINAL, sources_unchanged=unchanged,
                        sensor_samples=4096*3072, rows=summary, ok=ok)
        (work / 'summary.json').write_text(json.dumps(evidence, indent=2), encoding='utf-8')
        return int(not ok)


if __name__ == '__main__':
    sys.exit(main())
