import argparse
import csv
import itertools
import json
import os
import re
import signal
import socket
import subprocess
import time
import urllib.error
import urllib.request
from contextlib import contextmanager
from pathlib import Path

ENDPOINTS = {
    "/plain": (b"Hello, World!", "text/plain"),
    "/json": (b'{"message":"Hello, World!"}', "application/json"),
    "/users/12345": (b"12345", "text/plain"),
    "/": (b'id="ssr-marker"', "text/html"),
    "/cached": (b'id="ssr-marker"', "text/html"),
}


def expectation(stack, path):
    """(body or None, exact, mime or None, status) for a path.

    Paths outside ENDPOINTS are described by the stack's optional
    "expect": {"/path": {"status": 404, "contains": "...", "mime": "..."}}.
    """
    if path in ENDPOINTS:
        body, mime = ENDPOINTS[path]
        return body, path not in ("/", "/cached"), mime, 200
    spec = stack.get("expect", {}).get(path, {})
    contains = spec.get("contains")
    return (contains.encode() if contains else None), False, spec.get("mime"), spec.get("status", 200)


def fetch(url):
    try:
        with urllib.request.urlopen(url, timeout=2) as response:
            return response.status, response.read(), response.headers.get_content_type()
    except urllib.error.HTTPError as error:
        return error.code, error.read(), error.headers.get_content_type()


def smoke(base, server, stack, paths):
    checks = {path: expectation(stack, path) for path in paths}
    if "/users/12345" in checks:
        checks["/users/67890"] = (b"67890", True, "text/plain", 200)
    for _ in range(300):
        if server.poll() is not None:
            raise RuntimeError(f"server exited with status {server.returncode}; see server log")
        try:
            for path, (body, exact, mime, status) in checks.items():
                code, actual, kind = fetch(base + path)
                matches = body is None or (actual == body if exact else body in actual)
                if code != status or not matches or (mime and kind != mime):
                    raise RuntimeError(f"{path}: unexpected response {code} {kind}, {actual[:300]!r}")
            return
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


def measure(args, url, pid, log, duration, concurrency, status=200):
    command = [
        "taskset", "-c", args.client_cpus, args.oha, "--no-tui",
        "--output-format", "json", "--http-version", "1.1", "-w",
        "-z", f"{duration}s", "-c", str(concurrency), url,
    ]
    env = dict(os.environ, TOKIO_WORKER_THREADS="4")
    with log.open("w") as output, log.with_suffix(".stderr").open("w") as error, subprocess.Popen(
        command, stdout=output, stderr=error, env=env
    ) as client:
        peak = rss_kib(pid)
        while client.poll() is None:
            peak = max(peak, rss_kib(pid))
            time.sleep(0.25)
    if client.returncode:
        raise RuntimeError(f"load generator exited with status {client.returncode}; see {log}")
    result = json.loads(log.read_text())
    statuses = result["statusCodeDistribution"]
    if not statuses or result["errorDistribution"] or any(
        int(code) != status for code in statuses
    ):
        raise RuntimeError(f"invalid load run; see {log}")
    latency = result["latencyPercentiles"]
    return (result["summary"]["requestsPerSec"], latency["p50"] * 1000, latency["p99"] * 1000, peak)


def port_in_use(addr):
    host, port = addr.rsplit(":", 1)
    with socket.socket() as probe:
        return probe.connect_ex((host, int(port))) == 0


@contextmanager
def running_server(args, stack, log, addr):
    # SO_REUSEPORT servers would silently share the port with a stray one.
    if port_in_use(addr):
        raise RuntimeError(f"{addr} is already in use; stop the old server first")
    command = [os.path.expandvars(part.replace("{addr}", addr)) for part in stack["command"]]
    env = {**os.environ, "TOKIO_WORKER_THREADS": "4", "RUST_LOG": "warn", **stack.get("env", {})}
    with log.open("w") as output:
        server = subprocess.Popen(
            ["taskset", "-c", args.server_cpus, *command], env=env, cwd=stack.get("cwd"),
            start_new_session=True, stdout=output, stderr=subprocess.STDOUT,
        )
        try:
            smoke(f"http://{addr}", server, stack, stack["paths"])
            yield spin_trigger_pid(server.pid) if stack.get("spin") else server.pid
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


def run(args):
    stacks = json.loads(args.plan.read_text())
    args.output.mkdir(parents=True, exist_ok=True)
    addr = f"127.0.0.1:{args.port}"
    base = f"http://{addr}"
    with (args.output / "measurements.csv").open("w", newline="") as data:
        writer = csv.writer(data, lineterminator="\n")
        writer.writerow(("stack", "round", "concurrency", "path", "rps", "p50_ms", "p99_ms", "peak_rss_kib"))
        for round_index, concurrency in itertools.product(range(args.rounds), args.concurrency):
            order = stacks[round_index % len(stacks):] + stacks[:round_index % len(stacks)]
            if (round_index + args.concurrency.index(concurrency)) % 2:
                order = order[::-1]
            for stack in order:
                tag = f"{round_index + 1}-{concurrency}-{stacks.index(stack)}"
                paths = [path for path in stack["paths"] if not args.path or path in args.path]
                if not paths:
                    continue
                with running_server(args, stack, args.output / f"{tag}-server.log", addr) as pid:
                    for index, path in enumerate(paths):
                        prefix = args.output / f"{tag}-{index}"
                        status = expectation(stack, path)[3]
                        if args.warmup:
                            measure(args, base + path, pid, prefix.with_suffix(".warmup"), args.warmup, concurrency, status)
                        measurement = measure(args, base + path, pid, prefix.with_suffix(".json"), args.duration, concurrency, status)
                        row = (stack["label"], round_index + 1, concurrency, path, *measurement)
                        writer.writerow(row)
                        data.flush()
                        print(*row, sep="\t", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Compare HTTP/1.1 servers on Linux. Plan commands may use {addr} and $ENV variables.")
    parser.add_argument("--plan", type=Path, required=True, help="JSON list of stacks and server commands")
    parser.add_argument("--oha", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=Path("results/latest"))
    parser.add_argument("--port", type=int, default=18080)
    parser.add_argument("--server-cpus", default="0-3")
    parser.add_argument("--client-cpus", default="4-7")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--concurrency", type=int, nargs="+", default=[64])
    parser.add_argument("--warmup", type=int, default=5)
    parser.add_argument("--duration", type=int, default=10)
    parser.add_argument("--path", action="append")
    opts = parser.parse_args()
    if min(opts.rounds, opts.duration, *opts.concurrency) < 1 or opts.warmup < 0:
        parser.error("rounds, duration and concurrency must be positive; warmup must be nonnegative")
    run(opts)
