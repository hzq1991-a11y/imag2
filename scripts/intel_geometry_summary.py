"""Summarise the Intel geometry benchmark: v5 baseline against v7 VPP output."""

import json
import pathlib
import statistics

ROOT = pathlib.Path(__file__).resolve().parents[1]


def rows(name):
    data = json.loads((ROOT / "out" / "m5-v7" / name / "results.json").read_text(encoding="utf-8"))
    return {(row["preset"], row["source"]): row for row in data["rows"]}


baseline = rows("intel-baseline")
final = rows("intel-final")
ratios = []
for key, row in final.items():
    old = baseline[key]
    ratio = old["median_ms"] / row["median_ms"]
    ratios.append(ratio)
    print(
        f"{row['preset']:>22} {str(row['input_size']):<10} {row['bit_depth']} bit "
        f"{old['median_ms']:>5.0f} -> {row['median_ms']:>5.0f} ms  {ratio:4.2f}x  "
        f"PSNR {row['rgb_psnr_db']} dB  SSIM {row['rgb_ssim']}"
    )
print(f"cases {len(ratios)}  median ratio {statistics.median(ratios):.2f}x")
for name in ("baseline", "final"):
    data = json.loads((ROOT / "out" / "m5-v7" / f"intel-{name}" / "results.json").read_text(encoding="utf-8"))
    print(name, data["rows"][0]["backend_version"], "|", data["rows"][0]["method"][:110])
