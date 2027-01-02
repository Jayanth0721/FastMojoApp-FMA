#!/usr/bin/env python3
"""Compare FastAPI routes (`backend/routers/*.py`) against Axum routes (`android/core-rs/src/server.rs`).

Usage:
    python scripts/check_route_parity.py
    python scripts/check_route_parity.py --strict   # exit 1 on any mismatch
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def norm_path(path: str) -> str:
    # Normalize `{param}` names so `{filename}` and `{name}` match cleanly.
    p = re.sub(r"\{[^}:]+(?::[^}]+)?\}", "{}", path.strip())
    if len(p) > 1 and p.endswith("/"):
        p = p.rstrip("/")
    return p


def collect_fastapi_routes() -> set[tuple[str, str]]:
    routes: set[tuple[str, str]] = set()
    for py_file in sorted((ROOT / "backend" / "routers").glob("*.py")):
        text = py_file.read_text(encoding="utf-8")
        prefix_m = re.search(r'APIRouter\([^)]*prefix\s*=\s*"([^"]+)"', text)
        prefix = prefix_m.group(1) if prefix_m else ""
        for m in re.finditer(r'@router\.(get|post|put|delete|patch)\(\s*"([^"]+)"', text):
            method = m.group(1).upper()
            raw_path = m.group(2)
            full = (prefix.rstrip("/") + "/" + raw_path.lstrip("/")) if prefix else raw_path
            routes.add((method, norm_path(full)))
    return routes


def collect_axum_routes() -> set[tuple[str, str]]:
    routes: set[tuple[str, str]] = set()
    server_rs = (ROOT / "android" / "core-rs" / "src" / "server.rs").read_text(encoding="utf-8")
    # Split on `.route(` so multi-method chained handlers (`get(...).post(...)`) are all captured.
    for chunk in server_rs.split(".route(")[1:]:
        pm = re.match(r'\s*"([^"]+)"\s*,', chunk)
        if not pm:
            continue
        raw_path = pm.group(1)
        expr = chunk[pm.end() :]
        stop = re.search(r"\n\s*\.(?:route|layer|fallback|with_state|nest|merge)\(", expr)
        if stop:
            expr = expr[: stop.start()]
        for mm in re.finditer(r"\b(get|post|put|delete|patch)\(", expr):
            routes.add((mm.group(1).upper(), norm_path(raw_path)))
    return routes


def main() -> int:
    ap = argparse.ArgumentParser(description="Check FastAPI vs Axum route parity.")
    ap.add_argument("--strict", action="store_true", help="Exit 1 if any drift is found")
    args = ap.parse_args()

    py_routes = collect_fastapi_routes()
    rs_routes = collect_axum_routes()

    only_py = sorted(py_routes - rs_routes)
    only_rs = sorted(rs_routes - py_routes)
    shared = len(py_routes & rs_routes)

    print(f"FastAPI routes: {len(py_routes)} | Axum routes: {len(rs_routes)} | Matched: {shared}")
    if only_py:
        print(f"\nOnly in FastAPI ({len(only_py)}):")
        for m, p in only_py:
            print(f"  {m:6s} {p}")
    if only_rs:
        print(f"\nOnly in Axum core-rs ({len(only_rs)}):")
        for m, p in only_rs:
            print(f"  {m:6s} {p}")
    if not only_py and not only_rs:
        print("100% route parity!")

    if args.strict and (only_py or only_rs):
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
