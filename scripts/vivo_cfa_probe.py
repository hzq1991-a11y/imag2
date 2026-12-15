"""Lossless compression experiment for one known vivo DNG. JXL+CFA is experimental.

python -B scripts/vivo_cfa_probe.py
python -B scripts/vivo_cfa_probe.py --restore COPY.dng --output NEW.dng
Use only on this script's own copies. Needs NumPy, tifffile and imagecodecs.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import struct
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from dng_color_check import ROOT, digest, export, workflow, tifffile, np
import imagecodecs

NAME = 'IMG_20250412_122548'
SOURCE = ROOT / (NAME + '.dng')
SHA = '327c78e2858cd3e9226fd107c1058914a6bc2e776a120a8efc0b2ffdd0980322'
START = 26072
SHAPE = (3072, 4096)


def build(original, raw, mode):
    # Leave the original prefix in place. Only redirect the first IFD pointer.
    # The new directory shares the original non-raster out-of-line values.
    n, = struct.unpack_from('<H', original, 8)
    records = {struct.unpack_from('<H', original, i)[0]: original[i:i+12]
               for i in range(10, 10 + n * 12, 12)}

    def integer(tag, kind, value):
        records[tag] = struct.pack('<HHII', tag, kind, 1, value)

    if mode == 'sof3':
        payload = imagecodecs.ljpeg_encode(raw, bitspersample=16)
        integer(259, 3, 7)
    else:
        if mode == 'experimental-jxl-planes':
            raw = raw.reshape(1536, 2, 2048, 2).transpose(1, 0, 3, 2).copy().reshape(SHAPE)
            integer(50975, 3, 2)
            integer(52547, 3, 2)
        version = bytes([1, 7, int(52547 in records), 0])
        for tag in (50706, 50707):
            records[tag] = struct.pack('<HHI4s', tag, 1, 4, version)
        integer(259, 3, 52546)
        payload = imagecodecs.jpegxl_encode(raw, lossless=True, bitspersample=16, effort=9,
                                            usecontainer=False, numthreads=12)
    offset = START + 6 + len(records) * 12
    integer(273, 4, offset)
    integer(278, 4, SHAPE[0])
    integer(279, 4, len(payload))
    directory = struct.pack('<H', len(records)) + b''.join(records[k] for k in sorted(records)) + bytes(4)
    if START + len(directory) != offset:
        raise ValueError('Unexpected IFD layout')
    return original[:4] + struct.pack('<I', START) + original[8:START] + directory + payload


def recover(path):
    # Only for locally generated copies of the pinned capture.
    if path.stat().st_size > 32 * 1024**2:
        raise ValueError('Unexpected copy size')
    data = path.read_bytes()
    if data[:8] != b'II*\0' + struct.pack('<I', START):
        raise ValueError('Not a probe output')
    with tifffile.TiffFile(path) as doc:
        p, = doc.pages
        if (p.shape, p.bitspersample, int(p.photometric), p.tags[33422].value) != (SHAPE, 16, 32803, bytes([2,1,1,0])):
            raise ValueError('Unexpected CFA layout')
        offset, = p.dataoffsets
        size, = p.databytecounts
        if offset + size != len(data):
            raise ValueError('Invalid strip extent')
        if p.compression == 52546:
            raw = imagecodecs.jpegxl_decode(data[offset:], numthreads=12)
        elif p.compression == 7:
            raw = imagecodecs.ljpeg_decode(data[offset:])
        else:
            raise ValueError('Unexpected compression')
        if raw.shape != SHAPE or raw.dtype != np.uint16:
            raise ValueError('Unexpected decoded layout')
        if 52547 in p.tags:
            if p.tags[52547].value != 2 or p.tags[50975].value != 2:
                raise ValueError('Unexpected interleave factors')
            mosaic = np.empty_like(raw)
            for r in range(2):
                for c in range(2):
                    mosaic[r::2, c::2] = raw[r*1536:(r+1)*1536, c*2048:(c+1)*2048]
            raw = mosaic
    result = data[:4] + struct.pack('<I', 8) + data[8:START] + raw.astype('<u2', copy=False).tobytes()
    if hashlib.sha256(result).hexdigest() != SHA:
        raise ValueError('Restored file failed SHA-256')
    return result


def write_new(path, data):
    with path.open('xb') as stream:
        stream.write(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--restore', type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--exe', type=Path, default=ROOT / 'out/v26-portable/imag2.exe')
    args = parser.parse_args()
    if args.restore or args.output:
        if not (args.restore and args.output):
            parser.error('Specify both --restore and --output')
        write_new(args.output, recover(args.restore))
        print('Restored', args.output, digest(args.output))
        return
    exe = args.exe.resolve(strict=True)
    work = Path(tempfile.mkdtemp(dir=ROOT / 'out', prefix='v27-vivo-'))
    print('Testing', SOURCE, 'in', work, flush=True)
    original = SOURCE.read_bytes()
    if hashlib.sha256(original).hexdigest() != SHA:
        raise ValueError('Expected the known unmodified vivo capture')
    raw = np.frombuffer(original, dtype='<u2', offset=START).reshape(SHAPE)
    env = {k: v for k, v in os.environ.items() if not k.startswith('IMAG2_')}
    env['PATH'] = str(Path(env['SYSTEMROOT']) / 'System32')
    for key in ('APPDATA', 'LOCALAPPDATA'):
        (work / key).mkdir()
        env[key] = str(work / key)
    flow = work / 'linear.json'
    flow.write_text(json.dumps(workflow(False)), encoding='utf-8')
    ref = export(exe, env, work / 'reference', flow, SOURCE, SHA)
    baseline = tifffile.imread(ref['file'])
    rows = {}
    summary = dict(original_bytes=len(original), original_sha256=SHA, samples=raw.size,
                   script=digest(Path(__file__)), libjxl=imagecodecs.jpegxl_version(),
                   exe=digest(exe), reference=ref, results=rows)
    for mode in ('sof3', 'experimental-jxl', 'experimental-jxl-planes'):
        path = work / f'{NAME}_{mode}.dng'
        print('Encoding', mode, flush=True)
        write_new(path, build(original, raw, mode))
        restored = recover(path)
        if restored != original:
            raise ValueError('Byte comparison failed')
        size = path.stat().st_size
        row = rows[mode] = dict(file=path.name, sha256=digest(path), bytes=size,
                                saved_percent=100*(1-size/len(original)), restored_sha256=hashlib.sha256(restored).hexdigest(),
                                unequal_raw_samples=0, byte_exact_restore=True)
        result = row['development'] = export(exe, env, work / mode, flow, path, row['sha256'])
        if 'file' in result:
            image = tifffile.imread(result['file'])
            result['shape'] = image.shape
            result['matches_source'] = bool(np.array_equal(image, baseline))
        print(mode, size, 'restored exactly', result, flush=True)
        summary['source_unchanged'] = digest(SOURCE) == SHA
        (work / 'report.json').write_text(json.dumps(summary, indent=2), encoding='utf-8')
        if not summary['source_unchanged']:
            raise ValueError('Source changed')


if __name__ == '__main__':
    main()
