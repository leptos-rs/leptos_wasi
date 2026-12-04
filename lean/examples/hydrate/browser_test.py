#!/usr/bin/env python3
"""Browser check for the hydrate example.

Usage: browser_test.py <base-url> [--cdp http://localhost:9222]

Without --cdp it launches Playwright's Chromium. Checks:
- a nested route with params and a query renders without JS;
- the page hydrates and the counter increments through the server function;
- `<A>` links navigate client-side (no document reload) and update params,
  the query and the nested outlet;
- a relative `<A>` link resolves against the matched parent route;
- local state works after navigation, and back/forward re-render the route;
- no console error is reported.
"""

import argparse
import sys

from playwright.sync_api import expect, sync_playwright


def fail(message):
    print(f"FAIL: {message}")
    sys.exit(1)


def open_page(browser, base, path, javascript=True):
    context = browser.new_context(java_script_enabled=javascript)
    page = context.new_page()
    problems, documents = [], []
    page.on(
        "console",
        lambda message: message.type == "error" and problems.append(message.text),
    )
    page.on("pageerror", lambda error: problems.append(str(error)))
    page.on(
        "request",
        lambda request: request.resource_type == "document"
        and documents.append(request.url),
    )
    response = page.goto(base + path)
    if response is None or response.status != 200:
        fail(f"{path} answered {response and response.status}")
    return context, page, problems, documents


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

        context, page, _, _ = open_page(
            browser, base, "/teams/red/members/7?tab=info", False
        )
        for selector, text in [
            ("#team", "Team red"),
            ("#member", "Member 7"),
            ("#tab", "Tab info"),
        ]:
            if page.text_content(selector) != text:
                fail(f"no-JS {selector}: {page.text_content(selector)!r}")
        context.close()
        print("ok: nested route, params and query render without JS")

        context, page, problems, documents = open_page(browser, base, "/")
        page.wait_for_load_state("networkidle")
        page.click("#increment")
        expect(page.locator("#count")).to_have_text("2", timeout=5000)
        page.click("#increment")
        expect(page.locator("#count")).to_have_text("3", timeout=5000)
        print("ok: hydrated, server function increments")

        page.evaluate("() => { window.__marker = 1; }")
        page.click("a[href='/teams/red/members/7?tab=info']")
        expect(page.locator("#member")).to_have_text("Member 7", timeout=5000)
        expect(page.locator("#tab")).to_have_text("Tab info")
        expect(page.locator("#team")).to_have_text("Team red")
        if page.url != base + "/teams/red/members/7?tab=info":
            fail(f"URL after navigation: {page.url}")

        page.click("#local")
        page.click("#local")
        expect(page.locator("#clicks")).to_have_text("2", timeout=5000)

        page.click("a[href='/teams/blue/members/3?tab=stats']")
        expect(page.locator("#team")).to_have_text("Team blue", timeout=5000)
        expect(page.locator("#member")).to_have_text("Member 3")
        expect(page.locator("#tab")).to_have_text("Tab stats")
        print("ok: client navigation updates params, query and outlet")

        relative = page.locator("section a", has_text="First member")
        href = relative.get_attribute("href")
        if href != "/teams/blue/members/1":
            fail(f"relative link resolved to {href!r}")
        relative.click()
        expect(page.locator("#member")).to_have_text("Member 1", timeout=5000)
        expect(page.locator("#tab")).to_have_text("Tab ")
        if page.url != base + "/teams/blue/members/1":
            fail(f"URL after relative link: {page.url}")
        print("ok: relative link resolves against the parent route")

        page.go_back()
        expect(page.locator("#member")).to_have_text("Member 3", timeout=5000)
        page.go_back()
        expect(page.locator("#team")).to_have_text("Team red", timeout=5000)
        page.go_forward()
        expect(page.locator("#team")).to_have_text("Team blue", timeout=5000)
        page.click("a[href='/']")
        expect(page.locator("#increment")).to_be_visible(timeout=5000)
        print("ok: back/forward and home navigation")

        if page.evaluate("() => window.__marker") != 1:
            fail("navigation reloaded the document")
        if documents != [base + "/"]:
            fail(f"document requests after hydration: {documents}")
        if problems:
            fail(f"reported errors: {problems}")
        context.close()
        print("ok: one document load, no console errors")
        browser.close()
    print("PASS")


if __name__ == "__main__":
    main()
