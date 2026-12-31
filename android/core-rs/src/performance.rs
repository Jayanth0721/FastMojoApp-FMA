//! Performance (Task Manager): read-only live system snapshot.
//!
//! Phase 1 of the Performance module. Cross-platform parity with Python
//! `backend/services/performance.py`:
//!
//! * Windows: direct Win32 FFI (`GetSystemTimes`, `GlobalMemoryStatusEx`,
//!   `GetLogicalDriveStringsW`/`GetDiskFreeSpaceExW`, `GetIfTable2`,
//!   `GetSystemPowerStatus`).
//! * Android / Linux: `/proc/stat`, `/proc/meminfo`, `/proc/net/dev`,
//!   `statvfs`, `/sys/class/power_supply`, `/sys/class/thermal`.
//!
//! CPU usage and network rates are derived from the delta between consecutive
//! raw counter samples. The first call sleeps ~100 ms for a baseline.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

const CPU_SAMPLE_MS: u64 = 100;
const MIN_DELTA_SEC: f64 = 0.05;
const MAX_DELTA_SEC: f64 = 30.0;

#[derive(Clone, Copy, Default, Debug)]
struct RawCounters {
    cpu_idle: u64,
    cpu_total: u64,
    net_rx: u64,
    net_tx: u64,
}

#[derive(Clone, Copy, Debug)]
struct RawSample {
    counters: RawCounters,
    at: Instant,
}

static SAMPLER: Mutex<Option<RawSample>> = Mutex::new(None);

fn clamp_pct(value: f64) -> f64 {
    if value.is_nan() {
        return 0.0;
    }
    value.clamp(0.0, 100.0)
}

fn pct(part: f64, total: f64) -> f64 {
    if total <= 0.0 {
        0.0
    } else {
        clamp_pct((part / total) * 100.0)
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Returns `(idle, total)` jiffies from a `/proc/stat` aggregate `cpu` line.
fn parse_cpu_line(line: &str) -> Option<(u64, u64)> {
    let mut parts = line.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let mut values: Vec<u64> = Vec::new();
    for token in parts {
        values.push(token.parse::<u64>().ok()?);
    }
    if values.len() < 4 {
        return None;
    }
    let idle = values[3] + values.get(4).copied().unwrap_or(0);
    let total: u64 = values.iter().take(8).sum();
    Some((idle, total))
}

/// Returns `(total_bytes, available_bytes)` from `/proc/meminfo` text.
fn parse_meminfo(text: &str) -> (u64, u64) {
    let mut mem_total: u64 = 0;
    let mut mem_available: Option<u64> = None;
    let mut mem_free: u64 = 0;
    let mut buffers: u64 = 0;
    let mut cached: u64 = 0;
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let mut tokens = rest.split_whitespace();
        let Some(raw_value) = tokens.next() else {
            continue;
        };
        let Ok(mut value) = raw_value.parse::<u64>() else {
            continue;
        };
        let unit = tokens.next().unwrap_or("kB").to_ascii_lowercase();
        if unit == "kb" {
            value = value.saturating_mul(1024);
        } else if unit == "mb" {
            value = value.saturating_mul(1024 * 1024);
        }
        match key.trim() {
            "MemTotal" => mem_total = value,
            "MemAvailable" => mem_available = Some(value),
            "MemFree" => mem_free = value,
            "Buffers" => buffers = value,
            "Cached" => cached = value,
            _ => {}
        }
    }
    let available = mem_available.unwrap_or_else(|| mem_free + buffers + cached);
    let clamped = if mem_total > 0 {
        available.min(mem_total)
    } else {
        available
    };
    (mem_total, clamped)
}

/// Returns `(rx_bytes, tx_bytes)` summed over non-loopback interfaces.
fn parse_net_dev(text: &str) -> (u64, u64) {
    let mut rx_total: u64 = 0;
    let mut tx_total: u64 = 0;
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        if iface.trim() == "lo" {
            continue;
        }
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() < 9 {
            continue;
        }
        if let (Ok(rx), Ok(tx)) = (cols[0].parse::<u64>(), cols[8].parse::<u64>()) {
            rx_total = rx_total.saturating_add(rx);
            tx_total = tx_total.saturating_add(tx);
        }
    }
    (rx_total, tx_total)
}

