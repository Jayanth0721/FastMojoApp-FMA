//! Background filesystem job queue (Phase B) and File Shelf staging tray, mirroring the desktop
//! FastAPI `/api/fs/jobs/*`, `/api/fs/batch-rename` and `/api/fs/shelf/*` surface.
//!
//! Jobs run on dedicated worker threads with pause/resume/cancel, per-file parallel copying with
//! live progress, and interactive conflict resolution (`replace` / `skip` / `keep_both` /
//! apply-to-all). Completed work is pushed onto the shared [`fs_manager`] undo journal.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::fs_manager::{self, TrashItem};
use crate::system::AppState;

const FILE_COPY_WORKERS: usize = 4;
const CHUNK_SIZE: usize = 256 * 1024;
const JOB_HISTORY_LIMIT: usize = 50;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::SeqCst)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn norm_key(path: &Path) -> String {
    let s = path.to_string_lossy().to_string();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

fn path_exists(path: &Path) -> bool {
    path.exists() || fs::symlink_metadata(path).is_ok()
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn today_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

fn now_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn json_error(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

fn respond(result: Result<Value, (StatusCode, String)>) -> Response {
    match result {
        Ok(v) => Json(v).into_response(),
        Err((st, msg)) => json_error(st, &msg),
    }
}

// ---------------------------------------------------------------------------
// Job model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Conflict {
    source: String,
    dest: String,
    name: String,
    is_dir: bool,
    size: u64,
}

#[derive(Default)]
struct JobState {
    status: String,
    error: Option<String>,
    policy: String,
    decisions: HashMap<String, String>,
    pending_conflict: Option<Conflict>,
    total_bytes: u64,
    done_bytes: u64,
    total_items: usize,
    done_items: usize,
    skipped: usize,
    current_items: Vec<String>,
    result_pairs: Vec<(String, String)>,
    trash_items: Vec<TrashItem>,
    started_at: Option<f64>,
    finished_at: Option<f64>,
    paused: bool,
    cancel_requested: bool,
}

struct Job {
    id: String,
    kind: String,
    sources: Vec<String>,
    dest: Option<String>,
    trash: bool,
    created_at: f64,
    state: Mutex<JobState>,
    cv: Condvar,
}

#[derive(Debug)]
enum JobError {
    Cancelled,
    Failed(String),
}

impl From<io::Error> for JobError {
    fn from(e: io::Error) -> Self {
        JobError::Failed(e.to_string())
    }
}

fn lock_state(job: &Job) -> std::sync::MutexGuard<'_, JobState> {
    job.state.lock().unwrap_or_else(|e| e.into_inner())
}

fn measure(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_dir() {
        let mut total = 0u64;
        if let Ok(rd) = fs::read_dir(path) {
            for entry in rd.flatten() {
                total += measure(&entry.path());
            }
        }
        total
    } else {
        meta.len()
    }
}

fn remove_partial(target: &Path) {
    let _ = fs_manager::remove_any(target);
}

fn checkpoint(job: &Job) -> Result<(), JobError> {
    let mut st = lock_state(job);
    loop {
        if st.cancel_requested {
            return Err(JobError::Cancelled);
        }
        if st.paused {
            if st.status != "awaiting_conflict" {
                st.status = "paused".to_string();
            }
            let (guard, _) = job
                .cv
                .wait_timeout(st, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
            continue;
        }
        if st.status == "paused" {
            st.status = "running".to_string();
        }
        return Ok(());
    }
}

fn keep_both_target(dest: &Path, name: &str, is_dir: bool) -> PathBuf {
    let (stem, suffix) = if is_dir {
        (name.to_string(), String::new())
    } else {
        match name.rfind('.') {
            Some(idx) if idx > 0 => (name[..idx].to_string(), name[idx..].to_string()),
            _ => (name.to_string(), String::new()),
        }
    };
    let mut idx = 1usize;
    loop {
        let cand = dest.join(format!("{stem} ({idx}){suffix}"));
        if !path_exists(&cand) {
            return cand;
        }
        idx += 1;
    }
}

fn resolve_target(job: &Job, src: &Path, dest: &Path) -> Result<Option<PathBuf>, JobError> {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let target = dest.join(&name);
    let key = norm_key(src);
    loop {
        checkpoint(job)?;
        if !path_exists(&target) {
            return Ok(Some(target));
        }
        let action = {
            let mut st = lock_state(job);
            let action = st
                .decisions
                .get(&key)
                .cloned()
                .unwrap_or_else(|| st.policy.clone());
            if action == "ask" {
                st.pending_conflict = Some(Conflict {
                    source: src.to_string_lossy().to_string(),
                    dest: target.to_string_lossy().to_string(),
                    name: name.clone(),
                    is_dir: src.is_dir(),
                    size: measure(src),
                });
                st.status = "awaiting_conflict".to_string();
                job.cv.notify_all();
                loop {
                    if st.cancel_requested {
                        st.pending_conflict = None;
                        return Err(JobError::Cancelled);
                    }
                    if st.pending_conflict.is_none() {
                        break;
                    }
                    let (guard, _) = job
                        .cv
                        .wait_timeout(st, Duration::from_millis(100))
                        .unwrap_or_else(|e| e.into_inner());
                    st = guard;
                }
            }
            action
        };
        if action == "ask" {
            continue;
        }
        return match action.as_str() {
            "skip" => Ok(None),
            "keep_both" => Ok(Some(keep_both_target(dest, &name, src.is_dir()))),
            "replace" => {
                if let Err(e) = fs_manager::remove_any(&target) {
                    return Err(JobError::Failed(format!("Cannot replace {name}: {e}")));
                }
                Ok(Some(target))
            }
            _ => Ok(None),
        };
    }
}

fn copy_file_progress(job: &Job, src: &Path, target: &Path) -> Result<(), JobError> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut fin = File::open(src)?;
    let mut fout = File::create(target)?;
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        checkpoint(job)?;
        let n = fin.read(&mut buf)?;
        if n == 0 {
            break;
        }
        fout.write_all(&buf[..n])?;
        lock_state(job).done_bytes += n as u64;
    }
    if let Ok(meta) = fs::metadata(src) {
        let _ = fs::set_permissions(target, meta.permissions());
    }
    Ok(())
}

fn copy_tree_progress(job: &Job, src: &Path, target: &Path) -> Result<(), JobError> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(src)? {
        checkpoint(job)?;
        let entry = entry?;
        let path = entry.path();
        let out = target.join(entry.file_name());
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            // Copy the link target content when possible (matches desktop follow_symlinks=False fallback).
            if path.is_dir() {
                let _ = fs::create_dir_all(&out);
            } else if let Ok(content) = fs::read(&path) {
                let _ = fs::write(&out, content);
            }
        } else if meta.is_dir() {
            copy_tree_progress(job, &path, &out)?;
        } else {
            copy_file_progress(job, &path, &out)?;
        }
    }
    Ok(())
}

fn copy_with_progress(job: &Job, src: &Path, target: &Path) -> Result<(), JobError> {
    let meta = fs::symlink_metadata(src)?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        copy_tree_progress(job, src, target)
    } else {
        copy_file_progress(job, src, target)
    }
}

fn run_copy(job: &Job) -> Result<(), JobError> {
    let dest = PathBuf::from(job.dest.clone().unwrap_or_default());
    let mut work: Vec<(PathBuf, PathBuf)> = Vec::new();
    for raw in &job.sources {
        let src = PathBuf::from(raw);
        checkpoint(job)?;
        match resolve_target(job, &src, &dest)? {
            None => {
                let mut st = lock_state(job);
                st.skipped += 1;
                st.done_items += 1;
            }
            Some(target) => work.push((src, target)),
        }
    }
    if work.is_empty() {
        return Ok(());
    }
    {
        let mut st = lock_state(job);
        st.current_items = work
            .iter()
            .map(|(s, _)| {
                s.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            })
            .collect();
    }
    let workers = work.len().min(FILE_COPY_WORKERS);
    let next_idx = AtomicUsize::new(0);
    let first_err: Mutex<Option<JobError>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if first_err.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                    break;
                }
                let idx = next_idx.fetch_add(1, Ordering::SeqCst);
                if idx >= work.len() {
                    break;
                }
                let (src, target) = &work[idx];
                if let Err(e) = checkpoint(job) {
                    let mut fe = first_err.lock().unwrap_or_else(|e| e.into_inner());
                    if fe.is_none() {
                        *fe = Some(e);
                    }
                    break;
                }
                match copy_with_progress(job, src, target) {
                    Ok(()) => {
                        let mut st = lock_state(job);
                        st.result_pairs.push((
                            src.to_string_lossy().to_string(),
                            target.to_string_lossy().to_string(),
                        ));
                        st.done_items += 1;
                    }
                    Err(e) => {
                        remove_partial(target);
                        let mut fe = first_err.lock().unwrap_or_else(|e| e.into_inner());
                        let replace = match (&*fe, &e) {
                            (None, _) => true,
                            (Some(JobError::Cancelled), JobError::Failed(_)) => true,
                            _ => false,
                        };
                        if replace {
                            *fe = Some(e);
                        }
                        drop(fe);
                        {
                            let mut st = lock_state(job);
                            st.cancel_requested = true;
                        }
                        job.cv.notify_all();
                        break;
                    }
                }
            });
        }
    });
    let err = first_err.into_inner().unwrap_or_else(|e| e.into_inner());
    match err {
        None => Ok(()),
        Some(JobError::Failed(msg)) => Err(JobError::Failed(msg)),
        Some(JobError::Cancelled) => Err(JobError::Cancelled),
    }
}

fn run_move(job: &Job) -> Result<(), JobError> {
    let dest = PathBuf::from(job.dest.clone().unwrap_or_default());
    for raw in &job.sources {
        let src = PathBuf::from(raw);
        checkpoint(job)?;
        {
            let mut st = lock_state(job);
            st.current_items = vec![src
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()];
        }
        let Some(target) = resolve_target(job, &src, &dest)? else {
            let mut st = lock_state(job);
            st.skipped += 1;
            st.done_items += 1;
            continue;
        };
        let size = measure(&src);
        let meta = fs::symlink_metadata(&src)?;
        let is_dir = meta.is_dir() && !meta.file_type().is_symlink();
        if let Err(e) = fs::rename(&src, &target) {
            // Cross-volume (or cross-filesystem) fallback: stream copy with progress, then remove.
            if let Err(copy_err) = copy_with_progress(job, &src, &target) {
                if path_exists(&target) && path_exists(&src) {
                    remove_partial(&target);
                }
                return Err(copy_err);
            }
            let _ = e;
            if is_dir {
                fs::remove_dir_all(&src).map_err(|e| JobError::Failed(e.to_string()))?;
            } else {
                fs::remove_file(&src).map_err(|e| JobError::Failed(e.to_string()))?;
            }
            lock_state(job).done_bytes += size;
        } else {
            lock_state(job).done_bytes += size;
        }
        let mut st = lock_state(job);
        st.result_pairs.push((
            src.to_string_lossy().to_string(),
            target.to_string_lossy().to_string(),
        ));
        st.done_items += 1;
    }
    Ok(())
}

fn run_delete(state: &AppState, job: &Job) -> Result<(), JobError> {
    for raw in &job.sources {
        let src = PathBuf::from(raw);
        checkpoint(job)?;
        {
            let mut st = lock_state(job);
            st.current_items = vec![src
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()];
        }
        let size = measure(&src);
        if job.trash {
            let items = fs_manager::trash_paths(state, &[src.clone()])
                .map_err(|(_, msg)| JobError::Failed(msg))?;
            lock_state(job).trash_items.extend(items);
        } else {
            fs_manager::remove_any(&src)
                .map_err(|e| JobError::Failed(format!("{}: {e}", src.display())))?;
        }
        let mut st = lock_state(job);
        st.done_bytes += size;
        st.done_items += 1;
    }
    Ok(())
}

