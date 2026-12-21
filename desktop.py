"""FastMojoApp Desktop Wrapper.

Launches the FastAPI backend in a background thread and opens a native PyWebView window.
"""

import os
import shutil
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
import webbrowser
from pathlib import Path

import uvicorn
import webview

from app import app as fastapi_app

BASE_DIR = (
    Path(sys.executable).resolve().parent
    if getattr(sys, "frozen", False)
    else Path(__file__).resolve().parent
)


def find_free_port() -> int:
    """Find an available TCP port on localhost."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        sock.listen(1)
        return int(sock.getsockname()[1])


def get_preferred_port(preferred: int = 8000) -> int:
    """Try to bind to preferred port (8000) first, or fallback to free port."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        try:
            sock.bind(("127.0.0.1", preferred))
            return preferred
        except OSError:
            pass
    return find_free_port()


def start_server(port: int) -> None:
    """Run the FastAPI uvicorn server in a daemon thread."""
    if sys.stdout is None:
        sys.stdout = open(os.devnull, "w", encoding="utf-8")
    if sys.stderr is None:
        sys.stderr = open(os.devnull, "w", encoding="utf-8")
    uvicorn.run(fastapi_app, host="0.0.0.0", port=port, log_level="warning", log_config=None)


def wait_for_server(port: int, timeout: float = 30.0) -> bool:
    """Poll ``/api/health`` until the backend responds or ``timeout`` expires."""
    deadline = time.time() + timeout
    url = f"http://127.0.0.1:{port}/api/health"
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=1) as resp:
                if resp.status == 200:
                    return True
        except (urllib.error.URLError, ConnectionRefusedError, OSError):
            time.sleep(0.05)
    return False


def resolve_initial_launch(port: int, argv: list[str] | None = None) -> tuple[str, str]:
    """Return ``(url, window_title)``, opening directly into Media Player when given a file path."""
    args = argv if argv is not None else sys.argv[1:]
    default_url = f"http://127.0.0.1:{port}/"
    default_title = "FastMojoApp - 3-in-1 Media, Converter & Vault"
    for arg in args:
        if not arg or arg.startswith("-"):
            continue
        try:
            from backend.services.media import register_direct_local_file

            item = register_direct_local_file(arg)
        except Exception:
            item = None
        if item:
            return (
                f"http://127.0.0.1:{port}/media?open_local={item['id']}",
                f"FastMojoApp - {item['name']}",
            )
    return default_url, default_title


def main() -> None:
    os.environ.setdefault("FASTMOJO_DESKTOP_LAN_LOCK", "1")
    # Allow the soft synthesized startup chime and multi-track WebView audio in WebView2.
    os.environ.setdefault(
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "--autoplay-policy=no-user-gesture-required --enable-blink-features=AudioVideoTracks",
    )
    port = get_preferred_port(8000)
    server_thread = threading.Thread(target=start_server, args=(port,), daemon=True)
    server_thread.start()

    if not wait_for_server(port):
        print("ERROR: FastAPI server failed to start within timeout.", file=sys.stderr)
        sys.exit(1)

    url, title = resolve_initial_launch(port)
    print(f"FastMojoApp local backend ready on {url}")
    print("Launching native desktop application window...")

    try:
        webview.create_window(
            title,
            url,
            width=1440,
            height=900,
            min_size=(960, 640),
            resizable=True,
            text_select=True,
            background_color="#0B0F19",
        )
        webview.start(debug=False)
    except Exception as exc:
        print(f"PyWebView unavailable ({exc}); launching browser app window...", file=sys.stderr)
        _launch_app_window(url)
    finally:
        try:
            from backend.services.party import set_manual_projector_mode

            set_manual_projector_mode(False)
        except Exception:
            pass


def _launch_app_window(url: str) -> None:
    """Fallback to Edge/Chrome --app mode (or default browser) if PyWebView cannot start."""
    profile_dir = BASE_DIR / ".app_profile"
    profile_dir.mkdir(parents=True, exist_ok=True)
    candidates = [
        shutil.which("msedge"),
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        shutil.which("chrome"),
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ]
    for browser in candidates:
        if browser and Path(browser).exists():
            proc = subprocess.Popen([
                browser,
                f"--app={url}",
                f"--user-data-dir={profile_dir}",
                "--guest",
                "--disable-features=msEdgeImplicitSignIn",
                "--no-first-run",
                "--no-default-browser-check",
            ])
            proc.wait()
            return
    webbrowser.open(url)
    try:
        while True:
            time.sleep(1.0)
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
