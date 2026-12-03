import argparse
import json
from pathlib import Path

HTTP = ["/plain", "/json", "/users/12345"]
LEPTOS = [*HTTP, "/"]


def main():
    parser = argparse.ArgumentParser(description="Build an HTTP parity run plan.")
    parser.add_argument("--wasmtime", type=Path, required=True)
    parser.add_argument("--spin", type=Path, required=True)
    parser.add_argument("--wasi-fixture", type=Path, default=Path(__file__).resolve().parent)
    parser.add_argument("--spin-fixture", type=Path, required=True)
    parser.add_argument("--ruvel", type=Path)
    parser.add_argument("--laravel", type=Path)
    parser.add_argument("--ntex", type=Path)
    parser.add_argument("--nodelay", type=Path, help="Optional local Spin TCP_NODELAY experiment")
    parser.add_argument("--pilot", action="store_true")
    parser.add_argument("--p2-build", choices=("release", "bench-optimized", "binaryen", "precompiled"),
                        default="bench-optimized")
    parser.add_argument("--spin-build", choices=("release", "bench-optimized"), default="bench-optimized")
    args = parser.parse_args()
    wasi = args.wasi_fixture.resolve()
    spin = args.spin_fixture.resolve()
    configs = []

    def wasmtime(label, profile, abi, reuse, buffer=1, precompile=False):
        build = wasi / "target/wasm32-wasip2" / profile
        flags = ["-S", f"http-outgoing-body-buffer-chunks={buffer}"]
        if precompile:
            flags += ["--allow-precompiled"]
        if abi == "p3":
            flags += ["--max-instance-concurrent-reuse-count", "16"]
        configs.append({
            "label": label, "paths": LEPTOS,
            "command": [
                str(args.wasmtime.resolve()), "serve", "-S", "cli=y", "-O", "opt-level=2", "-C", "cache=y",
                "--max-instance-reuse-count", str(reuse), *flags, "--addr", "{addr}",
                str(build / f"{abi}.{'cwasm' if precompile else 'wasm'}"),
            ],
        })

    def spin_stack(label, profile, abi, fixture, nodelay=False):
        manifest = fixture / ("spin.toml" if fixture == spin else f"spin-{abi}.toml")
        env = {"LD_PRELOAD": str(args.nodelay.resolve())} if nodelay else {}
        # A staged manifest points to the selected profile and component.
        config = manifest.read_text()
        config = config.replace("/release/", f"/{profile}/")
        staged = fixture / "target" / f"spin-{abi}-{profile}.toml"
        staged.write_text(config.replace('source = "target/', 'source = "'))
        configs.append({
            "label": label, "paths": LEPTOS, "spin": True, "env": env, "cwd": str(fixture),
            "command": [str(args.spin.resolve()), "up", "--from", str(staged), "--listen", "{addr}"],
        })

    if args.pilot:
        wasmtime("Wasmtime P2 release reuse=128", "release", "p2", 128)
        wasmtime("Wasmtime P2 release tuned", "release", "p2", 20000, 64)
        wasmtime("Wasmtime P2 optimized tuned", "bench-optimized", "p2", 20000, 64)
        wasmtime("Wasmtime P2 optimized precompiled", "bench-optimized", "p2", 20000, 64, True)
        if (wasi / "target/wasm32-wasip2/bench-optimized/p2-opt.wasm").is_file():
            wasmtime("Wasmtime P2 optimized Binaryen", "bench-optimized", "p2-opt", 20000, 64)
        wasmtime("Wasmtime P3 optimized reuse=128", "bench-optimized", "p3", 128)
        spin_stack("Spin P2 default", "bench-optimized", "p2", wasi)
        spin_stack("Spin P3 final default", "bench-optimized", "p3", wasi)
        spin_stack("Spin March RC default", "bench-optimized", "rc", spin)
        if args.nodelay:
            spin_stack("Spin P3 final NODELAY release", "release", "p3", wasi, True)
    else:
        for name, server in [("Ruvel", args.ruvel), ("Laravel Rust", args.laravel), ("ntex", args.ntex)]:
            if server:
                configs.append({"label": name, "paths": HTTP, "command": [str(server.resolve()), "{addr}"]})
        profile = "release" if args.p2_build == "release" else "bench-optimized"
        abi = "p2-opt" if args.p2_build == "binaryen" else "p2"
        wasmtime("leptos_wasi + Wasmtime P2 tuned", profile, abi, 20000, 64, args.p2_build == "precompiled")
        wasmtime("leptos_wasi + Wasmtime P3", "bench-optimized", "p3", 128)
    if args.nodelay or not args.pilot:
        suffix = " TCP_NODELAY experiment" if args.nodelay else " default"
        p2_nodelay = bool(args.nodelay and args.pilot)
        spin_stack("leptos_wasi + Spin P2" + (suffix if p2_nodelay else " default"),
                   args.spin_build, "p2", wasi, p2_nodelay)
        spin_stack("leptos_wasi + Spin final P3" + suffix, args.spin_build, "p3", wasi, bool(args.nodelay))
        spin_stack("leptos-spin + Spin March RC" + suffix, args.spin_build, "rc", spin, bool(args.nodelay))
    print(json.dumps(configs, indent=2))


if __name__ == "__main__":
    main()