fn journal_completed(job: &Job, pairs: &[(String, String)], trash_items: &[TrashItem]) {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    match job.kind.as_str() {
        "copy" if !pairs.is_empty() => {
            let mut op = fs_manager::new_op("copy", format!("Copy {} item{}", pairs.len(), plural(pairs.len())));
            op.pairs = pairs.to_vec();
            fs_manager::push_journal(op);
        }
        "move" if !pairs.is_empty() => {
            let mut op = fs_manager::new_op("move", format!("Move {} item{}", pairs.len(), plural(pairs.len())));
            op.pairs = pairs.to_vec();
            fs_manager::push_journal(op);
        }
        "delete" if !trash_items.is_empty() => {
            let mut op = fs_manager::new_op(
                "trash",
                format!("Delete {} item{}", trash_items.len(), plural(trash_items.len())),
            );
            op.items = trash_items.to_vec();
            fs_manager::push_journal(op);
        }
        _ => {}
    }
    let mut changed: Vec<String> = Vec::new();
    for (a, b) in pairs {
        changed.push(a.clone());
        changed.push(b.clone());
    }
    for it in trash_items {
        changed.push(it.path.clone());
    }
    if !changed.is_empty() {
        crate::fs_index::notify_paths_changed(&changed);
    }
}

fn run_job(job: Arc<Job>, state: AppState) {
    {
        let mut st = lock_state(&job);
        if st.status == "cancelled" {
            return;
        }
        st.started_at = Some(now_secs());
        st.status = "running".to_string();
    }
    let result = (|| -> Result<(), JobError> {
        checkpoint(&job)?;
        let mut total = 0u64;
        for raw in &job.sources {
            checkpoint(&job)?;
            total += measure(Path::new(raw));
            lock_state(&job).total_bytes = total;
        }
        match job.kind.as_str() {
            "copy" => run_copy(&job),
            "move" => run_move(&job),
            "delete" => run_delete(&state, &job),
            other => Err(JobError::Failed(format!("Unknown job kind: {other}"))),
        }
    })();
    let (pairs, trash_items) = {
        let mut st = lock_state(&job);
        match result {
            Ok(()) => st.status = "completed".to_string(),
            Err(JobError::Cancelled) => st.status = "cancelled".to_string(),
            Err(JobError::Failed(msg)) => {
                st.status = "failed".to_string();
                st.error = Some(msg);
            }
        }
        if st.finished_at.is_none() {
            st.finished_at = Some(now_secs());
        }
        st.pending_conflict = None;
        st.current_items.clear();
        (st.result_pairs.clone(), st.trash_items.clone())
    };
    if !pairs.is_empty() || !trash_items.is_empty() {
        journal_completed(&job, &pairs, &trash_items);
    }
    let mut changed: Vec<String> = Vec::new();
    for (a, b) in &pairs {
        changed.push(a.clone());
        changed.push(b.clone());
    }
    for it in &trash_items {
        changed.push(it.path.clone());
    }
    if !changed.is_empty() {
        crate::media::notify_local_media_scanner(&state, &changed);
    }
    job.cv.notify_all();
}

fn job_public(job: &Job) -> Value {
    let st = lock_state(job);
    let now = now_secs();
    let started = st.started_at.unwrap_or(job.created_at);
    let end = st.finished_at.unwrap_or(now);
    let elapsed = (end - started).max(0.001);
    let percent = if st.status == "completed" {
        100.0
    } else if st.total_bytes > 0 {
        ((st.done_bytes as f64) * 100.0 / st.total_bytes as f64).min(100.0)
    } else if st.total_items > 0 {
        ((st.done_items as f64) * 100.0 / st.total_items as f64).min(100.0)
    } else {
        0.0
    };
    let active = matches!(
        st.status.as_str(),
        "queued" | "running" | "paused" | "awaiting_conflict"
    );
    let speed = if st.started_at.is_some()
        && matches!(st.status.as_str(), "running" | "paused" | "awaiting_conflict")
    {
        st.done_bytes as f64 / elapsed
    } else {
        0.0
    };
    let remaining = st.total_bytes.saturating_sub(st.done_bytes);
    let eta = if speed > 0.0 && remaining > 0 && matches!(st.status.as_str(), "running" | "paused") {
        (remaining as f64 / speed) as u64
    } else {
        0
    };
    let conflict = st.pending_conflict.as_ref().map(|c| {
        json!({
            "source": c.source,
            "dest": c.dest,
            "name": c.name,
            "is_dir": c.is_dir,
            "size": c.size,
        })
    });
    json!({
        "id": job.id,
        "kind": job.kind,
        "status": st.status,
        "sources": job.sources,
        "dest": job.dest,
        "trash": job.trash,
        "conflict_policy": st.policy,
        "total_bytes": st.total_bytes,
        "done_bytes": st.done_bytes,
        "total_items": st.total_items,
        "done_items": st.done_items,
        "skipped": st.skipped,
        "percent": (percent * 10.0).round() / 10.0,
        "speed_bps": speed.round(),
        "eta_sec": eta,
        "current_items": st.current_items,
        "pending_conflict": conflict,
        "error": st.error,
        "created_at": job.created_at,
        "started_at": st.started_at,
        "finished_at": st.finished_at,
        "active": active,
    })
}

struct JobStore {
    jobs: Vec<Arc<Job>>,
}

static JOBS: OnceLock<Mutex<JobStore>> = OnceLock::new();

fn store() -> &'static Mutex<JobStore> {
    JOBS.get_or_init(|| Mutex::new(JobStore { jobs: Vec::new() }))
}

fn prune_jobs_locked(store: &mut JobStore) {
    let finished: Vec<Arc<Job>> = store
        .jobs
        .iter()
        .filter(|j| {
            let st = lock_state(j);
            matches!(st.status.as_str(), "completed" | "cancelled" | "failed")
        })
        .cloned()
        .collect();
    if finished.len() <= JOB_HISTORY_LIMIT {
        return;
    }
    let mut with_times: Vec<(f64, String)> = finished
        .iter()
        .map(|j| {
            let st = lock_state(j);
            (st.finished_at.unwrap_or(j.created_at), j.id.clone())
        })
        .collect();
    with_times.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let excess = with_times.len() - JOB_HISTORY_LIMIT;
    let remove: HashSet<String> = with_times.into_iter().take(excess).map(|(_, id)| id).collect();
    store.jobs.retain(|j| !remove.contains(&j.id));
}

fn get_job(id: &str) -> Result<Arc<Job>, (StatusCode, String)> {
    let guard = store().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .jobs
        .iter()
        .find(|j| j.id == id)
        .cloned()
        .ok_or_else(|| (StatusCode::NOT_FOUND, "Job not found".to_string()))
}

fn validate_sources(
    kind: &str,
    sources: &[String],
    dest: Option<&str>,
) -> Result<(Vec<String>, Option<String>), (StatusCode, String)> {
    if sources.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "No source paths provided".to_string()));
    }
    let mut resolved: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in sources {
        let src = fs_manager::validate_fs_path(raw).map_err(|s| (s, "Invalid source path".to_string()))?;
        if !path_exists(&src) {
            return Err((StatusCode::NOT_FOUND, format!("Source not found: {}", src.display())));
        }
        if src.parent().is_none() {
            let msg = if kind == "delete" {
                "Cannot delete a drive root"
            } else {
                "Cannot copy or move a drive root"
            };
            return Err((StatusCode::BAD_REQUEST, msg.to_string()));
        }
        if seen.insert(norm_key(&src)) {
            resolved.push(src.to_string_lossy().to_string());
        }
    }
    let mut clean_dest = None;
    if kind == "copy" || kind == "move" {
        let dest_raw = dest.ok_or_else(|| (StatusCode::BAD_REQUEST, "Destination folder is required".to_string()))?;
        let dest_path =
            fs_manager::validate_fs_path(dest_raw).map_err(|s| (s, "Invalid destination path".to_string()))?;
        if !dest_path.is_dir() {
            return Err((StatusCode::NOT_FOUND, "Destination folder not found".to_string()));
        }
        for s in &resolved {
            let sp = PathBuf::from(s);
            if sp.is_dir() && dest_path.starts_with(&sp) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Cannot copy or move a folder into itself".to_string(),
                ));
            }
        }
        clean_dest = Some(dest_path.to_string_lossy().to_string());
    }
    Ok((resolved, clean_dest))
}

pub fn submit_job_sync(
    state: &AppState,
    kind: &str,
    sources: &[String],
    dest: Option<&str>,
    trash: bool,
    conflict_policy: &str,
) -> Result<Value, (StatusCode, String)> {
    if !matches!(kind, "copy" | "move" | "delete") {
        return Err((StatusCode::BAD_REQUEST, "Invalid job kind".to_string()));
    }
    let policy = if conflict_policy.trim().is_empty() {
        "ask".to_string()
    } else {
        conflict_policy.trim().to_lowercase()
    };
    if !matches!(policy.as_str(), "ask" | "replace" | "skip" | "keep_both") {
        return Err((StatusCode::BAD_REQUEST, "Invalid conflict policy".to_string()));
    }
    let (resolved, clean_dest) = validate_sources(kind, sources, dest)?;
    let total_items = resolved.len();
    let id = format!("job{:08x}", next_id());
    let job = Arc::new(Job {
        id,
        kind: kind.to_string(),
        sources: resolved,
        dest: clean_dest,
        trash,
        created_at: now_secs(),
        state: Mutex::new(JobState {
            status: "queued".to_string(),
            policy,
            total_items,
            ..Default::default()
        }),
        cv: Condvar::new(),
    });
    {
        let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
        guard.jobs.push(Arc::clone(&job));
        prune_jobs_locked(&mut guard);
    }
    let job_for_thread = Arc::clone(&job);
    let state_for_thread = state.clone();
    let _ = std::thread::Builder::new()
        .name("fma-fsjob".to_string())
        .spawn(move || run_job(job_for_thread, state_for_thread));
    Ok(job_public(&job))
}

pub fn list_jobs_sync() -> Value {
    let guard = store().lock().unwrap_or_else(|e| e.into_inner());
    let mut public: Vec<Value> = guard.jobs.iter().map(|j| job_public(j)).collect();
    public.sort_by(|a, b| {
        let at = a["created_at"].as_f64().unwrap_or(0.0);
        let bt = b["created_at"].as_f64().unwrap_or(0.0);
        bt.partial_cmp(&at).unwrap_or(std::cmp::Ordering::Equal)
    });
    let active = public.iter().filter(|j| j["active"].as_bool().unwrap_or(false)).count();
    json!({ "jobs": public, "active_count": active })
}

pub fn get_job_sync(id: &str) -> Result<Value, (StatusCode, String)> {
    get_job(id).map(|j| job_public(&j))
}

pub fn pause_job_sync(id: &str) -> Result<Value, (StatusCode, String)> {
    let job = get_job(id)?;
    {
        let mut st = lock_state(&job);
        if matches!(st.status.as_str(), "completed" | "cancelled" | "failed") {
            return Err((StatusCode::CONFLICT, "Job has already finished".to_string()));
        }
        if st.status == "awaiting_conflict" {
            return Err((StatusCode::CONFLICT, "Resolve the conflict before pausing".to_string()));
        }
        if st.status != "paused" {
            st.paused = true;
            st.status = "paused".to_string();
        }
    }
    Ok(job_public(&job))
}

