"""Performance (Task Manager) service: read-only live system snapshot.

Phase 1 of the Performance module. Collects CPU, RAM, fixed-disk, network,
battery and temperature metrics without any extra permissions or third-party
dependencies:

* Windows: direct Win32 APIs via ctypes (GetSystemTimes, GlobalMemoryStatusEx,
  GetLogicalDriveStringsW/GetDiskFreeSpaceExW, GetIfTable2, GetSystemPowerStatus).
* Linux / POSIX fallback: ``/proc/stat``, ``/proc/meminfo``, ``/proc/net/dev``,
  ``/sys/class/power_supply``, ``/sys/class/thermal`` and ``shutil.disk_usage``.

CPU usage and network rates are computed from the delta between consecutive
raw counter snapshots. The first call takes a short (~100 ms) baseline sample.
"""

from __future__ import annotations

import ctypes
import os
import shutil
import sys
import threading
import time
from pathlib import Path
from typing import Any, Optional

IS_WINDOWS = os.name == "nt"

_CPU_SAMPLE_SEC = 0.10
_MIN_DELTA_SEC = 0.05
_MAX_DELTA_SEC = 30.0

_lock = threading.Lock()
_last_raw: Optional[tuple[float, dict[str, int]]] = None


# ---------------------------------------------------------------------------
# Pure helpers (shared by Windows/Linux readers and unit tests)
# ---------------------------------------------------------------------------


def _clamp_pct(value: float) -> float:
    if value != value:  # NaN
        return 0.0
    return max(0.0, min(100.0, value))


def _pct(part: float, total: float) -> float:
    if total <= 0:
        return 0.0
    return _clamp_pct((part / total) * 100.0)


def parse_proc_stat_line(line: str) -> Optional[tuple[int, int]]:
    """Return ``(idle, total)`` jiffies from a ``/proc/stat`` aggregate line."""
    parts = line.split()
    if not parts or parts[0] != "cpu":
        return None
    try:
        values = [int(v) for v in parts[1:]]
    except ValueError:
        return None
    if len(values) < 4:
        return None
    idle = values[3] + (values[4] if len(values) > 4 else 0)
    total = sum(values[:8])
    return idle, total


def parse_proc_meminfo(text: str) -> tuple[int, int]:
    """Return ``(total_bytes, available_bytes)`` from ``/proc/meminfo`` text."""
    info: dict[str, int] = {}
    for line in text.splitlines():
        if ":" not in line:
            continue
        key, rest = line.split(":", 1)
        token = rest.strip().split()
        if not token:
            continue
        try:
            value = int(token[0])
        except ValueError:
            continue
        unit = token[1].lower() if len(token) > 1 else "kb"
        if unit == "kb":
            value *= 1024
        elif unit == "mb":
            value *= 1024 * 1024
        info[key.strip()] = value
    total = info.get("MemTotal", 0)
    available = info.get("MemAvailable")
    if available is None:
        available = (
            info.get("MemFree", 0)
            + info.get("Buffers", 0)
            + info.get("Cached", 0)
        )
    return total, min(available, total) if total else available


def parse_proc_net_dev(text: str) -> tuple[int, int]:
    """Return ``(rx_bytes, tx_bytes)`` summed over non-loopback interfaces."""
    rx_total = 0
    tx_total = 0
    for line in text.splitlines()[2:]:
        if ":" not in line:
            continue
        iface, rest = line.split(":", 1)
        if iface.strip() == "lo":
            continue
        cols = rest.split()
        if len(cols) < 9:
            continue
        try:
            rx_total += int(cols[0])
            tx_total += int(cols[8])
        except ValueError:
            continue
    return rx_total, tx_total


def compute_rate_delta(
    prev: dict[str, int],
    cur: dict[str, int],
    dt: float,
) -> dict[str, Any]:
    """Compute CPU percent and network byte rates from two raw samples."""
    cpu_d_total = cur.get("cpu_total", 0) - prev.get("cpu_total", 0)
    cpu_d_idle = cur.get("cpu_idle", 0) - prev.get("cpu_idle", 0)
    if cpu_d_total > 0 and cpu_d_idle >= 0:
        cpu_pct = _clamp_pct((1.0 - (cpu_d_idle / cpu_d_total)) * 100.0)
    else:
        cpu_pct = 0.0

    if dt <= 0:
        dt = 0.0
    rx_d = cur.get("net_rx", 0) - prev.get("net_rx", 0)
    tx_d = cur.get("net_tx", 0) - prev.get("net_tx", 0)
    if rx_d < 0:
        rx_d = 0
    if tx_d < 0:
        tx_d = 0
    rx_rate = int(rx_d / dt) if dt > 0 else 0
    tx_rate = int(tx_d / dt) if dt > 0 else 0
    return {
        "cpu_percent": round(cpu_pct, 1),
        "rx_bytes_per_sec": rx_rate,
        "tx_bytes_per_sec": tx_rate,
    }


# ---------------------------------------------------------------------------
# Windows readers (ctypes Win32)
# ---------------------------------------------------------------------------

_win_dlls: Optional[dict[str, Any]] = None


class _FILETIME(ctypes.Structure):
    _fields_ = [("dwLowDateTime", ctypes.c_uint32), ("dwHighDateTime", ctypes.c_uint32)]


