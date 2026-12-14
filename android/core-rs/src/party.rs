//! Movie Party state machine, Zero-Auth Normal LAN Cast, token/OTP verification, and SSE sync.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU16, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{ConnectInfo, Extension, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderName, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Deserialize;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use crate::config::{safe_filename, safe_resolve};
use crate::qr_svg::render_qr_svg;
use crate::system::{unix_iso_now, AppState};

/// 5-minute join window validity for Movie Party QR tickets and 6-digit OTPs.
pub const PARTY_JOIN_TTL_SEC: i64 = 300;
/// Cookie name storing guest viewer session token (matches desktop `PARTY_COOKIE_NAME`).
pub const PARTY_COOKIE_NAME: &str = "fastmojo_party_token";

/// Error tuple returned by `PartyRegistry` operations.
pub type PartyError = (StatusCode, &'static str);
/// Result returned by `PartyRegistry::join`: `(join_response_json, optional_sse_update)`.
pub type PartyJoinOutput = (Value, Option<(String, Value)>);

const URI_COMPONENT_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

const PARTY_ID_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Percent-encodes a single URI segment or query value using RFC 3986 unreserved characters.
pub fn encode_uri_component(raw: &str) -> String {
    utf8_percent_encode(raw, URI_COMPONENT_SET).to_string()
}

/// Extracts a named cookie value from `Cookie` request headers.
pub fn extract_cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    for raw_hdr in headers.get_all(header::COOKIE) {
        let Ok(s) = raw_hdr.to_str() else {
            continue;
        };
        for pair in s.split(';') {
            let trimmed = pair.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == name {
                    let val = v.trim().trim_matches('"');
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

fn extract_header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Extracts Movie Party viewer token from cookie `fastmojo_party_token` or `X-Party-Token` header.
pub fn extract_viewer_token(headers: &HeaderMap) -> Option<String> {
    extract_cookie_value(headers, PARTY_COOKIE_NAME)
        .or_else(|| extract_header_str(headers, "x-party-token"))
}

/// Extracts viewer token from cookie, `X-Party-Token` header, or optional `ptk` query parameter.
pub fn extract_viewer_token_with_query(headers: &HeaderMap, ptk: Option<&str>) -> Option<String> {
    extract_viewer_token(headers).or_else(|| {
        ptk.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

fn extract_host_secret(headers: &HeaderMap, query_secret: Option<&str>) -> Option<String> {
    query_secret
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| extract_header_str(headers, "x-host-secret"))
}

fn api_error(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

fn const_time_eq(a: &str, b: &str) -> bool {
    !a.is_empty() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

fn random_fill(buf: &mut [u8]) -> Result<(), StatusCode> {
    getrandom::getrandom(buf).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn encode_urlsafe_b64_no_pad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(triple >> 18) & 0x3F] as char);
        out.push(TABLE[(triple >> 12) & 0x3F] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(triple >> 6) & 0x3F] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[triple & 0x3F] as char);
        }
    }
    out
}

fn token_urlsafe(num_bytes: usize) -> Result<String, StatusCode> {
    let mut buf = vec![0u8; num_bytes];
    random_fill(&mut buf)?;
    Ok(encode_urlsafe_b64_no_pad(&buf))
}

fn gen_otp() -> Result<String, StatusCode> {
    const LIMIT: u32 = 1_000_000;
    let zone = u32::MAX - (u32::MAX % LIMIT);
    let mut raw = [0u8; 4];
    loop {
        random_fill(&mut raw)?;
        let n = u32::from_le_bytes(raw);
        if n < zone {
            return Ok(format!("{:06}", n % LIMIT));
        }
    }
}

fn gen_party_id(existing: &HashMap<String, PartySession>) -> Result<String, StatusCode> {
    let mut raw = [0u8; 6];
    for _ in 0..16 {
        random_fill(&mut raw)?;
        let code: String = raw
            .iter()
            .map(|&b| PARTY_ID_ALPHABET[(b & 31) as usize] as char)
            .collect();
        if !existing.contains_key(&code) {
            return Ok(code);
        }
    }
    let mut fallback = [0u8; 3];
    random_fill(&mut fallback)?;
    Ok(format!("{:02X}{:02X}{:02X}", fallback[0], fallback[1], fallback[2]))
}

/// Best-effort local Wi-Fi / LAN IPv4 lookup without transmitting network traffic.
pub fn detect_lan_ip(cached_ip: &str) -> String {
    let trimmed = cached_ip.trim();
    if !trimmed.is_empty() && trimmed != "127.0.0.1" && !trimmed.starts_with("169.254.") {
        return trimmed.to_string();
    }
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("192.168.1.1:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                if let IpAddr::V4(v4) = addr.ip() {
                    if !v4.is_loopback() && !v4.is_link_local() {
                        return v4.to_string();
                    }
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

/// Resolves reachable `http://<lan_ip>:<port>` origin for Cast / Movie Party QR links.
pub fn resolve_lan_base_url(
    host_header: &str,
    cached_ip: &str,
    default_port: u16,
) -> (String, String) {
    let lan_ip = detect_lan_ip(cached_ip);
    let mut port = default_port;
    let raw = host_header.trim();

    if !raw.is_empty() {
        let host_part = if raw.starts_with('[') {
            if let Some(end_bracket) = raw.find(']') {
                let host = &raw[..=end_bracket];
                let rest = &raw[end_bracket + 1..];
                if let Some(port_str) = rest.strip_prefix(':') {
                    if let Ok(p) = port_str.parse::<u16>() {
                        port = p;
                    }
                }
                host
            } else {
                raw
            }
        } else if let Some((left, right)) = raw.rsplit_once(':') {
            if let Ok(p) = right.parse::<u16>() {
                port = p;
                left
            } else {
                raw
            }
        } else {
            raw
        };

        let is_local_alias = matches!(
            host_part,
            "" | "127.0.0.1" | "localhost" | "0.0.0.0" | "::1" | "[::1]"
        );
        if !is_local_alias {
            let base = if port == 80 {
                format!("http://{host_part}")
            } else {
                format!("http://{host_part}:{port}")
            };
            return (base, lan_ip);
        }
    }

    let base = if port == 80 {
        format!("http://{lan_ip}")
    } else {
        format!("http://{lan_ip}:{port}")
    };
    (base, lan_ip)
}

#[derive(Debug, Clone)]
pub struct PartySession {
    pub party_id: String,
    pub filename: String,
    pub auth_mode: String,
    pub otp: String,
    pub qr_token: String,
    pub host_secret: String,
    pub created_at: f64,
    pub expires_at: f64,
    pub is_playing: bool,
    pub position_sec: f64,
    pub updated_at: f64,
    pub playback_rate: f64,
    pub duration_sec: f64,
    pub audio_track: usize,
    pub projector_mode: bool,
    pub stopped: bool,
    pub viewer_tokens: HashSet<String>,
    pub guests: HashMap<String, f64>,
}

impl PartySession {
    /// Computes live host playback position at timestamp `now`.
    pub fn current_position(&self, now: f64) -> f64 {
        if self.stopped {
            return self.position_sec.max(0.0);
        }
        let mut pos = self.position_sec;
        if self.is_playing && now > self.updated_at {
            pos += (now - self.updated_at) * self.playback_rate.max(0.25);
        }
        if self.duration_sec > 0.0 {
            pos = pos.min(self.duration_sec);
        }
        ((pos * 1000.0).round() / 1000.0).max(0.0)
    }

    /// Prunes guests inactive for more than 45s and returns active viewer count.
    pub fn prune_stale_guests(&mut self, now: f64) -> usize {
        self.guests.retain(|_, &mut seen| now - seen <= 45.0);
        self.guests.len()
    }

    /// Builds desktop-parity `PartySyncState` JSON payload.
    pub fn to_sync_payload(&mut self, now: f64) -> Value {
        let pos = self.current_position(now);
        let viewer_count = self.prune_stale_guests(now);
        let rem_join = (self.expires_at - now).round().max(0.0) as i64;
        json!({
            "party_id": self.party_id,
            "filename": self.filename,
            "auth_mode": self.auth_mode,
            "is_playing": self.is_playing && !self.stopped,
            "position_sec": pos,
            "playback_rate": self.playback_rate,
            "duration_sec": self.duration_sec,
            "audio_track": self.audio_track,
            "projector_mode": self.projector_mode,
            "stopped": self.stopped,
            "expires_in_sec": rem_join,
            "viewer_count": viewer_count,
            "server_ts": now,
        })
    }

    fn stream_url(&self) -> String {
        let mut url = format!(
            "/uploads/{}?party={}",
            encode_uri_component(&self.filename),
            self.party_id
        );
        if self.audio_track > 0 {
            url.push_str(&format!("&a={}", self.audio_track));
        }
        url
    }
}

#[derive(Default)]
struct PartyStore {
    parties: HashMap<String, PartySession>,
    normal_streams: HashMap<String, f64>,
}

/// Thread-safe registry for active Normal LAN streams and Movie Party sessions.
pub struct PartyRegistry {
    store: Mutex<PartyStore>,
    base_unix: f64,
    base_instant: Instant,
    clock_offset_ms: AtomicI64,
    default_port: AtomicU16,
}

impl Default for PartyRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PartyRegistry {
    /// Creates an empty `PartyRegistry` anchored to monotonic + wall clock time.
    pub fn new() -> Self {
        let base_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        Self {
            store: Mutex::new(PartyStore::default()),
            base_unix,
            base_instant: Instant::now(),
            clock_offset_ms: AtomicI64::new(0),
            default_port: AtomicU16::new(8765),
        }
    }

    /// Sets the active server listen port used when `Host` header omits a port.
    pub fn set_default_port(&self, port: u16) {
        if port > 0 {
            self.default_port.store(port, Ordering::Relaxed);
        }
    }

    /// Returns active default port for QR URL generation.
    pub fn default_port(&self) -> u16 {
        self.default_port.load(Ordering::Relaxed)
    }

    /// Returns monotonic wall-clock timestamp in Unix seconds.
    pub fn now(&self) -> f64 {
        let offset = self.clock_offset_ms.load(Ordering::Relaxed) as f64 / 1000.0;
        self.base_unix + self.base_instant.elapsed().as_secs_f64() + offset
    }

    /// Advances the internal party clock by `secs` (used by unit/integration tests for 300s expiry).
    pub fn advance_clock_secs(&self, secs: f64) {
        let delta_ms = (secs * 1000.0).round() as i64;
        self.clock_offset_ms.fetch_add(delta_ms, Ordering::Relaxed);
    }

    /// Enables zero-auth Normal LAN Cast for `clean_name`.
    pub fn enable_normal(&self, clean_name: &str) -> Result<(), StatusCode> {
        let now = self.now();
        let mut guard = self
            .store
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        guard.normal_streams.insert(clean_name.to_string(), now);
        Ok(())
    }

    /// Disables zero-auth Normal LAN Cast for `clean_name`.
    pub fn disable_normal(&self, clean_name: &str) -> Result<(), StatusCode> {
        let mut guard = self
            .store
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        guard.normal_streams.remove(clean_name);
        Ok(())
    }

    /// Returns whether zero-auth Normal LAN Cast is currently active for `clean_name`.
    pub fn is_normal_enabled(&self, clean_name: &str) -> bool {
        self.store
            .lock()
            .map(|g| g.normal_streams.contains_key(clean_name))
            .unwrap_or(false)
    }

    /// Returns `true` if any active (non-stopped) Movie Party has `projector_mode == true`.
    pub fn any_active_projector(&self) -> bool {
        self.store
            .lock()
            .map(|g| {
                g.parties
                    .values()
                    .any(|p| !p.stopped && p.projector_mode)
            })
            .unwrap_or(false)
    }

    /// Clears `projector_mode` flags across all stored Movie Parties.
    pub fn clear_projector_modes(&self) {
        if let Ok(mut guard) = self.store.lock() {
            for session in guard.parties.values_mut() {
                session.projector_mode = false;
            }
        }
    }

    /// Verifies remote LAN authorization for `/uploads/{filename}` when LAN lock is active.
    pub fn is_file_authorized_for_remote(
        &self,
        filename: &str,
        viewer_token: Option<&str>,
        party_id: Option<&str>,
    ) -> bool {
        let Ok(clean_name) = safe_filename(filename) else {
            return false;
        };
        let Ok(guard) = self.store.lock() else {
            return false;
        };
        if guard.normal_streams.contains_key(&clean_name) {
            return true;
        }
        let Some(vtok) = viewer_token.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        if let Some(pid) = party_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(session) = guard.parties.get(&pid.to_ascii_uppercase()) {
                if !session.stopped
                    && session.filename == clean_name
                    && session.viewer_tokens.contains(vtok)
                {
                    return true;
                }
            }
        }
        guard.parties.values().any(|session| {
            !session.stopped
                && session.filename == clean_name
                && session.viewer_tokens.contains(vtok)
        })
    }

    /// Creates and stores a new Movie Party session.
    pub fn create_session(
        &self,
        clean_name: &str,
        req: &PartyCreateRequest,
    ) -> Result<PartySession, StatusCode> {
        let mode = if req.auth_mode.trim().eq_ignore_ascii_case("otp") {
            "otp".to_string()
        } else {
            "qr".to_string()
        };
        let now = self.now();
        let otp = gen_otp()?;
        let qr_token = token_urlsafe(16)?;
        let host_secret = token_urlsafe(20)?;

        let mut guard = self
            .store
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let party_id = gen_party_id(&guard.parties)?;
        let session = PartySession {
            party_id: party_id.clone(),
            filename: clean_name.to_string(),
            auth_mode: mode,
            otp,
            qr_token,
            host_secret,
            created_at: now,
            expires_at: now + PARTY_JOIN_TTL_SEC as f64,
            is_playing: req.is_playing,
            position_sec: if req.position_sec.is_finite() {
                req.position_sec.max(0.0)
            } else {
                0.0
            },
            updated_at: now,
            playback_rate: 1.0,
            duration_sec: if req.duration_sec.is_finite() {
                req.duration_sec.max(0.0)
            } else {
                0.0
            },
            audio_track: req.audio_track,
            projector_mode: req.projector_mode,
            stopped: false,
            viewer_tokens: HashSet::new(),
            guests: HashMap::new(),
        };
        guard.parties.insert(party_id, session.clone());
        Ok(session)
    }

    /// Returns safe public party metadata (never exposes `otp`, `qr_token`, or `host_secret`).
    pub fn get_public_info(
        &self,
        party_id: &str,
        viewer_token: Option<&str>,
    ) -> Result<Value, PartyError> {
        let pid = party_id.trim().to_ascii_uppercase();
        let now = self.now();
        let mut guard = self
            .store
            .lock()
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Party lock poisoned"))?;
        let session = guard
            .parties
            .get_mut(&pid)
            .ok_or((StatusCode::NOT_FOUND, "Movie Party not found"))?;

        let rem = (session.expires_at - now).round().max(0.0) as i64;
        let authorized = viewer_token
            .map(|t| session.viewer_tokens.contains(t))
            .unwrap_or(false)
            && !session.stopped;
        let join_open = !session.stopped && now <= session.expires_at;
        let sync = if authorized {
            Some(session.to_sync_payload(now))
        } else {
            None
        };

        Ok(json!({
            "party_id": session.party_id,
            "filename": session.filename,
            "auth_mode": session.auth_mode,
            "stopped": session.stopped,
            "join_open": join_open,
            "expires_in_sec": rem,
            "authorized": authorized,
            "stream_url": session.stream_url(),
            "sync": sync,
        }))
    }

    /// Validates OTP/QR ticket within 300s (or reconnects an existing joined guest) and returns `(join_json, Option<(party_id, sync_payload)>)`.
    pub fn join(
        &self,
        party_id: &str,
        otp: &str,
        qr_token: &str,
        existing_viewer_token: Option<&str>,
    ) -> Result<PartyJoinOutput, PartyError> {
        let pid = party_id.trim().to_ascii_uppercase();
        let now = self.now();
        let new_vtok = token_urlsafe(20)
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Random generator failed"))?;

        let mut guard = self
            .store
            .lock()
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Party lock poisoned"))?;
        let session = guard
            .parties
            .get_mut(&pid)
            .ok_or((StatusCode::NOT_FOUND, "Movie Party not found"))?;

        if session.stopped {
            return Err((StatusCode::GONE, "This Movie Party was ended by the host."));
        }

        if let Some(existing) = existing_viewer_token {
            if session.viewer_tokens.contains(existing) {
                session.guests.insert(existing.to_string(), now);
                let sync = session.to_sync_payload(now);
                return Ok((
                    json!({
                        "success": true,
                        "viewer_token": existing,
                        "party_id": session.party_id,
                        "filename": session.filename,
                        "stream_url": session.stream_url(),
                        "sync": sync,
                    }),
                    None,
                ));
            }
        }

        if now > session.expires_at {
            return Err((StatusCode::GONE, "This 5-minute join code has expired."));
        }

        let clean_otp: String = otp.chars().filter(|c| c.is_ascii_digit()).collect();
        let clean_tk = qr_token.trim();
        let otp_ok = const_time_eq(&clean_otp, &session.otp);
        let qr_ok = const_time_eq(clean_tk, &session.qr_token);
        if !(otp_ok || qr_ok) {
            return Err((StatusCode::UNAUTHORIZED, "Invalid 6-digit OTP or QR join ticket."));
        }

        session.viewer_tokens.insert(new_vtok.clone());
        session.guests.insert(new_vtok.clone(), now);
        let sync = session.to_sync_payload(now);
        let party_id_out = session.party_id.clone();

        Ok((
            json!({
                "success": true,
                "viewer_token": new_vtok,
                "party_id": party_id_out,
                "filename": session.filename,
                "stream_url": session.stream_url(),
                "sync": sync,
            }),
            Some((party_id_out, sync)),
        ))
    }

    /// Returns authoritative `PartySyncState` for an authorized host or guest.
    pub fn get_state(
        &self,
        party_id: &str,
        viewer_token: Option<&str>,
        host_secret: Option<&str>,
    ) -> Result<Value, PartyError> {
        let pid = party_id.trim().to_ascii_uppercase();
        let now = self.now();
        let mut guard = self
            .store
            .lock()
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Party lock poisoned"))?;
        let session = guard
            .parties
            .get_mut(&pid)
            .ok_or((StatusCode::NOT_FOUND, "Movie Party not found"))?;

        let is_host = host_secret
            .map(|sec| const_time_eq(sec, &session.host_secret))
            .unwrap_or(false);
        let is_guest = viewer_token
            .map(|tok| session.viewer_tokens.contains(tok))
            .unwrap_or(false);

        if !(is_host || is_guest) {
            return Err((StatusCode::UNAUTHORIZED, "Join Movie Party first"));
        }
        if is_guest {
            if let Some(tok) = viewer_token {
                session.guests.insert(tok.to_string(), now);
            }
        }
        Ok(session.to_sync_payload(now))
    }

    /// Applies host-only playback/projector/stop transition and returns `(party_id, sync_payload)`.
    pub fn control(
        &self,
        party_id: &str,
        req: &PartyControlRequest,
    ) -> Result<(String, Value), PartyError> {
        let pid = party_id.trim().to_ascii_uppercase();
        let now = self.now();
        let mut guard = self
            .store
            .lock()
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Party lock poisoned"))?;
        let session = guard
            .parties
            .get_mut(&pid)
            .ok_or((StatusCode::NOT_FOUND, "Movie Party not found"))?;

        if !const_time_eq(&req.host_secret, &session.host_secret) {
            return Err((
                StatusCode::FORBIDDEN,
                "Only the Movie Party host can control playback.",
            ));
        }
        if session.stopped {
            return Err((StatusCode::GONE, "Movie Party already ended."));
        }

        // Advance server clock up to `now` before applying transition.
        session.position_sec = session.current_position(now);
        session.updated_at = now;

        if let Some(dur) = req.duration_sec {
            if dur.is_finite() && dur > 0.0 {
                session.duration_sec = dur;
            }
        }
        if let Some(pos) = req.position_sec {
            if pos.is_finite() {
                session.position_sec = pos.max(0.0);
            }
        }
        if let Some(rate) = req.playback_rate {
            if rate.is_finite() && rate > 0.0 {
                session.playback_rate = rate;
            }
        }
        if let Some(track) = req.audio_track {
            session.audio_track = track;
        }
        if let Some(ref mode) = req.auth_mode {
            let clean_mode = mode.trim().to_ascii_lowercase();
            if clean_mode == "qr" || clean_mode == "otp" {
                session.auth_mode = clean_mode;
            }
        }

        let act = req.action.trim().to_ascii_lowercase();
        let act = if act.is_empty() {
            "sync".to_string()
        } else {
            act
        };

        match act.as_str() {
            "play" => session.is_playing = true,
            "pause" => session.is_playing = false,
            "projector" => {
                if let Some(pm) = req.projector_mode {
                    session.projector_mode = pm;
                }
            }
            "stop" => {
                session.stopped = true;
                session.is_playing = false;
                session.projector_mode = false;
            }
            _ => {}
        }
        if act != "stop" && act != "projector" {
            if let Some(pm) = req.projector_mode {
                session.projector_mode = pm;
            }
        }

        let mut payload = session.to_sync_payload(now);
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("action".to_string(), Value::String(act));
        }
        Ok((session.party_id.clone(), payload))
    }
}

#[derive(Debug, Deserialize)]
pub struct NormalStreamRequest {
    pub filename: String,
}

#[derive(Debug, Deserialize)]
pub struct PartyCreateRequest {
    pub filename: String,
    #[serde(default = "default_auth_mode")]
    pub auth_mode: String,
    #[serde(default)]
    pub position_sec: f64,
    #[serde(default = "default_true")]
    pub is_playing: bool,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub audio_track: usize,
    #[serde(default)]
    pub projector_mode: bool,
}

fn default_auth_mode() -> String {
    "qr".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct PartyJoinRequest {
    #[serde(default)]
    pub otp: String,
    #[serde(default)]
    pub qr_token: String,
}

#[derive(Debug, Deserialize)]
pub struct PartyControlRequest {
    #[serde(default)]
    pub host_secret: String,
    #[serde(default = "default_action_sync")]
    pub action: String,
    pub position_sec: Option<f64>,
    pub playback_rate: Option<f64>,
    pub audio_track: Option<usize>,
    pub duration_sec: Option<f64>,
    pub projector_mode: Option<bool>,
    pub auth_mode: Option<String>,
}

fn default_action_sync() -> String {
    "sync".to_string()
}

#[derive(Debug, Deserialize)]
pub struct PartyAuthQuery {
    #[serde(default)]
    pub host_secret: Option<String>,
}

fn verify_upload_exists(state: &AppState, filename: &str) -> Result<(String, PathBuf), Response> {
    let clean_name = safe_filename(filename).map_err(|s| api_error(s, "Invalid filename"))?;
    let uploads_dir = state
        .inner
        .dirs
        .read()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"))?
        .uploads
        .clone();
    let path = safe_resolve(&uploads_dir, &clean_name)
        .map_err(|s| api_error(s, "Invalid media path"))?;
    if !path.is_file() {
        return Err(api_error(StatusCode::NOT_FOUND, "Media file not found"));
    }
    Ok((clean_name, path))
}

fn lan_origin_for_request(state: &AppState, headers: &HeaderMap) -> (String, String) {
    let host_header = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let cached_ip = state
        .inner
        .local_ip
        .read()
        .map(|s| s.clone())
        .unwrap_or_default();
    let default_port = state.inner.parties.default_port();
    resolve_lan_base_url(host_header, &cached_ip, default_port)
}

/// Enables Zero-Auth Normal LAN streaming (`POST /api/stream/normal/enable`).
pub async fn enable_normal_stream(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<NormalStreamRequest>,
) -> Response {
    let (clean_name, _) = match verify_upload_exists(&state, &req.filename) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Err(s) = state.inner.parties.enable_normal(&clean_name) {
        return api_error(s, "Failed to enable stream");
    }

    let (base_url, lan_ip) = lan_origin_for_request(&state, &headers);
    let encoded = encode_uri_component(&clean_name);
    let watch_url = format!("{base_url}/watch/{encoded}");
    let stream_url = format!("{base_url}/uploads/{encoded}");
    let qr_svg = match render_qr_svg(&watch_url, 200) {
        Ok(svg) => svg,
        Err(msg) => return api_error(StatusCode::BAD_REQUEST, &msg),
    };

    Json(json!({
        "success": true,
        "filename": clean_name,
        "lan_ip": lan_ip,
        "watch_url": watch_url,
        "stream_url": stream_url,
        "qr_svg": qr_svg,
    }))
    .into_response()
}

/// Disables Zero-Auth Normal LAN streaming (`POST /api/stream/normal/disable`).
pub async fn disable_normal_stream(
    State(state): State<AppState>,
    Json(req): Json<NormalStreamRequest>,
) -> Response {
    let clean_name = match safe_filename(&req.filename) {
        Ok(name) => name,
        Err(s) => return api_error(s, "Invalid filename"),
    };
    if let Err(s) = state.inner.parties.disable_normal(&clean_name) {
        return api_error(s, "Failed to disable stream");
    }
    Json(json!({
        "success": true,
        "filename": clean_name,
    }))
    .into_response()
}

/// Returns standalone auth-free player metadata (`GET /api/watch/{filename}`).
pub async fn watch_stream_meta(
    State(state): State<AppState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Path(filename): Path<String>,
) -> Response {
    let clean_name = match safe_filename(&filename) {
        Ok(name) => name,
        Err(s) => return api_error(s, "Invalid filename"),
    };
    let is_loopback =
        matches!(connect_info, Some(Extension(ConnectInfo(addr))) if addr.ip().is_loopback());
    // Authorize before verifying disk presence so unshared probes cannot leak file existence.
    if !state.is_lan_full_access() && !is_loopback && !state.inner.parties.is_normal_enabled(&clean_name) {
        return api_error(
            StatusCode::FORBIDDEN,
            "Normal LAN stream has been stopped by host",
        );
    }
    let (clean_name, _) = match verify_upload_exists(&state, &clean_name) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let (base_url, lan_ip) = lan_origin_for_request(&state, &headers);
    let encoded = encode_uri_component(&clean_name);
    Json(json!({
        "filename": clean_name,
        "stream_url": format!("/uploads/{encoded}"),
        "watch_url": format!("{base_url}/watch/{encoded}"),
        "lan_ip": lan_ip,
        "auth_required": false,
    }))
    .into_response()
}

/// Creates a Movie Party (`POST /api/party/create`) and activates keep-awake if `projector_mode` is set.
pub async fn create_party(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<PartyCreateRequest>,
) -> Response {
    let (clean_name, _) = match verify_upload_exists(&state, &req.filename) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let session = match state.inner.parties.create_session(&clean_name, &req) {
        Ok(s) => s,
        Err(status) => return api_error(status, "Failed to create Movie Party"),
    };

    state.sync_projector_keep_awake();

    let (base_url, lan_ip) = lan_origin_for_request(&state, &headers);
    let otp_url = format!("{base_url}/party/{}", session.party_id);
    let qr_url = format!("{otp_url}?tk={}", encode_uri_component(&session.qr_token));
    let qr_svg = match render_qr_svg(&qr_url, 220) {
        Ok(svg) => svg,
        Err(msg) => return api_error(StatusCode::BAD_REQUEST, &msg),
    };
    let join_url = if session.auth_mode == "qr" {
        qr_url.clone()
    } else {
        otp_url.clone()
    };

    Json(json!({
        "success": true,
        "party_id": session.party_id,
        "filename": session.filename,
        "auth_mode": session.auth_mode,
        "otp": session.otp,
        "qr_token": session.qr_token,
        "host_secret": session.host_secret,
        "join_url": join_url,
        "qr_url": qr_url,
        "otp_url": otp_url,
        "qr_svg": qr_svg,
        "expires_at": session.expires_at,
        "expires_in_sec": PARTY_JOIN_TTL_SEC,
        "lan_ip": lan_ip,
        "projector_mode": session.projector_mode,
    }))
    .into_response()
}

/// Returns public Movie Party metadata (`GET /api/party/{party_id}/info`) without leaking secrets.
pub async fn party_info(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(party_id): Path<String>,
) -> Response {
    let vtok = extract_viewer_token(&headers);
    match state.inner.parties.get_public_info(&party_id, vtok.as_deref()) {
        Ok(payload) => Json(payload).into_response(),
        Err((status, msg)) => api_error(status, msg),
    }
}

/// Validates guest OTP or QR ticket (`POST /api/party/{party_id}/join`) and sets viewer cookie.
pub async fn party_join(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(party_id): Path<String>,
    Json(req): Json<PartyJoinRequest>,
) -> Response {
    let existing = extract_viewer_token(&headers);
    let (res_json, sse_update) = match state.inner.parties.join(
        &party_id,
        &req.otp,
        &req.qr_token,
        existing.as_deref(),
    ) {
        Ok(v) => v,
        Err((status, msg)) => return api_error(status, msg),
    };

    if let Some((pid, sync_payload)) = sse_update {
        state.emit_event(&format!("party.{pid}"), sync_payload);
    }

    let vtok = res_json["viewer_token"].as_str().unwrap_or_default();
    let cookie_val = format!("{PARTY_COOKIE_NAME}={vtok}; HttpOnly; SameSite=Lax; Path=/");
    let mut resp = Json(res_json).into_response();
    if let Ok(hdr) = header::HeaderValue::from_str(&cookie_val) {
        resp.headers_mut().insert(header::SET_COOKIE, hdr);
    }
    resp
}

/// Returns live Movie Party sync state (`GET /api/party/{party_id}/state`).
pub async fn party_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(party_id): Path<String>,
    Query(query): Query<PartyAuthQuery>,
) -> Response {
    let vtok = extract_viewer_token(&headers);
    let hsec = extract_host_secret(&headers, query.host_secret.as_deref());
    match state
        .inner
        .parties
        .get_state(&party_id, vtok.as_deref(), hsec.as_deref())
    {
        Ok(payload) => Json(payload).into_response(),
        Err((status, msg)) => api_error(status, msg),
    }
}

/// Applies host-only playback/seek/projector/stop control (`POST /api/party/{party_id}/control`).
pub async fn party_control(
    State(state): State<AppState>,
    Path(party_id): Path<String>,
    Json(req): Json<PartyControlRequest>,
) -> Response {
    let (pid, payload) = match state.inner.parties.control(&party_id, &req) {
        Ok(v) => v,
        Err((status, msg)) => return api_error(status, msg),
    };

    state.sync_projector_keep_awake();
    state.emit_event(&format!("party.{pid}"), payload.clone());

    let mut out = payload;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("success".to_string(), Value::Bool(true));
    }
    Json(out).into_response()
}

/// Streams party-scoped SSE sync events (`GET /api/party/{party_id}/events`).
pub async fn party_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(party_id): Path<String>,
    Query(query): Query<PartyAuthQuery>,
) -> Response {
    let vtok = extract_viewer_token(&headers);
    let hsec = extract_host_secret(&headers, query.host_secret.as_deref());

    // Subscribe prior to reading snapshot so concurrent host controls cannot be missed.
    let rx = state.inner.events_tx.subscribe();
    let snapshot = match state
        .inner
        .parties
        .get_state(&party_id, vtok.as_deref(), hsec.as_deref())
    {
        Ok(s) => s,
        Err((status, msg)) => return api_error(status, msg),
    };

    let pid = snapshot["party_id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let expected_type = format!("party.{pid}");
    let hello = json!({
        "type": expected_type,
        "ts": unix_iso_now(),
        "data": snapshot,
    })
    .to_string();

    let initial = tokio_stream::once(Ok::<Event, Infallible>(
        Event::default().event("connected").data(hello),
    ));
    let updates = BroadcastStream::new(rx).filter_map(move |msg| match msg {
        Ok(text) => {
            let matches_party = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| {
                    v.get("type")
                        .and_then(|t| t.as_str())
                        .map(|t| t == expected_type)
                })
                .unwrap_or(false);
            if matches_party {
                Some(Ok::<Event, Infallible>(
                    Event::default().event("update").data(text),
                ))
            } else {
                None
            }
        }
        Err(_) => None,
    });

    let sse = Sse::new(initial.chain(updates)).keep_alive(KeepAlive::default());
    (
        [
            (header::CACHE_CONTROL, "no-cache"),
            (HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        sse,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_party_300s_expiry_rejects_new_guest_410_while_joined_guest_stays_200() {
        let reg = PartyRegistry::new();
        let req = PartyCreateRequest {
            filename: "demo.mp4".to_string(),
            auth_mode: "otp".to_string(),
            position_sec: 120.0,
            is_playing: true,
            duration_sec: 1200.0,
            audio_track: 0,
            projector_mode: false,
        };
        let session = reg.create_session("demo.mp4", &req).unwrap();
        let pid = session.party_id.clone();

        // Guest A joins within the 300s window using OTP
        let (join_a, _) = reg.join(&pid, &session.otp, "", None).unwrap();
        let guest_a_tok = join_a["viewer_token"].as_str().unwrap().to_string();
        assert!(reg.is_file_authorized_for_remote("demo.mp4", Some(&guest_a_tok), Some(&pid)));

        // Advance clock 301s past the 5-minute join TTL
        reg.advance_clock_secs(301.0);

        let pub_after = reg.get_public_info(&pid, None).unwrap();
        assert_eq!(pub_after["join_open"], false);
        assert_eq!(pub_after["expires_in_sec"], 0);

        // New guest without existing token must get 410 Gone even with valid OTP/QR ticket
        let new_guest_otp = reg.join(&pid, &session.otp, "", None);
        assert!(matches!(new_guest_otp, Err((StatusCode::GONE, _))));
        let new_guest_qr = reg.join(&pid, "", &session.qr_token, None);
        assert!(matches!(new_guest_qr, Err((StatusCode::GONE, _))));

        // Already-joined Guest A keeps watching cleanly (200 OK state & reconnect)
        let state_a = reg.get_state(&pid, Some(&guest_a_tok), None).unwrap();
        assert!(state_a["position_sec"].as_f64().unwrap() >= 420.0);
        let reconnect_a = reg.join(&pid, "", "", Some(&guest_a_tok)).unwrap();
        assert_eq!(reconnect_a.0["viewer_token"], guest_a_tok);
        assert!(reg.is_file_authorized_for_remote("demo.mp4", Some(&guest_a_tok), Some(&pid)));

        // Host stopping the party immediately revokes guest stream authorization
        let stop_req = PartyControlRequest {
            host_secret: session.host_secret,
            action: "stop".to_string(),
            position_sec: None,
            playback_rate: None,
            audio_track: None,
            duration_sec: None,
            projector_mode: None,
            auth_mode: None,
        };
        let (_, stopped_payload) = reg.control(&pid, &stop_req).unwrap();
        assert_eq!(stopped_payload["stopped"], true);
        assert!(!reg.is_file_authorized_for_remote("demo.mp4", Some(&guest_a_tok), Some(&pid)));
    }

    #[test]
    fn test_remote_authorization_normal_stream_and_party_tokens() {
        let reg = PartyRegistry::new();
        assert!(!reg.is_file_authorized_for_remote("secret.mp4", None, None));
        assert!(!reg.is_file_authorized_for_remote("secret.mp4", Some("forged"), None));

        reg.enable_normal("secret.mp4").unwrap();
        assert!(reg.is_file_authorized_for_remote("secret.mp4", None, None));
        assert!(!reg.is_file_authorized_for_remote("other.mp4", None, None));

        reg.disable_normal("secret.mp4").unwrap();
        assert!(!reg.is_file_authorized_for_remote("secret.mp4", None, None));
    }

    #[test]
    fn test_resolve_lan_base_url_preserves_port_and_external_hosts() {
        let (base, _) = resolve_lan_base_url("127.0.0.1:8765", "192.168.1.42", 8000);
        assert_eq!(base, "http://192.168.1.42:8765");

        let (tailscale, _) = resolve_lan_base_url("my-phone.ts.net:8443", "192.168.1.42", 8000);
        assert_eq!(tailscale, "http://my-phone.ts.net:8443");

        let (v6_local, _) = resolve_lan_base_url("[::1]:9100", "10.0.0.5", 8000);
        assert_eq!(v6_local, "http://10.0.0.5:9100");
    }
}