pub fn resume_job_sync(id: &str) -> Result<Value, (StatusCode, String)> {
    let job = get_job(id)?;
    {
        let mut st = lock_state(&job);
        if matches!(st.status.as_str(), "completed" | "cancelled" | "failed") {
            return Err((StatusCode::CONFLICT, "Job has already finished".to_string()));
        }
        if st.status != "paused" {
            return Err((StatusCode::CONFLICT, "Job is not paused".to_string()));
        }
        st.paused = false;
        st.status = if st.started_at.is_some() { "running" } else { "queued" }.to_string();
    }
    job.cv.notify_all();
    Ok(job_public(&job))
}

pub fn cancel_job_sync(id: &str) -> Result<Value, (StatusCode, String)> {
    let job = get_job(id)?;
    {
        let mut st = lock_state(&job);
        if matches!(st.status.as_str(), "completed" | "cancelled" | "failed") {
            return Ok(job_public(&job));
        }
        st.cancel_requested = true;
        st.paused = false;
        if matches!(st.status.as_str(), "queued" | "paused" | "awaiting_conflict") {
            st.status = "cancelled".to_string();
            st.pending_conflict = None;
            if st.finished_at.is_none() {
                st.finished_at = Some(now_secs());
            }
        }
    }
    job.cv.notify_all();
    Ok(job_public(&job))
}

pub fn resolve_conflict_sync(
    id: &str,
    action: &str,
    apply_to_all: bool,
) -> Result<Value, (StatusCode, String)> {
    let job = get_job(id)?;
    let act = action.trim().to_lowercase();
    if !matches!(act.as_str(), "replace" | "skip" | "keep_both" | "cancel") {
        return Err((StatusCode::BAD_REQUEST, "Invalid conflict action".to_string()));
    }
    {
        let mut st = lock_state(&job);
        if st.status != "awaiting_conflict" || st.pending_conflict.is_none() {
            return Err((StatusCode::CONFLICT, "Job has no pending conflict".to_string()));
        }
        let conflict = st.pending_conflict.clone().unwrap_or(Conflict {
            source: String::new(),
            dest: String::new(),
            name: String::new(),
            is_dir: false,
            size: 0,
        });
        let key = norm_key(Path::new(&conflict.source));
        match act.as_str() {
            "cancel" => {
                st.cancel_requested = true;
                st.pending_conflict = None;
                st.status = "cancelled".to_string();
                if st.finished_at.is_none() {
                    st.finished_at = Some(now_secs());
                }
            }
            _ => {
                if apply_to_all {
                    st.policy = act.clone();
                } else {
                    st.decisions.insert(key, act.clone());
                }
                st.pending_conflict = None;
                if st.status == "awaiting_conflict" {
                    st.status = "running".to_string();
                }
            }
        }
    }
    job.cv.notify_all();
    Ok(job_public(&job))
}

