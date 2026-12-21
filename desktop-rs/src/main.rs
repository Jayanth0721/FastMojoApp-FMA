#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod mpv_player;

use std::path::PathBuf;

use fastmojo_core::desktop_platform::{windows_keep_awake_hook, windows_ocr_hook};
use mpv_player::MpvController;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

fn resolve_base_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_web_dir(base_dir: &PathBuf) -> Option<PathBuf> {
    let candidates = [
        base_dir.join("frontend/dist/public"),
        base_dir.join("web"),
        PathBuf::from("frontend/dist/public"),
        PathBuf::from("frontend/target/dx/fastmojo-ui/release/web/public"),
    ];
    candidates
        .into_iter()
        .find(|p| p.join("index.html").is_file())
}

fn main() {
    // Allow the soft synthesized startup chime and multi-track WebView audio in WebView2.
    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--autoplay-policy=no-user-gesture-required --enable-blink-features=AudioVideoTracks",
        );
    }

    let base_dir = resolve_base_dir();
    let web_dir = resolve_web_dir(&base_dir);
    let port = fastmojo_core::start_local_server_with_hooks(
        base_dir,
        web_dir,
        8000,
        Some(windows_keep_awake_hook()),
        Some(windows_ocr_hook()),
        None,
    )
    .expect("Failed to start FastMojoApp local core");

    let (initial_url, window_title) = match std::env::args().nth(1) {
        Some(arg) => match fastmojo_core::register_direct_local_file(&arg) {
            Some((item_id, name)) => (
                format!("http://127.0.0.1:{port}/media?open_local={item_id}"),
                format!("FastMojoApp - {name}"),
            ),
            None => (
                format!("http://127.0.0.1:{port}/"),
                "FastMojoApp - 3-in-1 Media, Converter & Vault".to_string(),
            ),
        },
        None => (
            format!("http://127.0.0.1:{port}/"),
            "FastMojoApp - 3-in-1 Media, Converter & Vault".to_string(),
        ),
    };

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title(&window_title)
        .with_inner_size(LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(LogicalSize::new(960.0, 640.0))
        .build(&event_loop)
        .expect("Failed to create desktop window");

    let mpv = MpvController::default();
    let mpv_ipc = mpv.clone();
    let mpv_close = mpv.clone();
    let _webview = WebViewBuilder::new()
        .with_url(&initial_url)
        .with_background_color((11, 15, 25, 255))
        .with_ipc_handler(move |req| {
            let body = req.body();
            let Ok(msg) = serde_json::from_str::<serde_json::Value>(body) else {
                return;
            };
            match msg.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                "native_player_open" => {
                    if let Some(url) = msg.get("url").and_then(|v| v.as_str()) {
                        let pos = msg.get("positionSec").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        let _ = mpv_ipc.open(url, pos);
                    }
                }
                "native_player_control" => {
                    let action = msg.get("action").and_then(|v| v.as_str()).unwrap_or("");
                    let val = msg.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    mpv_ipc.control(action, val);
                }
                _ => {}
            }
        })
        .build(&window)
        .expect("Failed to initialize WebView2");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            mpv_close.control("close", 0.0);
            fastmojo_core::stop_local_server();
            *control_flow = ControlFlow::Exit;
        }
    });
}
