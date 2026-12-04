"""Same-run benchmark of the shared compare app on every server.

Each server runs pinned to --server-cpus with as many workers as CPUs; oha
runs on --client-cpus. Every endpoint is checked once before it is loaded,
and a run with any non-2xx response or transport error is rejected.

    python3 bench.py --oha oha --wasmtime wasmtime --output results/4cpu
    python3 bench.py ... --server-cpus 0 --concurrency 16 --output results/1cpu
"""

import argparse
import csv
import json
import os
import re
import signal
import socket
import subprocess
import time
import urllib.request
from contextlib import contextmanager
from pathlib import Path

HERE = Path(__file__).resolve().parent
FORM = "application/x-www-form-urlencoded"

# name: (method, path, body, headers, expected substring)
ENDPOINTS = {
    "counter page": ("GET", "/", None, {}, b"Increment Counter"),
    "about page": ("GET", "/about", None, {}, b'id="about"'),
    "islands-router nav": ("GET", "/about", None, {"Islands-Router": "true"}, b'id="about"'),
    "get_count": ("POST", "/api/get_count", b"", {"Content-Type": FORM}, b"0"),
    "increment_count": (
        "POST", "/api/increment_count", b"current=41&operation_id=bench",
        {"Content-Type": FORM}, b"42",
    ),
    "hello (GET json)": ("GET", "/api/hello", None, {}, b'{"message":"Hello, World!"}'),
    "static counter.js": ("GET", "/pkg/counter.js", None, {}, b"initSync"),
}


def servers(args, threads):
    site = HERE / "target/site"
    wasmtime = [
        args.wasmtime, "serve", "-S", "cli=y", "-O", "opt-level=2",
        "--max-instance-reuse-count", "20000", "--dir", f"{site}::/site",
        "--addr", "{addr}",
    ]
    return {
        "axum": [str(HERE / "target/release/compare-axum"), "{addr}"],
        "ntex": [str(HERE / "ntex/target/release/compare-ntex"), "{addr}"],
        "leptos_wasi (wasmtime serve)": [
            *wasmtime, str(HERE / "target/wasi/wasm32-wasip2/release/compare_wasi.wasm"),
        ],
        "lean (wasmtime serve)": [
            *wasmtime, str(HERE / "lean/target/wasm32-wasip2/release/compare_lean.wasm"),
        ],
        "lean (custom host)": [
            str(HERE / "../wasmtime-host/target/release/lean-wasmtime-host"),
            "--threads", str(threads), "--assets", f"/pkg={site}/pkg",
            "--addr", "{addr}", str(HERE / "lean/target/run/core/unbundled-module0.wasm"),
        ],
    }


def cpu_count(spec):
    count = 0
    for part in spec.split(","):
        lo, _, hi = part.partition("-")
        count += int(hi or lo) - int(lo) + 1
    return count


def request(base, endpoint):
    method, path, body, headers, _ = ENDPOINTS[endpoint]
    req = urllib.request.Request(base + path, data=body, method=method, headers=headers)
    with urllib.request.urlopen(req, timeout=5) as response:
        return response.status, response.read()


def check(base, endpoint):
    status, body = request(base, endpoint)
    expected = ENDPOINTS[endpoint][4]
    if status != 200 or expected not in body:
        raise RuntimeError(f"{endpoint}: status {status}, missing {expected!r}")


def rss_kib(pid):
    try:
        status = Path(f"/proc/{pid}/status").read_text()
    except FileNotFoundError:
        return 0
    return int(re.search(r"^VmRSS:\s+(\d+)", status, re.MULTILINE)[1])


