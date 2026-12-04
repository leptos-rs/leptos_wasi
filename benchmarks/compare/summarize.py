"""Markdown table of median req/s (and p99 ms) per server and endpoint.

Usage: python3 summarize.py results/4cpu/measurements.csv
"""

import csv
import statistics
import sys
from collections import defaultdict

rows = list(csv.DictReader(open(sys.argv[1])))
servers = list(dict.fromkeys(row["server"] for row in rows))
endpoints = list(dict.fromkeys(row["endpoint"] for row in rows))
rps, p99 = defaultdict(list), defaultdict(list)
for row in rows:
    key = row["server"], row["endpoint"]
    rps[key].append(float(row["rps"]))
    p99[key].append(float(row["p99_ms"]))

print("| Endpoint | " + " | ".join(servers) + " |")
print("|---|" + "---:|" * len(servers))
for endpoint in endpoints:
    cells = []
    for server in servers:
        key = server, endpoint
        if key in rps:
            cells.append(
                f"{statistics.median(rps[key]):,.0f} ({statistics.median(p99[key]):.2f} ms)"
            )
        else:
            cells.append("–")
    print(f"| {endpoint} | " + " | ".join(cells) + " |")
