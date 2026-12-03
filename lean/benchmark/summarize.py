"""Print the median run per stack and path from a run.py measurements.csv."""

import csv
import sys
from collections import defaultdict

rows = defaultdict(list)
with open(sys.argv[1]) as data:
    for row in csv.DictReader(data):
        rows[(row["stack"], row["concurrency"], row["path"])].append(row)

print("| Stack | Conns | Path | req/s | p50 ms | p99 ms | all runs | peak RSS MiB |")
print("|---|---:|---|---:|---:|---:|---|---:|")
for (stack, conns, path), runs in rows.items():
    runs.sort(key=lambda row: float(row["rps"]))
    median = runs[len(runs) // 2]
    every = ", ".join(f"{float(row['rps']):,.0f}" for row in runs)
    peak = max(int(row["peak_rss_kib"]) for row in runs) // 1024
    print(
        f"| {stack} | {conns} | `{path}` | {float(median['rps']):,.0f} | "
        f"{float(median['p50_ms']):.2f} | {float(median['p99_ms']):.2f} | {every} | {peak} |"
    )
