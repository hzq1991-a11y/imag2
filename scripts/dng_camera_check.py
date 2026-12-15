"""Cross-check inspect-dng against tifffile and independently unpack two CC0 CFA captures.

Run from imag2 with python -B scripts/dng_camera_check.py --exe out/v26-portable/imag2.exe
Requires the six local fixtures listed in docs/DNG-JXL.md. Never edits the sources.
"""
import argparse
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from dng_color_check import ROOT, SOURCES, digest, export, read16, tifffile, workflow, np
import imagecodecs

CFA = {
    'pixel4xl': '0c03a6c93b4b8593cd0e4426166e6389710007238b82eb23861ef191322f0c54',
    'pentax-k7': 'f441c36678dfca4f38e25a580f4f8485d78d8067a054153bc36be71e56c92386',
}
ROOT_TAGS = [271, 272, 274, 50708, 50728, 50729]
RAW_TAGS = [33421, 33422, 50713, 50714, 50717, 50718, 50719, 50720, 50829]


def fields(page, codes):
    result = {}
    for code in codes:
        if code not in page.tags:
            continue
        tag = page.tags[code]
        value = tag.value
        if tag.dtype == 2:
            # tifffile strips Pentax space padding. Check the wire text too.
            with Path(page.parent.filehandle.path).open('rb') as source:
                source.seek(tag.valueoffset)
                text = source.read(tag.count).rstrip(b'\0').decode('ascii')
            if text.rstrip(' ') != value:
                raise ValueError('Unexpected camera name normalization')
            value = text
        elif tag.dtype == 5:
            value = np.asarray(value).reshape(-1, 2).tolist()
        else:
            value = list(value) if isinstance(value, (tuple, bytes)) else [int(value)]
        result[tag.name] = value
    return result


def expected(root, raw):
    exif = root.tags[34665].value if 34665 in root.tags else {}
    values = {k: [list(exif[k])] for k in ('ExposureTime', 'FNumber', 'FocalLength') if k in exif}
    if 'ISOSpeedRatings' in exif:
        values['PhotographicSensitivity'] = [exif['ISOSpeedRatings']]
    return dict(ifd0=fields(root, ROOT_TAGS), exif=values, raw=fields(raw, RAW_TAGS), issues=[])


