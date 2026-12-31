"""Cleaner Phase 2: Windows safe leftover scan and trash-only cleanup.

The scan is read-only and bounded. It reads Windows ``Uninstall`` registry entries and compares
direct children of the user application-data roots (``%APPDATA%``, ``%LOCALAPPDATA%`` and
``%ProgramData%``) against installed programs. Orphan registry entries are surfaced for preview
only and are never modified or deleted.

Deletion is only allowed for direct children of those roots, rejects protected/link entries, and
always moves items to FastMojo Trash through the existing filesystem trash backend.
"""

from __future__ import annotations

import os
import re
import stat as stat_mod
import time
from pathlib import Path
from typing import Any

from fastapi import HTTPException

from backend.services import fs_manager

MAX_LEFTOVER_ENTRIES = 300
MAX_ORPHAN_ENTRIES = 100
MAX_REGISTRY_ENTRIES = 4000
MAX_WALK_DEPTH = 12
MAX_WALK_ENTRIES_PER_FOLDER = 8000
MAX_WALK_ENTRIES_TOTAL = 80_000
MAX_DELETE_PATHS = 300
SCAN_BUDGET_SEC = 20.0

_TOKEN_RE = re.compile(r"[a-z0-9]+")

GENERIC_TOKENS = frozenset({
    "the", "and", "for", "of", "inc", "llc", "ltd", "corp", "corporation", "company",
    "limited", "gmbh", "co", "app", "apps", "application", "applications", "software",
    "studio", "studios", "technology", "technologies", "solution", "solutions", "system",
    "systems", "service", "services", "client", "desktop", "windows", "win", "microsoft",
    "version", "update", "updater", "setup", "installer", "runtime", "framework",
    "redistributable", "x64", "x86", "edition", "pro", "premium", "enterprise", "home",
    "free", "trial", "beta", "alpha", "stable",
})

# Never scanned, never deletable (compared case-insensitively against direct child names).
PROTECTED_NAMES = frozenset({
    "microsoft", "packages", "programs", "temp", "tmp", "windows", "programdata",
    "application data", "local settings", "connecteddevicesplatform", "comms",
    "crashdumps", "pcsettings", "history", "iconcache", "package cache", "npm-cache",
    "pip", "uv", "yarn", "nuget", "node-gyp", "electron", "d3dscache", "common files",
    "internet explorer", "windows defender", "system volume information", "$recycle.bin",
    "appdata", "local", "roaming", "users", "desktop", "documents", "downloads", "public",
    "default", "all users", "start menu", "sendto", "templates", "cookies", "netcache",
    "webcache", "wmi", "regidlebackup", "spp", "usoshared", "usoprivate",
})

_UPDATE_RELEASE_TYPES = {"security update", "update", "hotfix", "service pack"}
_UPDATE_NAME_PREFIXES = ("update for ", "security update for ", "hotfix for ")
_SKIP_DIR_NAMES = {"$RECYCLE.BIN", "System Volume Information"}
_FILE_ATTRIBUTE_HIDDEN = 0x2
_FILE_ATTRIBUTE_SYSTEM = 0x4
_FILE_ATTRIBUTE_REPARSE_POINT = 0x400


def _platform_is_windows() -> bool:
    return os.name == "nt"


def _norm_key(path: str) -> str:
    return os.path.normcase(os.path.normpath(path))


def _is_protected_name(name: str) -> bool:
    cleaned = (name or "").strip().rstrip(". ").casefold()
    return cleaned in PROTECTED_NAMES or cleaned in (".", "..")


def _is_link_like(st: os.stat_result) -> bool:
    if stat_mod.S_ISLNK(st.st_mode):
        return True
    if os.name == "nt":
        attrs = getattr(st, "st_file_attributes", 0)
        if attrs & _FILE_ATTRIBUTE_REPARSE_POINT:
            return True
    return False


