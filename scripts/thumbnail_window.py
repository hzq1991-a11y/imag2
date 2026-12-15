"""Sample thumbnail completion in a real Windows GPUI window (Python 3.11+, Pillow).

Run from imag2 with python -B scripts/thumbnail_window.py --exe out/v22-portable/imag2-desktop.exe
The pixel test is calibrated for the two 03378 fixtures, 144 DPI and this layout.
Review the numbered filenames in the saved crops before interpreting the times.
PrintWindow observes window contents, not display scanout or frame intervals.
"""
from __future__ import annotations

import argparse
import ctypes as c
from ctypes import wintypes as w
from datetime import datetime
import json
import os
from pathlib import Path
import shutil
from statistics import median
import struct
import subprocess
import sys
import tempfile
import threading
import time

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from desktop_scroll_benchmark import NativeWindow, digest

ROOT = Path(__file__).resolve().parents[1]
SOURCES = (ROOT / 'out/v20-check/intel/03378_artistpointatsunset_5120x2880nv_decoded.png',
           ROOT / 'out/v22-check/photo.webp')
WINDOW = (2000, 1420)
CROP = (460, 1100)
LIST_TOP = 600
ROWS = 8
PITCH = 63  # 42 logical pixels at 150%. The list clips the last 11 px of the status text.
SKY = {'first': 620, 'bottom': 609}
clock = time.perf_counter


def capture(win):
    """Print only into a narrow bitmap. Never capture other windows or the desktop."""
    width, height = CROP
    dc = win.u.GetDC(win.hwnd)
    mem = win.g.CreateCompatibleDC(dc)
    bitmap = win.g.CreateCompatibleBitmap(dc, width, height)
    old = win.g.SelectObject(mem, bitmap)
    try:
        if not dc or not mem or not bitmap or not old or not win.u.PrintWindow(win.hwnd, mem, 2):
            raise c.WinError(c.get_last_error())
        win.g.SelectObject(mem, old)
        info = c.create_string_buffer(struct.pack('<IiiHHIIiiII', 40, width, -height, 1, 32,
                                                 0, width * height * 4, 0, 0, 0, 0))
        pixels = c.create_string_buffer(width * height * 4)
        if win.g.GetDIBits(mem, bitmap, 0, height, pixels, info, 0) != height:
            raise c.WinError(c.get_last_error())
        return Image.frombytes('RGB', CROP, pixels.raw, 'raw', 'BGRX').crop((0, LIST_TOP, width, height))
    finally:
        win.g.SelectObject(mem, old)
        win.g.DeleteObject(bitmap)
        win.g.DeleteDC(mem)
        win.u.ReleaseDC(win.hwnd, dc)


def ready(image, phase):
    # 03378 shows a bright peach sky above a darker blue forest. Check both
    # stripes across the image. Neither the ellipsis nor an error icon fits.
    def matches(y):
        sky = image.crop((49, y, 93, y + 2)).resize((1, 1), Image.Resampling.BOX).getpixel((0, 0))
        trees = image.crop((49, y + 5, 93, y + 8)).resize((1, 1), Image.Resampling.BOX).getpixel((0, 0))
        return sky[0] > 190 and sky[0] > sky[2] + 30 and trees[0] < 95 and trees[2] > trees[0] + 15
    start = 1 if phase == 'first' else 9
    # Per-row raster rounding varies by one pixel at 150% scaling. The two
    # pages differ by 11 pixels, so this tolerance cannot match the old page.
    return [start + i for i in range(ROWS)
            if any(matches(SKY[phase] - LIST_TOP + PITCH * i + dy) for dy in (0, 1, -1))]


def post(win, message, flags, point):
    owner = w.DWORD()
    win.u.GetWindowThreadProcessId(win.hwnd, c.byref(owner))
    if owner.value != win.pid:
        raise RuntimeError('Target window disappeared')
    if not win.u.PostMessageW(win.hwnd, message, flags, point):
        raise c.WinError(c.get_last_error())


def scroll(win):
    # Feed GPUI the normal mouse messages directly, without moving the system cursor.
    point = w.POINT(235, 774)
    if not win.u.ClientToScreen(win.hwnd, c.byref(point)):
        raise c.WinError(c.get_last_error())
    packed = (point.x & 65535) | ((point.y & 65535) << 16)
    post(win, 0x200, 0, 235 | (774 << 16))
    times = []
    for _ in range(20):
        if times:
            time.sleep(.015)
        times.append(clock())
        post(win, 0x20A, (-120 & 65535) << 16, packed)
    return times


