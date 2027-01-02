#!/usr/bin/env python3
"""Optional Playwright UI smoke test for FastMojoApp core routes.

Verifies each route renders non-empty UI with zero uncaught page/console errors.
Usage:
    pip install playwright && playwright install chromium
    python scripts/smoke_test.py --base-url http://127.0.0.1:8000
"""

from __future__ import annotations

import argparse
import sys

CORE_ROUTES = [
    ("Home", "/"),
    ("Media", "/media"),
    ("Files", "/files"),
    ("Convert", "/convert"),
    ("Compress", "/compress"),
    ("PDF Studio", "/pdf-studio"),
    ("CleanUP", "/cleaner"),
    ("Settings", "/settings"),
    ("About", "/about"),
]


def main() -> int:
    ap = argparse.ArgumentParser(description="Playwright smoke test for FastMojoApp core routes.")
    ap.add_argument("--base-url", default="http://127.0.0.1:8000", help="Running FastMojoApp base URL")
    ap.add_argument("--timeout-ms", type=int, default=15000, help="Per-route navigation timeout in ms")
    args = ap.parse_args()

    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("Playwright is not installed. Run: pip install playwright && playwright install chromium")
        return 2

    base = args.base_url.rstrip("/")
    failures: list[str] = []

    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        context = browser.new_context(viewport={"width": 1280, "height": 800})
        page = context.new_page()

        for label, route in CORE_ROUTES:
            console_errors: list[str] = []
            page_errors: list[str] = []
            def _on_console(msg, out=console_errors):
                if msg.type == "error":
                    out.append(msg.text)

            def _on_pageerror(err, out=page_errors):
                out.append(str(err))

            page.on("console", _on_console)
            page.on("pageerror", _on_pageerror)

            url = f"{base}{route}"
            try:
                resp = page.goto(url, wait_until="domcontentloaded", timeout=args.timeout_ms)
                page.wait_for_timeout(800)
                status = resp.status if resp else 0
                body_len = page.evaluate("() => (document.body.innerText || '').trim().length")
                if status >= 400 or body_len == 0 or page_errors or console_errors:
                    failures.append(
                        f"{label} ({route}): status={status} body_len={body_len} "
                        f"page_errors={page_errors} console_errors={console_errors}"
                    )
                    print(f"[FAIL] {label:12s} {route:12s} status={status} text={body_len} errs={len(page_errors)+len(console_errors)}")
                else:
                    print(f"[OK]   {label:12s} {route:12s} status={status} text={body_len}")
            except Exception as exc:
                failures.append(f"{label} ({route}): navigation failed: {exc}")
                print(f"[FAIL] {label:12s} {route:12s} {exc}")
            finally:
                page.remove_listener("console", _on_console)
                page.remove_listener("pageerror", _on_pageerror)

        browser.close()

    if failures:
        print(f"\nSmoke test FAILED ({len(failures)}/{len(CORE_ROUTES)} routes):")
        for f in failures:
            print(f"  - {f}")
        return 1
    print(f"\nSmoke test PASSED ({len(CORE_ROUTES)}/{len(CORE_ROUTES)} routes).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