def _is_hidden_or_system(name: str, st: os.stat_result | None) -> bool:
    if name.startswith("."):
        return True
    if os.name == "nt" and st is not None:
        attrs = getattr(st, "st_file_attributes", 0)
        if attrs & (_FILE_ATTRIBUTE_HIDDEN | _FILE_ATTRIBUTE_SYSTEM):
            return True
    return False


def _text_tokens(text: str) -> set[str]:
    return {
        tok
        for tok in _TOKEN_RE.findall((text or "").lower())
        if len(tok) >= 3 and tok not in GENERIC_TOKENS
    }


def _token_compact(text: str) -> str:
    raw = (text or "").lower()
    return "".join(
        tok
        for tok in _TOKEN_RE.findall(raw)
        if len(tok) >= 3 and tok not in GENERIC_TOKENS
    )


def _name_matches_fields(target: str, fields: list[str]) -> bool:
    tokens = _text_tokens(target)
    compact = _token_compact(target)
    if not compact:
        return False
    for field in fields:
        if not field:
            continue
        if tokens & _text_tokens(field):
            return True
        field_compact = _token_compact(field)
        if not field_compact:
            continue
        if len(compact) >= 4 and compact in field_compact:
            return True
        if len(field_compact) >= 4 and field_compact in compact:
            return True
    return False


def _match_target_name(name: str, is_dir: bool) -> str:
    return name if is_dir else Path(name).stem


def _build_app_matchers(entries: list[dict[str, Any]]) -> list[dict[str, Any]]:
    apps: list[dict[str, Any]] = []
    for entry in entries:
        apps.append({
            "name": entry.get("name", ""),
            "fields": [entry.get("name", ""), entry.get("publisher", "")],
        })
    return apps


def _match_installed_app(name: str, is_dir: bool, apps: list[dict[str, Any]]) -> str | None:
    target = _match_target_name(name, is_dir)
    for app in apps:
        if _name_matches_fields(target, app["fields"]):
            return app["name"]
    return None


def _match_orphan_app(
    name: str,
    is_dir: bool,
    orphans: list[dict[str, Any]],
) -> dict[str, Any] | None:
    target = _match_target_name(name, is_dir)
    for orphan in orphans:
        if _name_matches_fields(target, [orphan.get("name", ""), orphan.get("publisher", "")]):
            return orphan
    return None


def _extract_uninstaller(command: str) -> str:
    cmd = (command or "").strip()
    if not cmd:
        return ""
    if cmd.lower().startswith("msiexec"):
        return ""
    if cmd.startswith('"'):
        end = cmd.find('"', 1)
        if end > 1:
            return cmd[1:end].strip()
    match = re.match(r"(?i)^(.+?\.(?:exe|bat|cmd|com|msi))(?:\s|$)", cmd)
    if match:
        return match.group(1).strip().strip('"')
    token = cmd.split()[0].strip('"')
    return token if os.path.isabs(token) else ""


def _orphan_reasons(entry: dict[str, Any]) -> list[str]:
    reasons: list[str] = []
    install_location = (entry.get("install_location") or "").strip().strip('"')
    if install_location and not os.path.exists(install_location):
        reasons.append("Install location not found")
    uninstaller = _extract_uninstaller(entry.get("uninstall_string") or "")
    if not uninstaller:
        uninstaller = _extract_uninstaller(entry.get("quiet_uninstall_string") or "")
    if uninstaller and os.path.isabs(uninstaller) and not os.path.exists(uninstaller):
        reasons.append("Uninstaller not found")
    return reasons


def _reg_str(key: Any, winreg: Any, name: str) -> str:
    try:
        value, _kind = winreg.QueryValueEx(key, name)
        return value.strip() if isinstance(value, str) else ""
    except OSError:
        return ""


def _reg_int(key: Any, winreg: Any, name: str) -> int:
    try:
        value, _kind = winreg.QueryValueEx(key, name)
        if isinstance(value, int):
            return value
        return int(str(value).strip() or "0")
    except (OSError, ValueError):
        return 0