/// Computes `(cpu_percent, rx_bytes_per_sec, tx_bytes_per_sec)` from raw deltas.
fn compute_rates(prev: RawCounters, cur: RawCounters, dt: f64) -> (f64, u64, u64) {
    let d_total = cur.cpu_total.saturating_sub(prev.cpu_total);
    let cpu_pct = if d_total > 0 && cur.cpu_idle >= prev.cpu_idle {
        clamp_pct((1.0 - (cur.cpu_idle - prev.cpu_idle) as f64 / d_total as f64) * 100.0)
    } else {
        0.0
    };
    let d_rx = cur.net_rx.saturating_sub(prev.net_rx);
    let d_tx = cur.net_tx.saturating_sub(prev.net_tx);
    let (rx_rate, tx_rate) = if dt > 0.0 {
        ((d_rx as f64 / dt) as u64, (d_tx as f64 / dt) as u64)
    } else {
        (0, 0)
    };
    (round1(cpu_pct), rx_rate, tx_rate)
}

// ---------------------------------------------------------------------------
// Windows FFI
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod win {
    use serde_json::{json, Value};

    use super::RawCounters;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        fn as_u64(self) -> u64 {
            ((self.high as u64) << 32) | self.low as u64
        }
    }

    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct MibIfRow2 {
        interface_luid: u64,
        interface_index: u32,
        interface_guid: Guid,
        alias: [u16; 257],
        description: [u16; 257],
        physical_address_length: u32,
        physical_address: [u8; 32],
        permanent_physical_address: [u8; 32],
        mtu: u32,
        if_type: u32,
        tunnel_type: u32,
        media_type: u32,
        physical_medium_type: u32,
        access_type: u32,
        direction_type: u32,
        flags: u8,
        oper_status: u32,
        admin_status: u32,
        media_connect_state: u32,
        network_guid: Guid,
        connection_type: u32,
        transmit_link_speed: u64,
        receive_link_speed: u64,
        in_octets: u64,
        in_ucast_pkts: u64,
        in_nucast_pkts: u64,
        in_discards: u64,
        in_errors: u64,
        in_unknown_protos: u64,
        in_ucast_octets: u64,
        in_multicast_octets: u64,
        in_broadcast_octets: u64,
        out_octets: u64,
        out_ucast_pkts: u64,
        out_nucast_pkts: u64,
        out_discards: u64,
        out_errors: u64,
        out_ucast_octets: u64,
        out_multicast_octets: u64,
        out_broadcast_octets: u64,
        out_qlen: u64,
    }

    // Layout must match the Win32 MIB_IF_ROW2 (x64).
    const _: [(); 1352] = [(); std::mem::size_of::<MibIfRow2>()];
    const _: [(); 12] = [(); std::mem::size_of::<SystemPowerStatus>()];

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[repr(C)]
    struct MibIfTable2 {
        num_entries: u32,
        table: [MibIfRow2; 1],
    }

    extern "system" {
        fn GetSystemTimes(
            idle_time: *mut FileTime,
            kernel_time: *mut FileTime,
            user_time: *mut FileTime,
        ) -> i32;
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
        fn GetLogicalDriveStringsW(buffer_length: u32, buffer: *mut u16) -> u32;
        fn GetDriveTypeW(root_path_name: *const u16) -> u32;
        fn GetDiskFreeSpaceExW(
            directory_name: *const u16,
            free_bytes_available: *mut u64,
            total_number_of_bytes: *mut u64,
            total_number_of_free_bytes: *mut u64,
        ) -> i32;
        fn GetVolumeInformationW(
            root_path_name: *const u16,
            volume_name_buffer: *mut u16,
            volume_name_size: u32,
            volume_serial_number: *mut u32,
            maximum_component_length: *mut u32,
            file_system_flags: *mut u32,
            file_system_name_buffer: *mut u16,
            file_system_name_size: u32,
        ) -> i32;
        fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    }

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetIfTable2(table: *mut *mut u8) -> u32;
        fn FreeMibTable(memory: *mut u8);
    }

    fn wide_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len]).trim().to_string()
    }

    fn cpu_times() -> Option<(u64, u64)> {
        let mut idle = FileTime::default();
        let mut kernel = FileTime::default();
        let mut user = FileTime::default();
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        Some((idle.as_u64(), kernel.as_u64().wrapping_add(user.as_u64())))
    }

    fn net_totals() -> Option<(u64, u64)> {
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let rc = unsafe { GetIfTable2(&mut ptr) };
        if rc != 0 || ptr.is_null() {
            return None;
        }
        let mut rx: u64 = 0;
        let mut tx: u64 = 0;
        unsafe {
            let table = ptr as *const MibIfTable2;
            let count = (*table).num_entries as usize;
            let rows = ptr.add(8) as *const MibIfRow2;
            for idx in 0..count {
                let row = &*rows.add(idx);
                // IF_OPER_STATUS 1 == Up; loopback type 24; HardwareInterface bit 0.
                if row.oper_status != 1 || row.if_type == 24 || (row.flags & 0x1) == 0 {
                    continue;
                }
                rx = rx.saturating_add(row.in_octets);
                tx = tx.saturating_add(row.out_octets);
            }
            FreeMibTable(ptr);
        }
        Some((rx, tx))
    }

    pub fn read_raw() -> RawCounters {
        let mut raw = RawCounters::default();
        if let Some((idle, total)) = cpu_times() {
            raw.cpu_idle = idle;
            raw.cpu_total = total;
        }
        if let Some((rx, tx)) = net_totals() {
            raw.net_rx = rx;
            raw.net_tx = tx;
        }
        raw
    }

    pub fn memory() -> Value {
        let mut status = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        if ok == 0 {
            return super::empty_memory();
        }
        let total = status.total_phys;
        let available = status.avail_phys;
        let used = total.saturating_sub(available);
        json!({
            "total_bytes": total,
            "used_bytes": used,
            "available_bytes": available,
            "usage_percent": super::round1(super::pct(used as f64, total as f64)),
        })
    }

    pub fn disks() -> Vec<Value> {
        let mut buf = [0u16; 512];
        let len = unsafe { GetLogicalDriveStringsW(buf.len() as u32 - 1, buf.as_mut_ptr()) };
        if len == 0 {
            return Vec::new();
        }
        let mut results = Vec::new();
        let mut idx: usize = 0;
        while idx < len as usize && idx < buf.len() {
            let start = idx;
            while idx < buf.len() && buf[idx] != 0 {
                idx += 1;
            }
            if idx == start {
                break;
            }
            let root_slice = &buf[start..=idx];
            idx += 1;
            let root = wide_to_string(root_slice);
            if root.is_empty() {
                continue;
            }
            let drive_type = unsafe { GetDriveTypeW(root_slice.as_ptr()) };
            // DRIVE_FIXED == 3; skip removable/network/optical drives.
            if drive_type != 3 {
                continue;
            }
            let mut free_avail: u64 = 0;
            let mut total: u64 = 0;
            let mut total_free: u64 = 0;
            let ok = unsafe {
                GetDiskFreeSpaceExW(
                    root_slice.as_ptr(),
                    &mut free_avail,
                    &mut total,
                    &mut total_free,
                )
            };
            if ok == 0 || total == 0 {
                continue;
            }
            let mut vol_buf = [0u16; 261];
            let label_ok = unsafe {
                GetVolumeInformationW(
                    root_slice.as_ptr(),
                    vol_buf.as_mut_ptr(),
                    vol_buf.len() as u32,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                )
            };
            let label = if label_ok != 0 {
                wide_to_string(&vol_buf)
            } else {
                String::new()
            };
            let mount = root.trim_end_matches(['\\', '/']).to_string();
            let mount = if mount.is_empty() {
                root.clone()
            } else {
                mount
            };
            let used = total.saturating_sub(total_free);
            results.push(json!({
                "mount": mount,
                "label": if label.is_empty() { "Local Disk".to_string() } else { label },
                "total_bytes": total,
                "used_bytes": used,
                "free_bytes": total_free,
                "usage_percent": super::round1(super::pct(used as f64, total as f64)),
            }));
        }
        results
    }

    pub fn battery() -> Value {
        let mut status = SystemPowerStatus::default();
        let ok = unsafe { GetSystemPowerStatus(&mut status) };
        if ok == 0 {
            return Value::Null;
        }
        let flag = status.battery_flag;
        if flag == 128 || flag == 255 {
            return Value::Null;
        }
        let percent = if status.battery_life_percent == 255 {
            Value::Null
        } else {
            json!(status.battery_life_percent.min(100))
        };
        let plugged = status.ac_line_status == 1;
        let charging = plugged || (flag & 8) != 0;
        let remaining = if !plugged && !charging && status.battery_life_time != 0xFFFF_FFFF {
            json!(status.battery_life_time)
        } else {
            Value::Null
        };
        json!({
            "present": true,
            "percent": percent,
            "charging": charging,
            "plugged_in": plugged,
            "time_remaining_sec": remaining,
        })
    }

    pub fn temperature_c() -> Option<f64> {
        None
    }
}

