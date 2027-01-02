//! FastMojoApp Android native core library entrypoint and JNI bindings.

pub mod cleaner;
pub mod cloud;
pub mod config;
pub mod convert_data;
pub(crate) mod convert_data_types;
pub mod convert_docs_media;
pub(crate) mod convert_extract;
pub(crate) mod convert_formats;
pub mod desktop_platform;
pub mod fs_archives;
pub mod fs_index;
pub mod fs_jobs;
pub(crate) mod fs_jobs_util;
pub mod fs_manager;
pub(crate) mod fs_manager_types;
pub mod fs_office;
pub(crate) mod fs_office_types;
pub mod media;
pub(crate) mod media_subtitles;
pub mod party;
pub mod pdf_core;
pub mod pdf_edit;
pub(crate) mod pdf_edit_geom;
pub(crate) mod pdf_edit_redact;
pub mod qr_svg;
pub mod server;
pub mod system;
pub mod transfer;
pub mod vault;
pub(crate) mod vault_types;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use tokio::sync::oneshot;

struct RunningServer {
    port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
    state: system::AppState,
}

static SERVER_SLOT: OnceLock<Mutex<Option<RunningServer>>> = OnceLock::new();
static TOKIO_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

fn slot() -> &'static Mutex<Option<RunningServer>> {
    SERVER_SLOT.get_or_init(|| Mutex::new(None))
}

fn runtime() -> &'static tokio::runtime::Runtime {
    TOKIO_RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to start Tokio runtime")
    })
}

/// Starts the embedded Axum server on `0.0.0.0:<preferred_port>` (falling back to OS port `0`).
pub fn start_local_server(
    root_dir: PathBuf,
    web_dir: Option<PathBuf>,
    preferred_port: u16,
    keep_awake_hook: Option<system::KeepAwakeHook>,
) -> Result<u16, String> {
    start_local_server_with_ocr(root_dir, web_dir, preferred_port, keep_awake_hook, None)
}

/// Starts the embedded Axum server with optional keep-awake and offline OCR platform hooks.
pub fn start_local_server_with_ocr(
    root_dir: PathBuf,
    web_dir: Option<PathBuf>,
    preferred_port: u16,
    keep_awake_hook: Option<system::KeepAwakeHook>,
    pdf_ocr_hook: Option<pdf_core::PdfOcrHook>,
) -> Result<u16, String> {
    start_local_server_with_hooks(
        root_dir,
        web_dir,
        preferred_port,
        keep_awake_hook,
        pdf_ocr_hook,
        None,
    )
}

/// Starts the embedded Axum server with optional keep-awake, OCR, and local MediaStore hooks.
pub fn start_local_server_with_hooks(
    root_dir: PathBuf,
    web_dir: Option<PathBuf>,
    preferred_port: u16,
    keep_awake_hook: Option<system::KeepAwakeHook>,
    pdf_ocr_hook: Option<pdf_core::PdfOcrHook>,
    local_media_hook: Option<media::LocalMediaHook>,
) -> Result<u16, String> {
    let mut guard = slot().lock().map_err(|_| "Server lock poisoned".to_string())?;
    if let Some(existing) = guard.as_ref() {
        return Ok(existing.port);
    }

    let state = system::AppState::new(root_dir, web_dir, keep_awake_hook)
        .map_err(|e| format!("Workspace init error: {e}"))?;
    state.set_pdf_ocr_hook(pdf_ocr_hook);
    state.set_local_media_hook(local_media_hook);
    let state_for_srv = state.clone();
    let app = server::build_app(state_for_srv);
    let (tx, rx) = oneshot::channel::<()>();

    let state_for_port = state.clone();
    let port = runtime().block_on(async move {
        let listener = match tokio::net::TcpListener::bind(("0.0.0.0", preferred_port)).await {
            Ok(l) => l,
            Err(_) => tokio::net::TcpListener::bind(("0.0.0.0", 0))
                .await
                .map_err(|e| format!("Bind failed: {e}"))?,
        };
        let bound_port = listener.local_addr().map_err(|e| e.to_string())?.port();
        state_for_port.inner.parties.set_default_port(bound_port);
        tokio::spawn(async move {
            let make_svc = app.into_make_service_with_connect_info::<SocketAddr>();
            let _ = axum::serve(listener, make_svc)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });
        Ok::<u16, String>(bound_port)
    })?;

    *guard = Some(RunningServer {
        port,
        shutdown_tx: Some(tx),
        state,
    });
    Ok(port)
}