class _MEMORYSTATUSEX(ctypes.Structure):
    _fields_ = [
        ("dwLength", ctypes.c_uint32),
        ("dwMemoryLoad", ctypes.c_uint32),
        ("ullTotalPhys", ctypes.c_uint64),
        ("ullAvailPhys", ctypes.c_uint64),
        ("ullTotalPageFile", ctypes.c_uint64),
        ("ullAvailPageFile", ctypes.c_uint64),
        ("ullTotalVirtual", ctypes.c_uint64),
        ("ullAvailVirtual", ctypes.c_uint64),
        ("ullAvailExtendedVirtual", ctypes.c_uint64),
    ]


class _GUID(ctypes.Structure):
    _fields_ = [
        ("Data1", ctypes.c_uint32),
        ("Data2", ctypes.c_uint16),
        ("Data3", ctypes.c_uint16),
        ("Data4", ctypes.c_ubyte * 8),
    ]


class _MIB_IF_ROW2(ctypes.Structure):
    _fields_ = [
        ("InterfaceLuid", ctypes.c_uint64),
        ("InterfaceIndex", ctypes.c_uint32),
        ("InterfaceGuid", _GUID),
        ("Alias", ctypes.c_wchar * 257),
        ("Description", ctypes.c_wchar * 257),
        ("PhysicalAddressLength", ctypes.c_uint32),
        ("PhysicalAddress", ctypes.c_ubyte * 32),
        ("PermanentPhysicalAddress", ctypes.c_ubyte * 32),
        ("Mtu", ctypes.c_uint32),
        ("Type", ctypes.c_uint32),
        ("TunnelType", ctypes.c_uint32),
        ("MediaType", ctypes.c_uint32),
        ("PhysicalMediumType", ctypes.c_uint32),
        ("AccessType", ctypes.c_uint32),
        ("DirectionType", ctypes.c_uint32),
        ("InterfaceAndOperStatusFlags", ctypes.c_ubyte),
        ("OperStatus", ctypes.c_uint32),
        ("AdminStatus", ctypes.c_uint32),
        ("MediaConnectState", ctypes.c_uint32),
        ("NetworkGuid", _GUID),
        ("ConnectionType", ctypes.c_uint32),
        ("TransmitLinkSpeed", ctypes.c_uint64),
        ("ReceiveLinkSpeed", ctypes.c_uint64),
        ("InOctets", ctypes.c_uint64),
        ("InUcastPkts", ctypes.c_uint64),
        ("InNUcastPkts", ctypes.c_uint64),
        ("InDiscards", ctypes.c_uint64),
        ("InErrors", ctypes.c_uint64),
        ("InUnknownProtos", ctypes.c_uint64),
        ("InUcastOctets", ctypes.c_uint64),
        ("InMulticastOctets", ctypes.c_uint64),
        ("InBroadcastOctets", ctypes.c_uint64),
        ("OutOctets", ctypes.c_uint64),
        ("OutUcastPkts", ctypes.c_uint64),
        ("OutNUcastPkts", ctypes.c_uint64),
        ("OutDiscards", ctypes.c_uint64),
        ("OutErrors", ctypes.c_uint64),
        ("OutUcastOctets", ctypes.c_uint64),
        ("OutMulticastOctets", ctypes.c_uint64),
        ("OutBroadcastOctets", ctypes.c_uint64),
        ("OutQLen", ctypes.c_uint64),
    ]


class _SYSTEM_POWER_STATUS(ctypes.Structure):
    _fields_ = [
        ("ACLineStatus", ctypes.c_ubyte),
        ("BatteryFlag", ctypes.c_ubyte),
        ("BatteryLifePercent", ctypes.c_ubyte),
        ("SystemStatusFlag", ctypes.c_ubyte),
        ("BatteryLifeTime", ctypes.c_uint32),
        ("BatteryFullLifeTime", ctypes.c_uint32),
    ]


def _win32() -> dict[str, Any]:
    global _win_dlls
    if _win_dlls is not None:
        return _win_dlls
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    iphlpapi = ctypes.WinDLL("iphlpapi", use_last_error=True)

    kernel32.GetSystemTimes.argtypes = [
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
    ]
    kernel32.GetSystemTimes.restype = ctypes.c_int

    kernel32.GlobalMemoryStatusEx.argtypes = [ctypes.POINTER(_MEMORYSTATUSEX)]
    kernel32.GlobalMemoryStatusEx.restype = ctypes.c_int

    kernel32.GetLogicalDriveStringsW.argtypes = [ctypes.c_uint32, ctypes.c_wchar_p]
    kernel32.GetLogicalDriveStringsW.restype = ctypes.c_uint32
    kernel32.GetDriveTypeW.argtypes = [ctypes.c_wchar_p]
    kernel32.GetDriveTypeW.restype = ctypes.c_uint32
    kernel32.GetDiskFreeSpaceExW.argtypes = [
        ctypes.c_wchar_p,
        ctypes.POINTER(ctypes.c_uint64),
        ctypes.POINTER(ctypes.c_uint64),
        ctypes.POINTER(ctypes.c_uint64),
    ]
    kernel32.GetDiskFreeSpaceExW.restype = ctypes.c_int
    kernel32.GetVolumeInformationW.argtypes = [
        ctypes.c_wchar_p,
        ctypes.c_wchar_p,
        ctypes.c_uint32,
        ctypes.c_void_p,
        ctypes.c_void_p,
        ctypes.c_void_p,
        ctypes.c_wchar_p,
        ctypes.c_uint32,
    ]
    kernel32.GetVolumeInformationW.restype = ctypes.c_int
    kernel32.GetSystemPowerStatus.argtypes = [ctypes.POINTER(_SYSTEM_POWER_STATUS)]
    kernel32.GetSystemPowerStatus.restype = ctypes.c_int

    iphlpapi.GetIfTable2.argtypes = [ctypes.POINTER(ctypes.c_void_p)]
    iphlpapi.GetIfTable2.restype = ctypes.c_uint32
    iphlpapi.FreeMibTable.argtypes = [ctypes.c_void_p]
    iphlpapi.FreeMibTable.restype = None

    _win_dlls = {"kernel32": kernel32, "iphlpapi": iphlpapi}
    return _win_dlls