// ---------------------------------------------------------------------------
// POSIX (Linux / Android) readers
// ---------------------------------------------------------------------------

#[cfg(not(target_os = "windows"))]
mod unix {
    use std::fs;
    use std::path::Path;

    use serde_json::{json, Value};

    use super::RawCounters;

    #[repr(C)]
    struct Statvfs {
        f_bsize: u64,
        f_frsize: u64,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: u64,
        f_flag: u64,
        f_namemax: u64,
        // Trailing kernel/bionic padding; never read.
        spare: [u64; 6],
    }

    extern "C" {
        fn statvfs(path: *const core::ffi::c_char, buf: *mut Statvfs) -> i32;
    }

    fn read_cpu() -> Option<(u64, u64)> {
        let text = fs::read_to_string("/proc/stat").ok()?;
        let first = text.lines().next()?;
        super::parse_cpu_line(first)
    }

    fn read_net() -> Option<(u64, u64)> {
        let text = fs::read_to_string("/proc/net/dev").ok()?;
        Some(super::parse_net_dev(&text))
    }

    pub fn read_raw() -> RawCounters {
        let mut raw = RawCounters::default();
        if let Some((idle, total)) = read_cpu() {
            raw.cpu_idle = idle;
            raw.cpu_total = total;
        }
        if let Some((rx, tx)) = read_net() {
            raw.net_rx = rx;
            raw.net_tx = tx;
        }
        raw
    }