/// Registers an explicit local media file path in the running server for direct Open With launch.
pub fn register_direct_local_file(raw_path: &str) -> Option<(String, String)> {
    let guard = slot().lock().ok()?;
    let srv = guard.as_ref()?;
    media::register_direct_local_file_in_state(&srv.state, raw_path)
}

/// Updates the active LAN IP cached in `/api/health`, Cast, and Movie Party invites.
pub fn update_cached_lan_ip(ip: &str) {
    if let Ok(guard) = slot().lock() {
        if let Some(srv) = guard.as_ref() {
            if let Ok(mut w) = srv.state.inner.local_ip.write() {
                *w = ip.to_string();
            }
        }
    }
}

/// Clears Projector / Keep-Awake state when stopped natively (e.g. notification Stop button)
/// and broadcasts the state change to SSE listeners without re-invoking the JNI callback.
pub fn disable_projector_keep_awake() {
    if let Ok(guard) = slot().lock() {
        if let Some(srv) = guard.as_ref() {
            srv.state.clear_projector_from_native();
        }
    }
}

/// Stops the running embedded Axum server cleanly.
pub fn stop_local_server() {
    let srv_opt = slot().lock().ok().and_then(|mut guard| guard.take());
    if let Some(mut srv) = srv_opt {
        {
            let _guard = srv
                .state
                .inner
                .projector_sync_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            srv.state
                .inner
                .manual_projector_enabled
                .store(false, std::sync::atomic::Ordering::SeqCst);
            srv.state.inner.parties.clear_projector_modes();
            srv.state
                .inner
                .projector_enabled
                .store(false, std::sync::atomic::Ordering::SeqCst);
            srv.state
                .inner
                .keep_awake_active
                .store(false, std::sync::atomic::Ordering::SeqCst);
            (srv.state.inner.keep_awake_hook)(false);
        }
        if let Some(tx) = srv.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

#[cfg(target_os = "android")]
mod android_jni {
    use super::*;
    use jni::objects::{GlobalRef, JClass, JString, JValue};
    use jni::sys::{jboolean, jint, JNI_FALSE, JNI_TRUE};
    use jni::JNIEnv;

    /// Builds a `KeepAwakeHook` backed by a pinned `JavaVM` + `GlobalRef` to `CoreBridge`
    /// so background Tokio threads can invoke `CoreBridge.onProjectorKeepAwakeChanged(boolean)`
    /// without relying on the thread-local system ClassLoader.
    fn build_keep_awake_hook(env: &JNIEnv, class: &JClass) -> Option<system::KeepAwakeHook> {
        let jvm = env.get_java_vm().ok()?;
        let class_ref: GlobalRef = env.new_global_ref(class).ok()?;
        Some(std::sync::Arc::new(move |enabled: bool| {
            if let Ok(mut guard) = jvm.attach_current_thread() {
                let flag: jboolean = if enabled { JNI_TRUE } else { JNI_FALSE };
                if guard
                    .call_static_method(
                        &class_ref,
                        "onProjectorKeepAwakeChanged",
                        "(Z)V",
                        &[JValue::Bool(flag)],
                    )
                    .is_err()
                {
                    let _ = guard.exception_clear();
                }
            }
        }))
    }

    /// Builds a `PdfOcrHook` backed by `JavaVM` + `GlobalRef` to `CoreBridge` calling
    /// `CoreBridge.runOfflineOcr(String): String` on background Tokio worker threads.
    fn build_pdf_ocr_hook(env: &JNIEnv, class: &JClass) -> Option<pdf_core::PdfOcrHook> {
        let jvm = env.get_java_vm().ok()?;
        let class_ref: GlobalRef = env.new_global_ref(class).ok()?;
        Some(std::sync::Arc::new(move |image_path: &std::path::Path| {
            let mut guard = jvm.attach_current_thread().ok()?;
            let jpath = match guard.new_string(image_path.to_string_lossy().as_ref()) {
                Ok(s) => s,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return None;
                }
            };
            let val = match guard.call_static_method(
                &class_ref,
                "runOfflineOcr",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&jpath)],
            ) {
                Ok(v) => v,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return None;
                }
            };
            let jobj = match val.l() {
                Ok(o) => o,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return None;
                }
            };
            if jobj.is_null() {
                return None;
            }
            let jstr = JString::from(jobj);
            let res: Result<String, _> = guard.get_string(&jstr).map(Into::into);
            match res {
                Ok(text) => (!text.trim().is_empty()).then_some(text),
                Err(_) => {
                    let _ = guard.exception_clear();
                    None
                }
            }
        }))
    }

    /// Builds a `LocalMediaHook` delegating folder browsing and FD opens to `CoreBridge` via JNI.
    fn build_local_media_hook(env: &JNIEnv, class: &JClass) -> Option<media::LocalMediaHook> {
        // jni 0.21 JavaVM is not Clone, so share it across hook closures via Arc.
        let jvm = std::sync::Arc::new(env.get_java_vm().ok()?);
        let class_ref: GlobalRef = env.new_global_ref(class).ok()?;

        let jvm_f = std::sync::Arc::clone(&jvm);
        let ref_f = class_ref.clone();
        let list_folders = std::sync::Arc::new(move || -> String {
            let Ok(mut guard) = jvm_f.attach_current_thread() else {
                return r#"{"supported":false,"permission_required":false,"folders":[]}"#.to_string();
            };
            let val = match guard.call_static_method(
                &ref_f,
                "listLocalMediaFolders",
                "()Ljava/lang/String;",
                &[],
            ) {
                Ok(v) => v,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return r#"{"supported":false,"permission_required":false,"folders":[]}"#.to_string();
                }
            };
            let Ok(jobj) = val.l() else {
                let _ = guard.exception_clear();
                return r#"{"supported":false,"permission_required":false,"folders":[]}"#.to_string();
            };
            if jobj.is_null() {
                return r#"{"supported":false,"permission_required":false,"folders":[]}"#.to_string();
            }
            let jstr = JString::from(jobj);
            let res: Result<String, _> = guard.get_string(&jstr).map(Into::into);
            res.unwrap_or_else(|_| {
                let _ = guard.exception_clear();
                r#"{"supported":false,"permission_required":false,"folders":[]}"#.to_string()
            })
        });

        let jvm_i = std::sync::Arc::clone(&jvm);
        let ref_i = class_ref.clone();
        let list_items = std::sync::Arc::new(move |folder_id: &str| -> String {
            let Ok(mut guard) = jvm_i.attach_current_thread() else {
                return r#"{"folder_id":"","folder_name":"","items":[]}"#.to_string();
            };
            let Ok(jfid) = guard.new_string(folder_id) else {
                let _ = guard.exception_clear();
                return r#"{"folder_id":"","folder_name":"","items":[]}"#.to_string();
            };
            let val = match guard.call_static_method(
                &ref_i,
                "listLocalMediaFolderItems",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&jfid)],
            ) {
                Ok(v) => v,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return r#"{"folder_id":"","folder_name":"","items":[]}"#.to_string();
                }
            };
            let Ok(jobj) = val.l() else {
                let _ = guard.exception_clear();
                return r#"{"folder_id":"","folder_name":"","items":[]}"#.to_string();
            };
            if jobj.is_null() {
                return r#"{"folder_id":"","folder_name":"","items":[]}"#.to_string();
            }
            let jstr = JString::from(jobj);
            let res: Result<String, _> = guard.get_string(&jstr).map(Into::into);
            res.unwrap_or_else(|_| {
                let _ = guard.exception_clear();
                r#"{"folder_id":"","folder_name":"","items":[]}"#.to_string()
            })
        });

        let jvm_fd = std::sync::Arc::clone(&jvm);
        let ref_fd = class_ref.clone();
        let open_fd = std::sync::Arc::new(move |item_id: &str| -> i32 {
            let Ok(mut guard) = jvm_fd.attach_current_thread() else {
                return -1;
            };
            let Ok(jiid) = guard.new_string(item_id) else {
                let _ = guard.exception_clear();
                return -1;
            };
            match guard.call_static_method(
                &ref_fd,
                "openLocalMediaFd",
                "(Ljava/lang/String;)I",
                &[JValue::Object(&jiid)],
            ) {
                Ok(v) => v.i().unwrap_or(-1),
                Err(_) => {
                    let _ = guard.exception_clear();
                    -1
                }
            }
        });

        let jvm_s = std::sync::Arc::clone(&jvm);
        let ref_s = class_ref.clone();
        let list_sidecars = std::sync::Arc::new(move |item_id: &str| -> String {
            let empty = r#"{"media_name":"","sidecars":[]}"#.to_string();
            let Ok(mut guard) = jvm_s.attach_current_thread() else {
                return empty;
            };
            let Ok(jiid) = guard.new_string(item_id) else {
                let _ = guard.exception_clear();
                return empty;
            };
            let val = match guard.call_static_method(
                &ref_s,
                "listLocalMediaSidecars",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&jiid)],
            ) {
                Ok(v) => v,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return empty;
                }
            };
            let Ok(jobj) = val.l() else {
                let _ = guard.exception_clear();
                return empty;
            };
            if jobj.is_null() {
                return empty;
            }
            let jstr = JString::from(jobj);
            let res: Result<String, _> = guard.get_string(&jstr).map(Into::into);
            res.unwrap_or_else(|_| {
                let _ = guard.exception_clear();
                empty
            })
        });

        let jvm_t = std::sync::Arc::clone(&jvm);
        let ref_t = class_ref.clone();
        let get_thumb = std::sync::Arc::new(move |item_id: &str| -> Vec<u8> {
            let Ok(mut guard) = jvm_t.attach_current_thread() else {
                return Vec::new();
            };
            let Ok(jiid) = guard.new_string(item_id) else {
                let _ = guard.exception_clear();
                return Vec::new();
            };
            let val = match guard.call_static_method(
                &ref_t,
                "getLocalMediaThumb",
                "(Ljava/lang/String;)[B",
                &[JValue::Object(&jiid)],
            ) {
                Ok(v) => v,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return Vec::new();
                }
            };
            let Ok(jobj) = val.l() else {
                let _ = guard.exception_clear();
                return Vec::new();
            };
            if jobj.is_null() {
                return Vec::new();
            }
            let jarr = jni::objects::JByteArray::from(jobj);
            guard.convert_byte_array(&jarr).unwrap_or_else(|_| {
                let _ = guard.exception_clear();
                Vec::new()
            })
        });

        let jvm_p = std::sync::Arc::clone(&jvm);
        let ref_p = class_ref.clone();
        let request_permission = std::sync::Arc::new(move || {
            if let Ok(mut guard) = jvm_p.attach_current_thread() {
                if guard
                    .call_static_method(&ref_p, "requestLocalMediaPermission", "()V", &[])
                    .is_err()
                {
                    let _ = guard.exception_clear();
                }
            }
        });

        let jvm_fav = std::sync::Arc::clone(&jvm);
        let ref_fav = class_ref.clone();
        let set_favorite = std::sync::Arc::new(move |item_id: &str, favorite: bool| -> String {
            let fallback = r#"{"ok":false,"supported":false,"confirmation_required":false}"#.to_string();
            let Ok(mut guard) = jvm_fav.attach_current_thread() else {
                return fallback;
            };
            let Ok(jiid) = guard.new_string(item_id) else {
                let _ = guard.exception_clear();
                return fallback;
            };
            let flag: u8 = if favorite { 1 } else { 0 };
            let val = match guard.call_static_method(
                &ref_fav,
                "setLocalMediaFavorite",
                "(Ljava/lang/String;Z)Ljava/lang/String;",
                &[JValue::Object(&jiid), JValue::Bool(flag)],
            ) {
                Ok(v) => v,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return fallback;
                }
            };
            let Ok(jobj) = val.l() else {
                let _ = guard.exception_clear();
                return fallback;
            };
            if jobj.is_null() {
                return fallback;
            }
            let jstr = JString::from(jobj);
            let res: Result<String, _> = guard.get_string(&jstr).map(Into::into);
            res.unwrap_or_else(|_| {
                let _ = guard.exception_clear();
                fallback
            })
        });

        let jvm_st = std::sync::Arc::clone(&jvm);
        let ref_st = class_ref.clone();
        let system_trash_list = std::sync::Arc::new(move || -> String {
            let fallback = r#"{"supported":false,"items":[]}"#.to_string();
            let Ok(mut guard) = jvm_st.attach_current_thread() else {
                return fallback;
            };
            let val = match guard.call_static_method(
                &ref_st,
                "listLocalSystemTrash",
                "()Ljava/lang/String;",
                &[],
            ) {
                Ok(v) => v,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return fallback;
                }
            };
            let Ok(jobj) = val.l() else {
                let _ = guard.exception_clear();
                return fallback;
            };
            if jobj.is_null() {
                return fallback;
            }
            let jstr = JString::from(jobj);
            let res: Result<String, _> = guard.get_string(&jstr).map(Into::into);
            res.unwrap_or_else(|_| {
                let _ = guard.exception_clear();
                fallback
            })
        });

        let jvm_ta = std::sync::Arc::clone(&jvm);
        let ref_ta = class_ref.clone();
        let system_trash_action = std::sync::Arc::new(
            move |action: &str, ids_json: &str| -> String {
                let fallback = r#"{"ok":false,"supported":false,"confirmation_required":false}"#.to_string();
                let Ok(mut guard) = jvm_ta.attach_current_thread() else {
                    return fallback;
                };
                let Ok(jaction) = guard.new_string(action) else {
                    let _ = guard.exception_clear();
                    return fallback;
                };
                let Ok(jids) = guard.new_string(ids_json) else {
                    let _ = guard.exception_clear();
                    return fallback;
                };
                let val = match guard.call_static_method(
                    &ref_ta,
                    "runLocalMediaTrashAction",
                    "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&jaction), JValue::Object(&jids)],
                ) {
                    Ok(v) => v,
                    Err(_) => {
                        let _ = guard.exception_clear();
                        return fallback;
                    }
                };
                let Ok(jobj) = val.l() else {
                    let _ = guard.exception_clear();
                    return fallback;
                };
                if jobj.is_null() {
                    return fallback;
                }
                let jstr = JString::from(jobj);
                let res: Result<String, _> = guard.get_string(&jstr).map(Into::into);
                res.unwrap_or_else(|_| {
                    let _ = guard.exception_clear();
                    fallback
                })
            },
        );

        let jvm_np = std::sync::Arc::clone(&jvm);
        let ref_np = class_ref.clone();
        let notify_paths = std::sync::Arc::new(move |paths_json: &str| -> String {
            let fallback = r#"{"ok":false,"count":0}"#.to_string();
            let Ok(mut guard) = jvm_np.attach_current_thread() else {
                return fallback;
            };
            let Ok(jpaths) = guard.new_string(paths_json) else {
                let _ = guard.exception_clear();
                return fallback;
            };
            let val = match guard.call_static_method(
                &ref_np,
                "notifyLocalMediaPaths",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&jpaths)],
            ) {
                Ok(v) => v,
                Err(_) => {
                    let _ = guard.exception_clear();
                    return fallback;
                }
            };
            let Ok(jobj) = val.l() else {
                let _ = guard.exception_clear();
                return fallback;
            };
            if jobj.is_null() {
                return fallback;
            }
            let jstr = JString::from(jobj);
            let res: Result<String, _> = guard.get_string(&jstr).map(Into::into);
            res.unwrap_or_else(|_| {
                let _ = guard.exception_clear();
                fallback
            })
        });

        Some(media::LocalMediaHook {
            list_folders,
            list_items,
            open_fd,
            request_permission,
            list_sidecars,
            get_thumb,
            set_favorite,
            system_trash_list,
            system_trash_action,
            notify_paths,
        })
    }

    #[no_mangle]
    pub extern "system" fn Java_com_fastmojo_app_CoreBridge_startServer(
        mut env: JNIEnv,
        class: JClass,
        root_dir: JString,
        web_dir: JString,
        preferred_port: jint,
    ) -> jint {
        if root_dir.is_null() {
            return -1;
        }
        let root: String = match env.get_string(&root_dir) {
            Ok(s) => s.into(),
            Err(_) => {
                let _ = env.exception_clear();
                return -1;
            }
        };
        if root.trim().is_empty() {
            return -1;
        }

        let web: String = if web_dir.is_null() {
            String::new()
        } else {
            match env.get_string(&web_dir) {
                Ok(s) => s.into(),
                Err(_) => {
                    let _ = env.exception_clear();
                    String::new()
                }
            }
        };
        let web_opt = if web.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(web))
        };

        let port_u16 = u16::try_from(preferred_port).unwrap_or(8765);
        let hook = build_keep_awake_hook(&env, &class);
        let ocr_hook = build_pdf_ocr_hook(&env, &class);
        let local_media_hook = build_local_media_hook(&env, &class);
        match start_local_server_with_hooks(
            PathBuf::from(root),
            web_opt,
            port_u16,
            hook,
            ocr_hook,
            local_media_hook,
        ) {
            Ok(p) => p as jint,
            Err(_) => -1,
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_fastmojo_app_CoreBridge_stopServer(
        _env: JNIEnv,
        _class: JClass,
    ) {
        stop_local_server();
    }

    #[no_mangle]
    pub extern "system" fn Java_com_fastmojo_app_CoreBridge_setLanIp(
        mut env: JNIEnv,
        _class: JClass,
        ip: JString,
    ) {
        if ip.is_null() {
            return;
        }
        match env.get_string(&ip) {
            Ok(s) => {
                let ip_str: String = s.into();
                update_cached_lan_ip(&ip_str);
            }
            Err(_) => {
                let _ = env.exception_clear();
            }
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_fastmojo_app_CoreBridge_disableProjectorKeepAwake(
        _env: JNIEnv,
        _class: JClass,
    ) {
        disable_projector_keep_awake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex as StdMutex};

    #[test]
    fn server_lifecycle_updates_lan_ip_projector_state_and_releases_on_stop() {
        let dir = tempfile::tempdir().unwrap();
        let events: Arc<StdMutex<Vec<bool>>> = Arc::new(StdMutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);
        let hook: system::KeepAwakeHook = Arc::new(move |enabled| {
            events_cb.lock().unwrap().push(enabled);
        });

        let port = start_local_server(dir.path().to_path_buf(), None, 0, Some(hook)).unwrap();
        assert!(port > 0);

        update_cached_lan_ip("192.168.1.42");
        let mut sse_rx = {
            let guard = slot().lock().unwrap();
            let srv = guard.as_ref().unwrap();
            assert_eq!(*srv.state.inner.local_ip.read().unwrap(), "192.168.1.42");
            let rx = srv.state.inner.events_tx.subscribe();
            srv.state.set_projector_state(true, true);
            assert!(srv.state.inner.projector_enabled.load(Ordering::SeqCst));
            assert!(srv.state.inner.keep_awake_active.load(Ordering::SeqCst));
            rx
        };

        // Native notification stop clears Rust projector/keep_awake flags & emits SSE without hook recursion.
        disable_projector_keep_awake();
        {
            let guard = slot().lock().unwrap();
            let srv = guard.as_ref().unwrap();
            assert!(!srv.state.inner.projector_enabled.load(Ordering::SeqCst));
            assert!(!srv.state.inner.keep_awake_active.load(Ordering::SeqCst));
        }
        let first_evt = sse_rx.try_recv().unwrap();
        let second_evt = sse_rx.try_recv().unwrap();
        assert!(first_evt.contains("\"type\":\"projector\"") && first_evt.contains("\"enabled\":true"));
        assert!(second_evt.contains("\"type\":\"projector\"") && second_evt.contains("\"enabled\":false"));
        assert_eq!(events.lock().unwrap().as_slice(), &[true]);

        stop_local_server();
        assert!(slot().lock().unwrap().is_none());
        assert_eq!(events.lock().unwrap().as_slice(), &[true, false]);
    }
}