def observe(win, proc, folder, phase, origin):
    samples = []
    pending = None
    while clock() - origin < 15:
        if proc.poll() is not None:
            raise RuntimeError(f'Desktop exited during {phase}')
        before = clock()
        frame = capture(win)
        after = clock()
        rows = ready(frame, phase)
        samples.append({'capture_start_ms': round((before - origin) * 1000, 2),
                        'capture_end_ms': round((after - origin) * 1000, 2), 'ready': rows})
        if len(rows) == ROWS:
            if pending is not None:
                pending.save(folder / f'{phase}-previous.png')
            frame.save(folder / f'{phase}-complete.png')
            return {'complete_ms': samples[-1]['capture_end_ms'],
                    'previous_sample_ms': samples[-2]['capture_end_ms'] if len(samples) > 1 else None,
                    'samples': samples}
        pending = frame
        time.sleep(.02)
    if pending is not None:
        pending.save(folder / f'{phase}-timeout.png')
    raise TimeoutError(f'{phase}: check DPI, layout, filenames and wheel travel in {folder}')


def run(exe, corpus, folder):
    folder.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith('IMAG2_')}
    for key in ('APPDATA', 'LOCALAPPDATA'):
        (folder / key).mkdir()
        env[key] = str(folder / key)
    env['PATH'] = str(Path(env['SYSTEMROOT']) / 'System32')
    with (folder / 'desktop.log').open('wb') as log:
        launch = clock()
        proc = subprocess.Popen([exe, corpus], cwd=exe.parent, env=env, stdin=subprocess.DEVNULL,
                                stdout=log, stderr=log)
        # PrintWindow can block until the target responds. Only terminate our own child.
        watchdog = threading.Timer(50, proc.kill)
        watchdog.start()
        try:
            win = NativeWindow(proc.pid)
            while not win.find():
                if proc.poll() is not None or clock() - launch > 10:
                    raise RuntimeError('Desktop did not open a window within 10 seconds')
                time.sleep(.01)
            found = clock()
            if win.u.GetDpiForWindow(win.hwnd) != 144:
                raise RuntimeError('This pixel probe needs 144 DPI (150% scaling)')
            if not win.u.SetWindowPos(win.hwnd, None, 0, 0, *WINDOW, 0x4016):  # async, no move, z-order or activation
                raise c.WinError(c.get_last_error())
            first = observe(win, proc, folder, 'first', launch)
            events = scroll(win)
            bottom = observe(win, proc, folder, 'bottom', events[-1])
            post(win, 0x10, 0, 0)
            if proc.wait(timeout=5) != 0:
                raise RuntimeError('Desktop exit failed')
            return {'folder': folder.name, 'window_found_ms': round(1000 * (found - launch), 2),
                    'first': first, 'wheel_times_ms': [round(1000 * (t - events[0]), 2) for t in events],
                    'bottom': bottom}
        finally:
            watchdog.cancel()
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--rounds', type=int, choices=range(1, 11), default=3)
    args = parser.parse_args()
    exe = (ROOT / args.exe).resolve(strict=True)
    output = Path(tempfile.mkdtemp(prefix='v23-ui-', dir=ROOT / 'out'))
    print(f'Measuring {exe} in {output}', flush=True)
    files = {str(path.relative_to(ROOT)): digest(path) for path in SOURCES}
    for path in SOURCES:
        with Image.open(path) as photo:
            if photo.size != (5120, 2880):
                raise ValueError(f'Unexpected image size for {path}')
    report = {'started': datetime.now().astimezone().isoformat(), 'exe': str(exe),
              'exe_sha256': digest(exe), 'script_sha256': digest(Path(__file__)), 'sources': files,
              'window_px': WINDOW, 'dpi': 144, 'rows_per_page': ROWS,
              'method': 'PrintWindow samples every 20 ms plus capture overhead. Review filenames in the crops.',
              'first': 'process launch to first observation of thumbnails 01-08',
              'bottom': 'last of 20 directed WM_MOUSEWHEEL (-120, 15 ms apart) to observation of 09-16',
              'limits': 'One repeated photo, alternating PNG/WebP copies. Warm OS cache. No scanout or frame interval timing.',
              'runs': [], 'completed': False}
    try:
        with tempfile.TemporaryDirectory(dir=output) as temp:
            corpus = Path(temp)
            for index in range(16):
                source = SOURCES[index % 2]
                shutil.copyfile(source, corpus / f'photo-{index + 1:02}{source.suffix}')
            for i in range(args.rounds):
                result = run(exe, corpus, output / f'run-{i + 1}')
                report['runs'].append(result)
                print(f"Round {i + 1} first {result['first']['complete_ms']} ms, "
                      f"bottom {result['bottom']['complete_ms']} ms", flush=True)
            if any(digest(ROOT / name) != sha for name, sha in files.items()):
                raise RuntimeError('Original fixture changed')
        report['median_ms'] = {key: median(r[key]['complete_ms'] for r in report['runs']) for key in SKY}
        report['completed'] = True
        print(f"Medians {report['median_ms']} ms", flush=True)
    except Exception as error:
        report['error'] = str(error)
        raise
    finally:
        (output / 'report.json').write_text(json.dumps(report, indent=2), encoding='utf-8')


if __name__ == '__main__':
    main()