def _filetime_int(ft: _FILETIME) -> int:
    return (int(ft.dwHighDateTime) << 32) | int(ft.dwLowDateTime)


def _win_cpu_times() -> tuple[int, int]:
    k32 = _win32()["kernel32"]
    idle = _FILETIME()
    kernel = _FILETIME()
    user = _FILETIME()
    if not k32.GetSystemTimes(ctypes.byref(idle), ctypes.byref(kernel), ctypes.byref(user)):
        raise OSError("GetSystemTimes failed")
    idle_i = _filetime_int(idle)
    kernel_i = _filetime_int(kernel)
    user_i = _filetime_int(user)
    # Kernel time includes idle time.
    return idle_i, kernel_i + user_i


def _win_net_totals() -> tuple[int, int]:
    iphlpapi = _win32()["iphlpapi"]
    table_ptr = ctypes.c_void_p()
    if iphlpapi.GetIfTable2(ctypes.byref(table_ptr)) != 0 or not table_ptr.value:
        return 0, 0
    try:
        count = ctypes.cast(table_ptr, ctypes.POINTER(ctypes.c_uint32)).contents.value
        row_size = ctypes.sizeof(_MIB_IF_ROW2)
        rows_addr = table_ptr.value + ctypes.sizeof(ctypes.c_uint32) * 2
        rx_total = 0
        tx_total = 0
        for idx in range(int(count)):
            row = _MIB_IF_ROW2.from_address(rows_addr + idx * row_size)
            # IF_OPER_STATUS: 1 == IfOperStatusUp; IF_TYPE_SOFTWARE_LOOPBACK == 24.
            # Only physical NIC rows (HardwareInterface bit) carry unique counters;
            # filter-driver rows duplicate the same interface totals.
            if int(row.OperStatus) != 1 or int(row.Type) == 24:
                continue
            if not (int(row.InterfaceAndOperStatusFlags) & 0x1):
                continue
            rx_total += int(row.InOctets)
            tx_total += int(row.OutOctets)
        return rx_total, tx_total
    finally:
        iphlpapi.FreeMibTable(table_ptr)


def _win_memory() -> dict[str, Any]:
    k32 = _win32()["kernel32"]
    status = _MEMORYSTATUSEX()
    status.dwLength = ctypes.sizeof(_MEMORYSTATUSEX)
    if not k32.GlobalMemoryStatusEx(ctypes.byref(status)):
        return {
            "total_bytes": 0,
            "used_bytes": 0,
            "available_bytes": 0,
            "usage_percent": 0.0,
        }
    total = int(status.ullTotalPhys)
    available = int(status.ullAvailPhys)
    used = max(0, total - available)
    return {
        "total_bytes": total,
        "used_bytes": used,
        "available_bytes": available,
        "usage_percent": round(_pct(used, total), 1),
    }


def _win_disks() -> list[dict[str, Any]]:
    k32 = _win32()["kernel32"]
    buf = ctypes.create_unicode_buffer(512)
    length = k32.GetLogicalDriveStringsW(len(buf) - 1, buf)
    if not length:
        return []
    raw = buf[:length]
    drives = [d for d in raw.split("\x00") if d.strip()]
    results: list[dict[str, Any]] = []
    for root in drives:
        # DRIVE_FIXED == 3; skip removable/network/optical drives for speed.
        if int(k32.GetDriveTypeW(root)) != 3:
            continue
        free_avail = ctypes.c_uint64(0)
        total = ctypes.c_uint64(0)
        total_free = ctypes.c_uint64(0)
        if not k32.GetDiskFreeSpaceExW(
            root,
            ctypes.byref(free_avail),
            ctypes.byref(total),
            ctypes.byref(total_free),
        ):
            continue
        vol = ctypes.create_unicode_buffer(261)
        label_ok = k32.GetVolumeInformationW(
            root, vol, len(vol), None, None, None, None, 0
        )
        label = vol.value.strip() if label_ok else ""
        total_b = int(total.value)
        free_b = int(total_free.value)
        if total_b <= 0:
            continue
        used_b = max(0, total_b - free_b)
        mount = root.rstrip("\\/") or root
        results.append(
            {
                "mount": mount,
                "label": label or "Local Disk",
                "total_bytes": total_b,
                "used_bytes": used_b,
                "free_bytes": free_b,
                "usage_percent": round(_pct(used_b, total_b), 1),
            }
        )
    return results


def _win_battery() -> Optional[dict[str, Any]]:
    k32 = _win32()["kernel32"]
    status = _SYSTEM_POWER_STATUS()
    if not k32.GetSystemPowerStatus(ctypes.byref(status)):
        return None
    flag = int(status.BatteryFlag)
    if flag == 128 or flag == 255:
        return None
    percent_raw = int(status.BatteryLifePercent)
    percent = None if percent_raw == 255 else max(0, min(100, percent_raw))
    plugged = int(status.ACLineStatus) == 1
    charging = plugged or bool(flag & 8)
    life = int(status.BatteryLifeTime)
    remaining = None
    if not plugged and not charging and life != 0xFFFFFFFF:
        remaining = life
    return {
        "present": True,
        "percent": percent,
        "charging": charging,
        "plugged_in": plugged,
        "time_remaining_sec": remaining,
    }