    pub fn memory() -> Value {
        let Ok(text) = fs::read_to_string("/proc/meminfo") else {
            return super::empty_memory();
        };
        let (total, available) = super::parse_meminfo(&text);
        let used = total.saturating_sub(available);
        json!({
            "total_bytes": total,
            "used_bytes": used,
            "available_bytes": available,
            "usage_percent": super::round1(super::pct(used as f64, total as f64)),
        })
    }

    fn statvfs_for(mount: &str) -> Option<(u64, u64, u64)> {
        let mut c_path = mount.as_bytes().to_vec();
        c_path.push(0);
        let mut buf = Statvfs {
            f_bsize: 0,
            f_frsize: 0,
            f_blocks: 0,
            f_bfree: 0,
            f_bavail: 0,
            f_files: 0,
            f_ffree: 0,
            f_favail: 0,
            f_fsid: 0,
            f_flag: 0,
            f_namemax: 0,
            spare: [0; 6],
        };
        let rc = unsafe { statvfs(c_path.as_ptr() as *const core::ffi::c_char, &mut buf) };
        if rc != 0 {
            return None;
        }
        let block_size = if buf.f_frsize > 0 {
            buf.f_frsize
        } else {
            buf.f_bsize
        };
        let total = buf.f_blocks.saturating_mul(block_size);
        let free = buf.f_bavail.saturating_mul(block_size);
        let used = buf
            .f_blocks
            .saturating_sub(buf.f_bfree)
            .saturating_mul(block_size);
        Some((total, used, free))
    }

    pub fn disks() -> Vec<Value> {
        let mut mounts: Vec<(&str, &str)> = vec![("/", "Root")];
        if cfg!(target_os = "android") && Path::new("/storage/emulated/0").exists() {
            mounts.push(("/storage/emulated/0", "Internal storage"));
        }
        let mut results = Vec::new();
        let mut seen: Vec<(u64, u64)> = Vec::new();
        for (mount, label) in mounts {
            let Some((total, used, free)) = statvfs_for(mount) else {
                continue;
            };
            if total == 0 || seen.contains(&(total, free)) {
                continue;
            }
            seen.push((total, free));
            results.push(json!({
                "mount": mount,
                "label": label,
                "total_bytes": total,
                "used_bytes": used,
                "free_bytes": free,
                "usage_percent": super::round1(super::pct(used as f64, total as f64)),
            }));
        }
        results
    }

    pub fn battery() -> Value {
        let Ok(entries) = fs::read_dir("/sys/class/power_supply") else {
            return Value::Null;
        };
        let mut paths: Vec<_> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        paths.sort();
        for dir in paths {
            let kind = fs::read_to_string(dir.join("type"))
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if kind != "battery" {
                continue;
            }
            let percent_raw = fs::read_to_string(dir.join("capacity"))
                .ok()
                .and_then(|s| s.trim().parse::<u8>().ok());
            let percent = percent_raw
                .map(|p| json!(p.min(100)))
                .unwrap_or(Value::Null);
            let status = fs::read_to_string(dir.join("status"))
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let charging = status == "charging" || status == "full";
            let plugged = charging || status == "not charging";
            let mut remaining: Option<u32> = None;
            if status == "discharging" {
                for name in ["time_to_empty_now", "time_to_empty_avg"] {
                    if let Ok(raw) = fs::read_to_string(dir.join(name)) {
                        if let Ok(v) = raw.trim().parse::<u32>() {
                            if v > 0 {
                                remaining = Some(v);
                                break;
                            }
                        }
                    }
                }
            }
            let remaining_json = remaining.map(|v| json!(v)).unwrap_or(Value::Null);
            return json!({
                "present": true,
                "percent": percent,
                "charging": charging,
                "plugged_in": plugged,
                "time_remaining_sec": remaining_json,
            });
        }
        Value::Null
    }

