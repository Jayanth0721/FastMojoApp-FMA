//! Direct LAN Wi-Fi File Transfer sessions (5-minute QR / 6-digit PIN, zero internet).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

use crate::config::{safe_filename, safe_resolve};
use crate::party::{encode_uri_component, resolve_lan_base_url};
use crate::qr_svg::render_qr_svg;
use crate::system::AppState;

pub const TRANSFER_TTL_SEC: i64 = 300;
pub const MAX_PIN_ATTEMPTS: u32 = 5;
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB per transferred file

const ID_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn rand_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    let _ = getrandom::getrandom(&mut buf);
    buf
}

fn rand_id(len: usize) -> String {
    let raw = rand_bytes::<16>();
    (0..len)
        .map(|i| ID_ALPHABET[(raw[i % raw.len()] as usize) % ID_ALPHABET.len()] as char)
        .collect()
}

fn rand_hex16() -> String {
    hex::encode(rand_bytes::<16>())
}

fn rand_pin() -> String {
    let b = rand_bytes::<4>();
    let n = u32::from_be_bytes(b) % 1_000_000;
    format!("{n:06}")
}

fn ct_eq(a: &str, b: &str) -> bool {
    !a.is_empty() && a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

#[derive(Clone)]
struct TransferFile {
    id: String,
    name: String,
    stored_name: String,
    size: u64,
    source: String,
    added_at: i64,
}

struct TransferSession {
    id: String,
    pin: String,
    qr_token: String,
    session_token: String,
    created_at: i64,
    expires_at: i64,
    stopped: bool,
    failed_attempts: u32,
    files: HashMap<String, TransferFile>,
}

pub struct TransferRegistry {
    inner: Mutex<HashMap<String, TransferSession>>,
}

impl Default for TransferRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferRegistry {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    fn public_files(sess: &TransferSession) -> Vec<Value> {
        let mut items: Vec<&TransferFile> = sess.files.values().collect();
        items.sort_by(|a, b| b.added_at.cmp(&a.added_at));
        items
            .into_iter()
            .map(|f| {
                json!({
                    "id": f.id,
                    "name": f.name,
                    "size": f.size,
                    "source": f.source,
                })
            })
            .collect()
    }

    pub fn create(&self, attach: Vec<TransferFile>) -> (String, String, String, String, i64, Vec<Value>) {
        let now = now_epoch();
        let id = rand_id(8);
        let pin = rand_pin();
        let qr_token = rand_hex16();
        let session_token = rand_hex16();
        let expires_at = now + TRANSFER_TTL_SEC;
        let mut files = HashMap::new();
        for f in attach {
            files.insert(f.id.clone(), f);
        }
        let sess = TransferSession {
            id: id.clone(),
            pin: pin.clone(),
            qr_token: qr_token.clone(),
            session_token: session_token.clone(),
            created_at: now,
            expires_at,
            stopped: false,
            failed_attempts: 0,
            files,
        };
        let pub_files = Self::public_files(&sess);
        if let Ok(mut map) = self.inner.lock() {
            map.retain(|_, s| now - s.created_at <= 3600);
            map.insert(id.clone(), sess);
        }
        (id, pin, qr_token, session_token, expires_at, pub_files)
    }

    pub fn info(&self, session_id: &str, token: &str) -> Result<Value, (StatusCode, &'static str)> {
        let now = now_epoch();
        let map = self.inner.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Lock poisoned"))?;
        let sess = map.get(session_id).ok_or((StatusCode::NOT_FOUND, "Transfer session not found"))?;
        let remaining = (sess.expires_at - now).max(0);
        let expired = remaining <= 0;
        let authed = ct_eq(token, &sess.session_token) || ct_eq(token, &sess.qr_token);
        let ok = authed && !sess.stopped && !expired;
        Ok(json!({
            "session_id": sess.id,
            "stopped": sess.stopped,
            "expired": expired,
            "expires_in_sec": remaining,
            "file_count": sess.files.len(),
            "authorized": ok,
            "files": if ok { Self::public_files(sess) } else { vec![] },
        }))
    }

    pub fn join(&self, session_id: &str, pin: &str, token: &str) -> Result<Value, (StatusCode, &'static str)> {
        let now = now_epoch();
        let mut map = self.inner.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Lock poisoned"))?;
        let sess = map.get_mut(session_id).ok_or((StatusCode::NOT_FOUND, "Transfer session not found"))?;
        if sess.stopped {
            return Err((StatusCode::GONE, "Transfer session was stopped"));
        }
        if now >= sess.expires_at {
            return Err((StatusCode::GONE, "Transfer PIN/QR window expired"));
        }
        if sess.failed_attempts >= MAX_PIN_ATTEMPTS {
            sess.stopped = true;
            return Err((StatusCode::TOO_MANY_REQUESTS, "Too many invalid PIN attempts"));
        }
        let tok_ok = ct_eq(token.trim(), &sess.qr_token);
        let pin_ok = ct_eq(pin.trim(), &sess.pin);
        if !(tok_ok || pin_ok) {
            sess.failed_attempts += 1;
            if sess.failed_attempts >= MAX_PIN_ATTEMPTS {
                sess.stopped = true;
                return Err((StatusCode::TOO_MANY_REQUESTS, "Too many invalid PIN attempts; session closed"));
            }
            return Err((StatusCode::UNAUTHORIZED, "Invalid PIN or expired QR ticket"));
        }
        Ok(json!({
            "authorized": true,
            "session_id": sess.id,
            "session_token": sess.session_token,
            "expires_in_sec": (sess.expires_at - now).max(0),
            "files": Self::public_files(sess),
        }))
    }

    pub fn check_auth(&self, session_id: &str, token: &str) -> Result<(), (StatusCode, &'static str)> {
        let now = now_epoch();
        let map = self.inner.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Lock poisoned"))?;
        let sess = map.get(session_id).ok_or((StatusCode::NOT_FOUND, "Transfer session not found"))?;
        if sess.stopped {
            return Err((StatusCode::GONE, "Transfer session was stopped"));
        }
        if now >= sess.expires_at {
            return Err((StatusCode::GONE, "Transfer session expired"));
        }
        if ct_eq(token.trim(), &sess.session_token) || ct_eq(token.trim(), &sess.qr_token) {
            Ok(())
        } else {
            Err((StatusCode::UNAUTHORIZED, "Transfer authentication required"))
        }
    }

    pub fn list_files(&self, session_id: &str, token: &str) -> Result<Value, (StatusCode, &'static str)> {
        let now = now_epoch();
        let map = self.inner.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Lock poisoned"))?;
        let sess = map.get(session_id).ok_or((StatusCode::NOT_FOUND, "Transfer session not found"))?;
        if sess.stopped {
            return Err((StatusCode::GONE, "Transfer session was stopped"));
        }
        if now >= sess.expires_at {
            return Err((StatusCode::GONE, "Transfer session expired"));
        }
        if !ct_eq(token.trim(), &sess.session_token) && !ct_eq(token.trim(), &sess.qr_token) {
            return Err((StatusCode::UNAUTHORIZED, "Transfer authentication required"));
        }
        Ok(json!({
            "session_id": sess.id,
            "stopped": sess.stopped,
            "expires_in_sec": (sess.expires_at - now).max(0),
            "files": Self::public_files(sess),
        }))
    }

    fn add_file(&self, session_id: &str, file: TransferFile) -> Result<Value, (StatusCode, &'static str)> {
        let mut map = self.inner.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Lock poisoned"))?;
        let sess = map.get_mut(session_id).ok_or((StatusCode::NOT_FOUND, "Transfer session not found"))?;
        if sess.stopped {
            return Err((StatusCode::GONE, "Transfer session closed"));
        }
        let out = json!({
            "id": file.id,
            "name": file.name,
            "size": file.size,
            "source": file.source,
        });
        sess.files.insert(file.id.clone(), file);
        Ok(out)
    }

    pub fn resolve_file(&self, session_id: &str, file_id: &str, token: &str) -> Result<(String, String), (StatusCode, &'static str)> {
        let now = now_epoch();
        let map = self.inner.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Lock poisoned"))?;
        let sess = map.get(session_id).ok_or((StatusCode::NOT_FOUND, "Transfer session not found"))?;
        if sess.stopped {
            return Err((StatusCode::GONE, "Transfer session was stopped"));
        }
        if now >= sess.expires_at {
            return Err((StatusCode::GONE, "Transfer session expired"));
        }
        if !ct_eq(token.trim(), &sess.session_token) && !ct_eq(token.trim(), &sess.qr_token) {
            return Err((StatusCode::UNAUTHORIZED, "Transfer authentication required"));
        }
        let entry = sess.files.get(file_id).ok_or((StatusCode::NOT_FOUND, "Transferred file not found"))?;
        Ok((entry.name.clone(), entry.stored_name.clone()))
    }

    pub fn stop(&self, session_id: &str) -> Result<Value, (StatusCode, &'static str)> {
        let mut map = self.inner.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Lock poisoned"))?;
        let sess = map.get_mut(session_id).ok_or((StatusCode::NOT_FOUND, "Transfer session not found"))?;
        sess.stopped = true;
        Ok(json!({ "stopped": true, "session_id": session_id }))
    }
}

#[derive(Deserialize, Default)]
pub struct TransferCreateBody {
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Deserialize, Default)]
pub struct TransferJoinBody {
    #[serde(default)]
    pub pin: String,
    #[serde(default)]
    pub token: String,
}

