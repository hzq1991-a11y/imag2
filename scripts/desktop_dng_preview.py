"""Capture the isolated DNG input panel using only the launched process's window."""
from pathlib import Path
import os
import subprocess
import sys
import time
sys.path.insert(0, str(Path(__file__).resolve().parent))
from desktop_scroll_benchmark import NativeWindow, digest


def main():
    root = Path(__file__).resolve().parents[1]
    out = (root / sys.argv[1]).resolve()
    print(f'DNG preview window in {out}', flush=True)
    out.mkdir(parents=True, exist_ok=False)
    env = os.environ.copy()
    for key in ('APPDATA', 'LOCALAPPDATA'):
        (out / key).mkdir()
        env[key] = str(out / key)
    sources = [root / 'out/m4' / name for name in ('camera/sigma-sd-quattro.dng',
               'camera-result/sigma-sd-quattro_jxl.dng', 'input/linear8-le.dng')]
    hashes = list(map(digest, sources))
    (out / 'converted').mkdir()
    proc = subprocess.Popen([root / 'target/debug/imag2-desktop.exe', '--output-dir', out / 'converted', '--preset',
                             root / 'examples/dng-jxl.json', *sources], env=env, cwd=root)
    try:
        window = NativeWindow(proc.pid)
        deadline = time.monotonic() + 15
        while not window.find():
            if time.monotonic() >= deadline or proc.poll() is not None:
                raise RuntimeError('DNG window did not open')
            time.sleep(.1)
        if not window.u.SetWindowPos(window.hwnd, None, 0, 0, 2000, 1400, 0x16):
            raise RuntimeError('Could not resize the test window')
        print(f'Opened PID {proc.pid}, DPI {window.u.GetDpiForWindow(window.hwnd)}', flush=True)
        time.sleep(6)
        window.capture(out / 'input.png')
        for i, point in enumerate(sys.argv[2:]):
            x, y, *mode = point.split(',')
            x, y = int(x), int(y)
            pos = x | (y << 16)
            if proc.poll() is not None or not window.find():
                raise RuntimeError('Test window closed unexpectedly')
            for msg, flags in ((0x200, 0), (0x201, 1), (0x202, 0)):
                if not window.u.PostMessageW(window.hwnd, msg, flags, pos):
                    raise RuntimeError('Failed to post selection')
                time.sleep(.08)
            if mode == ['export']:
                # Exercise the close guard while the RAW worker owns a temporary file.
                deadline = time.monotonic() + 45
                while not any(p.stat().st_size > 1024 * 1024 for p in (out / 'converted').glob('.imag2-*.dng')):
                    if proc.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError('No active temporary DNG for the close test')
                    time.sleep(.1)
                window.u.PostMessageW(window.hwnd, 0x10, 0, 0)
                time.sleep(.4)
                window.capture(out / 'close-guard.png')
                expected = {'sigma-sd-quattro_jxl.dng', 'linear8-le_jxl.dng'}
                deadline = time.monotonic() + 120
                print('Waiting for the two verified outputs', flush=True)
                while {p.name for p in (out / 'converted').iterdir()} != expected:
                    if proc.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError('The expected DNG outputs did not appear')
                    time.sleep(.25)
            time.sleep(2)
            window.capture(out / f'selected-{i+1}.png')
        window.u.PostMessageW(window.hwnd, 0x10, 0, 0)
        if proc.wait(timeout=5) != 0:
            raise RuntimeError('Nonzero desktop exit')
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
    if hashes != list(map(digest, sources)):
        raise RuntimeError('Source bytes changed')
    print('Source SHA-256 unchanged, desktop exited cleanly')


if __name__ == '__main__':
    main()
