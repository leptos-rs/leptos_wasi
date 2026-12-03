"""Apply the regression gate to a same-run A/B measurements.csv.

Stacks are paired by label: "base:<name>" against "candidate:<name>".
Exit status 0 = pass, 1 = regression, 2 = rerun with more rounds.
"""

import argparse
import csv
import statistics
import sys
from collections import defaultdict

parser = argparse.ArgumentParser()
parser.add_argument("csv")
parser.add_argument("--pass-pct", type=float, default=3.0)
parser.add_argument("--fail-pct", type=float, default=5.0)
args = parser.parse_args()

runs = defaultdict(list)
with open(args.csv) as data:
    for row in csv.DictReader(data):
        side, _, name = row["stack"].partition(":")
        runs[(name, row["path"], side)].append(float(row["rps"]))

verdict = 0
print("| Stack | Path | base req/s | candidate req/s | change | gate |")
print("|---|---|---:|---:|---:|---|")
for name, path in sorted({(n, p) for n, p, _ in runs}):
    base = runs.get((name, path, "base"))
    cand = runs.get((name, path, "candidate"))
    if not base or not cand:
        continue
    b, c = statistics.median(base), statistics.median(cand)
    change = (c - b) / b * 100
    if change >= -args.pass_pct:
        gate = "pass"
    elif change >= -args.fail_pct:
        gate = "rerun"
        verdict = max(verdict, 2)
    else:
        gate = "FAIL"
        verdict = 1
    print(f"| {name} | `{path}` | {b:,.0f} | {c:,.0f} | {change:+.1f}% | {gate} |")
sys.exit(verdict)
