#!/usr/bin/env python3
"""Browser check of the shared compare app on every server started by
`serve.sh`, with a screenshot per page and server.

Usage: browser_test.py [--cdp http://localhost:9222] [--shots DIR] [name=url ...]

Per server:
- `/` and `/about` render without JS, in standards mode;
- `/about` loads the main wasm but not the counter island's split chunk;
- `/` fetches the chunk, loads the count (0) through `get_count`, and two
  clicks raise it to 2 through `increment_count`;
- the islands router moves `/` -> `/about` -> `/` without reloading the
  document (the fetch carries `Islands-Router`), and back/forward work;
- no console error or page error.
"""

import argparse
import re
import sys
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

SERVERS = {
    "axum": "http://127.0.0.1:3001",
    "ntex": "http://127.0.0.1:3002",
    "leptos_wasi-wasmtime-serve": "http://127.0.0.1:3003",
    "lean-wasmtime-serve": "http://127.0.0.1:3004",
    "lean-custom-host": "http://127.0.0.1:3005",
}
MAIN_WASM = re.compile(r"/pkg/counter(_bg)?\.wasm$")
COUNT = "div.tabular-nums"
STATUS = "[data-testid=counter-status]"
BUTTON = "button:has-text('Increment Counter')"


class Failure(Exception):
    pass


def open_page(browser, url, javascript=True):
    context = browser.new_context(
        java_script_enabled=javascript, viewport={"width": 1280, "height": 800}
    )
    page = context.new_page()
    wasm, problems = [], []
    page.on("request", lambda r: r.url.endswith(".wasm") and wasm.append(r.url))
    page.on("console", lambda m: m.type == "error" and problems.append(m.text))
    page.on("pageerror", lambda e: problems.append(str(e)))
    response = page.goto(url)
    if response is None or response.status != 200:
        raise Failure(f"{url} answered {response and response.status}")
    if page.evaluate("() => document.compatMode") != "CSS1Compat":
        raise Failure(f"{url} rendered in quirks mode")
    return context, page, wasm, problems


def settle(page):
    # The islands router swaps pages in a view transition; starting the next
    # navigation before it ends logs "Transition was skipped".
    page.wait_for_load_state("networkidle")
    page.wait_for_timeout(500)


def check(browser, name, base, shots):
    for path, marker in (("/", BUTTON), ("/about", "#about")):
        context, page, _, _ = open_page(browser, base + path, javascript=False)
        if not page.is_visible(marker):
            raise Failure(f"{path} without JS is missing {marker}")
        context.close()

    context, page, wasm, problems = open_page(browser, base + "/about")
    page.wait_for_load_state("networkidle")
    if not any(MAIN_WASM.search(url) for url in wasm):
        raise Failure(f"/about did not load the main wasm: {wasm}")
    if [url for url in wasm if not MAIN_WASM.search(url)]:
        raise Failure(f"/about fetched the island chunk: {wasm}")
    page.screenshot(path=shots / f"{name}-about.png")
    context.close()

    context, page, wasm, problems = open_page(browser, base + "/")
    expect(page.locator(STATUS)).to_have_text("Ready", timeout=10000)
    if not [url for url in wasm if not MAIN_WASM.search(url)]:
        raise Failure(f"/ did not fetch the island chunk: {wasm}")
    expect(page.locator(COUNT)).to_have_text("0")
    page.screenshot(path=shots / f"{name}-home.png")
    for expected in ("1", "2"):
        page.click(BUTTON)
        expect(page.locator(COUNT)).to_have_text(expected, timeout=5000)
        expect(page.locator(STATUS)).to_have_text("Ready", timeout=5000)
    page.screenshot(path=shots / f"{name}-incremented.png")

    fetches = []
    page.on(
        "request",
        lambda r: fetches.append((r.url, r.resource_type, r.headers.get("islands-router"))),
    )
    page.evaluate("() => { window.__marker = 1; }")
    page.click("nav a[href='/about']")
    expect(page.locator("#about")).to_be_visible(timeout=5000)
    settle(page)
    if page.url != base + "/about":
        raise Failure(f"URL after navigation: {page.url}")
    about = [f for f in fetches if f[0] == base + "/about"]
    if not about or about[0][1] == "document" or about[0][2] != "true":
        raise Failure(f"/about was not an islands-router fetch: {fetches}")
    page.click("nav a[href='/']")
    expect(page.locator(STATUS)).to_have_text("Ready", timeout=10000)
    settle(page)
    page.click(BUTTON)
    expect(page.locator(COUNT)).to_have_text("1", timeout=5000)
    page.go_back()
    expect(page.locator("#about")).to_be_visible(timeout=5000)
    settle(page)
    page.go_forward()
    expect(page.locator(BUTTON)).to_be_visible(timeout=5000)
    settle(page)
    if page.evaluate("() => window.__marker") != 1:
        raise Failure("navigation reloaded the document")
    page.screenshot(path=shots / f"{name}-after-navigation.png")
    if problems:
        raise Failure(f"console errors: {problems}")
    context.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cdp")
    parser.add_argument("--shots", type=Path, default=Path(__file__).parent / "screenshots")
    parser.add_argument("servers", nargs="*", help="name=url; default: all five")
    args = parser.parse_args()
    servers = dict(s.split("=", 1) for s in args.servers) or SERVERS
    args.shots.mkdir(parents=True, exist_ok=True)
    failed = []
    with sync_playwright() as p:
        browser = p.chromium.connect_over_cdp(args.cdp) if args.cdp else p.chromium.launch()
        for name, base in servers.items():
            try:
                check(browser, name, base.rstrip("/"), args.shots)
                print(f"PASS {name}")
            except Exception as error:  # noqa: BLE001
                failed.append(name)
                print(f"FAIL {name}: {error}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