def oha(args, base, endpoint, seconds, log, pid):
    method, path, body, headers, _ = ENDPOINTS[endpoint]
    command = [
        "taskset", "-c", args.client_cpus, args.oha, "--no-tui", "--output-format", "json",
        "--http-version", "1.1", "-w", "-z", f"{seconds}s", "-c", str(args.concurrency), "-m", method,
    ]
    for name, value in headers.items():
        command += ["-H", f"{name}: {value}"]
    if body is not None:
        command += ["-d", body.decode()]
    command.append(base + path)
    peak = 0
    with log.open("w") as out, subprocess.Popen(command, stdout=out, stderr=subprocess.STDOUT) as client:
        while client.poll() is None:
            peak = max(peak, rss_kib(pid))
            time.sleep(0.25)
    result = json.loads(log.read_text())
    codes = result["statusCodeDistribution"]
    if client.returncode or result["errorDistribution"] or any(int(code) != 200 for code in codes):
        raise RuntimeError(f"invalid load run for {endpoint}; see {log}")
    latency = result["latencyPercentiles"]
    return result["summary"]["requestsPerSec"], latency["p50"] * 1000, latency["p99"] * 1000, peak


@contextmanager
def running(args, command, log, addr):
    host, port = addr.rsplit(":", 1)
    with socket.socket() as probe:
        if probe.connect_ex((host, int(port))) == 0:
            raise RuntimeError(f"{addr} already in use")
    workers = str(cpu_count(args.server_cpus))
    env = dict(os.environ, WORKERS=workers, TOKIO_WORKER_THREADS=workers)
    command = [part.replace("{addr}", addr) for part in command]
    with log.open("w") as out:
        server = subprocess.Popen(
            ["taskset", "-c", args.server_cpus, *command], stdout=out, stderr=subprocess.STDOUT,
            env=env, cwd=HERE, start_new_session=True,
        )
    try:
        for _ in range(100):
            try:
                check(f"http://{addr}", "counter page")
                break
            except Exception:
                if server.poll() is not None:
                    raise RuntimeError(f"server exited; see {log}")
                time.sleep(0.1)
        else:
            raise RuntimeError(f"server not ready; see {log}")
        yield server.pid
    finally:
        os.killpg(server.pid, signal.SIGTERM)
        try:
            server.wait(timeout=5)
        except subprocess.TimeoutExpired:
            os.killpg(server.pid, signal.SIGKILL)
            server.wait()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--oha", required=True)
    parser.add_argument("--wasmtime", required=True)
    parser.add_argument("--output", type=Path, default=HERE / "results/latest")
    parser.add_argument("--server-cpus", default="0-3")
    parser.add_argument("--client-cpus", default="4-7")
    parser.add_argument("--concurrency", type=int, default=64)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--warmup", type=int, default=2)
    parser.add_argument("--duration", type=int, default=8)
    parser.add_argument("--port", type=int, default=18180)
    parser.add_argument("--server", action="append", help="only these servers")
    parser.add_argument("--endpoint", action="append", help="only these endpoints")
    args = parser.parse_args()

    stacks = servers(args, cpu_count(args.server_cpus))
    names = args.server or list(stacks)
    endpoints = args.endpoint or list(ENDPOINTS)
    args.output.mkdir(parents=True, exist_ok=True)
    addr = f"127.0.0.1:{args.port}"
    base = f"http://{addr}"
    with (args.output / "measurements.csv").open("w", newline="") as data:
        writer = csv.writer(data, lineterminator="\n")
        writer.writerow(("server", "round", "endpoint", "rps", "p50_ms", "p99_ms", "peak_rss_kib"))
        for round_index in range(args.rounds):
            # Rotate the order so no server always runs first or last.
            shift = round_index % len(names)
            for name in names[shift:] + names[:shift]:
                tag = f"{round_index + 1}-{re.sub(r'[^a-z0-9]+', '_', name)}"
                with running(args, stacks[name], args.output / f"{tag}.server.log", addr) as pid:
                    for index, endpoint in enumerate(endpoints):
                        check(base, endpoint)
                        log = args.output / f"{tag}-{index}"
                        if args.warmup:
                            oha(args, base, endpoint, args.warmup, log.with_suffix(".warmup.json"), pid)
                        row = (name, round_index + 1, endpoint,
                               *oha(args, base, endpoint, args.duration, log.with_suffix(".json"), pid))
                        writer.writerow(row)
                        data.flush()
                        print(*row, sep="\t", flush=True)


if __name__ == "__main__":
    main()