def _read_uninstall_entries() -> list[dict[str, Any]]:
    if not _platform_is_windows():
        return []
    try:
        import winreg
    except ImportError:
        return []

    sources = [
        ("HKLM", winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
        (
            "HKLM",
            winreg.HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        ("HKCU", winreg.HKEY_CURRENT_USER, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
    ]
    out: list[dict[str, Any]] = []
    try:
        for hive_label, hive, subkey in sources:
            if len(out) >= MAX_REGISTRY_ENTRIES:
                break
            try:
                root = winreg.OpenKey(hive, subkey, 0, winreg.KEY_READ)
            except OSError:
                continue
            try:
                with root:
                    index = 0
                    while len(out) < MAX_REGISTRY_ENTRIES:
                        try:
                            child_name = winreg.EnumKey(root, index)
                        except OSError:
                            break
                        index += 1
                        try:
                            child = winreg.OpenKey(root, child_name, 0, winreg.KEY_READ)
                        except OSError:
                            continue
                        try:
                            with child:
                                if _reg_int(child, winreg, "SystemComponent") == 1:
                                    continue
                                if _reg_str(child, winreg, "ParentKeyName"):
                                    continue
                                release_type = _reg_str(child, winreg, "ReleaseType").casefold()
                                if release_type in _UPDATE_RELEASE_TYPES:
                                    continue
                                name = _reg_str(child, winreg, "DisplayName")
                                if name.casefold().startswith(_UPDATE_NAME_PREFIXES):
                                    continue
                                install_location = _reg_str(child, winreg, "InstallLocation")
                                uninstall_string = _reg_str(child, winreg, "UninstallString")
                                if not name and not install_location and not uninstall_string:
                                    continue
                                out.append({
                                    "name": name or child_name,
                                    "publisher": _reg_str(child, winreg, "Publisher"),
                                    "version": _reg_str(child, winreg, "DisplayVersion"),
                                    "install_location": install_location,
                                    "uninstall_string": uninstall_string,
                                    "quiet_uninstall_string": _reg_str(
                                        child, winreg, "QuietUninstallString"
                                    ),
                                    "registry_path": f"{hive_label}\\{subkey}\\{child_name}",
                                })
                        except OSError:
                            continue
            except OSError:
                continue
    except Exception:
        # Registry reads must never crash the Cleaner page on restricted profiles.
        return out
    return out


def _leftover_roots() -> list[Path]:
    override = os.environ.get("FMA_CLEANER_LEFTOVER_ROOTS", "").strip()
    if override:
        raw = [p for p in override.split(os.pathsep) if p.strip()]
    elif _platform_is_windows():
        raw = [
            os.environ.get("APPDATA", ""),
            os.environ.get("LOCALAPPDATA", ""),
            os.environ.get("PROGRAMDATA", "") or r"C:\ProgramData",
        ]
    else:
        raw = []

    roots: list[Path] = []
    seen: set[str] = set()
    for item in raw:
        cleaned = item.strip().strip('"')
        if not cleaned:
            continue
        try:
            path = Path(cleaned).expanduser()
            if not path.is_absolute():
                continue
            resolved = path.resolve()
        except (OSError, ValueError):
            continue
        key = _norm_key(str(resolved))
        if key not in seen:
            seen.add(key)
            roots.append(resolved)
    return roots


def _bounded_dir_size(
    root: Path,
    deadline: float,
    budget: dict[str, int],
) -> tuple[int, bool]:
    total = 0
    files = 0
    truncated = False
    stack: list[tuple[Path, int]] = [(root, 1)]
    while stack:
        if time.monotonic() >= deadline or budget["entries"] >= MAX_WALK_ENTRIES_TOTAL:
            truncated = True
            break
        current, depth = stack.pop()
        try:
            it = os.scandir(current)
        except OSError:
            continue
        with it:
            for ent in it:
                if time.monotonic() >= deadline or budget["entries"] >= MAX_WALK_ENTRIES_TOTAL:
                    truncated = True
                    break
                if files >= MAX_WALK_ENTRIES_PER_FOLDER:
                    truncated = True
                    break
                budget["entries"] += 1
                try:
                    st = ent.stat(follow_symlinks=False)
                except OSError:
                    continue
                if _is_link_like(st):
                    continue
                if stat_mod.S_ISDIR(st.st_mode):
                    if ent.name in _SKIP_DIR_NAMES:
                        continue
                    if depth < MAX_WALK_DEPTH:
                        stack.append((Path(ent.path), depth + 1))
                elif stat_mod.S_ISREG(st.st_mode):
                    total += st.st_size
                    files += 1
    return total, truncated


def _scan_leftovers_inner(
    platform_label: str,
    supported: bool,
    roots: list[Path],
    entries: list[dict[str, Any]],
) -> dict[str, Any]:
    started = time.perf_counter()
    deadline = started + SCAN_BUDGET_SEC

    orphan_rows: list[dict[str, Any]] = []
    installed_entries: list[dict[str, Any]] = []
    missing_install_orphans: list[dict[str, Any]] = []
    for entry in entries:
        reasons = _orphan_reasons(entry)
        install_location = (entry.get("install_location") or "").strip().strip('"')
        install_missing = bool(install_location) and not os.path.exists(install_location)
        if reasons:
            orphan_rows.append({
                "name": entry.get("name", ""),
                "publisher": entry.get("publisher", ""),
                "version": entry.get("version", ""),
                "install_location": install_location,
                "uninstall_string": entry.get("uninstall_string", ""),
                "reason": "; ".join(reasons),
                "registry_path": entry.get("registry_path", ""),
            })
        if not install_missing:
            installed_entries.append(entry)
        if install_missing:
            missing_install_orphans.append(entry)

    orphan_rows.sort(key=lambda r: (r["name"].lower(), r["registry_path"].lower()))
    apps = _build_app_matchers(installed_entries)
    candidate_entries: list[dict[str, Any]] = []
    truncated = False
    walk_budget = {"entries": 0}
    total_candidates = 0
    total_bytes = 0

    for root in roots:
        if time.monotonic() >= deadline or walk_budget["entries"] >= MAX_WALK_ENTRIES_TOTAL:
            truncated = True
            break
        try:
            with os.scandir(root) as it:
                children = sorted(it, key=lambda e: e.name.lower())
        except OSError:
            continue
        for ent in children:
            if time.monotonic() >= deadline or walk_budget["entries"] >= MAX_WALK_ENTRIES_TOTAL:
                truncated = True
                break
            name = ent.name
            if _is_protected_name(name):
                continue
            try:
                st = ent.stat(follow_symlinks=False)
            except OSError:
                continue
            if _is_link_like(st) or _is_hidden_or_system(name, st):
                continue
            is_dir = stat_mod.S_ISDIR(st.st_mode)
            is_file = stat_mod.S_ISREG(st.st_mode)
            if not is_dir and not is_file:
                continue
            if _match_installed_app(name, is_dir, apps):
                continue
            orphan_hit = _match_orphan_app(name, is_dir, missing_install_orphans)
            if is_file and orphan_hit is None:
                continue

            entry_truncated = False
            if is_dir:
                size, entry_truncated = _bounded_dir_size(Path(ent.path), deadline, walk_budget)
            else:
                size = st.st_size
                walk_budget["entries"] += 1
            if entry_truncated:
                truncated = True

            if orphan_hit is not None:
                confidence = "likely"
                reason = (
                    f'Matches uninstalled app "{orphan_hit.get("name") or name}" '
                    "(install location missing)"
                )
                matched_app = orphan_hit.get("name", "")
            else:
                confidence = "review"
                reason = "No matching installed program in the Uninstall registry"
                matched_app = ""

            total_candidates += 1
            total_bytes += size
            if len(candidate_entries) < MAX_LEFTOVER_ENTRIES:
                candidate_entries.append({
                    "name": name,
                    "path": str(Path(ent.path)),
                    "root": str(root),
                    "kind": "dir" if is_dir else "file",
                    "size": size,
                    "modified_ms": _modified_ms(st),
                    "reason": reason,
                    "confidence": confidence,
                    "matched_app": matched_app,
                })

    candidate_entries.sort(key=lambda e: (e["confidence"] != "likely", -e["size"], e["path"].lower()))

    return {
        "platform": platform_label,
        "supported": supported,
        "message": "" if supported else (
            "Leftover cleanup is only available on Windows desktop."
        ),
        "scanned_roots": [str(r) for r in roots] if supported else [],
        "installed_apps": len(installed_entries),
        "orphan_entries": orphan_rows[:MAX_ORPHAN_ENTRIES],
        "orphan_entries_total": len(orphan_rows),
        "entries": candidate_entries,
        "entries_total": total_candidates,
        "total_bytes": total_bytes,
        "truncated": truncated,
        "scan_ms": int((time.perf_counter() - started) * 1000),
    }


def _modified_ms(st: os.stat_result) -> int:
    try:
        return int(st.st_mtime * 1000)
    except (OverflowError, ValueError):
        return 0


def scan_leftovers(
    entries: list[dict[str, Any]] | None = None,
    roots: list[str] | None = None,
) -> dict[str, Any]:
    """Scan Windows app-data roots for likely leftover folders/files and orphan registry entries."""
    override = bool(os.environ.get("FMA_CLEANER_LEFTOVER_ROOTS", "").strip())
    platform_windows = _platform_is_windows()
    supported = platform_windows or roots is not None or override
    platform_label = "windows" if platform_windows else "other"
    if not supported:
        return _scan_leftovers_inner(platform_label, False, [], [])

    roots_paths = _leftover_roots() if roots is None else [Path(r).resolve() for r in roots]
    if entries is None:
        entries = _read_uninstall_entries()
    return _scan_leftovers_inner(platform_label, True, roots_paths, entries)


def _validate_delete_paths(raw_paths: list[str]) -> list[str]:
    if not raw_paths:
        raise HTTPException(status_code=400, detail="No paths provided")
    if len(raw_paths) > MAX_DELETE_PATHS:
        raise HTTPException(status_code=400, detail="Too many leftover paths selected")
    roots = _leftover_roots()
    if not roots:
        raise HTTPException(
            status_code=400,
            detail="Leftover cleanup is only available on Windows desktop.",
        )
    root_keys = {_norm_key(os.path.realpath(str(root))) for root in roots}
    validated: list[str] = []
    seen: set[str] = set()
    for raw in raw_paths:
        if not isinstance(raw, str) or not raw.strip() or "\x00" in raw:
            raise HTTPException(status_code=400, detail="Invalid leftover path")
        path = Path(raw.strip())
        if not path.is_absolute() or path.parent == path:
            raise HTTPException(status_code=400, detail="Leftover path must be absolute")
        name = path.name
        if not name or _is_protected_name(name):
            raise HTTPException(
                status_code=400,
                detail="Protected system folder cannot be removed",
            )
        try:
            st = os.lstat(path)
        except FileNotFoundError as exc:
            raise HTTPException(status_code=404, detail=f"Item not found: {name}") from exc
        except OSError as exc:
            raise HTTPException(status_code=400, detail="Invalid leftover path") from exc
        if _is_link_like(st):
            raise HTTPException(status_code=400, detail="Links cannot be removed as leftovers")
        if _is_hidden_or_system(name, st):
            raise HTTPException(status_code=400, detail="Hidden or system items cannot be removed")
        try:
            parent_key = _norm_key(os.path.realpath(str(path.parent)))
        except OSError as exc:
            raise HTTPException(status_code=400, detail="Invalid leftover path") from exc
        if parent_key not in root_keys:
            raise HTTPException(
                status_code=400,
                detail="Path is not a direct child of an allowed leftover root",
            )
        full = os.path.normpath(str(path))
        key = _norm_key(full)
        if key not in seen:
            seen.add(key)
            validated.append(full)
    return validated


def delete_leftovers(raw_paths: list[str]) -> dict[str, Any]:
    """Validate selected leftover paths and move them to FastMojo Trash (never permanent)."""
    validated = _validate_delete_paths(raw_paths)
    return fs_manager.delete_paths(validated, trash=True)