    pub fn temperature_c() -> Option<f64> {
        let entries = fs::read_dir("/sys/class/thermal").ok()?;
        let mut best: Option<f64> = None;
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("thermal_zone") {
                continue;
            }
            let Ok(raw_text) = fs::read_to_string(entry.path().join("temp")) else {
                continue;
            };
            let Ok(raw) = raw_text.trim().parse::<i64>() else {
                continue;
            };
            let value = if raw > 1000 {
                raw as f64 / 1000.0
            } else {
                raw as f64
            };
            if value > 0.0 && value < 150.0 {
                if best.map(|b| value > b).unwrap_or(true) {
                    best = Some(value);
                }
            }
        }
        best.map(|v| (v * 10.0).round() / 10.0)
    }
}

fn empty_memory() -> Value {
    json!({
        "total_bytes": 0,
        "used_bytes": 0,
        "available_bytes": 0,
        "usage_percent": 0.0,
    })
}

#[cfg(target_os = "windows")]
fn read_raw() -> RawCounters {
    win::read_raw()
}

#[cfg(target_os = "windows")]
fn memory() -> Value {
    win::memory()
}

#[cfg(target_os = "windows")]
fn disks() -> Vec<Value> {
    win::disks()
}

#[cfg(target_os = "windows")]
fn battery() -> Value {
    win::battery()
}

#[cfg(target_os = "windows")]
fn temperature_c() -> Option<f64> {
    win::temperature_c()
}

#[cfg(not(target_os = "windows"))]
fn read_raw() -> RawCounters {
    unix::read_raw()
}

#[cfg(not(target_os = "windows"))]
fn memory() -> Value {
    unix::memory()
}

#[cfg(not(target_os = "windows"))]
fn disks() -> Vec<Value> {
    unix::disks()
}

#[cfg(not(target_os = "windows"))]
fn battery() -> Value {
    unix::battery()
}

#[cfg(not(target_os = "windows"))]
fn temperature_c() -> Option<f64> {
    unix::temperature_c()
}

fn sample_rates() -> (f64, u64, u64, RawCounters) {
    let t0 = Instant::now();
    let raw0 = read_raw();
    let prev = {
        let guard = SAMPLER.lock().unwrap_or_else(|e| e.into_inner());
        *guard
    };
    let base_and_cur: Option<(RawSample, RawSample)> = match prev {
        Some(p) => {
            let dt = t0.saturating_duration_since(p.at).as_secs_f64();
            if (MIN_DELTA_SEC..=MAX_DELTA_SEC).contains(&dt) {
                let cur = RawSample {
                    counters: raw0,
                    at: t0,
                };
                let mut guard = SAMPLER.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(cur);
                Some((p, cur))
            } else {
                None
            }
        }
        None => None,
    };
    let (base, cur) = base_and_cur.unwrap_or_else(|| {
        std::thread::sleep(Duration::from_millis(CPU_SAMPLE_MS));
        let t1 = Instant::now();
        let raw1 = read_raw();
        let cur = RawSample {
            counters: raw1,
            at: t1,
        };
        let mut guard = SAMPLER.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(cur);
        (
            RawSample {
                counters: raw0,
                at: t0,
            },
            cur,
        )
    });
    let dt = cur.at.saturating_duration_since(base.at).as_secs_f64();
    let (cpu_pct, rx_rate, tx_rate) = compute_rates(base.counters, cur.counters, dt);
    (cpu_pct, rx_rate, tx_rate, cur.counters)
}

fn platform_label() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        std::env::consts::OS
    }
}

fn collect_snapshot() -> Value {
    let started = Instant::now();
    let (cpu_percent, rx_rate, tx_rate, totals) = sample_rates();
    let logical_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let disk_list = disks();
    let sample_ms = started.elapsed().as_millis() as u64;
    json!({
        "platform": platform_label(),
        "supported": true,
        "message": "",
        "timestamp_ms": timestamp_ms,
        "sample_ms": sample_ms,
        "cpu": {
            "usage_percent": cpu_percent,
            "logical_cores": logical_cores,
        },
        "memory": memory(),
        "disks": disk_list,
        "network": {
            "rx_bytes_per_sec": rx_rate,
            "tx_bytes_per_sec": tx_rate,
            "total_rx_bytes": totals.net_rx,
            "total_tx_bytes": totals.net_tx,
            "available": true,
        },
        "battery": battery(),
        "temperature_c": temperature_c().map(|t| json!(t)).unwrap_or(Value::Null),
    })
}

/// `GET /api/performance/snapshot` — read-only live system metrics snapshot.
pub async fn performance_snapshot() -> Response {
    match tokio::task::spawn_blocking(collect_snapshot).await {
        Ok(value) => Json(value).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "Performance worker failed" })),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// Performance Phase 2 — Android/Linux deep tools (read-only, no root)