# ---------------------------------------------------------------------------
# POSIX readers (/proc, /sys)
# ---------------------------------------------------------------------------


def _proc_cpu_times() -> tuple[int, int]:
    with open("/proc/stat", "r", encoding="utf-8", errors="replace") as fh:
        first = fh.readline()
    parsed = parse_proc_stat_line(first)
    if parsed is None:
        raise OSError("Cannot parse /proc/stat")
    return parsed


def _proc_net_totals() -> tuple[int, int]:
    with open("/proc/net/dev", "r", encoding="utf-8", errors="replace") as fh:
        return parse_proc_net_dev(fh.read())


def _posix_memory() -> dict[str, Any]:
    try:
        text = Path("/proc/meminfo").read_text(encoding="utf-8", errors="replace")
        total, available = parse_proc_meminfo(text)
    except OSError:
        return {
            "total_bytes": 0,
            "used_bytes": 0,
            "available_bytes": 0,
            "usage_percent": 0.0,
        }
    used = max(0, total - available)
    return {
        "total_bytes": total,
        "used_bytes": used,
        "available_bytes": available,
        "usage_percent": round(_pct(used, total), 1),
    }


def _posix_disks() -> list[dict[str, Any]]:
    mounts = ["/"]
    results: list[dict[str, Any]] = []
    seen: set[tuple[int, int]] = set()
    for mount in mounts:
        try:
            usage = shutil.disk_usage(mount)
        except OSError:
            continue
        key = (usage.total, usage.free)
        if key in seen or usage.total <= 0:
            continue
        seen.add(key)
        used = int(usage.used)
        results.append(
            {
                "mount": mount,
                "label": "Root" if mount == "/" else mount,
                "total_bytes": int(usage.total),
                "used_bytes": used,
                "free_bytes": int(usage.free),
                "usage_percent": round(_pct(used, usage.total), 1),
            }
        )
    return results


def _read_sysfs_battery() -> Optional[dict[str, Any]]:
    base = Path("/sys/class/power_supply")
    try:
        entries = sorted(base.iterdir())
    except OSError:
        return None
    for entry in entries:
        try:
            kind = (entry / "type").read_text(encoding="utf-8").strip().lower()
        except OSError:
            continue
        if kind != "battery":
            continue
        percent: Optional[int] = None
        try:
            capacity = (entry / "capacity").read_text(encoding="utf-8").strip()
            percent = max(0, min(100, int(capacity)))
        except (OSError, ValueError):
            percent = None
        status = ""
        try:
            status = (entry / "status").read_text(encoding="utf-8").strip().lower()
        except OSError:
            status = ""
        charging = status in ("charging", "full")
        plugged = charging or status == "not charging"
        remaining: Optional[int] = None
        if status == "discharging":
            for name in ("time_to_empty_now", "time_to_empty_avg"):
                try:
                    raw = int((entry / name).read_text(encoding="utf-8").strip())
                except (OSError, ValueError):
                    continue
                if raw > 0:
                    remaining = raw
                    break
        return {
            "present": True,
            "percent": percent,
            "charging": charging,
            "plugged_in": plugged,
            "time_remaining_sec": remaining,
        }
    return None


def _read_thermal_c() -> Optional[float]:
    base = Path("/sys/class/thermal")
    try:
        zones = sorted(base.glob("thermal_zone*/temp"))
    except OSError:
        return None
    best: Optional[float] = None
    for zone in zones:
        try:
            raw = int(zone.read_text(encoding="utf-8").strip())
        except (OSError, ValueError):
            continue
        # Most kernels report millidegrees Celsius; guard against bogus values.
        value = raw / 1000.0 if raw > 1000 else float(raw)
        if 0.0 < value < 150.0 and (best is None or value > best):
            best = value
    return round(best, 1) if best is not None else None


# ---------------------------------------------------------------------------
# Raw counter readers + snapshot assembly
# ---------------------------------------------------------------------------


def _read_raw() -> dict[str, int]:
    raw = {"cpu_idle": 0, "cpu_total": 0, "net_rx": 0, "net_tx": 0}
    try:
        if IS_WINDOWS:
            raw["cpu_idle"], raw["cpu_total"] = _win_cpu_times()
            raw["net_rx"], raw["net_tx"] = _win_net_totals()
        else:
            raw["cpu_idle"], raw["cpu_total"] = _proc_cpu_times()
            raw["net_rx"], raw["net_tx"] = _proc_net_totals()
    except Exception:
        pass
    return raw


def _sample_rates() -> dict[str, Any]:
    global _last_raw
    t0 = time.monotonic()
    raw0 = _read_raw()
    with _lock:
        prev = _last_raw
        if prev is not None and _MIN_DELTA_SEC <= (t0 - prev[0]) <= _MAX_DELTA_SEC:
            _last_raw = (t0, raw0)
            base = prev
            cur = (t0, raw0)
        else:
            base = None
            cur = None
            _last_raw = None
    if base is None or cur is None:
        time.sleep(_CPU_SAMPLE_SEC)
        t1 = time.monotonic()
        raw1 = _read_raw()
        with _lock:
            _last_raw = (t1, raw1)
        base = (t0, raw0)
        cur = (t1, raw1)
    dt = cur[0] - base[0]
    rates = compute_rate_delta(base[1], cur[1], dt)
    total = {
        "rx": cur[1].get("net_rx", 0),
        "tx": cur[1].get("net_tx", 0),
    }
    return {"rates": rates, "totals": total}


