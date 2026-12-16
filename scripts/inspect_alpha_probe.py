"""Independently inspect NVENC alpha-request streams with FFmpeg software decoders."""
import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path

import numpy as np


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ffmpeg', type=Path, required=True)
    parser.add_argument('--dir', type=Path, required=True)
    args = parser.parse_args()
    root, exe = args.dir.resolve(), args.ffmpeg.resolve(strict=True)
    print(f'Inspecting {root} with {exe}', flush=True)
    reference = np.frombuffer((root / 'reference.gray').read_bytes(), dtype=np.uint8).astype(np.int32)
    rows = []
    for codec in ('obu', 'hevc'):
        for depth in (8, 10):
            source = root / f'nv-{depth}.{codec}'
            log = root / f'{source.name}.headers.log'
            print(f'Header and software Y-plane decode: {source.name}', flush=True)
            with log.open('xb') as stream:
                subprocess.run([str(exe), '-hide_banner', '-loglevel', 'info', '-i', str(source),
                                '-map', '0:v:0', '-c:v', 'copy', '-bsf:v', 'trace_headers',
                                '-f', 'null', '-'], stdout=subprocess.DEVNULL, stderr=stream,
                               timeout=30, check=True)
            fields = {}
            for line in log.read_text(encoding='utf-8', errors='replace').splitlines():
                match = re.search(r'\b(mono_chrome|chroma_format_idc|color_range|video_full_range_flag|high_bitdepth|bit_depth_luma_minus8)\s+.*=\s*(\d+)\s*$', line)
                if match:
                    key, value = match[1], int(match[2])
                    if key in fields and fields[key] != value:
                        raise ValueError(f'conflicting sequence field: {key}')
                    fields[key] = value
            required = ({'mono_chrome', 'color_range', 'high_bitdepth'} if codec == 'obu'
                        else {'chroma_format_idc', 'video_full_range_flag', 'bit_depth_luma_minus8'})
            if not required <= fields.keys():
                raise ValueError(f'missing sequence fields: {required - fields.keys()}')
            actual_depth = (10 if fields['high_bitdepth'] else 8) if codec == 'obu' else 8 + fields['bit_depth_luma_minus8']
            if actual_depth != depth:
                raise ValueError(f'encoded depth mismatch: {actual_depth} != {depth}')
            output = root / f'{source.name}.y.raw'
            with (root / f'{source.name}.decode.log').open('xb') as stream:
                subprocess.run([str(exe), '-hide_banner', '-v', 'error', '-n', '-hwaccel', 'none',
                                '-i', str(source), '-frames:v', '1', '-vf', 'extractplanes=y',
                                '-pix_fmt', 'gray' if depth == 8 else 'gray10le', '-f', 'rawvideo',
                                str(output)], stdout=subprocess.DEVNULL, stderr=stream,
                               timeout=30, check=True)
            actual = np.frombuffer(output.read_bytes(), dtype=np.uint8 if depth == 8 else '<u2').astype(np.int32)
            if actual.shape != reference.shape:
                raise ValueError('decoded plane size mismatch')
            expected = reference if depth == 8 else reference * 4 + reference // 64
            errors = np.abs(actual - expected)
            row = dict(codec=codec, depth=depth, fields=fields, bytes=source.stat().st_size,
                       actual_monochrome=(fields['mono_chrome'] == 1 if codec == 'obu' else fields['chroma_format_idc'] == 0),
                       sha256=hashlib.sha256(source.read_bytes()).hexdigest(),
                       max_error_native=int(errors.max()), mae_native=float(errors.mean()),
                       zero_region_range=[int(actual.reshape(320, 512)[:, :64].min()), int(actual.reshape(320, 512)[:, :64].max())],
                       opaque_region_range=[int(actual.reshape(320, 512)[:, 64:128].min()), int(actual.reshape(320, 512)[:, 64:128].max())])
            rows.append(row)
            print(json.dumps(row), flush=True)
    (root / 'inspection.json').write_text(json.dumps({'ffmpeg_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
                                                    'rows': rows}, indent=2), encoding='utf-8')


if __name__ == '__main__':
    main()