/// Test helper: cancel every active job, wait briefly for workers to stop, and clear history.
pub fn reset_jobs() {
    let jobs: Vec<Arc<Job>> = {
        let guard = store().lock().unwrap_or_else(|e| e.into_inner());
        guard.jobs.clone()
    };
    for job in &jobs {
        let mut st = lock_state(job);
        st.cancel_requested = true;
        st.paused = false;
        st.pending_conflict = None;
        if matches!(st.status.as_str(), "queued" | "running" | "paused" | "awaiting_conflict") {
            st.status = "cancelled".to_string();
            if st.finished_at.is_none() {
                st.finished_at = Some(now_secs());
            }
        }
        drop(st);
        job.cv.notify_all();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        let all_done = jobs.iter().all(|j| {
            let st = lock_state(j);
            matches!(st.status.as_str(), "completed" | "cancelled" | "failed")
        });
        if all_done {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    guard.jobs.clear();
}

// ---------------------------------------------------------------------------
// Mini regex engine (no external regex crate): literals, ., classes, anchors,
// groups, alternation and *, +, ? quantifiers with \1 / $1 replacements.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum RxClassItem {
    Range(char, char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

#[derive(Clone, Debug)]
enum RxNode {
    Lit(char),
    Any,
    Class { negated: bool, items: Vec<RxClassItem> },
    StartAnchor,
    EndAnchor,
    Group { index: Option<usize>, alts: Vec<Vec<RxNode>> },
    Repeat { node: Box<RxNode>, min: usize, max: Option<usize> },
}

struct RxParser {
    chars: Vec<char>,
    pos: usize,
    groups: usize,
}

impl RxParser {
    fn new(pattern: &str) -> Self {
        Self { chars: pattern.chars().collect(), pos: 0, groups: 0 }
    }
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }
    fn parse(mut self) -> Result<(Vec<Vec<RxNode>>, usize), String> {
        let alts = self.parse_alternation()?;
        if self.pos < self.chars.len() {
            return Err("Unexpected ')'".to_string());
        }
        Ok((alts, self.groups))
    }
    fn parse_alternation(&mut self) -> Result<Vec<Vec<RxNode>>, String> {
        let mut alts = Vec::new();
        loop {
            alts.push(self.parse_sequence()?);
            if self.peek() == Some('|') {
                self.pos += 1;
            } else {
                break;
            }
        }
        Ok(alts)
    }
    fn parse_sequence(&mut self) -> Result<Vec<RxNode>, String> {
        let mut seq = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.parse_atom()?;
            let node = self.parse_quantifier(atom)?;
            seq.push(node);
        }
        Ok(seq)
    }
    fn parse_quantifier(&mut self, atom: RxNode) -> Result<RxNode, String> {
        match self.peek() {
            Some('*') => {
                self.pos += 1;
                Ok(RxNode::Repeat { node: Box::new(atom), min: 0, max: None })
            }
            Some('+') => {
                self.pos += 1;
                Ok(RxNode::Repeat { node: Box::new(atom), min: 1, max: None })
            }
            Some('?') => {
                self.pos += 1;
                Ok(RxNode::Repeat { node: Box::new(atom), min: 0, max: Some(1) })
            }
            _ => Ok(atom),
        }
    }
    fn parse_atom(&mut self) -> Result<RxNode, String> {
        let c = self.next().ok_or_else(|| "Unexpected end of pattern".to_string())?;
        match c {
            '^' => Ok(RxNode::StartAnchor),
            '$' => Ok(RxNode::EndAnchor),
            '.' => Ok(RxNode::Any),
            '(' => {
                let capturing = if self.peek() == Some('?') {
                    self.pos += 1;
                    if self.next() != Some(':') {
                        return Err("Unsupported group syntax".to_string());
                    }
                    false
                } else {
                    true
                };
                let index = if capturing {
                    self.groups += 1;
                    Some(self.groups)
                } else {
                    None
                };
                let alts = self.parse_alternation()?;
                if self.next() != Some(')') {
                    return Err("Unclosed group".to_string());
                }
                Ok(RxNode::Group { index, alts })
            }
            '[' => self.parse_class(),
            '\\' => {
                let e = self.next().ok_or_else(|| "Trailing backslash".to_string())?;
                Ok(match e {
                    'd' => RxNode::Class { negated: false, items: vec![RxClassItem::Digit] },
                    'D' => RxNode::Class { negated: false, items: vec![RxClassItem::NotDigit] },
                    'w' => RxNode::Class { negated: false, items: vec![RxClassItem::Word] },
                    'W' => RxNode::Class { negated: false, items: vec![RxClassItem::NotWord] },
                    's' => RxNode::Class { negated: false, items: vec![RxClassItem::Space] },
                    'S' => RxNode::Class { negated: false, items: vec![RxClassItem::NotSpace] },
                    other => RxNode::Lit(other),
                })
            }
            '*' | '+' | '?' => Err("Nothing to repeat".to_string()),
            other => Ok(RxNode::Lit(other)),
        }
    }
    fn parse_class(&mut self) -> Result<RxNode, String> {
        let mut negated = false;
        if self.peek() == Some('^') {
            negated = true;
            self.pos += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let c = self.next().ok_or_else(|| "Unclosed character class".to_string())?;
            if c == ']' && !first {
                break;
            }
            let item = if c == '\\' {
                let e = self.next().ok_or_else(|| "Unclosed character class".to_string())?;
                match e {
                    'd' => RxClassItem::Digit,
                    'D' => RxClassItem::NotDigit,
                    'w' => RxClassItem::Word,
                    'W' => RxClassItem::NotWord,
                    's' => RxClassItem::Space,
                    'S' => RxClassItem::NotSpace,
                    other => RxClassItem::Range(other, other),
                }
            } else if c == ']' {
                RxClassItem::Range(']', ']')
            } else if self.peek() == Some('-')
                && self.chars.get(self.pos + 1).copied().map(|n| n != ']').unwrap_or(false)
            {
                self.pos += 1;
                let end = self.next().ok_or_else(|| "Unclosed character class".to_string())?;
                let end = if end == '\\' {
                    self.next().ok_or_else(|| "Unclosed character class".to_string())?
                } else {
                    end
                };
                RxClassItem::Range(c, end)
            } else {
                RxClassItem::Range(c, c)
            };
            first = false;
            items.push(item);
        }
        Ok(RxNode::Class { negated, items })
    }
}

fn class_item_matches(item: &RxClassItem, c: char) -> bool {
    match item {
        RxClassItem::Range(a, b) => c >= *a && c <= *b,
        RxClassItem::Digit => c.is_ascii_digit(),
        RxClassItem::NotDigit => !c.is_ascii_digit(),
        RxClassItem::Word => c.is_alphanumeric() || c == '_',
        RxClassItem::NotWord => !(c.is_alphanumeric() || c == '_'),
        RxClassItem::Space => c.is_whitespace(),
        RxClassItem::NotSpace => !c.is_whitespace(),
    }
}

fn class_matches(negated: bool, items: &[RxClassItem], c: char) -> bool {
    let any = items.iter().any(|it| class_item_matches(it, c));
    if negated {
        !any
    } else {
        any
    }
}

type RxGroups = Vec<Option<(usize, usize)>>;

fn rx_match_alts(
    alts: &[Vec<RxNode>],
    chars: &[char],
    pos: usize,
    groups: &mut RxGroups,
    k: &mut dyn FnMut(usize, &mut RxGroups) -> bool,
) -> bool {
    for seq in alts {
        if rx_match_seq(seq, 0, chars, pos, groups, k) {
            return true;
        }
    }
    false
}

fn rx_match_seq(
    seq: &[RxNode],
    idx: usize,
    chars: &[char],
    pos: usize,
    groups: &mut RxGroups,
    k: &mut dyn FnMut(usize, &mut RxGroups) -> bool,
) -> bool {
    if idx >= seq.len() {
        return k(pos, groups);
    }
    match &seq[idx] {
        RxNode::Lit(c) => {
            pos < chars.len()
                && chars[pos] == *c
                && rx_match_seq(seq, idx + 1, chars, pos + 1, groups, k)
        }
        RxNode::Any => {
            pos < chars.len()
                && chars[pos] != '\n'
                && rx_match_seq(seq, idx + 1, chars, pos + 1, groups, k)
        }
        RxNode::StartAnchor => {
            pos == 0 && rx_match_seq(seq, idx + 1, chars, pos, groups, k)
        }
        RxNode::EndAnchor => {
            pos == chars.len() && rx_match_seq(seq, idx + 1, chars, pos, groups, k)
        }
        RxNode::Class { negated, items } => {
            pos < chars.len()
                && class_matches(*negated, items, chars[pos])
                && rx_match_seq(seq, idx + 1, chars, pos + 1, groups, k)
        }
        RxNode::Group { index, alts } => match index {
            None => rx_match_alts(alts, chars, pos, groups, &mut |end, g| {
                rx_match_seq(seq, idx + 1, chars, end, g, k)
            }),
            Some(gi) => {
                let gi = *gi;
                let start = pos;
                let saved = groups.get(gi).copied().flatten();
                let ok = rx_match_alts(alts, chars, pos, groups, &mut |end, g| {
                    let old = g[gi];
                    g[gi] = Some((start, end));
                    if rx_match_seq(seq, idx + 1, chars, end, g, k) {
                        true
                    } else {
                        g[gi] = old;
                        false
                    }
                });
                if !ok {
                    if gi < groups.len() {
                        groups[gi] = saved;
                    }
                }
                ok
            }
        },
        RxNode::Repeat { node, min, max } => {
            rx_match_repeat(seq, idx, node, *min, *max, 0, chars, pos, groups, k)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rx_match_repeat(
    seq: &[RxNode],
    idx: usize,
    node: &RxNode,
    min: usize,
    max: Option<usize>,
    count: usize,
    chars: &[char],
    pos: usize,
    groups: &mut RxGroups,
    k: &mut dyn FnMut(usize, &mut RxGroups) -> bool,
) -> bool {
    let can_more = max.map(|m| count < m).unwrap_or(true);
    if count < min {
        if !can_more {
            return false;
        }
        return rx_match_seq(std::slice::from_ref(node), 0, chars, pos, groups, &mut |next_pos, g| {
            if next_pos == pos {
                return false;
            }
            rx_match_repeat(seq, idx, node, min, max, count + 1, chars, next_pos, g, k)
        });
    }
    if can_more {
        let more = rx_match_seq(
            std::slice::from_ref(node),
            0,
            chars,
            pos,
            groups,
            &mut |next_pos, g| {
                if next_pos == pos {
                    return false;
                }
                rx_match_repeat(seq, idx, node, min, max, count + 1, chars, next_pos, g, k)
            },
        );
        if more {
            return true;
        }
    }
    rx_match_seq(seq, idx + 1, chars, pos, groups, k)
}

fn rx_find(
    alts: &[Vec<RxNode>],
    group_count: usize,
    chars: &[char],
    from: usize,
) -> Option<(usize, usize, RxGroups)> {
    for start in from..=chars.len() {
        let mut groups: RxGroups = vec![None; group_count + 1];
        let mut found: Option<(usize, RxGroups)> = None;
        rx_match_alts(alts, chars, start, &mut groups, &mut |end, g| {
            found = Some((end, g.clone()));
            true
        });
        if let Some((end, g)) = found {
            return Some((start, end, g));
        }
    }
    None
}

fn mini_regex_sub(pattern: &str, text: &str, replacement: &str) -> Result<String, String> {
    let parser = RxParser::new(pattern);
    let (alts, group_count) = parser.parse()?;
    let chars: Vec<char> = text.chars().collect();
    let rep: Vec<char> = replacement.chars().collect();
    let mut out = String::new();
    let mut pos = 0usize;
    while pos <= chars.len() {
        let Some((start, end, groups)) = rx_find(&alts, group_count, &chars, pos) else {
            out.extend(&chars[pos..]);
            break;
        };
        out.extend(&chars[pos..start]);
        let mut i = 0usize;
        while i < rep.len() {
            let c = rep[i];
            if (c == '\\' || c == '$') && i + 1 < rep.len() {
                let n = rep[i + 1];
                if let Some(d) = n.to_digit(10) {
                    let gi = d as usize;
                    if gi < groups.len() {
                        if let Some((gs, ge)) = groups[gi] {
                            out.extend(&chars[gs..ge]);
                        }
                        i += 2;
                        continue;
                    }
                } else if c == '\\' && (n == '\\' || n == '$') {
                    out.push(n);
                    i += 2;
                    continue;
                }
            }
            out.push(c);
            i += 1;
        }
        if end == start {
            if start < chars.len() {
                out.push(chars[start]);
            }
            pos = start + 1;
        } else {
            pos = end;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Batch rename
// ---------------------------------------------------------------------------

fn split_name_ext(name: &str, is_dir: bool) -> (String, String) {
    if is_dir || (name.starts_with('.') && name.matches('.').count() == 1) {
        return (name.to_string(), String::new());
    }
    match name.rfind('.') {
        Some(idx) if idx > 0 => (name[..idx].to_string(), name[idx + 1..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

fn apply_case(text: &str, case: &str) -> String {
    match case {
        "lower" => text.to_lowercase(),
        "upper" => text.to_uppercase(),
        "title" => {
            let mut out = String::new();
            let mut run = String::new();
            let flush = |run: &mut String, out: &mut String| {
                if !run.is_empty() {
                    let mut chars = run.chars();
                    if let Some(first) = chars.next() {
                        out.extend(first.to_uppercase());
                        out.extend(chars.flat_map(|c| c.to_lowercase()));
                    }
                    run.clear();
                }
            };
            for c in text.chars() {
                if c.is_ascii_alphanumeric() {
                    run.push(c);
                } else {
                    flush(&mut run, &mut out);
                    out.push(c);
                }
            }
            flush(&mut run, &mut out);
            out
        }
        _ => text.to_string(),
    }
}

fn render_rename_template(
    pattern: &str,
    stem: &str,
    ext: &str,
    is_dir: bool,
    index: i64,
    date_str: &str,
) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    let mut saw_ext = false;
    while i < chars.len() {
        if chars[i] == '{' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|c| *c == '}') {
                let end = i + 1 + rel_end;
                let token: String = chars[i + 1..end].iter().collect();
                if token == "name" {
                    out.push_str(stem);
                    i = end + 1;
                    continue;
                }
                if token == "ext" {
                    out.push_str(ext);
                    saw_ext = true;
                    i = end + 1;
                    continue;
                }
                if token == "date" {
                    out.push_str(date_str);
                    i = end + 1;
                    continue;
                }
                if token == "n" || token.starts_with("n:") {
                    let width = if let Some(rest) = token.strip_prefix("n:") {
                        rest.trim_start_matches('0').parse::<usize>().unwrap_or(0)
                    } else {
                        0
                    };
                    let s = index.to_string();
                    if width > 0 && s.len() < width {
                        out.push_str(&"0".repeat(width - s.len()));
                    }
                    out.push_str(&s);
                    i = end + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    if !saw_ext && !is_dir && !ext.is_empty() {
        out.push('.');
        out.push_str(ext);
    }
    out
}

fn move_pairs_checked(moves: &[(PathBuf, PathBuf)], verb: &str) -> Result<(), (StatusCode, String)> {
    if moves.is_empty() {
        return Ok(());
    }
    let src_keys: HashSet<String> = moves.iter().map(|(s, _)| norm_key(s)).collect();
    for (src, dst) in moves {
        if !path_exists(src) {
            return Err((StatusCode::CONFLICT, format!("Cannot {verb}: missing {}", src.display())));
        }
        if path_exists(dst) && !src_keys.contains(&norm_key(dst)) {
            return Err((StatusCode::CONFLICT, format!("Cannot {verb}: destination exists {}", dst.display())));
        }
    }
    if moves.len() == 1 {
        let (src, dst) = &moves[0];
        if let Some(parent) = dst.parent() {
            let _ = fs::create_dir_all(parent);
        }
        return fs::rename(src, dst).map_err(|e| (StatusCode::CONFLICT, format!("Cannot {verb}: {e}")));
    }
    let mut temps: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
    let result = (|| -> Result<(), (StatusCode, String)> {
        for (src, dst) in moves {
            let parent = src.parent().unwrap_or_else(|| Path::new("."));
            let tmp = parent.join(format!(".fma_tmp_{:x}", next_id()));
            fs::rename(src, &tmp).map_err(|e| (StatusCode::CONFLICT, format!("Cannot {verb}: {e}")))?;
            temps.push((tmp, src.clone(), dst.clone()));
        }
        for (tmp, _src, dst) in &temps {
            if let Some(parent) = dst.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::rename(tmp, dst).map_err(|e| (StatusCode::CONFLICT, format!("Cannot {verb}: {e}")))?;
        }
        Ok(())
    })();
    if let Err(err) = result {
        for (tmp, src, _dst) in &temps {
            if path_exists(tmp) && !path_exists(src) {
                let _ = fs::rename(tmp, src);
            }
        }
        return Err(err);
    }
    Ok(())
}

pub struct BatchRenameParams<'a> {
    pub paths: &'a [String],
    pub pattern: &'a str,
    pub find: &'a str,
    pub replace: &'a str,
    pub use_regex: bool,
    pub case: &'a str,
    pub start: i64,
    pub step: i64,
    pub dry_run: bool,
    pub date: Option<&'a str>,
}

pub fn batch_rename_sync(p: BatchRenameParams<'_>) -> Result<Value, (StatusCode, String)> {
    if p.paths.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "No items provided".to_string()));
    }
    let case = if p.case.trim().is_empty() {
        "none".to_string()
    } else {
        p.case.trim().to_lowercase()
    };
    if !matches!(case.as_str(), "none" | "lower" | "upper" | "title") {
        return Err((StatusCode::BAD_REQUEST, "Invalid case transform".to_string()));
    }
    let template = if p.pattern.trim().is_empty() { "{name}" } else { p.pattern.trim() };
    let date_owned;
    let date_str: &str = match p.date {
        Some(d) if !d.trim().is_empty() => d.trim(),
        _ => {
            date_owned = today_iso();
            &date_owned
        }
    };
    if p.use_regex && !p.find.is_empty() {
        if let Err(e) = RxParser::new(p.find).parse() {
            return Err((StatusCode::BAD_REQUEST, format!("Invalid regex: {e}")));
        }
    }
    let mut seen_sources: HashSet<String> = HashSet::new();
    let mut sources: Vec<PathBuf> = Vec::new();
    for raw in p.paths {
        let path = fs_manager::validate_fs_path(raw)
            .map_err(|s| (s, "Invalid source path".to_string()))?;
        if !path_exists(&path) {
            return Err((StatusCode::NOT_FOUND, format!("Item not found: {}", path.display())));
        }
        if path.parent().is_none() {
            return Err((StatusCode::BAD_REQUEST, "Cannot rename a drive root".to_string()));
        }
        if seen_sources.insert(norm_key(&path)) {
            sources.push(path);
        }
    }
    struct Item {
        path: String,
        parent: String,
        old_name: String,
        new_name: String,
        new_path: String,
        is_dir: bool,
        changed: bool,
        error: Option<String>,
    }
    let mut items: Vec<Item> = Vec::new();
    for (idx, src) in sources.iter().enumerate() {
        let is_dir = src.is_dir();
        let old_name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let (stem, ext) = split_name_ext(&old_name, is_dir);
        let index = p.start + (idx as i64) * p.step;
        let mut candidate = render_rename_template(template, &stem, &ext, is_dir, index, date_str);
        if !p.find.is_empty() {
            if p.use_regex {
                match mini_regex_sub(p.find, &candidate, p.replace) {
                    Ok(v) => candidate = v,
                    Err(e) => return Err((StatusCode::BAD_REQUEST, format!("Invalid regex: {e}"))),
                }
            } else {
                candidate = candidate.replace(p.find, p.replace);
            }
        }
        candidate = apply_case(&candidate, &case);
        let (new_name, error) = match fs_manager::validate_entry_name(&candidate) {
            Ok(n) => (n, None),
            Err(_) => (candidate.clone(), Some("Invalid name".to_string())),
        };
        let parent = src
            .parent()
            .map(|pp| pp.to_string_lossy().to_string())
            .unwrap_or_default();
        let new_path = if parent.is_empty() {
            new_name.clone()
        } else {
            Path::new(&parent).join(&new_name).to_string_lossy().to_string()
        };
        items.push(Item {
            path: src.to_string_lossy().to_string(),
            parent,
            changed: new_name != old_name,
            old_name,
            new_name,
            new_path,
            is_dir,
            error,
        });
    }
    // Duplicate new names inside the batch (flag every row in a colliding group).
    let mut groups: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        if it.error.is_none() && it.changed {
            let key = (
                if cfg!(windows) { it.parent.to_lowercase() } else { it.parent.clone() },
                if cfg!(windows) { it.new_name.to_lowercase() } else { it.new_name.clone() },
            );
            groups.entry(key).or_default().push(i);
        }
    }
    for idxs in groups.values() {
        if idxs.len() > 1 {
            for &i in idxs {
                items[i].error = Some(format!("Duplicate new name '{}'", items[i].new_name));
            }
        }
    }
    for it in items.iter_mut() {
        if it.error.is_some() || !it.changed {
            continue;
        }
        let target_key = norm_key(Path::new(&it.new_path));
        if !seen_sources.contains(&target_key) && path_exists(Path::new(&it.new_path)) {
            it.error = Some(format!("Destination already exists: {}", it.new_name));
        }
    }
    let changed_count = items.iter().filter(|it| it.changed && it.error.is_none()).count();
    let error_count = items.iter().filter(|it| it.error.is_some()).count();
    let items_json: Vec<Value> = items
        .iter()
        .map(|it| {
            json!({
                "path": it.path,
                "parent": it.parent,
                "old_name": it.old_name,
                "new_name": it.new_name,
                "new_path": it.new_path,
                "is_dir": it.is_dir,
                "changed": it.changed,
                "error": it.error,
            })
        })
        .collect();
    let base = json!({
        "dry_run": p.dry_run,
        "pattern": template,
        "date": date_str,
        "items": items_json,
        "changed_count": changed_count,
        "error_count": error_count,
        "can_apply": error_count == 0 && changed_count > 0,
    });
    if p.dry_run {
        return Ok(base);
    }
    if error_count > 0 {
        let first = items.iter().find(|it| it.error.is_some()).unwrap();
        let err = first.error.clone().unwrap_or_default();
        let status = if err.contains("exists") || err.contains("Duplicate") {
            StatusCode::CONFLICT
        } else {
            StatusCode::BAD_REQUEST
        };
        return Err((status, format!("{}: {}", first.old_name, err)));
    }
    if changed_count == 0 {
        let mut out = base;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("success".to_string(), json!(true));
            obj.insert("renamed".to_string(), json!(0));
        }
        return Ok(fs_manager::with_journal(out));
    }
    let moves: Vec<(PathBuf, PathBuf)> = items
        .iter()
        .filter(|it| it.changed && it.error.is_none())
        .map(|it| (PathBuf::from(&it.path), PathBuf::from(&it.new_path)))
        .collect();
    move_pairs_checked(&moves, "rename")?;
    let n = moves.len();
    let mut op = fs_manager::new_op(
        "rename",
        format!("Batch rename {n} item{}", if n == 1 { "" } else { "s" }),
    );
    op.pairs = moves
        .iter()
        .map(|(a, b)| (a.to_string_lossy().to_string(), b.to_string_lossy().to_string()))
        .collect();
    fs_manager::push_journal(op);
    let mut out = base;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("dry_run".to_string(), json!(false));
        obj.insert("success".to_string(), json!(true));
        obj.insert("renamed".to_string(), json!(n));
    }
    Ok(fs_manager::with_journal(out))
}

// ---------------------------------------------------------------------------
// ZIP archive creation (File Shelf)
// ---------------------------------------------------------------------------

fn unique_arcname(arcname: &str, used: &mut HashSet<String>) -> String {
    if used.insert(arcname.to_lowercase()) {
        return arcname.to_string();
    }
    let p = Path::new(arcname);
    let parent = p
        .parent()
        .map(|pp| pp.to_string_lossy().replace('\\', "/"))
        .filter(|s| !s.is_empty() && s != ".");
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let suffix = p
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let mut idx = 2usize;
    loop {
        let cand_name = format!("{stem} ({idx}){suffix}");
        let cand = match &parent {
            Some(par) => format!("{par}/{cand_name}"),
            None => cand_name,
        };
        if used.insert(cand.to_lowercase()) {
            return cand;
        }
        idx += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn add_zip_dir<W: Write + io::Seek>(
    zw: &mut ZipWriter<W>,
    dir: &Path,
    arc_dir: &str,
    target_key: &str,
    used: &mut HashSet<String>,
    entries: &mut usize,
    opts: SimpleFileOptions,
) -> Result<(), String> {
    let mut children: Vec<_> = fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    children.sort_by_key(|e| e.file_name());
    if children.is_empty() {
        let arc = unique_arcname(&format!("{arc_dir}/"), used);
        zw.add_directory(arc, opts).map_err(|e| e.to_string())?;
        *entries += 1;
        return Ok(());
    }
    for entry in children {
        let path = entry.path();
        let fname = entry.file_name().to_string_lossy().to_string();
        let arc = format!("{arc_dir}/{fname}");
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            add_zip_dir(zw, &path, &arc, target_key, used, entries, opts)?;
        } else {
            if norm_key(&path) == target_key {
                continue;
            }
            let arcname = unique_arcname(&arc, used);
            zw.start_file(arcname, opts).map_err(|e| e.to_string())?;
            let mut f = File::open(&path).map_err(|e| e.to_string())?;
            io::copy(&mut f, zw).map_err(|e| e.to_string())?;
            *entries += 1;
        }
    }
    Ok(())
}

/// Writes `sources` into a ZIP archive at `target` atomically; returns the number of entries.
pub(crate) fn write_zip_archive(sources: &[PathBuf], target: &Path) -> Result<usize, String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = target
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".fma_zip_{:x}.tmp", next_id()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let target_key = norm_key(target);
    let mut used: HashSet<String> = HashSet::new();
    let mut entries = 0usize;
    let result = (|| -> Result<(), String> {
        let file = File::create(&tmp).map_err(|e| e.to_string())?;
        let mut zw = ZipWriter::new(io::BufWriter::new(file));
        for src in sources {
            let meta = fs::symlink_metadata(src).map_err(|e| e.to_string())?;
            let name = src
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "item".to_string());
            if meta.is_dir() && !meta.file_type().is_symlink() {
                add_zip_dir(&mut zw, src, &name, &target_key, &mut used, &mut entries, opts)?;
            } else {
                if norm_key(src) == target_key {
                    continue;
                }
                let arc = unique_arcname(&name, &mut used);
                zw.start_file(arc, opts).map_err(|e| e.to_string())?;
                let mut f = File::open(src).map_err(|e| e.to_string())?;
                io::copy(&mut f, &mut zw).map_err(|e| e.to_string())?;
                entries += 1;
            }
        }
        zw.finish().map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(entries)
}

pub fn create_zip_archive_sync(
    paths: &[String],
    dest_raw: &str,
    name: &str,
) -> Result<Value, (StatusCode, String)> {
    if paths.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "No paths provided".to_string()));
    }
    let dest = fs_manager::validate_fs_path(dest_raw)
        .map_err(|s| (s, "Invalid destination path".to_string()))?;
    if !dest.is_dir() {
        return Err((StatusCode::NOT_FOUND, "Destination folder not found".to_string()));
    }
    let mut sources: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in paths {
        let src = fs_manager::validate_fs_path(raw)
            .map_err(|s| (s, "Invalid source path".to_string()))?;
        if !path_exists(&src) {
            return Err((StatusCode::NOT_FOUND, format!("Source not found: {}", src.display())));
        }
        if src.parent().is_none() {
            return Err((StatusCode::BAD_REQUEST, "Cannot archive a drive root".to_string()));
        }
        if seen.insert(norm_key(&src)) {
            sources.push(src);
        }
    }
    let explicit = name.trim();
    let (archive_name, target) = if !explicit.is_empty() {
        let base = if explicit.to_lowercase().ends_with(".zip") {
            explicit.to_string()
        } else {
            format!("{explicit}.zip")
        };
        let clean = fs_manager::validate_entry_name(&base)
            .map_err(|s| (s, "Invalid archive name".to_string()))?;
        let t = dest.join(&clean);
        if path_exists(&t) {
            return Err((StatusCode::CONFLICT, format!("Destination already exists: {clean}")));
        }
        (clean, t)
    } else {
        let stamp = now_stamp();
        let mut an = format!("Archive {stamp}.zip");
        let mut t = dest.join(&an);
        let mut idx = 2usize;
        while path_exists(&t) {
            an = format!("Archive {stamp} ({idx}).zip");
            t = dest.join(&an);
            idx += 1;
        }
        (an, t)
    };
    let entries = write_zip_archive(&sources, &target)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Could not create archive: {e}")))?;
    let size = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    let mut op = fs_manager::new_op("archive", format!("Create archive {archive_name}"));
    op.archive = target.to_string_lossy().to_string();
    op.sources = sources.iter().map(|s| s.to_string_lossy().to_string()).collect();
    fs_manager::push_journal(op);
    Ok(fs_manager::with_journal(json!({
        "success": true,
        "archive": target.to_string_lossy(),
        "name": archive_name,
        "entries": entries,
        "size": size,
    })))
}

// ---------------------------------------------------------------------------
// File Shelf staging tray (in-memory, local-only)
// ---------------------------------------------------------------------------

static SHELF: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

fn shelf_store() -> &'static Mutex<Vec<String>> {
    SHELF.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn shelf_paths() -> Vec<String> {
    shelf_store().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn shelf_list_sync() -> Value {
    let raw_items = shelf_paths();
    let mut items = Vec::new();
    for raw in raw_items {
        let p = PathBuf::from(&raw);
        let mut exists = path_exists(&p);
        let mut is_dir = false;
        let mut size = 0u64;
        if exists {
            match fs::symlink_metadata(&p) {
                Ok(meta) => {
                    is_dir = meta.is_dir();
                    if !is_dir {
                        size = meta.len();
                    }
                }
                Err(_) => exists = false,
            }
        }
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        items.push(json!({
            "path": raw,
            "name": name,
            "exists": exists,
            "is_dir": is_dir,
            "size": size,
        }));
    }
    let count = items.len();
    json!({ "items": items, "count": count })
}

pub fn shelf_add_sync(paths: &[String]) -> Result<Value, (StatusCode, String)> {
    if paths.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "No paths provided".to_string()));
    }
    let mut validated = Vec::new();
    for raw in paths {
        let p = fs_manager::validate_fs_path(raw)
            .map_err(|s| (s, "Invalid path".to_string()))?;
        if !path_exists(&p) {
            return Err((StatusCode::NOT_FOUND, format!("Item not found: {}", p.display())));
        }
        validated.push(p.to_string_lossy().to_string());
    }
    {
        let mut shelf = shelf_store().lock().unwrap_or_else(|e| e.into_inner());
        let mut existing: HashSet<String> = shelf.iter().map(|x| norm_key(Path::new(x))).collect();
        for path in validated {
            if existing.insert(norm_key(Path::new(&path))) {
                shelf.push(path);
            }
        }
    }
    Ok(shelf_list_sync())
}

pub fn shelf_remove_sync(paths: &[String]) -> Result<Value, (StatusCode, String)> {
    let mut keys = HashSet::new();
    for raw in paths {
        let p = fs_manager::validate_fs_path(raw)
            .map_err(|s| (s, "Invalid path".to_string()))?;
        keys.insert(norm_key(&p));
    }
    {
        let mut shelf = shelf_store().lock().unwrap_or_else(|e| e.into_inner());
        shelf.retain(|x| !keys.contains(&norm_key(Path::new(x))));
    }
    Ok(shelf_list_sync())
}

pub fn shelf_clear_sync() -> Value {
    shelf_store().lock().unwrap_or_else(|e| e.into_inner()).clear();
    shelf_list_sync()
}

pub fn reset_shelf() {
    shelf_store().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn shelf_convert_sync(
    state: &AppState,
    target_format: Option<&str>,
) -> Result<Value, (StatusCode, String)> {
    let paths = shelf_paths();
    if paths.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "No paths provided".to_string()));
    }
    let (converted_dir, config_home) = {
        let dirs = state.inner.dirs.read().map_err(|_| {
            (StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned".to_string())
        })?;
        (dirs.converted.clone(), dirs.config_home.clone())
    };
    let mut results: Vec<Value> = Vec::new();
    for raw in paths {
        let path = match fs_manager::validate_fs_path(&raw) {
            Ok(p) => p,
            Err(_) => {
                results.push(json!({ "source": raw, "name": "", "success": false, "error": "Invalid path" }));
                continue;
            }
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if !path.exists() {
            results.push(json!({ "source": raw, "name": name, "success": false, "error": "File not found" }));
            continue;
        }
        if !path.is_file() {
            results.push(json!({ "source": raw, "name": name, "success": false, "error": "Only files can be converted" }));
            continue;
        }
        let content = match fs::read(&path) {
            Ok(c) => c,
            Err(e) => {
                results.push(json!({ "source": raw, "name": name, "success": false, "error": e.to_string() }));
                continue;
            }
        };
        let res = crate::convert_docs_media::convert_document_sync(
            crate::convert_docs_media::ConvertRequestParams {
                filename: name.clone(),
                content,
                target_format: target_format.map(|s| s.to_string()),
                quality: None,
                scale: None,
                bitrate: None,
            },
            &converted_dir,
            &config_home,
            None,
        );
        let mut map = Map::new();
        map.insert("source".to_string(), json!(raw));
        map.insert("name".to_string(), json!(name));
        if let Value::Object(obj) = res {
            for (k, v) in obj {
                map.insert(k, v);
            }
        }
        results.push(Value::Object(map));
    }
    let converted = results
        .iter()
        .filter(|r| r["success"].as_bool().unwrap_or(false))
        .count();
    let failed = results.len() - converted;
    Ok(json!({
        "success": converted > 0 && converted == results.len(),
        "converted": converted,
        "failed": failed,
        "results": results,
    }))
}

// ---------------------------------------------------------------------------
// HTTP handlers
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct JobReq {
    pub sources: Vec<String>,
    #[serde(default)]
    pub dest: Option<String>,
    #[serde(default = "default_true")]
    pub trash: bool,
    #[serde(default)]
    pub conflict_policy: Option<String>,
}

fn default_true() -> bool {
    true
}

/// `POST /api/fs/jobs/copy`
pub async fn fs_jobs_copy(State(state): State<AppState>, Json(req): Json<JobReq>) -> Response {
    let policy = req.conflict_policy.unwrap_or_else(|| "ask".to_string());
    let res = tokio::task::spawn_blocking(move || {
        submit_job_sync(&state, "copy", &req.sources, req.dest.as_deref(), true, &policy)
    })
    .await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `POST /api/fs/jobs/move`
pub async fn fs_jobs_move(State(state): State<AppState>, Json(req): Json<JobReq>) -> Response {
    let policy = req.conflict_policy.unwrap_or_else(|| "ask".to_string());
    let res = tokio::task::spawn_blocking(move || {
        submit_job_sync(&state, "move", &req.sources, req.dest.as_deref(), true, &policy)
    })
    .await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `POST /api/fs/jobs/delete`
pub async fn fs_jobs_delete(State(state): State<AppState>, Json(req): Json<JobReq>) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        submit_job_sync(&state, "delete", &req.sources, None, req.trash, "ask")
    })
    .await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `GET /api/fs/jobs`
pub async fn fs_jobs_list() -> Response {
    Json(list_jobs_sync()).into_response()
}

/// `GET /api/fs/jobs/{job_id}`
pub async fn fs_jobs_get(AxumPath(job_id): AxumPath<String>) -> Response {
    respond(get_job_sync(&job_id))
}

/// `POST /api/fs/jobs/{job_id}/pause`
pub async fn fs_jobs_pause(AxumPath(job_id): AxumPath<String>) -> Response {
    respond(pause_job_sync(&job_id))
}

/// `POST /api/fs/jobs/{job_id}/resume`
pub async fn fs_jobs_resume(AxumPath(job_id): AxumPath<String>) -> Response {
    respond(resume_job_sync(&job_id))
}

/// `POST /api/fs/jobs/{job_id}/cancel`
pub async fn fs_jobs_cancel(AxumPath(job_id): AxumPath<String>) -> Response {
    respond(cancel_job_sync(&job_id))
}

#[derive(Debug, Deserialize)]
pub struct ResolveConflictReq {
    pub action: String,
    #[serde(default)]
    pub apply_to_all: bool,
}

/// `POST /api/fs/jobs/{job_id}/resolve`
pub async fn fs_jobs_resolve(
    AxumPath(job_id): AxumPath<String>,
    Json(req): Json<ResolveConflictReq>,
) -> Response {
    respond(resolve_conflict_sync(&job_id, &req.action, req.apply_to_all))
}

#[derive(Debug, Deserialize)]
pub struct BatchRenameReq {
    pub paths: Vec<String>,
    #[serde(default)]
    pub pattern: Option<String>,
    #[serde(default)]
    pub find: Option<String>,
    #[serde(default)]
    pub replace: Option<String>,
    #[serde(default)]
    pub use_regex: bool,
    #[serde(default)]
    pub case: Option<String>,
    #[serde(default)]
    pub start: Option<i64>,
    #[serde(default)]
    pub step: Option<i64>,
    #[serde(default = "default_true")]
    pub dry_run: bool,
    #[serde(default)]
    pub date: Option<String>,
}

/// `POST /api/fs/batch-rename`
pub async fn fs_batch_rename(Json(req): Json<BatchRenameReq>) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        let pattern = req.pattern.unwrap_or_else(|| "{name}".to_string());
        let find = req.find.unwrap_or_default();
        let replace = req.replace.unwrap_or_default();
        let case = req.case.unwrap_or_else(|| "none".to_string());
        batch_rename_sync(BatchRenameParams {
            paths: &req.paths,
            pattern: &pattern,
            find: &find,
            replace: &replace,
            use_regex: req.use_regex,
            case: &case,
            start: req.start.unwrap_or(1),
            step: req.step.unwrap_or(1),
            dry_run: req.dry_run,
            date: req.date.as_deref(),
        })
    })
    .await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct ShelfPathsReq {
    pub paths: Vec<String>,
}

