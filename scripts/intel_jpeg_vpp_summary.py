"""Print a compact Markdown table from intel_jpeg_vpp_benchmark.py results."""
import json
import sys
from pathlib import Path

report = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
print(f"rounds={report['rounds']} jobs={report['successful_jobs']} inputs_unmodified={report['inputs_unmodified']}")
print("| 尺寸 | 变体 | worker | 基线墙钟 ms | 当前墙钟 ms | 墙钟倍率 | 基线和执行 ms | 当前和执行 ms | 执行和倍率 | 基线 MAE | 当前 MAE |")
print("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
for result in report["results"]:
    b, c = result["summary"]["baseline"], result["summary"]["current"]
    s = result["summary"]
    print(f"| {result['size']} | {result['variant']} | {result['workers']} | "
          f"{b['wall_median_ms']:.2f} | {c['wall_median_ms']:.2f} | {s['wall_speedup']:.3f}× | "
          f"{b['execute_sum_median_ms']:.2f} | {c['execute_sum_median_ms']:.2f} | {s['execute_sum_speedup']:.3f}× | "
          f"{b['quality_mae_max']:.6f} | {c['quality_mae_max']:.6f} |")
