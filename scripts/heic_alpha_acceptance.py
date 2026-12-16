"""Persist native HEIC alpha CLI acceptance evidence for NVIDIA/Intel 8/10 bit."""
import argparse
import hashlib
import json
import sys
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from gpu_alpha_probe import run, workflow


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    exe, root = args.exe.resolve(strict=True), args.out.resolve()
    print(f'HEIC alpha acceptance: {exe}; {root}', flush=True)
    root.mkdir(parents=True, exist_ok=False)
    y, x = np.indices((320, 512))
    rgba = np.empty((320, 512, 4), dtype=np.uint8)
    rgba[:, :, 0] = x % 256
    rgba[:, :, 1] = y % 256
    rgba[:, :, 2] = (x * 3 + y * 7) % 256
    rgba[:, :, 3] = np.where(x < 64, 0, np.where(x < 128, 255,
        np.where(x < 384, x - 128, ((x // 8 + y // 8) % 2) * 255)))
    source = root / 'rgba.png'
    Image.fromarray(rgba).save(source)
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    result = {'source_sha256': digest, 'executable_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(), 'rows': []}
    for vendor in ('nvidia', 'intel'):
        for depth in (8, 10):
            work = root / f'{vendor}-{depth}'
            work.mkdir()
            preset = workflow(vendor, 'heic', depth)
            preset['nodes'][-1]['kind']['export']['encoder']['quality'] = 45
            preset_path = work / 'workflow.json'
            preset_path.write_text(json.dumps(preset, indent=2), encoding='utf-8')
            encoded = run(exe, preset_path, source, work / 'encoded', work / 'encode.json')
            decoder = exe.parents[2] / f'examples/{vendor}-decode.json'
            decoded = run(exe, decoder, Path(encoded['output']), work / 'decoded', work / 'decode.json')
            with Image.open(decoded['output']) as image:
                if image.mode != 'RGBA':
                    raise ValueError(f'alpha missing: {image.mode}')
                actual = np.array(image)
            if actual.shape != rgba.shape:
                raise ValueError('geometry mismatch')
            delta = np.abs(actual[:, :, 3].astype(np.int16) - rgba[:, :, 3].astype(np.int16))
            if delta.max() > 4 or delta.mean() > .5:
                raise ValueError('alpha tolerance exceeded')
            method = encoded['verification']['method']
            if 'dual-item' not in method or 'alpha' not in method or encoded['backend'] != f'{vendor}-heic':
                raise ValueError('wrong route')
            row = {'vendor': vendor, 'depth': depth, 'bytes': Path(encoded['output']).stat().st_size,
                   'sha256': hashlib.sha256(Path(encoded['output']).read_bytes()).hexdigest(),
                   'rgba8_alpha_max': int(delta.max()), 'rgba8_alpha_mae': float(delta.mean()),
                   'encode_ms': encoded['timings']['execute_ms'], 'verification': method,
                   'decoder': decoded['verification']['method']}
            result['rows'].append(row)
            print(f'{vendor} {depth}: alpha max={row["rgba8_alpha_max"]} MAE={row["rgba8_alpha_mae"]:.6f}', flush=True)
    if hashlib.sha256(source.read_bytes()).hexdigest() != digest:
        raise ValueError('source changed')
    (root / 'results.json').write_text(json.dumps(result, indent=2), encoding='utf-8')


if __name__ == '__main__':
    main()
