import argparse
import csv
import os
import re
import signal
import subprocess
import time
import urllib.error
import urllib.request
from pathlib import Path


ENDPOINTS = {
    "/plain": (b"Hello, World!", "text/plain"),
    "/json": (b'{"message":"Hello, World!"}', "application/json"),
    "/users/12345": (b"12345", "text/plain"),
}


def smoke(base, server):
    checks = {**ENDPOINTS, "/users/67890": (b"67890", "text/plain")}
    for _ in range(300):
        if server.poll() is not None:
            raise RuntimeError(f"server exited with status {server.returncode}; see server log")
        try:
            for path, expected in checks.items():
                with urllib.request.urlopen(base + path, timeout=2) as response:
                    actual = (response.read(), response.headers.get_content_type())
                    if response.status != 200 or actual != expected:
                        raise RuntimeError(f"{path}: unexpected response {response.status}, {actual!r}")
            return
        except urllib.error.HTTPError as error:
            raise RuntimeError(f"{error.url}: unexpected HTTP status {error.code}") from error
        except urllib.error.URLError:
            time.sleep(0.1)
    raise RuntimeError("server did not become healthy; see server log")


def spin_trigger_pid(launcher):
    children = subprocess.check_output(
        ["ps", "--no-headers", "--ppid", str(launcher), "-o", "pid=,args="], text=True
    )
    for line in children.splitlines():
        pid, command = line.strip().split(None, 1)
        if " trigger http" in command:
            return int(pid)
    raise RuntimeError(f"could not identify Spin HTTP trigger under PID {launcher}: {children}")


def rss_kib(pid):
    status = Path(f"/proc/{pid}/status").read_text()
    return int(re.search(r"^VmRSS:\s+(\d+)", status, re.MULTILINE)[1])


def percentile_ms(output, percentile):
    match = re.search(rf"^\s*{percentile}%\s+([\d.]+)(us|ms|s|m)\b", output, re.MULTILINE)
    return float(match[1]) * {"us": 0.001, "ms": 1, "s": 1000, "m": 60000}[match[2]]


def measure(args, url, pid, log, duration):
    command = [
        "taskset", "-c", args.client_cpus, args.wrk, "-t", "4",
        "-c", "64", "-d", f"{duration}s", "--timeout", "2s", "--latency", url,
    ]
    with log.open("w") as output, subprocess.Popen(
        command, stdout=output, stderr=subprocess.STDOUT
    ) as client:
        peak = rss_kib(pid)
        while client.poll() is None:
            peak = max(peak, rss_kib(pid))
            time.sleep(0.25)
    output = log.read_text()
    if client.returncode or "Socket errors:" in output or "Non-2xx or 3xx responses:" in output:
        raise RuntimeError(f"invalid load run; see {log}")
    return (
        float(re.search(r"Requests/sec:\s+([\d.]+)", output)[1]),
        percentile_ms(output, 50), percentile_ms(output, 99), peak,
    )


def server_command(args, addr):
    if args.runtime == "wasmtime":
        return [
            args.server, "serve", "-S", "cli=y", "--addr", addr,
            "--max-instance-reuse-count", "128", "--max-instance-concurrent-reuse-count", "16",
            args.app,
        ]
    if args.runtime == "spin":
        return [args.server, "up", "--from", args.app, "--listen", addr]
    return [args.server, addr]


def run(args):
    args.output.mkdir(parents=True, exist_ok=True)
    addr = f"127.0.0.1:{args.port}"
    base = f"http://{addr}"
    command = ["taskset", "-c", args.server_cpus, *server_command(args, addr)]
    env = dict(os.environ, TOKIO_WORKER_THREADS="4", RUST_LOG="warn")
    with (args.output / "measurements.csv").open("w", newline="") as data:
        writer = csv.writer(data, lineterminator="\n")
        writer.writerow(("stack", "round", "path", "rps", "p50_ms", "p99_ms", "peak_rss_kib"))
        for round_number in range(1, args.rounds + 1):
            with (args.output / f"{round_number}-server.log").open("w") as log:
                server = subprocess.Popen(
                    command, env=env, start_new_session=True, stdout=log, stderr=subprocess.STDOUT
                )
                try:
                    smoke(base, server)
                    host_pid = spin_trigger_pid(server.pid) if args.runtime == "spin" else server.pid
                    for index, path in enumerate(args.path or ENDPOINTS):
                        tag = f"{round_number}-{index}"
                        measure(args, base + path, host_pid, args.output / f"{tag}.warmup", 2)
                        result = measure(args, base + path, host_pid, args.output / f"{tag}.wrk", 5)
                        row = (args.label, round_number, path, *result)
                        writer.writerow(row)
                        data.flush()
                        print(*row, sep="\t", flush=True)
                finally:
                    try:
                        os.killpg(server.pid, signal.SIGTERM)
                    except ProcessLookupError:
                        pass
                    try:
                        server.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        os.killpg(server.pid, signal.SIGKILL)
                        server.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Benchmark a Leptos HTTP fixture on Linux.")
    parser.add_argument("--runtime", choices=("spin", "wasmtime", "native"), required=True)
    parser.add_argument("--label", required=True)
    parser.add_argument("--server", type=Path, required=True)
    parser.add_argument("--app", type=Path, help="Wasm component for Wasmtime or spin.toml for Spin")
    parser.add_argument("--wrk", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=Path("results"))
    parser.add_argument("--port", type=int, default=18080)
    parser.add_argument("--server-cpus", default="0-3")
    parser.add_argument("--client-cpus", default="4-7")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--path", action="append", choices=ENDPOINTS)
    args = parser.parse_args()
    if args.runtime != "native" and args.app is None:
        parser.error("--app is required when using a component runtime")
    run(args)