#[derive(Deserialize, Default)]
pub struct TokenQuery {
    #[serde(default)]
    pub tk: String,
}

fn extract_token(headers: &HeaderMap, query_tk: &str) -> String {
    if !query_tk.trim().is_empty() {
        return query_tk.trim().to_string();
    }
    headers
        .get("x-transfer-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn err_resp((status, msg): (StatusCode, &'static str)) -> Response {
    (status, Json(json!({ "detail": msg }))).into_response()
}

fn unique_dest(dir: &std::path::Path, raw_name: &str) -> Result<(String, PathBuf), StatusCode> {
    let base_raw = raw_name.rsplit(['/', '\\']).next().unwrap_or("");
    let base_name = safe_filename(base_raw).unwrap_or_else(|_| "transfer_file.bin".to_string());
    let dest = safe_resolve(dir, &base_name).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !dest.exists() {
        return Ok((base_name, dest));
    }
    let (stem, ext) = match base_name.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (base_name.clone(), String::new()),
    };
    for i in 1..1000 {
        let cand = format!("{stem}_{i}{ext}");
        let p = safe_resolve(dir, &cand).map_err(|_| StatusCode::BAD_REQUEST)?;
        if !p.exists() {
            return Ok((cand, p));
        }
    }
    let fallback = format!("{stem}_{}{ext}", rand_id(6));
    let p = safe_resolve(dir, &fallback).map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok((fallback, p))
}