//
// Ports        : /proc/net/tcp + /proc/net/udp, inode→PID via /proc/*/fd/
// File locks   : /proc/*/fd/ symlink scan
// Startup apps : honest Android notice (needs PackageManager via JNI)
// ---------------------------------------------------------------------------

/// Listening TCP/UDP ports with address, PID, process name.
///
/// Reads `/proc/net/tcp` (state `0A` = LISTEN) and `/proc/net/udp`,
/// then resolves socket inodes to PIDs by scanning `/proc/*/fd/`
/// symlinks of the form `socket:[<inode>]`.
pub fn get_ports() -> Value {
    let mut inode_to_pid: std::collections::HashMap<u64, (u32, String)> =
        std::collections::HashMap::new();

    // Build inode → (pid, cmdline) map from /proc.
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let pid_str = entry.file_name().to_string_lossy().to_string();
            let Ok(pid): Result<u32, _> = pid_str.parse() else {
                continue;
            };
            let fd_dir = format!("/proc/{pid}/fd");
            if let Ok(fd_entries) = std::fs::read_dir(&fd_dir) {
                for fd_entry in fd_entries.flatten() {
                    if let Ok(target) = fd_entry.path().read_link() {
                        let target_s = target.to_string_lossy().to_string();
                        if let Some(inode_str) = target_s
                            .strip_prefix("socket:[")
                            .and_then(|s| s.strip_suffix(']'))
                        {
                            if let Ok(inode) = inode_str.parse::<u64>() {
                                // Read process name from cmdline.
                                let cmdline =
                                    std::fs::read_to_string(format!("/proc/{pid}/cmdline"))
                                        .unwrap_or_default();
                                let proc_name =
                                    cmdline.split('\0').next().unwrap_or("").trim().to_string();
                                let proc_name = if proc_name.is_empty() {
                                    format!("pid-{pid}")
                                } else {
                                    proc_name
                                };
                                inode_to_pid.insert(inode, (pid, proc_name));
                            }
                        }
                    }
                }
            }
        }
    }

    let mut ports: Vec<Value> = Vec::new();

    // TCP: state column is field 4 (0-indexed), 0x0A = LISTEN.
    if let Some(tcp_entries) = parse_proc_net_tcp_udp("/proc/net/tcp") {
        for entry in tcp_entries {
            if entry.state != 0x0A {
                continue;
            }
            let (pid, proc_name) = inode_to_pid
                .get(&entry.inode)
                .cloned()
                .unwrap_or((0, "unknown".to_string()));
            ports.push(json!({
                "protocol": "TCP",
                "local_address": entry.local_address,
                "local_port": entry.local_port,
                "pid": pid,
                "process_name": proc_name,
                "exe_path": "",
                "state": "LISTEN",
            }));
        }
    }

    // UDP: connectionless, all entries are bound/listening.
    if let Some(udp_entries) = parse_proc_net_tcp_udp("/proc/net/udp") {
        for entry in udp_entries {
            let (pid, proc_name) = inode_to_pid
                .get(&entry.inode)
                .cloned()
                .unwrap_or((0, "unknown".to_string()));
            ports.push(json!({
                "protocol": "UDP",
                "local_address": entry.local_address,
                "local_port": entry.local_port,
                "pid": pid,
                "process_name": proc_name,
                "exe_path": "",
                "state": "BOUND",
            }));
        }
    }

    ports.sort_by(|a, b| {
        a["protocol"]
            .as_str()
            .unwrap_or("")
            .cmp(&b["protocol"].as_str().unwrap_or(""))
            .then_with(|| {
                a["local_address"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(&b["local_address"].as_str().unwrap_or(""))
            })
            .then_with(|| {
                a["local_port"]
                    .as_u64()
                    .unwrap_or(0)
                    .cmp(&b["local_port"].as_u64().unwrap_or(0))
            })
    });

    json!({
        "platform": platform_label(),
        "supported": true,
        "message": "",
        "ports": ports,
        "total": ports.len(),
    })
}

/// Parses `/proc/net/tcp` or `/proc/net/udp` into entries.
///
/// Each line (after the header) has the format:
///   sl  local_address rem_address   st tx_queue rx_queue ... inode
struct NetEntry {
    local_address: String,
    local_port: u64,
    state: u32,
    inode: u64,
}

