//! FastMojoApp Android native core library entrypoint and JNI bindings.

pub mod config;
pub mod server;
pub mod system;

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
    let mut guard = slot().lock().map_err(|_| "Server lock poisoned".to_string())?;
    if let Some(existing) = guard.as_ref() {
        return Ok(existing.port);
    }

    let state = system::AppState::new(root_dir, web_dir, keep_awake_hook)
        .map_err(|e| format!("Workspace init error: {e}"))?;
    let app = server::build_app(state.clone());
    let (tx, rx) = oneshot::channel::<()>();

    let port = runtime().block_on(async move {
        let listener = match tokio::net::TcpListener::bind(("0.0.0.0", preferred_port)).await {
            Ok(l) => l,
            Err(_) => tokio::net::TcpListener::bind(("0.0.0.0", 0))
                .await
                .map_err(|e| format!("Bind failed: {e}"))?,
        };
        let bound_port = listener.local_addr().map_err(|e| e.to_string())?.port();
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

/// Stops the running embedded Axum server cleanly.
pub fn stop_local_server() {
    if let Ok(mut guard) = slot().lock() {
        if let Some(mut srv) = guard.take() {
            (srv.state.inner.keep_awake_hook)(false);
            if let Some(tx) = srv.shutdown_tx.take() {
                let _ = tx.send(());
            }
        }
    }
}

#[cfg(target_os = "android")]
mod android_jni {
    use super::*;
    use jni::objects::{JClass, JString};
    use jni::sys::jint;
    use jni::JNIEnv;

    #[no_mangle]
    pub extern "system" fn Java_com_fastmojo_app_CoreBridge_startServer(
        mut env: JNIEnv,
        _class: JClass,
        root_dir: JString,
        web_dir: JString,
        preferred_port: jint,
    ) -> jint {
        let root: String = env.get_string(&root_dir).map(Into::into).unwrap_or_default();
        let web: String = env.get_string(&web_dir).map(Into::into).unwrap_or_default();
        let web_opt = if web.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(web))
        };
        let port_u16 = u16::try_from(preferred_port).unwrap_or(8765);
        match start_local_server(PathBuf::from(root), web_opt, port_u16, None) {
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
        if let Ok(s) = env.get_string(&ip) {
            let ip_str: String = s.into();
            update_cached_lan_ip(&ip_str);
        }
    }
}
