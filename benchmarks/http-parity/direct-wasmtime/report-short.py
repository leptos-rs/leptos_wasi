import argparse
import csv
import json
import statistics
from collections import defaultdict
from pathlib import Path

HTTP = ("/plain", "/json", "/users/12345")
DIRECT = "Direct WASI HTTP P2"
REFERENCE = "Leptos WASI P2 tuned (reference)"
CANDIDATE = "Leptos WASI P2 selected"


def load(output, name, rounds):
    folder = output / name
    plan = json.loads((folder / "plan.json").read_text())
    expected = {
        (stack["label"], run, path): folder / f"{run}-64-{i}-{j}"
        for run in range(1, rounds + 1)
        for i, stack in enumerate(plan)
        for j, path in enumerate(stack["paths"])
    }
    with (folder / "measurements.csv").open() as source:
        rows = list(csv.DictReader(source))
    keys = {(r["stack"], int(r["round"]), r["path"]) for r in rows}
    if keys != expected.keys() or len(rows) != len(expected):
        raise ValueError(f"Incomplete {name}: {len(rows)} of {len(expected)}")
    stats = defaultdict(list)
    for row in rows:
        assert row["concurrency"] == "64"
        prefix = expected[row["stack"], int(row["round"]), row["path"]]
        for suffix in (".warmup", ".json"):
            record = json.loads(prefix.with_suffix(suffix).read_text())
            assert record["summary"]["successRate"] == 1
            assert not record["errorDistribution"] and set(record["statusCodeDistribution"]) == {"200"}
        data = tuple(float(row[x]) for x in ("rps", "p50_ms", "p99_ms", "peak_rss_kib"))
        assert data[:3] == (record["summary"]["requestsPerSec"], record["latencyPercentiles"]["p50"] * 1000,
                            record["latencyPercentiles"]["p99"] * 1000)
        stats[row["stack"], row["path"]].append(data)
    return {key: tuple(map(statistics.median, zip(*samples))) for key, samples in stats.items()}


def cell(sample):
    if not sample:
        return "—"
    rps, p50, p99, rss = sample
    return f"{rps:,.0f} / {p50:.3f} / {p99:.3f} / {rss / 1024:.1f}"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    comparison = load(args.output, "comparison", 3)
    pilot = load(args.output, "pilot", 1)
    confirmation = load(args.output, "confirmation", 3)
    settings = json.loads((args.output / "selection.json").read_text())

    print("# Direct WASI HTTP and Leptos on Wasmtime")
    print("\nAll runs used oha 1.17.0, HTTP/1.1 keep-alive, 64 connections, a 5-second")
    print("warmup and a 10-second timed window, with server/client CPUs pinned to")
    print("0–3/4–7. All warmup and timed responses were HTTP 200 without client errors.")
    print("Wasmtime 50.0.0 ran both locally precompiled P2 guests with speed codegen,")
    print("the compiler cache enabled, reuse 20,000 and 64 outgoing-body chunks.")
    print("The [stopped parity matrix](../RESULTS.md#full-parity-protocol) includes the")
    print("native and Spin stacks under a longer protocol; those are not matched short runs.")
    print("\n## Matched direct vs. Leptos (three runs)")
    print("\nThe direct stack ran first in each round.")
    print("\nEach cell is **req/s / p50 ms / p99 ms / peak RSS MiB**, each the median of three runs.")
    print("\n| Stack | Plaintext | JSON | Path |\n|---|---:|---:|---:|")
    for label in (DIRECT, REFERENCE):
        print("| " + " | ".join([label, *(cell(comparison[label, path]) for path in HTTP)]) + " |")
    print("\nThe direct guest does not render SSR and returns fixed JSON bytes; Leptos")
    print("serializes a typed result. This is a framework-free lower-overhead control,")
    print("not a claim that the guests perform equal work internally.")
    print("\n## Leptos Wasmtime tuning")
    print("\nPlaintext flag screening was a single timed sample per setting, compared")
    print("with a JIT baseline using the same guest and base settings. Treat near ties as noise.")
    print("\n| Configuration | req/s / p50 ms / p99 ms / RSS MiB |\n|---|---:|")
    for (label, _), sample in pilot.items():
        print(f"| {label} | {cell(sample)} |")
    for label in settings["rejected"]:
        print(f"| {label} | Not measured: failed preflight |")
    if "Epoch interruption" in settings["rejected"]:
        print("\nEnabling epoch interruption alone returned HTTP 500 in preflight; it is not an overhead measurement.")
    print("\nCandidate: **" + settings["candidate"] + "**.")
    if settings["flags"]:
        print("\nAdditional CLI flags: `" + " ".join(settings["flags"]) + "`.")
    print("\nThree-run confirmation (separate from the direct comparison):")
    plan = json.loads((args.output / "confirmation/plan.json").read_text())
    print("Artifact mode: " + ("AOT for both configurations." if all(
        s["command"][-1].endswith(".cwasm") for s in plan
    ) else "cached JIT for both configurations."))
    print("\n| Configuration | Plaintext | SSR |\n|---|---:|---:|")
    for label in dict.fromkeys(label for label, _ in confirmation):
        print("| " + " | ".join([label, *(cell(confirmation[label, path]) for path in ("/plain", "/"))]) + " |")
    if (CANDIDATE, "/plain") in confirmation:
        gains = [confirmation[CANDIDATE, path][0] / confirmation[REFERENCE, path][0] for path in ("/plain", "/")]
        print(f"\nCandidate request-rate change: {gains[0] - 1:+.1%} plaintext, {gains[1] - 1:+.1%} SSR.")
        if min(gains) >= 1.03:
            print("The candidate improved both tested endpoints by at least 3%; check latency and RSS before adoption.")
        else:
            print("Retain the existing tuned flags; the candidate did not improve both workloads by at least 3%.")
    else:
        print("\nRetain the existing tuned flags; the one-sample screen selected no additional flags.")
    print("\nStartup timing and guest profiling were omitted to keep this follow-up short.")
    print("Raw measurements: [direct comparison](reference-comparison.csv),")
    print("[flag screen](reference-pilot.csv), and [confirmation](reference-confirmation.csv).")


if __name__ == "__main__":
    main()
