#!/usr/bin/env python3
"""Browser check for the islands example.

Usage: browser_test.py <base-url> [--cdp http://localhost:9222]

Without --cdp it launches Playwright's Chromium. Checks:
- the page renders without JS;
- the lazy island's split chunk is fetched on `/` but not on `/about`;
- the counter hydrates and increments through the server function;
- the islands router navigates client-side: the `Toggle` island in the
  shared nav keeps its state, the fetch carries `Islands-Router`, and
  the document is not reloaded;
- no CSP violation or console error is reported.
"""

import argparse
import re
import sys

from playwright.sync_api import expect, sync_playwright

MAIN_WASM = re.compile(r"/pkg/islands(_bg)?\.wasm$")


def fail(message):
    print(f"FAIL: {message}")
    sys.exit(1)


def open_page(browser, base, path, javascript=True):
    context = browser.new_context(java_script_enabled=javascript)
    page = context.new_page()
    wasm, problems = [], []
    page.on(
        "request",
        lambda request: request.url.endswith(".wasm") and wasm.append(request.url),
    )
    page.on(
        "console",
        lambda message: message.type == "error" and problems.append(message.text),
    )
    page.on("pageerror", lambda error: problems.append(str(error)))
    response = page.goto(base + path)
    if response is None or response.status != 200:
        fail(f"{path} answered {response and response.status}")
    return context, page, wasm, problems, response


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("base")
    parser.add_argument("--cdp")
    args = parser.parse_args()
    base = args.base.rstrip("/")
    with sync_playwright() as p:
        browser = (
            p.chromium.connect_over_cdp(args.cdp)
            if args.cdp
            else p.chromium.launch()
        )

        context, page, _, _, response = open_page(browser, base, "/", False)
        if page.text_content("#count") != "1" or not page.is_visible("#static"):
            fail("page without JS is missing server-rendered content")
        policy = response.headers.get("content-security-policy", "")
        if "'nonce-" not in policy:
            fail(f"no nonce in Content-Security-Policy: {policy!r}")
        context.close()
        print("ok: renders without JS, CSP header present")

        context, page, wasm, problems, _ = open_page(browser, base, "/about")
        page.wait_for_load_state("networkidle")
        if not any(MAIN_WASM.search(url) for url in wasm):
            fail(f"/about did not load the main wasm: {wasm}")
        chunks = [url for url in wasm if not MAIN_WASM.search(url)]
        if chunks:
            fail(f"/about fetched split chunks it does not need: {chunks}")
        if problems:
            fail(f"/about reported errors: {problems}")
        context.close()
        print("ok: /about loads no split chunk")

        context, page, wasm, problems, _ = open_page(browser, base, "/")
        page.wait_for_load_state("networkidle")
        chunks = [url for url in wasm if not MAIN_WASM.search(url)]
        if not chunks:
            fail(f"/ did not fetch the lazy island chunk: {wasm}")
        page.click("#increment")
        # Polled from Python: a string predicate would need 'unsafe-eval'.
        expect(page.locator("#count")).to_have_text("2", timeout=5000)
        page.click("#increment")
        expect(page.locator("#count")).to_have_text("3", timeout=5000)
        if problems:
            fail(f"/ reported errors: {problems}")
        context.close()
        print(f"ok: island chunk fetched ({len(chunks)}), counter increments")

        context, page, wasm, problems, _ = open_page(browser, base, "/")
        page.wait_for_load_state("networkidle")
        navigations = []
        page.on(
            "request",
            lambda request: navigations.append(
                (request.url, request.resource_type,
                 request.headers.get("islands-router"))
            ),
        )
        page.evaluate("() => { window.__marker = 1; }")
        page.click("#toggle")
        expect(page.locator("#toggle")).to_have_text("on", timeout=5000)
        page.click("a[href='/about']")
        expect(page.locator("#about")).to_be_visible(timeout=5000)
        if page.url != base + "/about":
            fail(f"URL after navigation: {page.url}")
        if page.evaluate("() => window.__marker") != 1:
            fail("navigation reloaded the document")
        if page.text_content("#toggle") != "on":
            fail("Toggle island lost its state across navigation")
        about = [n for n in navigations if n[0] == base + "/about"]
        if not about or about[0][1] == "document" or about[0][2] != "true":
            fail(f"/about was not an islands-router fetch: {navigations}")
        page.click("a[href='/']")
        expect(page.locator("#count")).to_have_text("1", timeout=5000)
        page.click("#increment")
        expect(page.locator("#count")).to_have_text("2", timeout=5000)
        page.go_back()
        expect(page.locator("#about")).to_be_visible(timeout=5000)
        if page.evaluate("() => window.__marker") != 1:
            fail("history navigation reloaded the document")
        if problems:
            fail(f"navigation reported errors: {problems}")
        context.close()
        print("ok: islands router keeps the nav island and rehydrates /")
        browser.close()
    print("PASS")


if __name__ == "__main__":
    main()