/// `GET /api/fs/shelf`
pub async fn fs_shelf_list() -> Response {
    Json(shelf_list_sync()).into_response()
}

/// `POST /api/fs/shelf/add`
pub async fn fs_shelf_add(Json(req): Json<ShelfPathsReq>) -> Response {
    let res = tokio::task::spawn_blocking(move || shelf_add_sync(&req.paths)).await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `POST /api/fs/shelf/remove`
pub async fn fs_shelf_remove(Json(req): Json<ShelfPathsReq>) -> Response {
    let res = tokio::task::spawn_blocking(move || shelf_remove_sync(&req.paths)).await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `POST /api/fs/shelf/clear`
pub async fn fs_shelf_clear() -> Response {
    Json(shelf_clear_sync()).into_response()
}

#[derive(Debug, Deserialize)]
pub struct ShelfDestReq {
    pub dest: String,
    #[serde(default)]
    pub conflict_policy: Option<String>,
}

/// `POST /api/fs/shelf/copy`
pub async fn fs_shelf_copy(State(state): State<AppState>, Json(req): Json<ShelfDestReq>) -> Response {
    let policy = req.conflict_policy.unwrap_or_else(|| "ask".to_string());
    let res = tokio::task::spawn_blocking(move || {
        submit_job_sync(&state, "copy", &shelf_paths(), Some(&req.dest), true, &policy)
    })
    .await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// `POST /api/fs/shelf/move`
pub async fn fs_shelf_move(State(state): State<AppState>, Json(req): Json<ShelfDestReq>) -> Response {
    let policy = req.conflict_policy.unwrap_or_else(|| "ask".to_string());
    let res = tokio::task::spawn_blocking(move || {
        submit_job_sync(&state, "move", &shelf_paths(), Some(&req.dest), true, &policy)
    })
    .await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize)]
pub struct ShelfZipReq {
    pub dest: String,
    #[serde(default)]
    pub name: String,
}

/// `POST /api/fs/shelf/zip`
pub async fn fs_shelf_zip(Json(req): Json<ShelfZipReq>) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        create_zip_archive_sync(&shelf_paths(), &req.dest, &req.name)
    })
    .await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct ShelfConvertReq {
    #[serde(default)]
    pub target_format: Option<String>,
}