def _collect() -> dict[str, Any]:
    started = time.perf_counter()
    sampled = _sample_rates()
    rates = sampled["rates"]
    totals = sampled["totals"]

    if IS_WINDOWS:
        platform = "windows"
        memory = _win_memory()
        disks = _win_disks()
        battery = _win_battery()
        temperature_c: Optional[float] = None
    else:
        platform = "linux"
        memory = _posix_memory()
        disks = _posix_disks()
        battery = _read_sysfs_battery()
        temperature_c = _read_thermal_c()

    elapsed_ms = int((time.perf_counter() - started) * 1000)
    return {
        "platform": platform,
        "supported": True,
        "message": "",
        "timestamp_ms": int(time.time() * 1000),
        "sample_ms": elapsed_ms,
        "cpu": {
            "usage_percent": rates["cpu_percent"],
            "logical_cores": os.cpu_count() or 1,
        },
        "memory": memory,
        "disks": disks,
        "network": {
            "rx_bytes_per_sec": rates["rx_bytes_per_sec"],
            "tx_bytes_per_sec": rates["tx_bytes_per_sec"],
            "total_rx_bytes": int(totals["rx"]),
            "total_tx_bytes": int(totals["tx"]),
            "available": True,
        },
        "battery": battery,
        "temperature_c": temperature_c,
    }


def snapshot() -> dict[str, Any]:
    """Return a single live performance snapshot (safe, read-only)."""
    try:
        return _collect()
    except Exception as exc:  # pragma: no cover - defensive fallback
        return {
            "platform": "windows" if IS_WINDOWS else ("linux" if sys.platform.startswith("linux") else sys.platform),
            "supported": False,
            "message": f"Performance snapshot failed: {exc}",
            "timestamp_ms": int(time.time() * 1000),
            "sample_ms": 0,
            "cpu": {"usage_percent": 0.0, "logical_cores": os.cpu_count() or 1},
            "memory": {
                "total_bytes": 0,
                "used_bytes": 0,
                "available_bytes": 0,
                "usage_percent": 0.0,
            },
            "disks": [],
            "network": {
                "rx_bytes_per_sec": 0,
                "tx_bytes_per_sec": 0,
                "total_rx_bytes": 0,
                "total_tx_bytes": 0,
                "available": False,
            },
            "battery": None,
            "temperature_c": None,
        }


def reset_sampler() -> None:
    """Clear cached raw counters (used by tests)."""
    global _last_raw
    with _lock:
        _last_raw = None


# ---------------------------------------------------------------------------
# Performance Phase 2 — Windows deep tools (read-only, no admin/UAC)
#
# Ports        : listening TCP/UDP listeners via GetExtendedTcpTable/UdpTable
# File locks   : processes holding a file via Windows Restart Manager
# Startup apps : registry Run/RunOnce + Startup-folder entries
#
# Every reader below is Windows-only. On non-Windows platforms each function
# returns an honest "Windows-only" supported=False payload instead of failing.
# ---------------------------------------------------------------------------