fn parse_proc_net_tcp_udp(path: &str) -> Option<Vec<NetEntry>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut entries = Vec::new();
    for line in text.lines().skip(1) {
        let mut cols = line.split_whitespace();
        let _slot = cols.next()?;
        let local_addr = cols.next()?;
        let _remote_addr = cols.next()?;
        let state_str = cols.next()?;
        let _tx_queue = cols.next()?;
        let _rx_queue = cols.next()?;
        // Skip columns until we reach inode. The inode is typically the 10th
        // field (index 9) for tcp and 9th (index 8) for udp, but we just scan
        // the remaining tokens for the first pure-u64 value after the state.
        let mut inode: Option<u64> = None;
        for tok in cols.by_ref() {
            if let Ok(val) = tok.parse::<u64>() {
                inode = Some(val);
                break;
            }
        }
        let state = u32::from_str_radix(state_str, 16).unwrap_or(0);
        // Split local_address "hexIP:hexPort".
        let (ip_hex, port_hex) = local_addr.rsplit_once(':')?;
        let port = u32::from_str_radix(port_hex, 16).unwrap_or(0) as u64;
        let ip = hex_ip_to_dotted(ip_hex);
        entries.push(NetEntry {
            local_address: ip,
            local_port: port,
            state,
            inode: inode.unwrap_or(0),
        });
    }
    if entries.is_empty() {
        None
    } else {
        Some(entries)
    }
}

/// Converts a hex IP string (e.g. "00000000" or "0100007F") to dotted decimal.
fn hex_ip_to_dotted(hex: &str) -> String {
    let v = u32::from_str_radix(hex, 16).unwrap_or(0);
    // /proc/net/tcp and /proc/net/udp encode IPv4 addresses in little-endian host order on ARM/x86.
    format!(
        "{}.{}.{}.{}",
        v & 0xFF,
        (v >> 8) & 0xFF,
        (v >> 16) & 0xFF,
        (v >> 24) & 0xFF
    )
}

/// Find processes holding `path` via `/proc/*/fd/` symlink scan.
pub fn get_file_locks(path: &str) -> Value {
    let canonical = match std::fs::canonicalize(path) {
        Ok(p) => p.to_string_lossy().to_string(),
        Err(_) => {
            return json!({
                "platform": platform_label(),
                "supported": true,
                "message": "File path does not exist.",
                "path": path,
                "locked": false,
                "locks": [],
            });
        }
    };

    let mut locks: Vec<Value> = Vec::new();

    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let pid_str = entry.file_name().to_string_lossy().to_string();
            let Ok(_pid): Result<u32, _> = pid_str.parse() else {
                continue;
            };
            let fd_dir = format!("/proc/{pid_str}/fd");
            if let Ok(fd_entries) = std::fs::read_dir(&fd_dir) {
                for fd_entry in fd_entries.flatten() {
                    if let Ok(target) = fd_entry.path().read_link() {
                        let target_s = target.to_string_lossy().to_string();
                        if target_s == canonical || target_s == path {
                            let cmdline =
                                std::fs::read_to_string(format!("/proc/{pid_str}/cmdline"))
                                    .unwrap_or_default();
                            let proc_name =
                                cmdline.split('\0').next().unwrap_or("").trim().to_string();
                            let proc_name = if proc_name.is_empty() {
                                format!("pid-{pid_str}")
                            } else {
                                proc_name
                            };
                            let pid: u64 = pid_str.parse().unwrap_or(0);
                            locks.push(json!({
                                "process_name": proc_name,
                                "pid": pid,
                                "app_name": "",
                                "exe_path": "",
                                "status": "Running",
                            }));
                        }
                    }
                }
            }
        }
    }

    locks.sort_by(|a, b| {
        a["process_name"]
            .as_str()
            .unwrap_or("")
            .cmp(&b["process_name"].as_str().unwrap_or(""))
            .then_with(|| {
                a["pid"]
                    .as_u64()
                    .unwrap_or(0)
                    .cmp(&b["pid"].as_u64().unwrap_or(0))
            })
    });

    json!({
        "platform": platform_label(),
        "supported": true,
        "message": "",
        "path": canonical,
        "locked": !locks.is_empty(),
        "locks": locks,
    })
}

/// Startup apps enumeration.
///
/// On Android this requires the PackageManager (query apps with
/// `BOOT_COMPLETED` receivers) which is only available via JNI/CoreBridge.
/// Pure Rust core-rs cannot access it, so we return an honest
/// `supported: false` payload.
pub fn get_startup_apps() -> Value {
    json!({
        "platform": platform_label(),
        "supported": false,
        "message": "Startup apps enumeration requires Android PackageManager via JNI/CoreBridge - not available in core-rs.",
        "items": [],
        "total": 0,
    })
}

/// `GET /api/performance/ports` — listening TCP/UDP ports.
pub async fn performance_ports() -> Response {
    match tokio::task::spawn_blocking(get_ports).await {
        Ok(value) => Json(value).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "Port enumeration failed" })),
        )
            .into_response(),
    }
}

/// `GET /api/performance/locks?path=` — processes holding a file.
pub async fn performance_locks(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let path = params.get("path").cloned().unwrap_or_default();
    if path.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "detail": "path parameter is required" })),
        )
            .into_response();
    }
    match tokio::task::spawn_blocking(move || get_file_locks(&path)).await {
        Ok(value) => Json(value).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "File lock lookup failed" })),
        )
            .into_response(),
    }
}