/// `POST /api/fs/shelf/convert`
pub async fn fs_shelf_convert(
    State(state): State<AppState>,
    body: Option<Json<ShelfConvertReq>>,
) -> Response {
    let target = body.and_then(|Json(b)| b.target_format);
    let res = tokio::task::spawn_blocking(move || shelf_convert_sync(&state, target.as_deref())).await;
    match res {
        Ok(r) => respond(r),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Filesystem worker failed"),
    }
}

/// Stage explicit local files into the uploads directory and open a QR transfer session.
async fn stage_paths_and_open_transfer(
    state: AppState,
    headers: HeaderMap,
    paths: Vec<String>,
) -> Response {
    if paths.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "No paths provided");
    }
    if paths.len() > 25 {
        return json_error(StatusCode::BAD_REQUEST, "Transfer supports up to 25 files at a time");
    }
    let upload_dir = match state.inner.dirs.read().ok().map(|d| d.uploads.clone()) {
        Some(d) => d,
        None => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Workspace lock poisoned"),
    };
    let mut staged: Vec<String> = Vec::new();
    for raw in &paths {
        let src = match fs_manager::validate_fs_path(raw) {
            Ok(p) => p,
            Err(st) => return json_error(st, "Invalid path"),
        };
        if !path_exists(&src) {
            return json_error(StatusCode::NOT_FOUND, &format!("File not found: {}", src.display()));
        }
        if !src.is_file() {
            return json_error(
                StatusCode::BAD_REQUEST,
                &format!("Only files can be transferred: {}", src.display()),
            );
        }
        let name = match src.file_name().map(|n| n.to_string_lossy().to_string()) {
            Some(n) if !n.is_empty() => n,
            _ => return json_error(StatusCode::BAD_REQUEST, "Invalid file name"),
        };
        if fs_manager::validate_entry_name(&name).is_err() {
            return json_error(StatusCode::BAD_REQUEST, "Invalid file name");
        }
        let (stem, suffix) = match name.rfind('.') {
            Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
            _ => (name.clone(), String::new()),
        };
        let mut candidate = name.clone();
        let mut idx = 1usize;
        while upload_dir.join(&candidate).exists() {
            candidate = format!("{stem}_{idx}{suffix}");
            idx += 1;
        }
        if let Err(e) = fs::create_dir_all(&upload_dir) {
            return json_error(StatusCode::BAD_REQUEST, &format!("Could not stage {name}: {e}"));
        }
        if let Err(e) = fs::copy(&src, upload_dir.join(&candidate)) {
            return json_error(StatusCode::BAD_REQUEST, &format!("Could not stage {name}: {e}"));
        }
        staged.push(candidate);
    }
    let resp = crate::transfer::create_transfer(
        State(state.clone()),
        headers,
        Some(Json(crate::transfer::TransferCreateBody { files: staged.clone() })),
    )
    .await;
    let status = resp.status();
    let bytes = match axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Failed to read transfer response"),
    };
    if !status.is_success() {
        return (
            status,
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            bytes,
        )
            .into_response();
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(mut v) => {
            if let Some(obj) = v.as_object_mut() {
                obj.insert("staged".to_string(), json!(staged));
            }
            Json(v).into_response()
        }
        Err(_) => (status, bytes).into_response(),
    }
}

