"""Measure real GPUI draw/DirectX-submit/arena-clear work while scrolling.

Uses GPUI 0.3.12's existing ZED_MEASUREMENTS hook. Native stderr goes to
an ordinary file handle, never a subprocess PIPE. This does not measure
input dispatch, vsync wait, GPU completion, or displayed-frame intervals.
"""
from __future__ import annotations

import argparse
import ctypes as c
from ctypes import wintypes as w
from datetime import datetime
import hashlib
import json
import math
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
import time
import zlib

DURATION = re.compile(r"^frame duration: ([0-9]+(?:\.[0-9]+)?)(ns|µs|μs|us|ms|s)$")
SCALE = {"ns": 1e-6, "µs": .001, "μs": .001, "us": .001, "ms": 1., "s": 1000.}


def frame_samples(raw: bytes) -> list[float]:
    samples = []
    for line in raw.decode("utf-8", errors="strict").splitlines():
        if line.startswith("frame duration:"):
            match = DURATION.fullmatch(line)
            if match is None:
                raise ValueError(f"Unrecognized GPUI duration: {line!r}")
            samples.append(float(match[1]) * SCALE[match[2]])
    return samples


def statistics(samples: list[float]) -> dict:
    if not samples:
        raise ValueError("No GPUI frame samples; ZED_MEASUREMENTS hook did not run")
    ordered = sorted(samples)
    def percentile(q):
        return ordered[max(0, math.ceil(q * len(ordered)) - 1)]
    return {
        "count": len(samples), "min_ms": ordered[0], "p50_ms": percentile(.5),
        "p95_ms": percentile(.95), "p99_ms": percentile(.99), "max_ms": ordered[-1],
        "at_or_above_16_ms": sum(value >= 16. for value in samples),
        "all_below_16_ms": all(value < 16. for value in samples),
    }


def digest(path: Path) -> str:
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def complete_log_end(path: Path) -> int:
    raw = path.read_bytes()
    return raw.rfind(b"\n") + 1


