"""Persist explicit Intel JPEG CLI encode/decode evidence (Pillow + NumPy)."""
import argparse
import hashlib
import json
import subprocess
import sys
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from gpu_alpha_probe import run

ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    exe, out = args.exe.resolve(strict=True), args.out.resolve()
    print(f'Intel JPEG acceptance: {exe}; {out}', flush=True)
    out.mkdir(parents=True, exist_ok=False)
    y, x = np.indices((320, 512))
    reference = np.stack((x * 255 // 511, y * 255 // 319,
                          (x + y) * 255 // 830), axis=2).astype(np.uint8)
    source = out / 'source.png'
    Image.fromarray(reference).save(source)
    source_hash = digest(source)
    encoder = ROOT / 'examples/intel-jpeg.json'
    encode = run(exe, encoder, source, out / 'encoded', out / 'encode.json')
    encoded = Path(encode['output'])
    if encode['backend'] != 'intel-jpeg' or 'oneVPL HW JPEG encode' not in encode['verification']['method']:
        raise ValueError('wrong JPEG encode route')
    encoded_hash = digest(encoded)
    with Image.open(encoded) as image:
        software = np.asarray(image.convert('RGB'), dtype=np.int16)
    encode_error = np.abs(software - reference.astype(np.int16))
    if software.shape != reference.shape or encode_error.mean() > 3:
        raise ValueError('independent JPEG encode readback failed')
    # Reuse the public Intel PNG decode preset, which also routes JPEG sources.
    decode = run(exe, ROOT / 'examples/intel-decode.json', encoded,
                 out / 'decoded', out / 'decode.json')
    if decode['backend'] != 'intel-jpeg' or 'oneVPL HW JPEG decode' not in decode['verification']['method']:
        raise ValueError('wrong JPEG decode route')
    with Image.open(decode['output']) as image:
        actual = np.asarray(image.convert('RGB'), dtype=np.int16)
    decode_error = np.abs(actual - software)
    if actual.shape != software.shape or decode_error.max() > 5:
        raise ValueError('hardware decode differs from independent JPEG decoder')
    if digest(source) != source_hash or digest(encoded) != encoded_hash:
        raise ValueError('input changed during decode')
    print('Check explicit GPU doctor status', flush=True)
    with (out / 'doctor.json').open('xb') as stdout, (out / 'doctor.stderr.txt').open('xb') as stderr:
        subprocess.run([str(exe), 'doctor', '--gpu'], check=True, timeout=120,
                       stdout=stdout, stderr=stderr)
    statuses = json.loads((out / 'doctor.json').read_text(encoding='utf-8'))
    status = next(item for item in statuses if item['id'] == 'intel-jpeg')
    if not status['available'] or 'encode: verified' not in status['detail'] or 'decode: verified' not in status['detail']:
        raise ValueError(f'JPEG doctor status is not verified: {status}')
    result = {
        'executable_sha256': digest(exe), 'source_sha256': source_hash,
        'encoded_sha256': encoded_hash, 'encoded_bytes': encoded.stat().st_size,
        'width': 512, 'height': 320, 'quality': 88,
        'encode_rgb_mae': float(encode_error.mean()),
        'encode_rgb_max': int(encode_error.max()),
        'decode_rgb_mae': float(decode_error.mean()),
        'decode_rgb_max': int(decode_error.max()),
        'encode_ms': encode['timings']['execute_ms'],
        'decode_ms': decode['timings']['execute_ms'],
        'encoder': encode['verification']['method'],
        'decoder': decode['verification']['method'],
        'doctor': status,
        'timing_scope': 'single fresh CLI process per task; execution excludes preflight probes; not a throughput comparison',
    }
    (out / 'results.json').write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(f'PASS: {result["encoded_bytes"]} bytes, encode MAE {result["encode_rgb_mae"]:.6f}, decode max {result["decode_rgb_max"]}', flush=True)


if __name__ == '__main__':
    main()