/// `GET /api/performance/startup` — startup apps.
pub async fn performance_startup() -> Response {
    match tokio::task::spawn_blocking(get_startup_apps).await {
        Ok(value) => Json(value).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "Startup enumeration failed" })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_line_parsing_handles_iowait_and_guest_columns() {
        let line = "cpu  100 20 30 400 50 6 7 8 9 10";
        let (idle, total) = parse_cpu_line(line).unwrap();
        assert_eq!(idle, 450);
        assert_eq!(total, 100 + 20 + 30 + 400 + 50 + 6 + 7 + 8);
        assert!(parse_cpu_line("intr 123").is_none());
        assert!(parse_cpu_line("cpu 1 2").is_none());
    }

    #[test]
    fn meminfo_parsing_prefers_memavailable_and_falls_back() {
        let with_available = "MemTotal:       1000 kB\nMemFree:  100 kB\nMemAvailable: 250 kB\nBuffers: 10 kB\nCached: 40 kB\n";
        assert_eq!(parse_meminfo(with_available), (1000 * 1024, 250 * 1024));
        let fallback = "MemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 10 kB\nCached: 40 kB\n";
        assert_eq!(parse_meminfo(fallback), (1000 * 1024, 150 * 1024));
    }

    #[test]
    fn net_dev_parsing_skips_loopback_and_sums_interfaces() {
        let text = "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0\n  eth0: 1200 3 0 0 0 0 0 0 800 2 0 0 0 0 0 0\n  wlan0: 300 1 0 0 0 0 0 0 200 1 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(text), (1500, 1000));
    }

    #[test]
    fn rate_delta_computes_cpu_and_network_rates() {
        let prev = RawCounters {
            cpu_idle: 100,
            cpu_total: 400,
            net_rx: 1000,
            net_tx: 500,
        };
        let cur = RawCounters {
            cpu_idle: 150,
            cpu_total: 500,
            net_rx: 2000,
            net_tx: 900,
        };
        let (cpu, rx, tx) = compute_rates(prev, cur, 2.0);
        assert_eq!(cpu, 50.0);
        assert_eq!(rx, 500);
        assert_eq!(tx, 200);
        let (zero_cpu, zero_rx, zero_tx) = compute_rates(prev, prev, 0.0);
        assert_eq!(zero_cpu, 0.0);
        assert_eq!(zero_rx, 0);
        assert_eq!(zero_tx, 0);
    }

    #[test]
    fn snapshot_returns_expected_fields() {
        let snap = collect_snapshot();
        assert_eq!(snap["supported"], json!(true));
        assert_eq!(snap["platform"], json!(platform_label()));
        assert!(snap["cpu"]["logical_cores"].as_u64().unwrap_or(0) >= 1);
        assert!(snap["cpu"]["usage_percent"].is_number());
        assert!(snap["memory"]["total_bytes"].is_u64());
        assert!(snap["disks"].is_array());
        assert!(snap["network"]["rx_bytes_per_sec"].is_u64());
        assert!(snap["network"]["available"].as_bool().unwrap_or(false));
        assert!(snap.get("battery").is_some());
        assert!(snap.get("temperature_c").is_some());
    }

    #[test]
    fn hex_ip_to_dotted_converts_hex_to_dotted_decimal() {
        assert_eq!(hex_ip_to_dotted("00000000"), "0.0.0.0");
        assert_eq!(hex_ip_to_dotted("0100007F"), "127.0.0.1");
        assert_eq!(hex_ip_to_dotted("0A00000A"), "10.0.0.10");
        assert_eq!(hex_ip_to_dotted("0A0A10AC"), "172.16.10.10");
    }

    #[test]
    fn startup_apps_returns_unsupported_on_non_android() {
        let result = get_startup_apps();
        assert_eq!(result["platform"], json!(platform_label()));
        assert_eq!(result["supported"], json!(false));
        assert!(result["message"]
            .as_str()
            .unwrap_or("")
            .contains("PackageManager"));
        assert_eq!(result["items"], json!([]));
        assert_eq!(result["total"], json!(0));
    }

    #[test]
    fn get_file_locks_returns_not_existing_for_missing_path() {
        let result = get_file_locks("/proc/nonexistent_file_xyz");
        assert_eq!(result["platform"], json!(platform_label()));
        assert_eq!(result["supported"], json!(true));
        assert_eq!(result["locked"], json!(false));
        assert_eq!(result["locks"], json!([]));
        assert!(result["message"]
            .as_str()
            .unwrap_or("")
            .contains("does not exist"));
    }
}