def corpus_manifest(root: Path) -> dict:
    entries = []
    for path in sorted(root.glob("*.jpg")):
        entries.append({"name": path.name, "bytes": path.stat().st_size,
                        "sha256": digest(path)})
    if len(entries) != 500:
        raise ValueError(f"Expected 500 synthetic JPEG files, found {len(entries)}")
    encoded = json.dumps(entries, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return {"path": str(root), "count": len(entries), "width": 6000, "height": 4000,
            "description": "existing synthetic corpus: 10 pixel patterns, 50 independent files each",
            "manifest_sha256": hashlib.sha256(encoded).hexdigest(), "files": entries}


class NativeWindow:
    def __init__(self, pid: int):
        self.pid = pid
        self.u = c.WinDLL("user32", use_last_error=True)
        self.g = c.WinDLL("gdi32", use_last_error=True)
        self.u.SetProcessDPIAware()
        self.u.GetForegroundWindow.restype = w.HWND
        self.u.IsWindowVisible.argtypes = [w.HWND]
        self.u.GetWindowThreadProcessId.argtypes = [w.HWND, c.POINTER(w.DWORD)]
        self.u.GetWindowRect.argtypes = [w.HWND, c.POINTER(w.RECT)]
        self.u.GetClientRect.argtypes = [w.HWND, c.POINTER(w.RECT)]
        self.u.ClientToScreen.argtypes = [w.HWND, c.POINTER(w.POINT)]
        self.u.SetForegroundWindow.argtypes = [w.HWND]
        self.u.SetWindowPos.argtypes = [w.HWND, w.HWND, c.c_int, c.c_int, c.c_int, c.c_int, w.UINT]
        self.u.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
        self.u.SendMessageTimeoutW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM,
                                               w.UINT, w.UINT, c.POINTER(c.c_size_t)]
        self.u.SendMessageTimeoutW.restype = c.c_ssize_t
        self.u.SetCursorPos.argtypes = [c.c_int, c.c_int]
        self.u.GetCursorPos.argtypes = [c.POINTER(w.POINT)]
        self.u.WindowFromPoint.argtypes = [w.POINT]
        self.u.WindowFromPoint.restype = w.HWND
        self.u.GetAncestor.argtypes = [w.HWND, w.UINT]
        self.u.GetAncestor.restype = w.HWND
        self.u.GetDpiForWindow.argtypes = [w.HWND]
        self.u.GetDC.argtypes = [w.HWND]
        self.u.GetDC.restype = w.HDC
        self.u.ReleaseDC.argtypes = [w.HWND, w.HDC]
        self.u.PrintWindow.argtypes = [w.HWND, w.HDC, w.UINT]
        self.g.CreateCompatibleDC.argtypes = [w.HDC]
        self.g.CreateCompatibleDC.restype = w.HDC
        self.g.CreateCompatibleBitmap.argtypes = [w.HDC, c.c_int, c.c_int]
        self.g.CreateCompatibleBitmap.restype = w.HBITMAP
        self.g.SelectObject.argtypes = [w.HDC, w.HGDIOBJ]
        self.g.SelectObject.restype = w.HGDIOBJ
        self.g.GetDIBits.argtypes = [w.HDC, w.HBITMAP, w.UINT, w.UINT, c.c_void_p, c.c_void_p, w.UINT]
        self.g.DeleteObject.argtypes = [w.HGDIOBJ]
        self.g.DeleteDC.argtypes = [w.HDC]
        self.hwnd = None
        self.previous = self.u.GetForegroundWindow()
        self.cursor = w.POINT()
        self.u.GetCursorPos(c.byref(self.cursor))

    def find(self):
        windows = []
        callback_type = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
        @callback_type
        def visit(hwnd, _):
            owner = w.DWORD()
            self.u.GetWindowThreadProcessId(hwnd, c.byref(owner))
            if owner.value == self.pid and self.u.IsWindowVisible(hwnd):
                rect = w.RECT()
                self.u.GetWindowRect(hwnd, c.byref(rect))
                windows.append(((rect.right - rect.left) * (rect.bottom - rect.top), hwnd))
            return True
        self.u.EnumWindows(visit, 0)
        if windows:
            self.hwnd = max(windows)[1]
        return self.hwnd is not None

    def activate(self, width, height):
        self.u.ShowWindow.argtypes = [w.HWND, c.c_int]
        self.u.ShowWindow(self.hwnd, 9)
        if not self.u.SetWindowPos(self.hwnd, w.HWND(-1), 20, 20, width, height, 0):
            raise c.WinError(c.get_last_error())
        activated = self.focus()
        time.sleep(.5)
        if self.u.GetForegroundWindow() != self.hwnd:
            raise RuntimeError(f"Target did not become foreground; no wheel input sent (target={self.hwnd}, foreground={self.u.GetForegroundWindow()}, activated={activated}, winerror={c.get_last_error()})")
        client = w.RECT()
        self.u.GetClientRect(self.hwnd, c.byref(client))
        return {"physical_window": [width, height], "physical_client": [client.right, client.bottom],
                "dpi": self.u.GetDpiForWindow(self.hwnd),
                "screen": [self.u.GetSystemMetrics(0), self.u.GetSystemMetrics(1)]}

    def focus(self):
        if self.u.GetForegroundWindow() == self.hwnd or self.u.SetForegroundWindow(self.hwnd):
            return True
        rect = w.RECT()
        self.u.GetWindowRect(self.hwnd, c.byref(rect))
        point = w.POINT(rect.left + 180, rect.top + 18)
        if not self.u.SetCursorPos(point.x, point.y):
            raise c.WinError(c.get_last_error())
        actual = w.POINT()
        if not self.u.GetCursorPos(c.byref(actual)) or (actual.x, actual.y) != (point.x, point.y):
            raise RuntimeError("Cursor did not reach the target title bar")
        if self.u.GetAncestor(self.u.WindowFromPoint(actual), 2) != self.hwnd:
            return False
        hit = c.c_size_t()
        packed = (actual.x & 0xffff) | ((actual.y & 0xffff) << 16)
        if not self.u.SendMessageTimeoutW(self.hwnd, 0x84, 0, packed, 3, 1000, c.byref(hit)) or hit.value != 2:
            return False
        self.send_mouse(2)
        self.send_mouse(4)
        time.sleep(.1)
        return self.u.GetForegroundWindow() == self.hwnd

    def wheel(self, x, y, delta):
        if self.u.GetForegroundWindow() != self.hwnd:
            raise RuntimeError("Foreground changed; stopped before sending more input")
        point = w.POINT(x, y)
        if not self.u.ClientToScreen(self.hwnd, c.byref(point)):
            raise c.WinError(c.get_last_error())
        if not self.u.SetCursorPos(point.x, point.y):
            raise c.WinError(c.get_last_error())
        actual = w.POINT()
        if not self.u.GetCursorPos(c.byref(actual)) or (actual.x, actual.y) != (point.x, point.y):
            raise RuntimeError("Cursor did not reach the requested list position")
        if self.u.GetAncestor(self.u.WindowFromPoint(actual), 2) != self.hwnd:
            raise RuntimeError("Requested input point does not hit the target window")
        self.send_mouse(0x800, delta)

    def send_mouse(self, flags, data=0):
        class MouseInput(c.Structure):
            _fields_ = [("dx", w.LONG), ("dy", w.LONG), ("mouseData", w.DWORD),
                        ("dwFlags", w.DWORD), ("time", w.DWORD), ("extra", c.c_size_t)]
        class InputUnion(c.Union):
            _fields_ = [("mouse", MouseInput)]
        class Input(c.Structure):
            _fields_ = [("type", w.DWORD), ("value", InputUnion)]
        event = Input(type=0, value=InputUnion(mouse=MouseInput(mouseData=data & 0xffffffff, dwFlags=flags)))
        self.u.SendInput.argtypes = [w.UINT, c.POINTER(Input), c.c_int]
        self.u.SendInput.restype = w.UINT
        if self.u.SendInput(1, c.byref(event), c.sizeof(event)) != 1:
            raise c.WinError(c.get_last_error())

    def capture(self, path: Path):
        # PrintWindow is synchronous; isolate it so an unresponsive app cannot
        # hang the benchmark. Use inherited stdio, never a subprocess PIPE.
        subprocess.run([sys.executable, str(Path(__file__).resolve()), "--capture-only",
                        str(self.pid), str(path)], check=True, timeout=5,
                       stdin=subprocess.DEVNULL)

    def capture_direct(self, path: Path):
        rect = w.RECT()
        self.u.GetWindowRect(self.hwnd, c.byref(rect))
        width, height = rect.right - rect.left, rect.bottom - rect.top
        dc = self.u.GetDC(self.hwnd)
        mem = self.g.CreateCompatibleDC(dc)
        bitmap = self.g.CreateCompatibleBitmap(dc, width, height)
        old = self.g.SelectObject(mem, bitmap)
        try:
            if not self.u.PrintWindow(self.hwnd, mem, 2):
                raise c.WinError(c.get_last_error())
            self.g.SelectObject(mem, old)
            info = c.create_string_buffer(struct.pack("<IiiHHIIiiII", 40, width, -height, 1, 32, 0,
                                                      width * height * 4, 0, 0, 0, 0))
            pixels = c.create_string_buffer(width * height * 4)
            if self.g.GetDIBits(mem, bitmap, 0, height, pixels, info, 0) != height:
                raise c.WinError(c.get_last_error())
            rows = bytearray()
            raw = pixels.raw
            for y in range(height):
                row = raw[y * width * 4:(y + 1) * width * 4]
                rgb = bytearray(width * 3)
                rgb[0::3], rgb[1::3], rgb[2::3] = row[2::4], row[1::4], row[0::4]
                rows.append(0)
                rows.extend(rgb)
            def chunk(tag, data):
                return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))
            path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
                             + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
        finally:
            self.g.SelectObject(mem, old)
            self.g.DeleteObject(bitmap)
            self.g.DeleteDC(mem)
            self.u.ReleaseDC(self.hwnd, dc)

    def restore(self):
        if self.hwnd:
            self.u.SetWindowPos(self.hwnd, w.HWND(-2), 0, 0, 0, 0, 0x13)
        self.u.SetCursorPos(self.cursor.x, self.cursor.y)
        if self.previous:
            self.u.SetForegroundWindow(self.previous)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/imag2-desktop.exe"))
    parser.add_argument("--corpus", type=Path, default=Path("out/m3-accept/synthetic-500"))
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--steps", type=int, default=600)
    parser.add_argument("--interval-ms", type=float, default=20.)
    parser.add_argument("--delta", type=int, default=60)
    parser.add_argument("--rounds", type=int, default=2)
    parser.add_argument("--width", type=int, default=2000)
    parser.add_argument("--height", type=int, default=1400)
    parser.add_argument("--warmup-seconds", type=float, default=8.)
    args = parser.parse_args()
    if not (100 <= args.steps <= 1000 and 5 <= args.interval_ms <= 100 and 1 <= args.rounds <= 3
            and 1 <= args.delta <= 120 and 1 <= args.warmup_seconds <= 20):
        parser.error("Benchmark limits: steps 100..1000, interval 5..100 ms, rounds 1..3, delta 1..120, warmup 1..20 s")
    root = Path(__file__).resolve().parents[1]
    exe, corpus, output = [(root / value).resolve() for value in (args.exe, args.corpus, args.output)]
    print(f"imag2 scroll benchmark: {exe}; output={output}", flush=True)
    output.mkdir(parents=True, exist_ok=False)
    manifest = corpus_manifest(corpus)
    (output / "corpus.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    env = os.environ.copy()
    env.update(ZED_MEASUREMENTS="1", APPDATA=str(output / "roaming"), LOCALAPPDATA=str(output / "local"))
    (output / "roaming").mkdir()
    (output / "local").mkdir()
    results = {
        "schema_version": 1, "started_at": datetime.now().astimezone().isoformat(),
        "metric": "GPUI draw + DirectX render/Present + arena clear wall time",
        "not_measured": ["input dispatch", "waiting for vsync", "GPU completion", "displayed-frame intervals"],
        "hook": "gpui-pre 0.3.12 window.rs:2030-2053; gpui-pre-util 0.3.12 lib.rs:169-185",
        "sampling": "phase samples are diagnostic; acceptance uses continuous first-wheel-to-process-exit envelope, including screenshots and gaps; no trimming",
        "exe": str(exe), "exe_sha256": digest(exe),
        "script_sha256": digest(Path(__file__)),
        "corpus_manifest_sha256": manifest["manifest_sha256"], "options": vars(args) | {"exe": str(exe), "corpus": str(corpus), "output": str(output)},
        "phases": [], "source_files_unchanged": False, "collection_completed": False,
        "threshold_status": "unmeasured", "coverage_status": "manual_required",
        "coverage_requirement": "Review first/last-row screenshots and raw diagnostics before accepting this run",
    }
    log_path = output / "frames.stderr.log"
    process = None
    window = None
    started = time.monotonic()
    try:
        with log_path.open("wb", buffering=0) as stderr, (output / "desktop.stdout.log").open("wb", buffering=0) as stdout:
            process = subprocess.Popen([str(exe), str(corpus)], cwd=root, env=env,
                                       stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr)
            results["pid"] = process.pid
            print(f"Desktop pid={process.pid}; waiting for native window", flush=True)
            window = NativeWindow(process.pid)
            ready_deadline = time.monotonic() + 15
            while not window.find():
                if process.poll() is not None or time.monotonic() >= ready_deadline:
                    raise RuntimeError("Desktop exited or failed to open its window within 15 seconds")
                time.sleep(.1)
            results["window"] = window.activate(args.width, args.height)
            print(f"Window ready: {results['window']}; warming previews", flush=True)
            time.sleep(args.warmup_seconds)
            window.capture(output / "00-first.png")
            # DPI-scaled input list: choose its center below the filter and above the footer.
            dpi_scale = results["window"]["dpi"] / 96
            x, y = int(300 * dpi_scale), int(520 * dpi_scale)
            wheel_lines = w.UINT()
            if not window.u.SystemParametersInfoW(0x68, 0, c.byref(wheel_lines), 0):
                raise c.WinError(c.get_last_error())
            results["window"]["wheel_scroll_lines"] = wheel_lines.value
            for sweep in range(args.rounds):
                for direction in [-1, 1]:
                    if not window.focus():
                        raise RuntimeError("Could not activate target before scroll phase")
                    if time.monotonic() - started > 160:
                        raise TimeoutError("Benchmark exceeded 160 second cooperative scrolling limit")
                    label = f"{sweep + 1:02}-{'down' if direction == -1 else 'up'}"
                    offset = complete_log_end(log_path)
                    results.setdefault("envelope_byte_start", offset)
                    phase_start = time.monotonic()
                    print(f"{label}: {args.steps} OS wheel events, delta={direction * args.delta}, interval={args.interval_ms} ms", flush=True)
                    for step in range(args.steps):
                        if time.monotonic() - started > 160:
                            raise TimeoutError("Benchmark exceeded 160 second cooperative scrolling limit")
                        if process.poll() is not None:
                            raise RuntimeError("Desktop exited during scroll")
                        window.wheel(x, y, direction * args.delta)
                        time.sleep(args.interval_ms / 1000.)
                    # Include the final input's submitted frame before closing the phase.
                    time.sleep(.08)
                    end_offset = complete_log_end(log_path)
                    with log_path.open("rb") as log:
                        log.seek(offset)
                        samples = frame_samples(log.read(end_offset - offset))
                    phase = {"name": label, "wheel_events": args.steps, "wheel_delta": direction * args.delta,
                             "elapsed_seconds": time.monotonic() - phase_start,
                             "stderr_byte_start": offset, "stderr_byte_end": end_offset,
                             "draw_submit_clear_ms": samples, "statistics": statistics(samples)}
                    results["phases"].append(phase)
                    print(f"{label}: {phase['statistics']}", flush=True)
                    if len(samples) < args.steps // 2:
                        raise RuntimeError("Too few frames; verify wheel hits the list and traverses it")
                    window.capture(output / f"{label}.png")
                    time.sleep(.15)
            results["source_files_unchanged"] = corpus_manifest(corpus)["manifest_sha256"] == manifest["manifest_sha256"]
            if not results["source_files_unchanged"]:
                raise RuntimeError("Source corpus changed during benchmark")
            results["aggregate"] = statistics([sample for phase in results["phases"] for sample in phase["draw_submit_clear_ms"]])
            results["scroll_completed"] = True
    except Exception as error:
        results["error"] = f"{type(error).__name__}: {error}"
        print(results["error"], flush=True)
    finally:
        cleanup_errors = []
        if window is not None:
            try:
                window.restore()
            except Exception as error:
                cleanup_errors.append(f"restore: {type(error).__name__}: {error}")
            try:
                if window.hwnd and not window.u.PostMessageW(window.hwnd, 0x10, 0, 0):
                    raise c.WinError(c.get_last_error())
            except Exception as error:
                cleanup_errors.append(f"close: {type(error).__name__}: {error}")
        if process is not None:
            try:
                results["desktop_exit_code"] = process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                results["forced_cleanup"] = True
                try:
                    process.terminate()
                    results["desktop_exit_code"] = process.wait(timeout=5)
                except Exception as error:
                    cleanup_errors.append(f"terminate: {type(error).__name__}: {error}")
            except Exception as error:
                cleanup_errors.append(f"wait: {type(error).__name__}: {error}")
        results["cleanup_errors"] = cleanup_errors
        try:
            if "envelope_byte_start" in results:
                raw = log_path.read_bytes()
                if raw and not raw.endswith(b"\n"):
                    raise ValueError("Final GPUI log ends with a partial line")
                envelope = frame_samples(raw[results["envelope_byte_start"]:])
                results["envelope_byte_end"] = len(raw)
                results["envelope_draw_submit_clear_ms"] = envelope
                results["envelope_statistics"] = statistics(envelope)
                results["stderr_diagnostics"] = [line for line in raw.decode("utf-8").splitlines()
                                                   if line and not line.startswith("frame duration:")]
            results["collection_completed"] = bool(
                results.get("scroll_completed") and results["source_files_unchanged"]
                and results.get("desktop_exit_code") == 0 and not results.get("forced_cleanup")
                and not results.get("error") and not results.get("stderr_diagnostics")
                and not cleanup_errors
            )
            if results["collection_completed"]:
                results["threshold_status"] = "pass" if results["envelope_statistics"]["all_below_16_ms"] else "fail"
        except Exception as error:
            results["error"] = f"{type(error).__name__}: {error}"
        results["elapsed_seconds"] = time.monotonic() - started
        (output / "report.json").write_text(json.dumps(results, indent=2, ensure_ascii=False, default=str), encoding="utf-8")
    if not results["collection_completed"]:
        raise SystemExit(1)
    print(f"Saved {output / 'report.json'}; envelope={results['envelope_statistics']}; coverage=manual_required", flush=True)
    if results["threshold_status"] != "pass":
        raise SystemExit(2)


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--capture-only":
        capture_window = NativeWindow(int(sys.argv[2]))
        if not capture_window.find():
            raise SystemExit("Capture target disappeared")
        capture_window.capture_direct(Path(sys.argv[3]))
    else:
        main()
