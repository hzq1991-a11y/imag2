"""Recover only IMG_20250412_122548_experimental-jxl-planes.dng from this experiment.
Requires Python 3.10+ and djxl 0.13.0. Only the SHA-256 verified output is written.
Usage: python restore_vivo.py INPUT.dng NEW.dng [--djxl PATH_TO_DJXL]
"""
import argparse
import hashlib
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

ARCHIVE = '47cd188fe307a17f4dd1b40a6294469b0f47c2621998132461f81050299faf6b'
ORIGINAL = '327c78e2858cd3e9226fd107c1058914a6bc2e776a120a8efc0b2ffdd0980322'
PGM = b'P5\n4096 3072\n65535\n'


def restore(source, output, decoder):
    print('Reading', source, flush=True)
    if source.stat().st_size != 12632514:
        raise ValueError('Expected the specific 12,632,514-byte grouped JXL copy')
    data = source.read_bytes()
    if hashlib.sha256(data).hexdigest() != ARCHIVE:
        raise ValueError('Unexpected archive SHA-256. This tool is for one verified copy only.')
    ifd, = struct.unpack_from('<I', data, 4)
    count, = struct.unpack_from('<H', data, ifd)
    start = ifd + 2 + 12 * count + 4
    with tempfile.TemporaryDirectory() as tmp:
        packed, pgm = Path(tmp) / 'raw.jxl', Path(tmp) / 'raw.pgm'
        packed.write_bytes(data[start:])
        subprocess.run([decoder, packed, pgm, '--bits_per_sample=16'], check=True, timeout=60)
        image = pgm.read_bytes()
    if not image.startswith(PGM) or len(image) != len(PGM) + 4096*3072*2:
        raise ValueError('Unexpected PGM layout. Use djxl 0.13.0.')
    # Reassemble even/odd sensor rows and columns, converting big-endian PGM
    # samples back to little-endian TIFF. The old IFD is still at offset 8.
    pixels = bytearray(4096*3072*2)
    for y in range(3072):
        row = len(PGM) + ((y % 2) * 1536 + y // 2) * 8192
        for x in (0, 1):
            src = row + x * 4096
            dst = y * 8192 + x * 2
            pixels[dst:(y+1)*8192:4] = image[src+1:src+4096:2]
            pixels[dst+1:(y+1)*8192:4] = image[src:src+4096:2]
    original = data[:4] + struct.pack('<I', 8) + data[8:ifd] + pixels
    if hashlib.sha256(original).hexdigest() != ORIGINAL:
        raise ValueError('Decoded content failed the original file SHA-256 check')
    with output.open('xb') as stream:
        stream.write(original)
    if hashlib.sha256(output.read_bytes()).hexdigest() != ORIGINAL:
        raise OSError('Restored file failed read-back verification')
    print('Verified', output, ORIGINAL)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--djxl', type=Path)
    args = parser.parse_args()
    bundled = Path(__file__).resolve().parents[1] / 'third_party/libjxl-0.13.0/x64-windows/bin/djxl.exe'
    decoder = args.djxl or (bundled if bundled.is_file() else shutil.which('djxl'))
    if not decoder:
        parser.error('Pass --djxl pointing to the JPEG XL decoder')
    restore(args.source, args.output, decoder)
