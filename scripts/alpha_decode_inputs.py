"""Generate larger canonical HEIC alpha inputs for decode-only comparisons."""
import json
import subprocess
from pathlib import Path
import numpy as np
from PIL import Image

root = Path(__file__).resolve().parents[1]
out = root / 'out/v33-alpha-large'
print(f'Generate alpha benchmark inputs: {out}', flush=True)
out.mkdir(exist_ok=False)
y, x = np.indices((1152, 2048))
a = np.empty((1152, 2048, 4), dtype=np.uint8)
a[:, :, 0] = x * 255 // 2047
a[:, :, 1] = y * 255 // 1151
a[:, :, 2] = (x + y) * 255 // 3198
a[:, :, 3] = np.where(x < 256, 0, np.where(x < 512, 255, (x // 4 + y // 8) % 256))
source = out / 'rgba.png'
Image.fromarray(a).save(source)
for depth in (8, 10):
    graph = json.loads((root / f'examples/nvidia-heic{"-10" if depth == 10 else ""}.json').read_text(encoding='utf-8'))
    for node in graph['nodes']:
        if node['kind']['type'] == 'export':
            node['kind']['export']['metadata'] = 'strip'
            node['kind']['export']['color'] = 'unmanaged'
    preset = out / f'encode-{depth}.json'
    preset.write_text(json.dumps(graph, indent=2), encoding='utf-8')
    print(f'Encode 2048x1152 {depth}-bit HEIC alpha', flush=True)
    subprocess.run([str(root / 'target/debug/imag2.exe'), 'run', '--workflow', str(preset), '--workers', '1', '--memory-mb', '2048', '--output', str(out / f'heic-{depth}'), '--report', str(out / f'report-{depth}.json'), str(source)], check=True, timeout=90, stdout=subprocess.DEVNULL)