if IS_WINDOWS:
    import socket
    import struct
    import winreg  # noqa: WPS433 - Windows-only stdlib module

    from ctypes import wintypes

    _IPHLPAPI_DLL: Optional[Any] = None
    _KERNEL32_DLL: Optional[Any] = None
    _PSAPI_DLL: Optional[Any] = None
    _RSTRMGR_DLL: Optional[Any] = None

    # TCP/IP table types (iphlpapi)
    TCP_TABLE_OWNER_PID_ALL = 5
    UDP_TABLE_OWNER_PID = 1
    TCP_STATE_LISTEN = 2

    # Process access rights (kernel32/psapi) — read-only, limited.
    PROCESS_QUERY_LIMITED_INFORMATION = 0x1000

    # Restart Manager app status values
    RmStatusRunning = 0

    class _MIB_TCPROW_OWNER_PID(ctypes.Structure):
        _fields_ = [
            ("dwState", ctypes.c_uint32),
            ("dwLocalAddr", ctypes.c_uint32),
            ("dwLocalPort", ctypes.c_uint32),
            ("dwRemoteAddr", ctypes.c_uint32),
            ("dwRemotePort", ctypes.c_uint32),
            ("dwOwningPid", ctypes.c_uint32),
        ]

    class _MIB_TCPTABLE_OWNER_PID(ctypes.Structure):
        _fields_ = [
            ("dwNumEntries", ctypes.c_uint32),
            ("table", _MIB_TCPROW_OWNER_PID * 1),
        ]

    class _MIB_UDPROW_OWNER_PID(ctypes.Structure):
        _fields_ = [
            ("dwLocalAddr", ctypes.c_uint32),
            ("dwLocalPort", ctypes.c_uint32),
            ("dwOwningPid", ctypes.c_uint32),
        ]

    class _MIB_UDPTABLE_OWNER_PID(ctypes.Structure):
        _fields_ = [
            ("dwNumEntries", ctypes.c_uint32),
            ("table", _MIB_UDPROW_OWNER_PID * 1),
        ]

    # Restart Manager (rstrtmgr)
    class _RM_UNIQUE_PROCESS(ctypes.Structure):
        _fields_ = [
            ("dwProcessId", ctypes.c_uint32),
            ("ProcessCreationTime", _FILETIME),
        ]

    class _RM_PROCESS_INFO(ctypes.Structure):
        _fields_ = [
            ("Process", _RM_UNIQUE_PROCESS),
            ("AppName", ctypes.c_wchar * 256),
            ("ServiceShortName", ctypes.c_wchar * 64),
            ("ApplicationType", ctypes.c_uint32),
            ("AppStatus", ctypes.c_uint32),
            ("TSSessionId", ctypes.c_uint32),
            ("Restartable", ctypes.c_bool),
        ]

    def _dlls() -> dict[str, Any]:
        global _IPHLPAPI_DLL, _KERNEL32_DLL, _PSAPI_DLL, _RSTRMGR_DLL
        if _IPHLPAPI_DLL is not None:
            return {
                "iphlpapi": _IPHLPAPI_DLL,
                "kernel32": _KERNEL32_DLL,
                "psapi": _PSAPI_DLL,
                "rstrtmgr": _RSTRMGR_DLL,
            }
        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        psapi = ctypes.WinDLL("psapi", use_last_error=True)
        iphlpapi = ctypes.WinDLL("iphlpapi", use_last_error=True)
        rstrtmgr = ctypes.WinDLL("rstrtmgr", use_last_error=True)

        kernel32.OpenProcess.argtypes = [
            ctypes.c_uint32,
            ctypes.c_bool,
            ctypes.c_uint32,
        ]
        kernel32.OpenProcess.restype = wintypes.HANDLE
        kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
        kernel32.CloseHandle.restype = ctypes.c_bool

        psapi.QueryFullProcessImageNameW.argtypes = [
            wintypes.HANDLE,
            ctypes.c_uint32,
            ctypes.c_wchar_p,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        psapi.QueryFullProcessImageNameW.restype = ctypes.c_bool

        psapi.GetModuleBaseNameW.argtypes = [
            wintypes.HANDLE,
            wintypes.HANDLE,
            ctypes.c_wchar_p,
            ctypes.c_uint32,
        ]
        psapi.GetModuleBaseNameW.restype = ctypes.c_uint32

        iphlpapi.GetExtendedTcpTable.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.c_bool,
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.c_ulong,
        ]
        iphlpapi.GetExtendedTcpTable.restype = ctypes.c_uint32
        iphlpapi.GetExtendedUdpTable.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.c_bool,
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.c_ulong,
        ]
        iphlpapi.GetExtendedUdpTable.restype = ctypes.c_uint32

        rstrtmgr.RmStartSession.argtypes = [
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.c_uint32,
            ctypes.c_wchar * 256,
        ]
        rstrtmgr.RmStartSession.restype = ctypes.c_uint32
        rstrtmgr.RmEndSession.argtypes = [ctypes.c_uint32]
        rstrtmgr.RmEndSession.restype = ctypes.c_uint32
        rstrtmgr.RmRegisterResources.argtypes = [
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_wchar_p),
            ctypes.c_uint32,
            ctypes.c_void_p,
            ctypes.c_uint32,
            ctypes.c_void_p,
        ]
        rstrtmgr.RmRegisterResources.restype = ctypes.c_uint32
        rstrtmgr.RmGetList.argtypes = [
            ctypes.c_uint32,
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.POINTER(ctypes.c_uint32),
            ctypes.POINTER(_RM_PROCESS_INFO),
            ctypes.POINTER(ctypes.c_uint32),
        ]
        rstrtmgr.RmGetList.restype = ctypes.c_uint32

        _IPHLPAPI_DLL = iphlpapi
        _KERNEL32_DLL = kernel32
        _PSAPI_DLL = psapi
        _RSTRMGR_DLL = rstrtmgr
        return {
            "iphlpapi": iphlpapi,
            "kernel32": kernel32,
            "psapi": psapi,
            "rstrtmgr": rstrtmgr,
        }

    def _win_proc_info(pid: int) -> tuple[str, str]:
        """Return (process_name, exe_path) for a PID, best-effort."""
        dlls = _dlls()
        kernel32 = dlls["kernel32"]
        psapi = dlls["psapi"]
        handle = kernel32.OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION, False, ctypes.c_uint32(pid)
        )
        if not handle:
            return ("", "")
        try:
            buf = ctypes.create_unicode_buffer(261)
            size = ctypes.c_uint32(ctypes.sizeof(buf))
            if psapi.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(size)):
                exe_path = buf.value
            else:
                exe_path = ""
            base = ctypes.create_unicode_buffer(261)
            if psapi.GetModuleBaseNameW(handle, None, base, ctypes.sizeof(base)):
                proc_name = base.value
            else:
                proc_name = ""
            return (proc_name, exe_path)
        finally:
            kernel32.CloseHandle(handle)

    def _addr_port_from_dword(addr: int, port_raw: int) -> tuple[str, int]:
        try:
            ip_str = socket.inet_ntoa(struct.pack("<I", addr & 0xFFFFFFFF))
        except (OSError, OverflowError):
            ip_str = ""
        port = socket.ntohs(port_raw & 0xFFFF)
        return (ip_str, port)

    def _read_table(
        table_func: Any,
        row_type: Any,
        table_type: Any,
        af_inet: int,
    ) -> list[dict[str, Any]]:
        dlls = _dlls()
        iphlpapi = dlls["iphlpapi"]
        size = ctypes.c_uint32(0)
        # First call to get required buffer size.
        ret = table_func(
            None,
            ctypes.byref(size),
            False,
            af_inet,
            table_type,
            0,
        )
        if ret != 0 and size.value == 0:
            return []
        buf = ctypes.create_string_buffer(size.value)
        arr = ctypes.cast(buf, ctypes.POINTER(table_type))
        ret = table_func(
            buf,
            ctypes.byref(size),
            False,
            af_inet,
            table_type,
            0,
        )
        if ret != 0:
            return []
        rows = arr.contents
        out: list[dict[str, Any]] = []
        for idx in range(int(rows.dwNumEntries)):
            row = rows.table[idx]
            out.append(
                {
                    "local_addr": "",
                    "local_port": 0,
                    "remote_addr": "",
                    "remote_port": 0,
                    "owning_pid": int(row.dwOwningPid),
                    "state": int(row.dwState),
                    "_row": row,
                }
            )
        return out

    def _tcp_listeners() -> list[dict[str, Any]]:
        dlls = _dlls()
        rows = _read_table(
            dlls["iphlpapi"].GetExtendedTcpTable,
            _MIB_TCPROW_OWNER_PID,
            _MIB_TCPTABLE_OWNER_PID,
            2,  # AF_INET
        )
        listeners: list[dict[str, Any]] = []
        for entry in rows:
            row = entry["_row"]
            if int(row.dwState) != TCP_STATE_LISTEN:
                continue
            ip_str, port = _addr_port_from_dword(int(row.dwLocalAddr), int(row.dwLocalPort))
            listeners.append(
                {
                    "protocol": "TCP",
                    "local_address": ip_str,
                    "local_port": port,
                    "pid": entry["owning_pid"],
                    "state": "LISTEN",
                }
            )
        return listeners

    def _udp_listeners() -> list[dict[str, Any]]:
        dlls = _dlls()
        rows = _read_table(
            dlls["iphlpapi"].GetExtendedUdpTable,
            _MIB_UDPROW_OWNER_PID,
            _MIB_UDPTABLE_OWNER_PID,
            2,  # AF_INET
        )
        listeners: list[dict[str, Any]] = []
        for entry in rows:
            row = entry["_row"]
            ip_str, port = _addr_port_from_dword(int(row.dwLocalAddr), int(row.dwLocalPort))
            listeners.append(
                {
                    "protocol": "UDP",
                    "local_address": ip_str,
                    "local_port": port,
                    "pid": entry["owning_pid"],
                    "state": "BOUND",
                }
            )
        return listeners

    def get_ports() -> dict[str, Any]:
        """List listening TCP/UDP ports with address, PID, process name, exe path."""
        try:
            tcp = _tcp_listeners()
            udp = _udp_listeners()
        except Exception as exc:  # pragma: no cover - defensive
            return {
                "platform": "windows",
                "supported": True,
                "message": f"Port enumeration failed: {exc}",
                "ports": [],
                "total": 0,
            }

        # Resolve process info for unique PIDs (bounded, best-effort).
        seen_pids: dict[int, tuple[str, str]] = {}
        ports: list[dict[str, Any]] = []
        for entry in tcp + udp:
            pid = int(entry["pid"])
            if pid not in seen_pids:
                proc_name, exe_path = _win_proc_info(pid) if pid else ("", "")
                seen_pids[pid] = (proc_name, exe_path)
            proc_name, exe_path = seen_pids[pid]
            ports.append(
                {
                    "protocol": entry["protocol"],
                    "local_address": entry["local_address"],
                    "local_port": entry["local_port"],
                    "pid": pid,
                    "process_name": proc_name,
                    "exe_path": exe_path,
                    "state": entry["state"],
                }
            )

        ports.sort(key=lambda p: (p["protocol"], p["local_address"], p["local_port"]))
        return {
            "platform": "windows",
            "supported": True,
            "message": "",
            "ports": ports,
            "total": len(ports),
        }

    def get_file_locks(path: str) -> dict[str, Any]:
        """Find processes holding ``path`` using Windows Restart Manager."""
        if not path or not os.path.exists(path):
            return {
                "platform": "windows",
                "supported": True,
                "message": "File path does not exist.",
                "path": path,
                "locked": False,
                "locks": [],
            }
        dlls = _dlls()
        rstrtmgr = dlls["rstrtmgr"]
        session = ctypes.c_uint32(0)
        key = ctypes.create_unicode_buffer(256)
        try:
            ret = rstrtmgr.RmStartSession(ctypes.byref(session), 0, key)
            if ret != 0:
                return {
                    "platform": "windows",
                    "supported": True,
                    "message": "Restart Manager session could not be started.",
                    "path": path,
                    "locked": False,
                    "locks": [],
                }
            try:
                abs_path = str(Path(path).resolve())
                resources = (ctypes.c_wchar_p * 1)(abs_path)
                ret = rstrtmgr.RmRegisterResources(
                    session, 1, resources, 0, None, 0, None
                )
                if ret != 0:
                    return {
                        "platform": "windows",
                        "supported": True,
                        "message": "Could not register file with Restart Manager.",
                        "path": path,
                        "locked": False,
                        "locks": [],
                    }
                needed = ctypes.c_uint32(0)
                ret = rstrtmgr.RmGetList(
                    session, ctypes.byref(needed), None, None, None
                )
                if ret not in (0, 234):  # 234 == ERROR_MORE_DATA
                    return {
                        "platform": "windows",
                        "supported": True,
                        "message": "Restart Manager query failed.",
                        "path": path,
                        "locked": False,
                        "locks": [],
                    }
                count = max(1, int(needed.value))
                proc_arr = (_RM_PROCESS_INFO * count)()
                proc_needed = ctypes.c_uint32(count)
                session_must_reboot = ctypes.c_uint32(0)
                ret = rstrtmgr.RmGetList(
                    session,
                    ctypes.byref(proc_needed),
                    ctypes.byref(session_must_reboot),
                    proc_arr,
                    ctypes.byref(needed),
                )
                locks: list[dict[str, Any]] = []
                if ret == 0:
                    for idx in range(int(proc_needed.value)):
                        info = proc_arr[idx]
                        pid = int(info.Process.dwProcessId)
                        proc_name, exe_path = _win_proc_info(pid) if pid else ("", "")
                        locks.append(
                            {
                                "process_name": info.AppName or proc_name or "",
                                "pid": pid,
                                "app_name": info.AppName or "",
                                "exe_path": exe_path,
                                "status": "Running"
                                if int(info.AppStatus) == RmStatusRunning
                                else "Other",
                            }
                        )
                locks.sort(key=lambda l: (l["process_name"], l["pid"]))
                return {
                    "platform": "windows",
                    "supported": True,
                    "message": "",
                    "path": abs_path,
                    "locked": len(locks) > 0,
                    "locks": locks,
                }
            finally:
                rstrtmgr.RmEndSession(session)
        except Exception as exc:  # pragma: no cover - defensive
            return {
                "platform": "windows",
                "supported": True,
                "message": f"File lock lookup failed: {exc}",
                "path": path,
                "locked": False,
                "locks": [],
            }

    def _reg_run_values(hive: Any, subkey: str) -> list[dict[str, Any]]:
        """Read one registry Run/RunOnce key, returning entry dicts."""
        items: list[dict[str, Any]] = []
        try:
            with winreg.OpenKey(hive, subkey, 0, winreg.KEY_READ | winreg.KEY_WOW64_64KEY) as key:
                idx = 0
                while True:
                    try:
                        name, value, _vtype = winreg.EnumValue(key, idx)
                    except OSError:
                        break
                    idx += 1
                    # Disabled entries are commonly prefixed with "~" or have empty value.
                    enabled = not str(name).startswith("~") and bool(str(value).strip())
                    items.append(
                        {
                            "name": name,
                            "location": f"{subkey}",
                            "command": str(value).strip(),
                            "enabled": enabled,
                            "scope": "system" if hive == winreg.HKEY_LOCAL_MACHINE else "user",
                            "entry_type": "registry",
                        }
                    )
        except (FileNotFoundError, OSError, PermissionError):
            pass
        return items

    def _startup_folder_items() -> list[dict[str, Any]]:
        """Read per-user and all-users Startup folders."""
        items: list[dict[str, Any]] = []
        for env_var, scope in (
            ("APPDATA", "user"),
            ("ALLUSERSPROFILE", "system"),
        ):
            base = os.environ.get(env_var)
            if not base:
                continue
            startup_dir = Path(base) / "Microsoft" / "Windows" / "Start Menu" / "Programs" / "Startup"
            if not startup_dir.is_dir():
                continue
            for entry in sorted(startup_dir.iterdir()):
                if entry.is_file() or entry.is_symlink():
                    items.append(
                        {
                            "name": entry.name,
                            "location": str(startup_dir),
                            "command": str(entry),
                            "enabled": True,
                            "scope": scope,
                            "entry_type": "startup_folder",
                        }
                    )
        return items

    def get_startup_apps() -> dict[str, Any]:
        """List registry Run/RunOnce and Startup-folder auto-start entries."""
        try:
            keys = [
                (winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Run"),
                (winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\RunOnce"),
                (
                    winreg.HKEY_LOCAL_MACHINE,
                    r"Software\Microsoft\Windows\CurrentVersion\Run",
                ),
                (
                    winreg.HKEY_LOCAL_MACHINE,
                    r"Software\Microsoft\Windows\CurrentVersion\RunOnce",
                ),
            ]
            items: list[dict[str, Any]] = []
            for hive, subkey in keys:
                items.extend(_reg_run_values(hive, subkey))
            items.extend(_startup_folder_items())
            items.sort(key=lambda i: (i["scope"], i["location"], i["name"]))
            return {
                "platform": "windows",
                "supported": True,
                "message": "",
                "items": items,
                "total": len(items),
            }
        except Exception as exc:  # pragma: no cover - defensive
            return {
                "platform": "windows",
                "supported": True,
                "message": f"Startup enumeration failed: {exc}",
                "items": [],
                "total": 0,
            }

else:
    def get_ports() -> dict[str, Any]:
        return {
            "platform": "linux" if sys.platform.startswith("linux") else sys.platform,
            "supported": False,
            "message": "Port enumeration is Windows-only.",
            "ports": [],
            "total": 0,
        }

    def get_file_locks(path: str) -> dict[str, Any]:
        return {
            "platform": "linux" if sys.platform.startswith("linux") else sys.platform,
            "supported": False,
            "message": "File locks are Windows-only.",
            "path": path,
            "locked": False,
            "locks": [],
        }

    def get_startup_apps() -> dict[str, Any]:
        return {
            "platform": "linux" if sys.platform.startswith("linux") else sys.platform,
            "supported": False,
            "message": "Startup apps are Windows-only.",
            "items": [],
            "total": 0,
        }
