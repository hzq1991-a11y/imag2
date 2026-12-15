"""Run X-02 against a built imag2 CLI. Python 3.9+, standard library only.

From the project root run `python scripts/e2e.py [--exe path/to/imag2.exe]`.
Stdout is a single JSON document. Each invocation retains its fixtures, CLI
stdout/stderr and report.json in a new directory under out/v21-e2e/.
"""

import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
EXAMPLES = ROOT / "examples"


def jpeg_fixture():
    # One 8x8 gray block with zero DC difference and end-of-block. The COM
    # marker must also survive reconstruction, even though it changes no pixels.
    def segment(marker, payload):
        return struct.pack(">HH", marker, len(payload) + 2) + payload

    code_zero = b"\x01" + bytes(16)  # One 1-bit Huffman code for symbol zero.
    return b"".join((
        b"\xff\xd8",
        segment(0xfffe, b"imag2 byte reconstruction"),
        segment(0xffdb, b"\0" + b"\x10" * 64),
        segment(0xffc0, bytes.fromhex("08 0008 0008 01 01 11 00")),
        segment(0xffc4, b"\0" + code_zero + b"\x10" + code_zero),
        segment(0xffda, bytes.fromhex("01 01 00 00 3f 00")),
        b"\x3f\xff\xd9",  # DC=0, EOB, six padding bits, EOI
    ))


def dng_fixture():
    # Classic little-endian TIFF with one uncompressed RGB LinearRaw strip.
    # Store the pixel and BitsPerSample blocks before IFD0.
    pixels = bytes(range(256)) * 3
    bits = struct.pack("<3H", 8, 8, 8)
    bits_offset = 8 + len(pixels)
    fields = [  # tag, type, count, inline value or file offset
        (254, 4, 1, 0), (256, 4, 1, 16), (257, 4, 1, 16),
        (258, 3, 3, bits_offset), (259, 3, 1, 1), (262, 3, 1, 34892),
        (273, 4, 1, 8), (277, 3, 1, 3), (278, 4, 1, 16),
        (279, 4, 1, len(pixels)), (284, 3, 1, 1),
        (50706, 1, 4, 0x0401), (50707, 1, 4, 0x0301),
    ]
    header = struct.pack("<2sHI", b"II", 42, bits_offset + len(bits))
    entries = b"".join(struct.pack("<HHII", *f) for f in fields)
    return header + pixels + bits + struct.pack("<H", len(fields)) + entries + bytes(4)


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check(condition, message):
    if not condition:
        raise ValueError(message)


def verify_output(job, source, output):
    check(job["state"] == "succeeded" and not job["error"], f"failed job for {source}")
    # Rust canonicalizes Windows paths with the extended-length prefix.
    check(source.samefile(job["source"]) and output.samefile(job["output"]),
          f"unexpected paths for {source}")
    check(job["source_hash"] == sha256(source) and job["hash"] == sha256(output),
          f"CLI hash mismatch for {output}")
    check(job["verification"] is not None, f"missing verification for {output}")


def run_checks(exe, work, timeout, report):
    def invoke(name, *args, expected=0):
        print(f"[e2e] {name}", file=sys.stderr, flush=True)
        out, err = work / f"{name}.json", work / f"{name}.stderr.txt"
        # Use real file handles. The Windows sandbox disallows subprocess pipes.
        with out.open("xb") as stdout, err.open("xb") as stderr:
            proc = subprocess.run([exe, *args], cwd=work, stdin=subprocess.DEVNULL,
                                  stdout=stdout, stderr=stderr, timeout=timeout)
        report["exit_codes"][name] = proc.returncode
        check(proc.returncode == expected,
              f"{name} exited {proc.returncode}, expected {expected}. See {err.name} and {out.name}")
        return json.loads(out.read_text(encoding="utf-8"))

    source, broken, raw = work / "sample.jpg", work / "broken.jpg", work / "linear.dng"
    source.write_bytes(jpeg_fixture())
    broken.write_bytes(b"not a JPEG")
    raw.write_bytes(dng_fixture())
    original = {path: sha256(path) for path in (source, broken, raw)}
    encode = ("run", "--workflow", EXAMPLES / "jpeg-to-jxl.json")
    decode = ("run", "--workflow", EXAMPLES / "jxl-to-jpeg.json")
    archive, restore = work / "archive", work / "restore"
    jxl, jpeg = archive / "sample.jxl", restore / "sample.jpg"
    forward, = invoke("encode", *encode, "-o", archive, source)["jobs"]
    verify_output(forward, source, jxl)
    reverse, = invoke("decode", *decode, "-o", restore, jxl)["jobs"]
    verify_output(reverse, jxl, jpeg)
    check(sha256(jpeg) == original[source], "reconstructed JPEG differs from original")
    report["roundtrip"] = {"source_sha256": original[source], "jxl_sha256": forward["hash"],
                           "restored_sha256": sha256(jpeg)}

    mixed = work / "mixed"
    batch = invoke("mixed", *encode, "-o", mixed, broken, source, expected=1)
    jobs = {Path(job["source"]).name: job for job in batch["jobs"]}
    summary = batch["summary"]
    check(len(batch["jobs"]) == summary["total"] == 2 and
          summary["succeeded"] == summary["failed"] == 1, f"wrong mixed summary {summary}")
    verify_output(jobs[source.name], source, mixed / jxl.name)
    failed = jobs[broken.name]
    check(failed["state"] == "failed" and failed["error"]["code"] == "unsupported_format"
          and failed["hash"] is None, "wrong failure for invalid JPEG")
    check(list(mixed.iterdir()) == [mixed / jxl.name], "unexpected files in mixed output")
    report["mixed"] = {"summary": summary, "error_code": failed["error"]["code"]}

    info = invoke("inspect", "inspect-dng", raw)
    check(info["eligible_layout"] and info["can_recompress"] and len(info["candidate_ifds"]) == 1,
          f"DNG layout rejected {info['rejection_reasons']}")
    dst = work / "dry-run"
    plan = invoke("preflight", "run", "--workflow", EXAMPLES / "dng-jxl.json",
                  "--dry-run", "-o", dst, raw)
    job, = plan["jobs"]
    check(job["state"] == "planned" and job["preflight_error"] is None and
          job["export"]["encoder"]["format"] == "dng_jxl", "DNG dry run did not plan dng_jxl")
    check(not dst.exists(), "DNG dry run created an output directory")
    report["dng"] = {"eligible_layout": info["eligible_layout"], "can_recompress": info["can_recompress"],
                     "state": job["state"], "output_created": dst.exists()}
    for path, digest in original.items():
        check(sha256(path) == digest, f"source changed {path.name}")
    report["sources_unchanged"] = True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/imag2.exe")
    parser.add_argument("--timeout", type=int, default=30, help="seconds per CLI invocation")
    args = parser.parse_args()
    exe = args.exe.resolve()
    print(f"[e2e] {exe}", file=sys.stderr, flush=True)
    report = {"ok": False, "exe": str(exe), "exit_codes": {}}
    try:
        check(args.timeout > 0, "timeout must be positive")
        base = ROOT / "out/v21-e2e"
        base.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(dir=base, prefix="run-"))
        report["report"] = str(work / "report.json")
        report["exe_sha256"] = sha256(exe)
        run_checks(exe, work, args.timeout, report)
        report["ok"] = True
    except (OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired) as exc:
        report["error"] = f"{type(exc).__name__}: {exc}"
    if "report" in report:
        try:
            Path(report["report"]).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        except OSError as exc:
            report.update(ok=False, write_error=str(exc))
    print(json.dumps(report))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