def unpack(source, page, order, folder):
    # Fixed-hash fixtures only. Preserve the IFD graph and all other offsets.
    body = bytearray(source.read_bytes())
    bits = page.bitspersample
    height, width = page.shape
    th, tw = (page.tilelength, page.tilewidth) if page.is_tiled else (height, width)
    offsets, counts = (324, 325) if page.is_tiled else (273, 279)
    struct.pack_into(order + 'H', body, page.tags[259].valueoffset, 1)
    if len(body) % 2:
        body.append(0)
    mosaic = np.empty(page.shape, dtype=np.uint16)
    for i, (start, size) in enumerate(zip(page.dataoffsets, page.databytecounts, strict=True)):
        block = imagecodecs.ljpeg_decode(bytes(body[start:start + size])).reshape(th, tw)
        y, x = divmod(i, (width + tw - 1) // tw)
        dest = mosaic[y*th:(y+1)*th, x*tw:(x+1)*tw]
        dest[:] = block[:dest.shape[0], :dest.shape[1]]
        payload = (block.astype(order + 'u2').tobytes() if bits == 16 else
                   imagecodecs.packints_encode(block, bits, runlen=tw))
        for code, value in ((offsets, len(body)), (counts, len(payload))):
            struct.pack_into(order + 'I', body, page.tags[code].valueoffset + 4*i, value)
        body.extend(payload)
    path = folder / 'unpacked.dng'
    path.write_bytes(body)
    with tifffile.TiffFile(path) as doc:
        check = doc.pages[0].pages[0]
        if check.compression != 1 or not np.array_equal(check.asarray(), mosaic):
            raise ValueError('Independent unpacking mismatch')
    return path, mosaic


def locate_green(mosaic, linear, pattern):
    # Compare local green differences at one green Bayer site. These
    # fixtures are unrotated, with at most a small integer sensor margin.
    h, w = linear.shape[:2]
    dy, dx = mosaic.shape[0] - h, mosaic.shape[1] - w
    if not (0 <= dx <= 128 and 0 <= dy <= 128):
        raise ValueError('Unexpected sensor margins')
    py, px = divmod(pattern.index(1), 2)
    y, x = np.mgrid[64+py:h-64:32, 64+px:w-64:32]
    green = linear[:, :, 1].astype(float)
    target = green[y, x+4] - green[y, x-4]
    scores = []
    # Include deliberately displaced controls even for full-frame images.
    for top in range(-8, dy+9, 2):
        for left in range(-8, dx+9, 2):
            sensor = mosaic[y+top, x+left+4].astype(float) - mosaic[y+top, x+left-4]
            scores.append((float(np.corrcoef(target.ravel(), sensor.ravel())[0, 1]), top, left))
    scores.sort(reverse=True)
    score, top, left = scores[0]
    if not (0 <= top <= dy and 0 <= left <= dx and score > scores[1][0]):
        raise ValueError(f'No unique in-frame alignment: {scores[:2]}')
    return dict(left=left, top=top, width=w, height=h, correlation=score,
                second=scores[1][0], candidates=len(scores))


def neutral_check(exe, env, folder, flow, control, crop):
    # Paint a 128x128 reference at an even sensor origin in a disposable copy.
    # Black levels, Bayer pattern and AsShotNeutral come from tifffile alone.
    body = bytearray(control.read_bytes())
    y, x = 1536, 2048
    with tifffile.TiffFile(control) as doc:
        root = doc.pages[0]
        page = root.pages[0]
        neutral = root.tags[50728]
        pairs = np.array(neutral.value).reshape(3, 2)
        ratios = pairs[:, 0] / pairs[:, 1]
        pattern = list(page.tags[33422].value)
        black = page.tags[50714]
        levels = np.asarray(black.value, dtype=float)
        if black.dtype == 5:
            levels = levels[::2] / levels[1::2]
        values = np.rint(levels + ratios[pattern] * (page.tags[50717].value - levels) * 0.15)
        patch = np.tile(values.reshape(2, 2), (64, 64)).astype(np.uint16)
        if page.is_tiled:
            index = (y // 256) * ((page.imagewidth + 255) // 256) + x // 256
            start, stride = page.dataoffsets[index], 512
        else:
            stride = page.imagewidth * 12 // 8
            start = page.dataoffsets[0] + y * stride + x * 12 // 8
        for i, line in enumerate(patch):
            data = (line.astype('<u2').tobytes() if page.is_tiled else imagecodecs.packints_encode(line, 12))
            pos = start + i * stride
            body[pos:pos + len(data)] = data
        flat = struct.pack(doc.byteorder + '6I', *([1, 1] * 3))
        offset = neutral.valueoffset
    result = {'bayer_codes': values.tolist()}
    for kind in ('as_shot', 'unity'):
        if kind == 'unity':
            body[offset:offset + len(flat)] = flat
        source = folder / f'{kind}.dng'
        source.write_bytes(body)
        with tifffile.TiffFile(source) as doc:
            if not np.array_equal(doc.pages[0].pages[0].asarray()[y:y+128, x:x+128], patch):
                raise ValueError('Neutral patch wire mismatch')
        entry = export(exe, env, folder / kind, flow, source, digest(source))
        linear = read16(entry)
        top, left = y - crop['top'], x - crop['left']
        rgb = np.median(linear[top+32:top+96, left+32:left+96], axis=(0, 1))
        if not 0 < rgb.min() <= rgb.max() < 65535:
            raise ValueError('Clipped neutral patch')
        result[kind] = dict(rgb=rgb.tolist(), relative_spread=float(np.ptp(rgb) / rgb.mean()))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    exe = parser.parse_args().exe.resolve(strict=True)
    work = Path(tempfile.mkdtemp(dir=ROOT / 'out', prefix='v26-check-'))
    print('Checking', exe, work, flush=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith('IMAG2_')}
    env['PATH'] = str(Path(env['SYSTEMROOT']) / 'System32')
    for key in ('LOCALAPPDATA', 'APPDATA'):
        (work / key).mkdir()
        env[key] = str(work / key)
    flow = work / 'linear.json'
    flow.write_text(json.dumps(workflow(False)), encoding='utf-8')
    results = {}
    summary = dict(exe_sha256=digest(exe), script_sha256=digest(Path(__file__)),
                   imagecodecs=imagecodecs.__version__, tifffile=tifffile.__version__, results=results, ok=False)
    sources = {**SOURCES, **{k: f'out/v26-camera/{k}.dng' for k in CFA}}
    try:
        for name, relative in sources.items():
            source = ROOT / relative
            folder = work / name
            folder.mkdir()
            sha = digest(source)
            if name in CFA and CFA[name] != sha:
                raise ValueError(f'Unexpected fixture {name}')
            row = results[name] = dict(sha256=sha, ok=False)
            try:
                reports = []
                for option in ([], ['--camera']):
                    output = folder / ('camera.json' if option else 'default.json')
                    with output.open('wb') as stream:
                        subprocess.run([exe, 'inspect-dng', *option, source], cwd=exe.parent, env=env,
                                       stdout=stream, timeout=30, check=True)
                    reports.append(json.loads(output.read_text(encoding='utf-8')))
                plain, report = reports
                camera = report.pop('camera')
                if plain != report or 'camera' in plain:
                    raise ValueError('Structural inspection changed')
                with tifffile.TiffFile(source) as doc:
                    root = doc.pages[0]
                    raw, = [p for p in [root, *(root.pages or [])] if p.photometric in (32803, 34892)]
                    reference = expected(root, raw)
                    if camera != reference:
                        raise ValueError(f'{name}: {camera} vs {reference}')
                    row['fields'] = sum(len(camera[k]) for k in ('ifd0', 'raw', 'exif'))
                    print(name, row['fields'], 'fields matched', flush=True)
                    if name in CFA:
                        if raw.photometric != 32803 or raw.compression != 7 or report['can_recompress']:
                            raise ValueError('Expected compressed CFA rejected for archival')
                        row.update(sensor_shape=raw.shape, segments=len(raw.dataoffsets), bits=raw.bitspersample,
                                   default_crop=camera['raw']['DefaultCropSize'])
                        control, mosaic = unpack(source, raw, doc.byteorder, folder)
                        arrays = []
                        for kind, path in [('compressed', source), ('control', control)]:
                            entry = row[kind] = export(exe, env, folder / kind, flow, path, digest(path))
                            if 'export_error' in entry:
                                raise ValueError(entry['export_error'])
                            arrays.append(read16(entry))
                        row['unequal_samples'] = int(np.count_nonzero(arrays[0] != arrays[1]))
                        crop = row['green_alignment'] = locate_green(mosaic, arrays[0], camera['raw']['CFAPattern'])
                        print(name, crop, 'differences', row['unequal_samples'], flush=True)
                        if row['unequal_samples'] or not crop['correlation'] > 0.8:
                            raise ValueError('Unexpected image difference or weak alignment')
                        wb = row['neutral_patch'] = neutral_check(exe, env, folder, flow, control, crop)
                        print(name, wb, flush=True)
                        if not wb['as_shot']['relative_spread'] < 0.03 < wb['unity']['relative_spread']:
                            raise ValueError('Expected a neutral patch only with the original AsShotNeutral')
                row['ok'] = True
            finally:
                row['source_unchanged'] = sha == digest(source)
                if not row['source_unchanged']:
                    raise ValueError('Source changed')
        summary['ok'] = True
    finally:
        (work / 'summary.json').write_text(json.dumps(summary, indent=2), encoding='utf-8')


if __name__ == '__main__':
    main()
