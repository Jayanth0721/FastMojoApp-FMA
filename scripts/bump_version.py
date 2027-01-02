#!/usr/bin/env python3
"""Single-command version bumper for FastMojoApp (FMA).

Updates all 9 versioned files + increments Android `versionCode` by +1 in lockstep.
Usage:
    python scripts/bump_version.py 1.0.0 --dry-run
    python scripts/bump_version.py 1.0.0
    python scripts/bump_version.py 1.0.0 --changelog   # also prepends a stub section
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

PATTERNS: list[tuple[str, str, str]] = [
    (".github/workflows/release.yml", r'(default:\s*"v)\d+\.\d+\.\d+(")', r"\g<1>{v}\g<2>"),
    ("README.md", r"(# FastMojoApp \(FMA\) ⚡ v)\d+\.\d+\.\d+", r"\g<1>{v}"),
    ("README.md", r"(Version-v)\d+\.\d+\.\d+(-6366f1)", r"\g<1>{v}\g<2>"),
    ("README.md", r"(releases/tag/v)\d+\.\d+\.\d+", r"\g<1>{v}"),
    ("android/app/build.gradle.kts", r'(versionName\s*=\s*")\d+\.\d+\.\d+(")', r"\g<1>{v}\g<2>"),
    ("android/core-rs/src/system.rs", r'(pub const APP_VERSION: &str = ")\d+\.\d+\.\d+(")', r"\g<1>{v}\g<2>"),
    ("android/core-rs/tests/parity_system_and_guard.rs", r'(assert_eq!\(body\["version"\], ")\d+\.\d+\.\d+(")', r"\g<1>{v}\g<2>"),
    ("backend/routers/system.py", r'(APP_VERSION\s*=\s*")\d+\.\d+\.\d+(")', r"\g<1>{v}\g<2>"),
    ("frontend/src/pages/settings.rs", r'("v)\d+\.\d+\.\d+( • AGPL-3\.0 Open Source")', r"\g<1>{v}\g<2>"),
    ("frontend/src/pages/about.rs", r'(FastMojoApp v)\d+\.\d+\.\d+( · AGPL-3\.0)', r"\g<1>{v}\g<2>"),
    ("installer.iss", r'(#define MyAppVersion ")\d+\.\d+\.\d+(")', r"\g<1>{v}\g<2>"),
]


def main() -> int:
    ap = argparse.ArgumentParser(description="Bump FastMojoApp version across all release files.")
    ap.add_argument("version", help="New semver version without leading 'v' (e.g. 1.0.0)")
    ap.add_argument("--dry-run", action="store_true", help="Show planned changes without writing files")
    ap.add_argument("--changelog", action="store_true", help="Prepend a stub [vX.Y.Z] section to CHANGELOG.md")
    args = ap.parse_args()

    ver = args.version.lstrip("v").strip()
    if not re.fullmatch(r"\d+\.\d+\.\d+", ver):
        print(f"ERROR: invalid version '{args.version}' (expected X.Y.Z)", file=sys.stderr)
        return 2

    updates: dict[Path, str] = {}
    errors: list[str] = []

    def load(rel: str) -> tuple[Path, str]:
        p = ROOT / rel
        if p not in updates:
            updates[p] = p.read_text(encoding="utf-8")
        return p, updates[p]

    for rel, pat, repl in PATTERNS:
        p, text = load(rel)
        new_text, count = re.subn(pat, repl.format(v=ver), text)
        if count == 0:
            errors.append(f"No match in {rel} for pattern: {pat}")
        else:
            updates[p] = new_text

    # Increment Android versionCode by +1
    gradle_rel = "android/app/build.gradle.kts"
    gp, gtext = load(gradle_rel)
    m = re.search(r"(versionCode\s*=\s*)(\d+)", gtext)
    if not m:
        errors.append(f"No versionCode found in {gradle_rel}")
    else:
        old_code = int(m.group(2))
        new_code = old_code + 1
        updates[gp] = gtext[: m.start(2)] + str(new_code) + gtext[m.end(2) :]
        print(f"versionCode: {old_code} -> {new_code}")

    # Optional CHANGELOG stub
    if args.changelog:
        cp, ctext = load("CHANGELOG.md")
        heading = f"## [v{ver}]"
        if heading not in ctext:
            stub = f"{heading}\n### Changed\n- TBD\n\n"
            new_ctext, count = re.subn(r"(## \[v\d+\.\d+\.\d+\])", stub + r"\1", ctext, count=1)
            if count == 0:
                errors.append("No previous version heading found in CHANGELOG.md")
            else:
                updates[cp] = new_ctext

    if errors:
        for e in errors:
            print(f"ERROR: {e}", file=sys.stderr)
        return 1

    mode = "DRY RUN" if args.dry_run else "UPDATED"
    for p, content in sorted(updates.items()):
        rel = p.relative_to(ROOT).as_posix()
        orig = p.read_text(encoding="utf-8")
        if content != orig:
            print(f"[{mode}] {rel}")
            if not args.dry_run:
                p.write_text(content, encoding="utf-8")

    print(f"\nVersion target: v{ver}")
    if args.dry_run:
        print("Re-run without --dry-run to apply.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
