"""Compare Intel JPEG->JPEG baseline/current for EXIF and orthogonal operations.

The identity variant is a byte-for-byte regression control.  The transformed
variants inject EXIF orientation without re-encoding and optionally crop,
rotate and mirror; only the current build should report a oneVPL VPP surface
chain.  All outputs are reopened by Pillow and compared with an independent
reference.  This measures the same quality setting, not equal-quality codecs.
"""
import argparse
import hashlib
import io
import json
import statistics
import subprocess
import time
from pathlib import Path

import numpy as np
from PIL import Image, ImageOps

ROOT = Path(__file__).resolve().parents[1]
ORIENTATION6 = "exif6"
TRANSFORMED = "exif6_crop_rotate_flip"
IDENTITY = "identity"
VARIANTS = (IDENTITY, ORIENTATION6, TRANSFORMED)


def digest(path):
    with Path(path).open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def native_path(path):
    text = str(path)
    if text.startswith("\\\\?\\"):
        text = text[4:]
    return Path(text)


def tagged_orientation6(original):
    if not original.startswith(b"\xff\xd8"):
        raise ValueError("not a JPEG")
    exif = bytearray(b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0")
    exif += b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0"
    return original[:2] + b"\xff\xe1" + (len(exif) + 2).to_bytes(2, "big") + exif + original[2:]


def geometry(size):
    display_w, display_h = (size[1], size[0]) if size[0] > size[1] else size
    return [
        {"type": "crop", "x": 32, "y": 48,
         "width": display_w - 128, "height": display_h - 256},
        {"type": "rotate", "degrees": 90},
        {"type": "flip", "axis": "horizontal"},
    ]


def make_graph(operations):
    nodes = [{"id": "source", "inputs": [], "kind": {"type": "source"}}]
    previous = "source"
    for index, operation in enumerate(operations):
        node = f"op-{index}"
        nodes.append({"id": node, "inputs": [previous],
                      "kind": {"type": "operation", "operation": operation}})
        previous = node
    nodes.append({"id": "out", "inputs": [previous], "kind": {"type": "export", "export": {
        "encoder": {"format": "jpeg", "quality": 95, "background": [255, 255, 255]},
        "metadata": "strip", "color": "unmanaged", "backend": "intel",
        "naming": "{stem}.{ext}"}}})
    return {"schema_version": 4, "name": "Intel JPEG VPP benchmark", "nodes": nodes}


def reference(image, variant, operations):
    image = ImageOps.exif_transpose(image).convert("RGB")
    if variant == TRANSFORMED:
        for operation in operations:
            if operation["type"] == "crop":
                image = image.crop((operation["x"], operation["y"],
                                    operation["x"] + operation["width"],
                                    operation["y"] + operation["height"]))
            elif operation["type"] == "rotate":
                image = image.transpose(Image.Transpose.ROTATE_270)
            elif operation["type"] == "flip":
                image = ImageOps.mirror(image)
            else:
                raise ValueError(operation)
    return np.asarray(image, dtype=np.int16)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--current", type=Path, required=True)
    parser.add_argument("--prepared", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--vips", type=Path, default=ROOT / "third_party/libvips-all-8.19.0/vips-dev-8.19/bin/libvips-42.dll")
    parser.add_argument("--rounds", type=int, choices=range(1, 5), default=3)
    parser.add_argument("--workers", type=int, nargs="+", choices=[1, 2], default=[1, 2])
    parser.add_argument("--max-mae", type=float, default=15.0)
    args = parser.parse_args()
    paths = {name: value.resolve(strict=True) for name, value in {
        "baseline": args.baseline, "current": args.current, "prepared": args.prepared,
        "vips": args.vips}.items()}
    out = args.out.resolve()
    print(f"Intel JPEG VPP comparison: {out}", flush=True)
    out.mkdir(parents=True, exist_ok=False)
    builds = {name: paths[name] for name in ("baseline", "current")}
    build_hashes = {name: digest(path) for name, path in builds.items()}
    source_hashes = {}
    oriented = out / "prepared-orientation6"
    sources = {}
    operations = {}
    for size in ("2048x1152", "5120x2880"):
        inputs = sorted((paths["prepared"] / size / "jpeg-inputs").glob("*.jpg"))
        if len(inputs) != 6:
            raise ValueError(f"expected six JPEG inputs for {size}")
        sources[size] = paths["prepared"] / size / "jpeg-inputs"
        size_oriented = oriented / size
        size_oriented.mkdir(parents=True)
        for path in inputs:
            raw = path.read_bytes()
            source_hashes[path] = digest(path)
            with Image.open(io.BytesIO(raw)) as image:
                if image.getexif().get(274) not in (None, 1):
                    raise ValueError(f"source already oriented: {path}")
                operations[size] = geometry(image.size)
            tagged = size_oriented / path.name
            tagged.write_bytes(tagged_orientation6(raw))
            source_hashes[tagged] = digest(tagged)
    graphs = {}
    for size in sources:
        for variant in VARIANTS:
            for build_name, executable in builds.items():
                ops = operations[size] if variant == TRANSFORMED else []
                path = out / f"graph-{size}-{variant}-{build_name}.json"
                path.write_text(json.dumps(make_graph(ops), indent=2) + "\n", encoding="utf-8")
                graphs[(size, variant, build_name)] = (path, ops)
    results = []
    successful = 0
    for size in sources:
        for workers_per_run in args.workers:
            for variant in VARIANTS:
                runs = {name: [] for name in builds}
                stable_hashes = {}
                for round_index in range(args.rounds):
                    order = ["baseline", "current"]
                    if (round_index + VARIANTS.index(variant)) % 2:
                        order.reverse()
                    for build_name in order:
                        exe = builds[build_name]
                        graph, ops = graphs[(size, variant, build_name)]
                        input_dir = sources[size] if variant == IDENTITY else oriented / size
                        tag = f"{size}-{variant}-w{workers_per_run}-r{round_index}-{build_name}"
                        print(f"Run {tag}", flush=True)
                        report_path = out / f"{tag}-report.json"
                        exports = out / tag
                        start = time.perf_counter()
                        with (out / f"{tag}.stdout.txt").open("xb") as stdout, \
                             (out / f"{tag}.stderr.txt").open("xb") as stderr:
                            run = subprocess.run(
                                [str(exe), "--vips-library", str(paths["vips"]), "run",
                                 "--workflow", str(graph), str(input_dir), "--output", str(exports),
                                 "--workers", str(workers_per_run), "--backend-threads", "2",
                                 "--memory-mb", "4096", "--report", str(report_path)],
                                stdout=stdout, stderr=stderr, timeout=300, check=False)
                        wall_ms = (time.perf_counter() - start) * 1000
                        if run.returncode:
                            raise RuntimeError(f"{tag} failed: exit {run.returncode}")
                        report = json.loads(report_path.read_text(encoding="utf-8"))
                        jobs = report["jobs"]
                        if len(jobs) != 6 or report["summary"]["succeeded"] != 6:
                            raise ValueError(f"{tag}: incomplete batch")
                        hashes = {}
                        quality = []
                        for job in jobs:
                            if job["state"] != "succeeded" or job["backend"] != "intel-jpeg":
                                raise ValueError(f"{tag}: unexpected route {job}")
                            method = job["verification"]["method"]
                            marker = "cropped/rotated/mirrored by oneVPL VPP"
                            if variant == IDENTITY or build_name == "baseline":
                                if marker in method:
                                    raise ValueError(f"{tag}: unexpected VPP surface route: {method}")
                            elif marker not in method:
                                raise ValueError(f"{tag}: VPP surface route not reported: {method}")
                            if variant == IDENTITY and "direct D3D11 NV12 surface to oneVPL HW JPEG encode" not in method:
                                raise ValueError(f"{tag}: identity surface route not reported: {method}")
                            output = Path(job["output"])
                            if native_path(output).parent != exports:
                                raise ValueError(f"{tag}: output escaped requested directory")
                            hashes[output.name] = digest(output)
                            with Image.open(output) as actual, Image.open(job["source"]) as expected_image:
                                actual_rgb = np.asarray(actual.convert("RGB"), dtype=np.int16)
                                expected_rgb = reference(expected_image, variant, ops)
                            if actual_rgb.shape != expected_rgb.shape:
                                raise ValueError(f"{tag}: {output.name} dimensions {actual_rgb.shape} != {expected_rgb.shape}")
                            error = np.abs(actual_rgb - expected_rgb)
                            mae, maximum = float(error.mean()), int(error.max())
                            if mae > args.max_mae:
                                raise ValueError(f"{tag}: {output.name} independent RGB MAE {mae} exceeds {args.max_mae}")
                            quality.append({"name": output.name, "rgb_mae": mae, "rgb_max": maximum})
                        if build_name in stable_hashes and stable_hashes[build_name] != hashes:
                            raise ValueError(f"{tag}: output bytes changed between rounds")
                        stable_hashes[build_name] = hashes
                        execute_ms = [job["timings"]["execute_us"] / 1000 for job in jobs]
                        runs[build_name].append({"wall_ms": wall_ms, "execute_ms": execute_ms,
                            "execute_sum_ms": sum(execute_ms), "report": str(report_path),
                            "quality": quality, "output_hashes": hashes})
                        successful += 6
                if variant == IDENTITY and stable_hashes["baseline"] != stable_hashes["current"]:
                    raise ValueError("identity bytes changed in current build")
                summary = {}
                for build_name, values in runs.items():
                    summary[build_name] = {
                        "wall_median_ms": statistics.median(item["wall_ms"] for item in values),
                        "execute_sum_median_ms": statistics.median(item["execute_sum_ms"] for item in values),
                        "single_job_execute_median_ms": statistics.median(t for item in values for t in item["execute_ms"]),
                        "quality_mae_max": max(point["rgb_mae"] for item in values for point in item["quality"]),
                        "quality_rgb_max": max(point["rgb_max"] for item in values for point in item["quality"]),
                    }
                summary["wall_speedup"] = summary["baseline"]["wall_median_ms"] / summary["current"]["wall_median_ms"]
                summary["execute_sum_speedup"] = summary["baseline"]["execute_sum_median_ms"] / summary["current"]["execute_sum_median_ms"]
                results.append({"size": size, "variant": variant, "workers": workers_per_run, "runs": runs,
                    "summary": summary, "identity_bytes_equal": stable_hashes["baseline"] == stable_hashes["current"] if variant == IDENTITY else None})
                print(f"PASS {size} {variant} w{workers_per_run}: {summary}", flush=True)
    for path, value in source_hashes.items():
        if digest(path) != value:
            raise ValueError(f"input changed: {path}")
    for name, path in builds.items():
        if digest(path) != build_hashes[name]:
            raise ValueError(f"executable changed: {path}")
    report = {"build_profile": "release", "rounds": args.rounds, "backend_threads": 2,
        "memory_mb": 4096, "vips_library": str(paths["vips"]), "executable_sha256": build_hashes,
        "successful_jobs": successful, "inputs_unmodified": True,
        "timing_scope": "wall includes startup, preflight, execution, verification, commit and exit; execute_sum is the sum of per-job execute_ms and single-job medians must not be summed across workers",
        "quality_scope": "Pillow full RGB decode/reference; same JPEG quality 95 for both builds, not equal quality across codecs",
        "results": results}
    (out / "results.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"ALL PASS: {successful} jobs; {out / 'results.json'}", flush=True)


if __name__ == "__main__":
    main()