pub async fn create_transfer(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<TransferCreateBody>>,
) -> Response {
    let upload_dir = state.inner.dirs.read().ok().map(|d| d.uploads.clone());
    let mut attached = Vec::new();
    if let (Some(Json(req)), Some(dir)) = (body, upload_dir) {
        let now = now_epoch();
        for fname in req.files.into_iter().take(25) {
            let Ok(clean) = safe_filename(&fname) else {
                continue;
            };
            if let Ok(resolved) = safe_resolve(&dir, &clean) {
                if let Ok(meta) = std::fs::metadata(&resolved) {
                    if meta.is_file() {
                        attached.push(TransferFile {
                            id: rand_id(10),
                            name: clean.clone(),
                            stored_name: clean,
                            size: meta.len(),
                            source: "host".to_string(),
                            added_at: now,
                        });
                    }
                }
            }
        }
    }

    let (id, pin, qr_token, session_token, expires_at, files) = state.inner.transfers.create(attached);
    let host_header = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let cached_ip = state.inner.local_ip.read().ok().map(|s| s.clone()).unwrap_or_default();
    let (base_url, lan_ip) = resolve_lan_base_url(host_header, &cached_ip, 8765);
    let join_url = format!("{base_url}/transfer/{}?tk={qr_token}", encode_uri_component(&id));
    let qr_svg = render_qr_svg(&join_url, 220).unwrap_or_default();
    Json(json!({
        "session_id": id,
        "pin": pin,
        "session_token": session_token,
        "lan_ip": lan_ip,
        "expires_at": expires_at,
        "expires_in_sec": TRANSFER_TTL_SEC,
        "join_url": join_url,
        "qr_svg": qr_svg,
        "files": files,
    }))
    .into_response()
}

