import argparse
import csv
import json
import statistics
import subprocess
import sys
from collections import defaultdict
from pathlib import Path
from types import SimpleNamespace

TUNED = ["-S", "cli=y", "-O", "opt-level=2", "-C", "cache=y", "--max-instance-reuse-count", "20000",
         "-S", "http-outgoing-body-buffer-chunks=64"]
POOL = ["-O", "pooling-allocator=y,pooling-total-component-instances=128,pooling-total-core-instances=512,"
              "pooling-total-memories=256,pooling-total-tables=256,pooling-total-stacks=256"]
MEMORY = ["-O", "signals-based-traps=y,memory-reservation=4294967296,memory-guard-size=4294967296"]
FAST = ["-C", "compiler=cranelift", "-W", "epoch-interruption=n,nan-canonicalization=n,relaxed-simd-deterministic=n"]
LABEL_DIRECT = "Direct WASI HTTP P2"
LABEL_REFERENCE = "Leptos WASI P2 tuned (reference)"
LABEL_SELECTED = "Leptos WASI P2 selected"
HTTP = ["/plain", "/json", "/users/12345"]


def stack(wasmtime, label, artifact, flags=(), paths=HTTP):
    return {"label": label, "paths": paths, "command": [
        str(wasmtime), "serve", *TUNED, *flags,
        *(["--allow-precompiled"] if artifact.suffix == ".cwasm" else []),
        "--addr", "{addr}", str(artifact),
    ]}


def settings(oha, output, rounds=3, warmup=5):
    return SimpleNamespace(plan=output / "plan.json", output=output, oha=str(oha),
                           server_cpus="0-3", client_cpus="4-7", concurrency=[64],
                           warmup=warmup, duration=10, path=None, rounds=rounds, port=18083)


def scores(file):
    data = defaultdict(list)
    with file.open() as stream:
        for row in csv.DictReader(stream):
            data[row["stack"], row["path"]].append(float(row["rps"]))
    return {k: statistics.median(v) for k, v in data.items()}


def main():
    parser = argparse.ArgumentParser()
    for name in ("fixture", "wasmtime", "oha", "direct", "output"):
        parser.add_argument(f"--{name}", required=True, type=lambda path: Path(path).resolve())
    parser.add_argument("--tune-only", action="store_true")
    args = parser.parse_args()
    sys.path.insert(0, str(args.fixture))
    from run import run, running_server

    def config(*parts, **options):
        return stack(args.wasmtime, *parts, **options)

    def measure(name, stacks, rounds=3, warmup=5):
        output = args.output / name
        output.mkdir(parents=True, exist_ok=True)
        run_args = settings(args.oha, output, rounds, warmup)
        run_args.plan.write_text(json.dumps(stacks, indent=2) + "\n")
        run(run_args)
        return output / "measurements.csv"

    artifact = args.fixture / "target/wasm32-wasip2/bench-optimized/p2.wasm"
    aot = artifact.with_suffix(".cwasm")
    if not args.tune_only:
        measure("comparison", [config(LABEL_DIRECT, args.direct), config(LABEL_REFERENCE, aot)])
    experiments = {
        "Default tuned JIT": [],
        "Bounded pool": POOL,
        "On-demand allocator": ["-O", "pooling-allocator=n"],
        "Large guards": MEMORY,
        "Bounded pool and large guards": [*POOL, *MEMORY],
        "Explicit fast defaults": [*FAST, "-O", "signals-based-traps=y"],
        "Epoch interruption": ["-W", "epoch-interruption=y"],
        "Fuel enabled": ["-W", "fuel=1000000000000"],
        "Deterministic NaNs/SIMD": ["-W", "nan-canonicalization=y,relaxed-simd-deterministic=y"],
        "Signal traps off": ["-O", "signals-based-traps=n"],
        "Cranelift opt level 0": ["-O", "opt-level=0"],
    }
    cpu_flags = set(next(line for line in Path("/proc/cpuinfo").read_text().splitlines()
                         if line.startswith("flags")).split(":", 1)[1].split())
    if {"sse4_1", "avx", "avx2", "abm"} <= cpu_flags:
        experiments["Explicit host ISA features"] = ["-C", "cranelift-has_sse41,cranelift-has_avx,"
                                                           "cranelift-has_avx2,cranelift-has_lzcnt"]
    pilot_args = settings(args.oha, args.output, rounds=1)
    accepted = []
    rejected = {}
    for index, (label, flags) in enumerate(experiments.items()):
        variant = config(label, artifact, flags, ["/plain"])
        try:
            with running_server(pilot_args, variant, args.output / f"preflight-{index}.log", "127.0.0.1:18083"):
                pass
        except RuntimeError as error:
            if not flags:
                raise
            rejected[label] = str(error)
            print(f"Rejected {label}: {error}; see preflight-{index}.log", flush=True)
        else:
            accepted.append(variant)
    pilot = scores(measure("pilot", accepted, rounds=1))
    eligible = {"Default tuned JIT", "Bounded pool", "On-demand allocator", "Large guards",
                "Bounded pool and large guards", "Explicit fast defaults", "Explicit host ISA features"}
    signal = {label: value for (label, path), value in pilot.items() if label in eligible}
    best = max(signal, key=signal.get)
    flags = experiments[best]
    confirmation = [config(LABEL_REFERENCE, aot, paths=["/plain", "/"])]
    if flags:
        try:
            chosen = args.output / "selected.cwasm"
            subprocess.run(["taskset", "-c", "0-3", str(args.wasmtime), "compile", "-O", "opt-level=2",
                            "-C", "cache=y", *flags, str(artifact), "-o", str(chosen)], check=True, timeout=45)
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            print("Candidate AOT failed; confirming candidate and reference as JIT instead", flush=True)
            chosen = artifact
            confirmation = [config(LABEL_REFERENCE, artifact, paths=["/plain", "/"])]
        confirmation.append(config(LABEL_SELECTED, chosen, flags, ["/plain", "/"]))
    measure("confirmation", confirmation)
    (args.output / "selection.json").write_text(json.dumps(
        {"candidate": best, "flags": flags, "experiments": experiments, "rejected": rejected}, indent=2
    ) + "\n")


if __name__ == "__main__":
    main()