/// `POST /api/fs/shelf/transfer`: stage shelf files into uploads and open a Wi-Fi transfer session.
pub async fn fs_shelf_transfer(State(state): State<AppState>, headers: HeaderMap) -> Response {
    stage_paths_and_open_transfer(state, headers, shelf_paths()).await
}

/// `POST /api/fs/quick-share`: instant LAN QR download card for the selected files.
pub async fn fs_quick_share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ShelfPathsReq>,
) -> Response {
    stage_paths_and_open_transfer(state, headers, req.paths).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_manager::{redo_last_sync, undo_last_sync};

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        let guard = crate::fs_manager::test_journal_lock();
        reset_jobs();
        reset_shelf();
        guard
    }

    fn test_state(root: &Path) -> AppState {
        AppState::new(root.to_path_buf(), None, None).expect("state")
    }

    fn wait_done(id: &str, timeout_ms: u64) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let v = get_job_sync(id).expect("job");
            let status = v["status"].as_str().unwrap_or("");
            if matches!(status, "completed" | "cancelled" | "failed") {
                return v;
            }
            if std::time::Instant::now() > deadline {
                panic!("job {id} timed out in status {status}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_status(id: &str, wanted: &str, timeout_ms: u64) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let v = get_job_sync(id).expect("job");
            if v["status"].as_str() == Some(wanted) {
                return v;
            }
            if std::time::Instant::now() > deadline {
                panic!("job {id} never reached {wanted}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn p(path: &Path) -> String {
        path.to_string_lossy().to_string()
    }

    #[test]
    fn batch_rename_preview_apply_undo_redo_and_collisions() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("alpha.txt"), b"a").unwrap();
        fs::write(root.join("beta.txt"), b"b").unwrap();

        let paths = vec![p(&root.join("alpha.txt")), p(&root.join("beta.txt"))];
        let preview = batch_rename_sync(BatchRenameParams {
            paths: &paths,
            pattern: "img_{n:03}",
            find: "",
            replace: "",
            use_regex: false,
            case: "",
            start: 1,
            step: 1,
            dry_run: true,
            date: None,
        })
        .unwrap();
        assert_eq!(preview["dry_run"], true);
        assert_eq!(preview["changed_count"], 2);
        assert_eq!(preview["can_apply"], true);
        assert_eq!(preview["items"][0]["new_name"], "img_001.txt");
        assert_eq!(preview["items"][1]["new_name"], "img_002.txt");
        assert!(root.join("alpha.txt").exists());

        // apply
        let applied = batch_rename_sync(BatchRenameParams {
            paths: &paths,
            pattern: "img_{n:03}",
            find: "",
            replace: "",
            use_regex: false,
            case: "",
            start: 1,
            step: 1,
            dry_run: false,
            date: None,
        })
        .unwrap();
        assert_eq!(applied["renamed"], 2);
        assert!(root.join("img_001.txt").exists());
        assert!(root.join("img_002.txt").exists());
        assert_eq!(fs::read(root.join("img_002.txt")).unwrap(), b"b");
        assert!(!root.join("alpha.txt").exists());

        // undo / redo via journal
        let state = test_state(root);
        assert!(undo_last_sync(&state).is_ok());
        assert!(root.join("alpha.txt").exists());
        assert!(!root.join("img_001.txt").exists());
        assert!(redo_last_sync(&state).is_ok());
        assert!(root.join("img_001.txt").exists());

        // template + regex + case
        let r = batch_rename_sync(BatchRenameParams {
            paths: &[p(&root.join("img_001.txt")), p(&root.join("img_002.txt"))],
            pattern: "{name}",
            find: r"img_(\d+)",
            replace: "pic_$1",
            use_regex: true,
            case: "upper",
            start: 1,
            step: 1,
            dry_run: true,
            date: None,
        })
        .unwrap();
        assert_eq!(r["items"][0]["new_name"], "PIC_001.TXT");
        assert_eq!(r["items"][1]["new_name"], "PIC_002.TXT");

        // {ext} placeholder is not auto-appended
        let ext = batch_rename_sync(BatchRenameParams {
            paths: &[p(&root.join("img_001.txt"))],
            pattern: "{name}.{ext}",
            find: "",
            replace: "",
            use_regex: false,
            case: "none",
            start: 1,
            step: 1,
            dry_run: true,
            date: Some("2026-01-02"),
        })
        .unwrap();
        assert_eq!(ext["items"][0]["new_name"], "img_001.txt");
        assert_eq!(ext["items"][0]["changed"], false);

        // duplicate new names flagged on every row
        fs::write(root.join("x1.txt"), b"1").unwrap();
        fs::write(root.join("x2.txt"), b"2").unwrap();
        let dup_paths = vec![p(&root.join("x1.txt")), p(&root.join("x2.txt"))];
        let dup = batch_rename_sync(BatchRenameParams {
            paths: &dup_paths,
            pattern: "same",
            find: "",
            replace: "",
            use_regex: false,
            case: "none",
            start: 1,
            step: 1,
            dry_run: true,
            date: None,
        })
        .unwrap();
        assert_eq!(dup["error_count"], 2);
        assert_eq!(dup["can_apply"], false);
        let err = batch_rename_sync(BatchRenameParams {
            paths: &dup_paths,
            pattern: "same",
            find: "",
            replace: "",
            use_regex: false,
            case: "none",
            start: 1,
            step: 1,
            dry_run: false,
            date: None,
        })
        .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        assert!(root.join("x1.txt").exists());

        // destination collision with existing unrelated file
        fs::write(root.join("existing.txt"), b"e").unwrap();
        let col = batch_rename_sync(BatchRenameParams {
            paths: &[p(&root.join("x1.txt"))],
            pattern: "existing",
            find: "",
            replace: "",
            use_regex: false,
            case: "none",
            start: 1,
            step: 1,
            dry_run: true,
            date: None,
        })
        .unwrap();
        assert_eq!(col["error_count"], 1);
    }

    #[test]
    fn batch_rename_validation_rejects_traversal_and_null_bytes() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("a.txt"), b"a").unwrap();
        let state = test_state(root);

        let bad_paths = vec!["relative/a.txt".to_string(), format!("{}\0bad", p(&root.join("a.txt")))];
        for bp in &bad_paths {
            let err = batch_rename_sync(BatchRenameParams {
                paths: std::slice::from_ref(bp),
                pattern: "{name}",
                find: "",
                replace: "",
                use_regex: false,
                case: "none",
                start: 1,
                step: 1,
                dry_run: true,
                date: None,
            })
            .unwrap_err();
            assert_eq!(err.0, StatusCode::BAD_REQUEST);
        }

        // invalid regex
        let err = batch_rename_sync(BatchRenameParams {
            paths: &[p(&root.join("a.txt"))],
            pattern: "{name}",
            find: "(unclosed",
            replace: "x",
            use_regex: true,
            case: "none",
            start: 1,
            step: 1,
            dry_run: true,
            date: None,
        })
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);

        // invalid case transform
        let err = batch_rename_sync(BatchRenameParams {
            paths: &[p(&root.join("a.txt"))],
            pattern: "{name}",
            find: "",
            replace: "",
            use_regex: false,
            case: "weird",
            start: 1,
            step: 1,
            dry_run: true,
            date: None,
        })
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);

        // empty paths
        let err = batch_rename_sync(BatchRenameParams {
            paths: &[],
            pattern: "{name}",
            find: "",
            replace: "",
            use_regex: false,
            case: "none",
            start: 1,
            step: 1,
            dry_run: true,
            date: None,
        })
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);

        // missing path
        let err = batch_rename_sync(BatchRenameParams {
            paths: &[p(&root.join("nope.txt"))],
            pattern: "{name}",
            find: "",
            replace: "",
            use_regex: false,
            case: "none",
            start: 1,
            step: 1,
            dry_run: true,
            date: None,
        })
        .unwrap_err();
        assert_eq!(err.0, StatusCode::NOT_FOUND);

        // invalid template result (path separator in new name)
        let err = batch_rename_sync(BatchRenameParams {
            paths: &[p(&root.join("a.txt"))],
            pattern: "bad/name",
            find: "",
            replace: "",
            use_regex: false,
            case: "none",
            start: 1,
            step: 1,
            dry_run: false,
            date: None,
        })
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);

        // job submission rejects traversal / null bytes
        for bad in bad_paths {
            let err = submit_job_sync(&state, "copy", &[bad], Some(&p(root)), true, "ask").unwrap_err();
            assert_eq!(err.0, StatusCode::BAD_REQUEST);
        }
        let err = submit_job_sync(&state, "copy", &[p(&root.join("a.txt"))], Some("relative"), true, "ask").unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn batch_rename_large_preview_stays_responsive() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut paths = Vec::with_capacity(1000);
        for i in 0..1000 {
            let name = format!("file_{i:04}.txt");
            fs::write(root.join(&name), b"x").unwrap();
            paths.push(p(&root.join(&name)));
        }
        let started = std::time::Instant::now();
        let preview = batch_rename_sync(BatchRenameParams {
            paths: &paths,
            pattern: "renamed_{n:04}",
            find: "",
            replace: "",
            use_regex: false,
            case: "none",
            start: 1,
            step: 1,
            dry_run: true,
            date: None,
        })
        .unwrap();
        assert_eq!(preview["changed_count"], 1000);
        assert_eq!(preview["error_count"], 0);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn copy_job_completes_and_undo_redo() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let state = test_state(root);
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("src/sub")).unwrap();
        fs::create_dir(root.join("dest")).unwrap();
        fs::write(root.join("src/a.txt"), b"hello").unwrap();
        fs::write(root.join("src/sub/b.txt"), b"world").unwrap();

        let job = submit_job_sync(&state, "copy", &[p(&root.join("src"))], Some(&p(&root.join("dest"))), true, "ask").unwrap();
        let id = job["id"].as_str().unwrap().to_string();
        let done = wait_done(&id, 10_000);
        assert_eq!(done["status"], "completed");
        assert_eq!(done["percent"], 100.0);
        assert_eq!(done["done_items"], 1);
        assert_eq!(done["skipped"], 0);
        assert_eq!(fs::read(root.join("dest/src/a.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(root.join("dest/src/sub/b.txt")).unwrap(), b"world");

        // list includes job
        let list = list_jobs_sync();
        assert_eq!(list["active_count"], 0);
        assert!(list["jobs"].as_array().unwrap().iter().any(|j| j["id"] == id));

        // undo / redo
        assert!(undo_last_sync(&state).is_ok());
        assert!(!root.join("dest/src").exists());
        assert!(redo_last_sync(&state).is_ok());
        assert_eq!(fs::read(root.join("dest/src/a.txt")).unwrap(), b"hello");
    }

    #[test]
    fn copy_job_conflicts_ask_skip_keep_both_replace_apply_all() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let state = test_state(root);
        fs::create_dir(root.join("dest")).unwrap();
        fs::write(root.join("one.txt"), b"new-one").unwrap();
        fs::write(root.join("two.txt"), b"new-two").unwrap();
        fs::write(root.join("dest/one.txt"), b"old-one").unwrap();
        fs::write(root.join("dest/two.txt"), b"old-two").unwrap();
        let sources = vec![p(&root.join("one.txt")), p(&root.join("two.txt"))];
        let dest = p(&root.join("dest"));

        // ask -> skip first, keep_both second
        let job = submit_job_sync(&state, "copy", &sources, Some(&dest), true, "ask").unwrap();
        let id = job["id"].as_str().unwrap().to_string();
        let c1 = wait_status(&id, "awaiting_conflict", 5000);
        assert_eq!(c1["pending_conflict"]["name"], "one.txt");
        // pause is rejected while awaiting conflict
        assert!(pause_job_sync(&id).is_err());
        resolve_conflict_sync(&id, "skip", false).unwrap();
        let c2 = wait_status(&id, "awaiting_conflict", 5000);
        assert_eq!(c2["pending_conflict"]["name"], "two.txt");
        resolve_conflict_sync(&id, "keep_both", false).unwrap();
        let done = wait_done(&id, 10_000);
        assert_eq!(done["status"], "completed");
        assert_eq!(done["skipped"], 1);
        assert_eq!(fs::read(root.join("dest/one.txt")).unwrap(), b"old-one");
        assert_eq!(fs::read(root.join("dest/two.txt")).unwrap(), b"old-two");
        assert_eq!(fs::read(root.join("dest/two (1).txt")).unwrap(), b"new-two");

        // ask -> replace with apply_to_all replaces both remaining
        fs::write(root.join("three.txt"), b"new-three").unwrap();
        fs::write(root.join("dest/three.txt"), b"old-three").unwrap();
        fs::write(root.join("dest/one.txt"), b"old-one-2").unwrap();
        let sources2 = vec![p(&root.join("one.txt")), p(&root.join("three.txt"))];
        let job2 = submit_job_sync(&state, "copy", &sources2, Some(&dest), true, "ask").unwrap();
        let id2 = job2["id"].as_str().unwrap().to_string();
        wait_status(&id2, "awaiting_conflict", 5000);
        resolve_conflict_sync(&id2, "replace", true).unwrap();
        let done2 = wait_done(&id2, 10_000);
        assert_eq!(done2["status"], "completed");
        assert_eq!(done2["conflict_policy"], "replace");
        assert_eq!(fs::read(root.join("dest/one.txt")).unwrap(), b"new-one");
        assert_eq!(fs::read(root.join("dest/three.txt")).unwrap(), b"new-three");

        // pre-set skip policy
        fs::write(root.join("four.txt"), b"new-four").unwrap();
        fs::write(root.join("dest/four.txt"), b"old-four").unwrap();
        let job3 = submit_job_sync(&state, "copy", &[p(&root.join("four.txt"))], Some(&dest), true, "skip").unwrap();
        let done3 = wait_done(job3["id"].as_str().unwrap(), 10_000);
        assert_eq!(done3["status"], "completed");
        assert_eq!(done3["skipped"], 1);
        assert_eq!(fs::read(root.join("dest/four.txt")).unwrap(), b"old-four");
    }

    #[test]
    fn move_job_and_delete_job_trash_undo() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let state = test_state(root);
        fs::create_dir(root.join("dest")).unwrap();
        fs::write(root.join("m.txt"), b"move me").unwrap();
        let job = submit_job_sync(&state, "move", &[p(&root.join("m.txt"))], Some(&p(&root.join("dest"))), true, "ask").unwrap();
        let done = wait_done(job["id"].as_str().unwrap(), 10_000);
        assert_eq!(done["status"], "completed");
        assert!(!root.join("m.txt").exists());
        assert_eq!(fs::read(root.join("dest/m.txt")).unwrap(), b"move me");
        assert!(undo_last_sync(&state).is_ok());
        assert!(root.join("m.txt").exists());
        assert!(redo_last_sync(&state).is_ok());
        assert!(!root.join("m.txt").exists());

        // move conflict keep_both
        fs::write(root.join("m.txt"), b"second").unwrap();
        let job2 = submit_job_sync(&state, "move", &[p(&root.join("m.txt"))], Some(&p(&root.join("dest"))), true, "keep_both").unwrap();
        let done2 = wait_done(job2["id"].as_str().unwrap(), 10_000);
        assert_eq!(done2["status"], "completed");
        assert_eq!(fs::read(root.join("dest/m.txt")).unwrap(), b"move me");
        assert_eq!(fs::read(root.join("dest/m (1).txt")).unwrap(), b"second");

        // delete to trash + undo
        let job3 = submit_job_sync(&state, "delete", &[p(&root.join("dest/m.txt"))], None, true, "ask").unwrap();
        let done3 = wait_done(job3["id"].as_str().unwrap(), 10_000);
        assert_eq!(done3["status"], "completed");
        assert!(!root.join("dest/m.txt").exists());
        assert!(undo_last_sync(&state).is_ok());
        assert_eq!(fs::read(root.join("dest/m.txt")).unwrap(), b"move me");

        // permanent delete
        let job4 = submit_job_sync(&state, "delete", &[p(&root.join("dest/m.txt"))], None, false, "ask").unwrap();
        let done4 = wait_done(job4["id"].as_str().unwrap(), 10_000);
        assert_eq!(done4["status"], "completed");
        assert!(!root.join("dest/m.txt").exists());
    }

    #[test]
    fn jobs_validation_and_errors() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let state = test_state(root);
        fs::write(root.join("a.txt"), b"a").unwrap();

        // missing source
        let err = submit_job_sync(&state, "copy", &[p(&root.join("missing.txt"))], Some(&p(root)), true, "ask").unwrap_err();
        assert_eq!(err.0, StatusCode::NOT_FOUND);
        // no sources
        let err = submit_job_sync(&state, "copy", &[], Some(&p(root)), true, "ask").unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        // missing dest
        let err = submit_job_sync(&state, "copy", &[p(&root.join("a.txt"))], None, true, "ask").unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        // dest not found
        let err = submit_job_sync(&state, "copy", &[p(&root.join("a.txt"))], Some(&p(&root.join("nope"))), true, "ask").unwrap_err();
        assert_eq!(err.0, StatusCode::NOT_FOUND);
        // folder into itself
        fs::create_dir(root.join("folder")).unwrap();
        let err = submit_job_sync(&state, "copy", &[p(&root.join("folder"))], Some(&p(&root.join("folder"))), true, "ask").unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        // invalid kind / policy
        assert!(submit_job_sync(&state, "bogus", &[p(&root.join("a.txt"))], Some(&p(root)), true, "ask").is_err());
        assert!(submit_job_sync(&state, "copy", &[p(&root.join("a.txt"))], Some(&p(root)), true, "bogus").is_err());
        // missing job
        assert_eq!(get_job_sync("job-nope").unwrap_err().0, StatusCode::NOT_FOUND);
        assert_eq!(pause_job_sync("job-nope").unwrap_err().0, StatusCode::NOT_FOUND);
        // resolve invalid action (use a real copy into a fresh dest so the job completes)
        fs::create_dir(root.join("out")).unwrap();
        let job = submit_job_sync(&state, "copy", &[p(&root.join("a.txt"))], Some(&p(&root.join("out"))), true, "ask").unwrap();
        let id = job["id"].as_str().unwrap().to_string();
        let _ = wait_done(&id, 5000);
        assert_eq!(resolve_conflict_sync(&id, "bogus", false).unwrap_err().0, StatusCode::BAD_REQUEST);
        assert_eq!(resolve_conflict_sync(&id, "skip", false).unwrap_err().0, StatusCode::CONFLICT);
        // finished jobs cannot be paused
        assert_eq!(pause_job_sync(&id).unwrap_err().0, StatusCode::CONFLICT);
    }

    #[test]
    fn shelf_add_remove_zip_undo_redo_and_copy() {
        let _g = lock();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let state = test_state(root);
        fs::write(root.join("a.txt"), b"aaa").unwrap();
        fs::write(root.join("b.txt"), b"bbb").unwrap();
        fs::create_dir(root.join("out")).unwrap();

        let added = shelf_add_sync(&[p(&root.join("a.txt")), p(&root.join("b.txt")), p(&root.join("a.txt"))]).unwrap();
        assert_eq!(added["count"], 2);
        let again = shelf_add_sync(&[p(&root.join("a.txt"))]).unwrap();
        assert_eq!(again["count"], 2);
        let listed = shelf_list_sync();
        assert_eq!(listed["items"][0]["name"], "a.txt");
        assert_eq!(listed["items"][0]["exists"], true);

        // invalid / missing paths rejected
        assert!(shelf_add_sync(&["relative/x".to_string()]).is_err());
        assert!(shelf_add_sync(&[format!("{}\0x", p(&root.join("a.txt")))]).is_err());
        assert_eq!(shelf_add_sync(&[p(&root.join("nope.txt"))]).unwrap_err().0, StatusCode::NOT_FOUND);
        assert_eq!(shelf_add_sync(&[]).unwrap_err().0, StatusCode::BAD_REQUEST);

        // zip from shelf paths
        let zip = create_zip_archive_sync(&shelf_paths(), &p(&root.join("out")), "bundle").unwrap();
        assert_eq!(zip["success"], true);
        assert_eq!(zip["name"], "bundle.zip");
        assert_eq!(zip["entries"], 2);
        let zip_path = root.join("out/bundle.zip");
        assert!(zip_path.exists());
        let mut archive = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        assert_eq!(archive.len(), 2);
        assert_eq!(archive.by_name("a.txt").unwrap().bytes().count(), 3);

        // collision on explicit name
        assert_eq!(
            create_zip_archive_sync(&shelf_paths(), &p(&root.join("out")), "bundle").unwrap_err().0,
            StatusCode::CONFLICT
        );

        // undo trashes archive, redo rewrites it
        assert!(undo_last_sync(&state).is_ok());
        assert!(!zip_path.exists());
        assert!(redo_last_sync(&state).is_ok());
        assert!(zip_path.exists());
        let archive2 = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        assert_eq!(archive2.len(), 2);
        assert!(undo_last_sync(&state).is_ok());
        assert!(!zip_path.exists());

        // shelf copy job to dest
        fs::create_dir(root.join("dest")).unwrap();
        let job = submit_job_sync(&state, "copy", &shelf_paths(), Some(&p(&root.join("dest"))), true, "ask").unwrap();
        let done = wait_done(job["id"].as_str().unwrap(), 10_000);
        assert_eq!(done["status"], "completed");
        assert_eq!(fs::read(root.join("dest/a.txt")).unwrap(), b"aaa");
        assert_eq!(fs::read(root.join("dest/b.txt")).unwrap(), b"bbb");

        // remove / clear
        let removed = shelf_remove_sync(&[p(&root.join("a.txt"))]).unwrap();
        assert_eq!(removed["count"], 1);
        let cleared = shelf_clear_sync();
        assert_eq!(cleared["count"], 0);
    }

    #[test]
    fn mini_regex_engine_matches_common_patterns() {
        assert_eq!(mini_regex_sub(r"\d+", "file123.txt", "#").unwrap(), "file#.txt");
        assert_eq!(mini_regex_sub(r"(\w+)-(\d+)", "img-42.png", "$2_$1").unwrap(), "42_img.png");
        assert_eq!(mini_regex_sub(r"^IMG_", "IMG_001.JPG", "pic_").unwrap(), "pic_001.JPG");
        assert_eq!(mini_regex_sub(r"\.jpe?g$", "photo.jpeg", ".jpg").unwrap(), "photo.jpg");
        assert_eq!(mini_regex_sub(r"[aeiou]", "banana", "").unwrap(), "bnn");
        assert_eq!(mini_regex_sub(r"[^0-9]+", "a1b2", "-").unwrap(), "-1-2");
        assert_eq!(mini_regex_sub(r"a|b", "cab", "x").unwrap(), "cxx");
        assert!(RxParser::new("(unclosed").parse().is_err());
    }
}