pub async fn transfer_info(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Query(q): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    let tok = extract_token(&headers, &q.tk);
    match state.inner.transfers.info(&session_id, &tok) {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

pub async fn join_transfer(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Json(body): Json<TransferJoinBody>,
) -> Response {
    match state.inner.transfers.join(&session_id, &body.pin, &body.token) {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

pub async fn list_files(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Query(q): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    let tok = extract_token(&headers, &q.tk);
    match state.inner.transfers.list_files(&session_id, &tok) {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

pub async fn upload_files(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Query(q): Query<TokenQuery>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    let tok = extract_token(&headers, &q.tk);
    if let Err(e) = state.inner.transfers.check_auth(&session_id, &tok) {
        return err_resp(e);
    }
    let Some(upload_dir) = state.inner.dirs.read().ok().map(|d| d.uploads.clone()) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Upload directory unavailable").into_response();
    };
    let _ = tokio::fs::create_dir_all(&upload_dir).await;

    let mut uploaded = Vec::new();
    let mut count = 0usize;
    while let Ok(Some(mut field)) = multipart.next_field().await {
        if count >= 25 {
            break;
        }
        let raw_name = field.file_name().unwrap_or("transfer_file.bin").to_string();
        let Ok((stored_name, dest)) = unique_dest(&upload_dir, &raw_name) else {
            return (StatusCode::BAD_REQUEST, Json(json!({ "detail": "Invalid filename" }))).into_response();
        };
        let Ok(mut out) = tokio::fs::File::create(&dest).await else {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "detail": "Write error" }))).into_response();
        };
        let mut total: u64 = 0;
        let mut write_failed = false;
        while let Ok(Some(chunk)) = field.chunk().await {
            total += chunk.len() as u64;
            if total > MAX_FILE_BYTES {
                let _ = out.flush().await;
                drop(out);
                let _ = tokio::fs::remove_file(&dest).await;
                return (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    Json(json!({ "detail": "File exceeds 512 MiB transfer limit" })),
                )
                    .into_response();
            }
            if out.write_all(&chunk).await.is_err() {
                write_failed = true;
                break;
            }
        }
        if write_failed {
            drop(out);
            let _ = tokio::fs::remove_file(&dest).await;
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "detail": "Failed saving file" }))).into_response();
        }
        let _ = out.flush().await;
        let entry = TransferFile {
            id: rand_id(10),
            name: stored_name.clone(),
            stored_name,
            size: total,
            source: "peer".to_string(),
            added_at: now_epoch(),
        };
        match state.inner.transfers.add_file(&session_id, entry) {
            Ok(val) => uploaded.push(val),
            Err(e) => {
                let _ = tokio::fs::remove_file(&dest).await;
                return err_resp(e);
            }
        }
        count += 1;
    }

    Json(json!({ "uploaded": uploaded })).into_response()
}

pub async fn download_file(
    State(state): State<AppState>,
    Path((session_id, file_id)): Path<(String, String)>,
    Query(q): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    let tok = extract_token(&headers, &q.tk);
    let (display_name, stored_name) = match state.inner.transfers.resolve_file(&session_id, &file_id, &tok) {
        Ok(pair) => pair,
        Err(e) => return err_resp(e),
    };
    let Some(upload_dir) = state.inner.dirs.read().ok().map(|d| d.uploads.clone()) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Upload directory unavailable").into_response();
    };
    let Ok(resolved) = safe_resolve(&upload_dir, &stored_name) else {
        return (StatusCode::NOT_FOUND, "File not found").into_response();
    };
    let Ok(file) = tokio::fs::File::open(&resolved).await else {
        return (StatusCode::NOT_FOUND, "File not found").into_response();
    };
    let safe_disp = display_name.replace('"', "_");
    let stream = ReaderStream::new(file);
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{safe_disp}\"")),
            (header::HeaderName::from_static("x-content-type-options"), "nosniff".to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

pub async fn stop_transfer(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
) -> Response {
    match state.inner.transfers.stop(&session_id) {
        Ok(val) => Json(val).into_response(),
        Err(e) => err_resp(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_pin_lockout_and_join() {
        let reg = TransferRegistry::new();
        let (sid, pin, qr_tok, sess_tok, _exp, _files) = reg.create(vec![]);
        let unauth = reg.info(&sid, "").unwrap();
        assert_eq!(unauth["authorized"], false);

        for _ in 0..4 {
            assert_eq!(reg.join(&sid, "wrong!", "").unwrap_err().0, StatusCode::UNAUTHORIZED);
        }
        assert_eq!(reg.join(&sid, "wrong!", "").unwrap_err().0, StatusCode::TOO_MANY_REQUESTS);

        // Fresh session joins cleanly via PIN or QR token
        let (sid2, pin2, qr2, tok2, _, _) = reg.create(vec![]);
        let joined = reg.join(&sid2, &pin2, "").unwrap();
        assert_eq!(joined["authorized"], true);
        assert_eq!(joined["session_token"], tok2);
        let joined_qr = reg.join(&sid2, "", &qr2).unwrap();
        assert_eq!(joined_qr["authorized"], true);
        assert_ne!(pin, pin2);
        assert_ne!(qr_tok, qr2);
        assert_ne!(sess_tok, tok2);
    }
}
