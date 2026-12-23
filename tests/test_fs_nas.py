"""Offline-fast NAS / WebDAV integration tests (Module 10, Phase C).

Uses a stdlib mock WebDAV server (PROPFIND Depth 0/1, GET/Range, PUT) so every
test stays local, deterministic, and fast.
"""

from __future__ import annotations

import base64
import json
import os
import socket
import tempfile
import threading
import time
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app
import backend.services.cloud as cloud_svc
from backend.services import fs_manager


AUTH_OK = "Basic " + base64.b64encode(b"nasuser:naspass").decode("ascii")


class MockWebdavState:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.files: dict[str, bytes | None] = {
            "/": None,
            "/Archive": None,
            "/Movies": None,
            "/Movies/Test Clip.mp4": b"REAL-WEBDAV-BINARY-STREAM-0123456789",
            "/notes.txt": b"hello from nas",
            "/big.txt": b"x" * 2500,
            "/blob.bin": b"\x00\x01\x02binary",
            "/.hidden": b"secret",
        }
        self.expected_auth: str | None = AUTH_OK
        self.huge = False
        self.delay = 0.0
        self.active = 0
        self.max_active = 0
        self.requests: list[tuple[str, str, str, str]] = []

    def child_paths(self, remote_dir: str) -> list[str]:
        base = "/" if remote_dir == "/" else remote_dir.rstrip("/") + "/"
        out: list[str] = []
        for p in self.files:
            if p == remote_dir or p == "/":
                continue
            if p.startswith(base) and "/" not in p[len(base):]:
                out.append(p)
        return sorted(out)


def _make_handler(state: MockWebdavState):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):  # noqa: A003 - silence test server
            return

        def _begin(self) -> None:
            with state.lock:
                state.active += 1
                if state.active > state.max_active:
                    state.max_active = state.active

        def _end(self) -> None:
            with state.lock:
                state.active -= 1

        def _send(self, status: int, body: bytes = b"", headers: dict[str, str] | None = None) -> None:
            self.send_response(status)
            for k, v in (headers or {}).items():
                self.send_header(k, v)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)

        def _remote(self) -> str:
            raw = urllib.parse.urlsplit(self.path).path
            if raw.startswith("/dav"):
                raw = raw[4:]
            raw = urllib.parse.unquote(raw)
            if not raw.startswith("/"):
                raw = "/" + raw
            if raw != "/":
                raw = raw.rstrip("/")
            return raw or "/"

        def _authorized(self) -> bool:
            auth = self.headers.get("Authorization", "")
            with state.lock:
                state.requests.append((self.command, self._remote(), self.headers.get("Depth", ""), auth))
                expected = state.expected_auth
            if expected is None:
                return True
            return auth == expected

        def _delay(self) -> None:
            delay = state.delay
            if delay > 0:
                time.sleep(delay)

        def do_PROPFIND(self):  # noqa: N802
            self._begin()
            try:
                if not self._authorized():
                    self._send(401, b"Unauthorized")
                    return
                self._delay()
                remote = self._remote()
                with state.lock:
                    exists = remote in state.files
                    huge = state.huge
                    files_snapshot = dict(state.files)
                if not exists:
                    self._send(404, b"Not found")
                    return
                depth = self.headers.get("Depth", "0")
                href_base = "/dav" + ("" if remote == "/" else urllib.parse.quote(remote))
                responses = []
                if huge:
                    body = (
                        '<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">'
                        + ("x" * (2 * 1024 * 1024 + 4096))
                        + "</D:multistatus>"
                    ).encode("utf-8")
                    self._send(207, body, {"Content-Type": "application/xml; charset=utf-8"})
                    return

                def resp_xml(path: str, is_dir: bool, payload: bytes | None, href: str) -> str:
                    lock = "<D:collection/>" if is_dir else ""
                    size = "" if is_dir else f"<D:getcontentlength>{len(payload or b'')}</D:getcontentlength>"
                    modified = (
                        ""
                        if is_dir
                        else "<D:getlastmodified>Mon, 14 Dec 2026 06:00:00 GMT</D:getlastmodified>"
                    )
                    return (
                        f"<D:response><D:href>{href}</D:href><D:propstat><D:prop>"
                        f"<D:resourcetype>{lock}</D:resourcetype>{size}{modified}"
                        "</D:prop></D:propstat></D:response>"
                    )

                is_root_or_dir = files_snapshot.get(remote) is None
                responses.append(
                    resp_xml(remote, is_root_or_dir, files_snapshot.get(remote), href_base + ("/" if is_root_or_dir else ""))
                )
                if depth != "0":
                    for child in state.child_paths(remote):
                        child_val = files_snapshot.get(child)
                        child_dir = child_val is None
                        child_href = "/dav" + urllib.parse.quote(child) + ("/" if child_dir else "")
                        responses.append(resp_xml(child, child_dir, child_val, child_href))
                xml = (
                    '<?xml version="1.0" encoding="utf-8"?>'
                    '<D:multistatus xmlns:D="DAV:">' + "".join(responses) + "</D:multistatus>"
                ).encode("utf-8")
                self._send(207, xml, {"Content-Type": "application/xml; charset=utf-8"})
            finally:
                self._end()

        def do_GET(self):  # noqa: N802
            self._begin()
            try:
                if not self._authorized():
                    self._send(401, b"Unauthorized")
                    return
                self._delay()
                remote = self._remote()
                with state.lock:
                    payload = state.files.get(remote)
                if payload is None:
                    self._send(404, b"Not found")
                    return
                ctype = "video/mp4" if remote.lower().endswith(".mp4") else "application/octet-stream"
                if remote.lower().endswith(".txt"):
                    ctype = "text/plain; charset=utf-8"
                range_header = self.headers.get("Range", "")
                if range_header.startswith("bytes=") and "-" in range_header:
                    try:
                        start_s, end_s = range_header[6:].split("-", 1)
                        start = int(start_s) if start_s else 0
                        end = int(end_s) if end_s else len(payload) - 1
                    except ValueError:
                        start, end = 0, len(payload) - 1
                    end = min(end, len(payload) - 1)
                    if start <= end:
                        chunk = payload[start: end + 1]
                        self._send(
                            206,
                            chunk,
                            {
                                "Content-Type": ctype,
                                "Accept-Ranges": "bytes",
                                "Content-Range": f"bytes {start}-{end}/{len(payload)}",
                            },
                        )
                        return
                self._send(200, payload, {"Content-Type": ctype, "Accept-Ranges": "bytes"})
            finally:
                self._end()

        def do_PUT(self):  # noqa: N802
            self._begin()
            try:
                if not self._authorized():
                    self._send(401, b"Unauthorized")
                    return
                self._delay()
                length = int(self.headers.get("Content-Length", "0") or "0")
                body = self.rfile.read(length) if length else b""
                remote = self._remote()
                with state.lock:
                    state.files[remote] = body
                self._send(201, b"", {"Content-Type": "text/plain"})
            finally:
                self._end()

        def do_HEAD(self):  # noqa: N802
            self._send(404, b"")

    return Handler


class TestFsNasWebdav(unittest.TestCase):
    def setUp(self):
        fs_manager.reset_journal()
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        self.uploads = self.root / "uploads"
        self.uploads.mkdir()
        self.dest = self.root / "downloaded"
        self.dest.mkdir()

        self.state = MockWebdavState()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _make_handler(self.state))
        self.server.daemon_threads = True
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.base_url = f"http://127.0.0.1:{self.server.server_port}/dav"

        closed = socket.socket()
        closed.bind(("127.0.0.1", 0))
        closed_port = closed.getsockname()[1]
        closed.close()
        self.offline_url = f"http://127.0.0.1:{closed_port}/dav"

        self.patch_config = patch.object(cloud_svc, "CONFIG_FILE", self.root / "cloud_configs.json")
        self.patch_uploads = patch.object(cloud_svc, "UPLOAD_DIR", self.uploads)
        self.patch_config.start()
        self.patch_uploads.start()
        cloud_svc.save_raw_configs(
            [
                {
                    "provider": "webdav",
                    "name": "Lab NAS",
                    "config_type": "webdav",
                    "url": self.base_url,
                    "username": "nasuser",
                    "password": "naspass",
                    "path": "/",
                    "enabled": True,
                    "last_synced": None,
                },
                {
                    "provider": "disabled_nas",
                    "name": "Disabled NAS",
                    "config_type": "webdav",
                    "url": self.base_url,
                    "username": "nasuser",
                    "password": "naspass",
                    "path": "/",
                    "enabled": False,
                    "last_synced": None,
                },
                {
                    "provider": "empty_nas",
                    "name": "Empty NAS",
                    "config_type": "webdav",
                    "url": "",
                    "username": "",
                    "password": "",
                    "path": "/",
                    "enabled": True,
                    "last_synced": None,
                },
                {
                    "provider": "offline_nas",
                    "name": "Offline NAS",
                    "config_type": "webdav",
                    "url": self.offline_url,
                    "username": "nasuser",
                    "password": "naspass",
                    "path": "/",
                    "enabled": True,
                    "last_synced": None,
                },
                {
                    "provider": "noauth_nas",
                    "name": "Open NAS",
                    "config_type": "webdav",
                    "url": self.base_url,
                    "username": "",
                    "password": "",
                    "path": "/",
                    "enabled": True,
                    "last_synced": None,
                },
                {
                    "provider": "google_drive",
                    "name": "Google Drive",
                    "config_type": "google_drive",
                    "url": "https://drive.google.com",
                    "username": "",
                    "password": "",
                    "path": "/FastMojoApp",
                    "enabled": True,
                    "last_synced": None,
                },
            ]
        )
        self.client = TestClient(fastmojo_app.app)

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=2)
        self.patch_uploads.stop()
        self.patch_config.stop()
        self.tmp.cleanup()
        fs_manager.reset_journal()

    # ---- roots + cloud endpoints ----

    def test_roots_surface_enabled_webdav_shares_only(self):
        r = self.client.get("/api/fs/roots")
        self.assertEqual(r.status_code, 200)
        nas = [x for x in r.json()["roots"] if x["kind"] == "nas"]
        by_id = {x["id"]: x for x in nas}
        self.assertIn("nas:webdav", by_id)
        self.assertEqual(by_id["nas:webdav"]["name"], "Lab NAS")
        self.assertEqual(by_id["nas:webdav"]["path"], "nas://webdav/")
        self.assertNotIn("nas:disabled_nas", by_id)
        self.assertNotIn("nas:empty_nas", by_id)
        self.assertNotIn("nas:google_drive", by_id)
        self.assertIn("nas:offline_nas", by_id)

    def test_cloud_browse_webdav_parses_dirs_first_and_percent_decoded_names(self):
        r = self.client.get("/api/cloud/browse/webdav", params={"path": "/"})
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertFalse(body["offline"])
        self.assertIsNone(body.get("error"))
        files = body["files"]
        self.assertEqual([f["name"] for f in files[:2]], ["Archive", "Movies"])
        self.assertTrue(all(f["is_dir"] for f in files[:2]))
        names = [f["name"] for f in files]
        self.assertIn("Test Clip.mp4", [f["name"] for f in self.client.get(
            "/api/cloud/browse/webdav", params={"path": "/Movies"}
        ).json()["files"]])
        movies = self.client.get("/api/cloud/browse/webdav", params={"path": "/Movies"}).json()["files"]
        self.assertEqual(movies[0]["name"], "..")
        self.assertEqual(movies[0]["path"], "/")
        clip = next(f for f in movies if f["name"] == "Test Clip.mp4")
        self.assertEqual(clip["path"], "/Movies/Test Clip.mp4")
        self.assertEqual(clip["size"], len(self.state.files["/Movies/Test Clip.mp4"]))
        self.assertEqual(clip["type"], "video")
        self.assertTrue(any(m == "PROPFIND" and d == "1" for m, _, d, _ in self.state.requests))
        # Auth header was sent because username/password are configured
        self.assertTrue(all(auth == AUTH_OK for _, _, _, auth in self.state.requests))

    def test_cloud_browse_error_and_offline_are_structured_and_fail_fast(self):
        # 401 -> HTTP error, not offline
        self.state.expected_auth = "Basic wrong"
        r = self.client.get("/api/cloud/browse/webdav")
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertEqual(body["files"], [])
        self.assertIn("401", body["error"])
        self.assertFalse(body["offline"])
        self.state.expected_auth = AUTH_OK

        # > 2 MiB XML is capped
        self.state.huge = True
        r = self.client.get("/api/cloud/browse/webdav")
        body = r.json()
        self.assertEqual(body["files"], [])
        self.assertIn("2 MiB", body["error"])
        self.assertFalse(body["offline"])
        self.state.huge = False

        # Unreachable share returns offline=true quickly
        start = time.perf_counter()
        r = self.client.get("/api/cloud/browse/offline_nas")
        elapsed = time.perf_counter() - start
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertEqual(body["files"], [])
        self.assertTrue(body["offline"])
        self.assertIn("Network check", body["error"])
        self.assertLess(elapsed, 4.5)

        # test endpoint online + offline
        ok = self.client.post("/api/cloud/test/webdav").json()
        self.assertTrue(ok["ok"])
        self.assertIn("successfully", ok["message"].lower())
        bad = self.client.post("/api/cloud/test/offline_nas").json()
        self.assertFalse(bad["ok"])
        self.assertEqual(bad["quota"], "Offline / Reachability error")
        empty = self.client.post("/api/cloud/test/empty_nas").json()
        self.assertFalse(empty["ok"])

    def test_cloud_import_streams_remote_bytes_and_rejects_bad_paths(self):
        r = self.client.post(
            "/api/cloud/import",
            json={"provider": "webdav", "remote_path": "/Movies/Test Clip.mp4"},
        )
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertTrue(body["success"])
        self.assertFalse(body["offline"])
        expected = self.state.files["/Movies/Test Clip.mp4"]
        self.assertEqual(body["size"], len(expected))
        self.assertEqual((self.uploads / "Test Clip.mp4").read_bytes(), expected)

        for bad in ("../../evil.mp4", "/Movies/../evil.mp4", "/a\x00b.mp4"):
            r = self.client.post(
                "/api/cloud/import", json={"provider": "webdav", "remote_path": bad}
            )
            self.assertEqual(r.status_code, 400, f"bad remote path {bad!r}")
        self.assertEqual(
            self.client.post(
                "/api/cloud/import", json={"provider": "webdav", "remote_path": "/"}
            ).status_code,
            400,
        )
        self.assertEqual(
            self.client.post(
                "/api/cloud/import", json={"provider": "ghost", "remote_path": "/a.mp4"}
            ).status_code,
            404,
        )
        self.assertEqual(
            self.client.post(
                "/api/cloud/import", json={"provider": "../bad", "remote_path": "/a.mp4"}
            ).status_code,
            400,
        )

        # Missing remote file -> structured failure and no local file
        missing = self.client.post(
            "/api/cloud/import", json={"provider": "webdav", "remote_path": "/nope.mp4"}
        ).json()
        self.assertFalse(missing["success"])
        self.assertIn("404", missing["message"])
        self.assertFalse(missing["offline"])
        self.assertFalse((self.uploads / "nope.mp4").exists())

        # 401 -> structured failure without placeholder
        self.state.expected_auth = "Basic wrong"
        denied = self.client.post(
            "/api/cloud/import", json={"provider": "webdav", "remote_path": "/notes.txt"}
        ).json()
        self.assertFalse(denied["success"])
        self.assertIn("401", denied["message"])
        self.assertFalse(denied["offline"])
        self.assertFalse((self.uploads / "notes.txt").exists())
        self.state.expected_auth = AUTH_OK

        # Offline share fails fast and marks offline
        start = time.perf_counter()
        offline = self.client.post(
            "/api/cloud/import", json={"provider": "offline_nas", "remote_path": "/notes.txt"}
        ).json()
        elapsed = time.perf_counter() - start
        self.assertFalse(offline["success"])
        self.assertTrue(offline["offline"])
        self.assertLess(elapsed, 5.0)
        self.assertFalse((self.uploads / "notes.txt").exists())

    def test_basic_auth_only_sent_when_credentials_present(self):
        self.state.expected_auth = None
        r = self.client.get("/api/cloud/browse/noauth_nas")
        self.assertEqual(r.status_code, 200)
        self.assertFalse(r.json()["offline"])
        self.assertTrue(self.state.requests)
        self.assertTrue(all(auth == "" for _, _, _, auth in self.state.requests))

    # ---- nas:// routing through /api/fs/* ----

    def test_nas_list_pagination_hidden_and_parent(self):
        r = self.client.get("/api/fs/list", params={"path": "nas://webdav/"})
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertEqual(body["path"], "nas://webdav/")
        self.assertIsNone(body["parent"])
        self.assertEqual(body["nas"], "webdav")
        self.assertEqual(body["nas_name"], "Lab NAS")
        self.assertFalse(body["offline"])
        names = [e["name"] for e in body["entries"]]
        self.assertEqual(names[:2], ["Archive", "Movies"])
        self.assertEqual(names[2:], ["big.txt", "blob.bin", "notes.txt"])
        self.assertNotIn(".hidden", names)
        self.assertEqual(body["total"], 5)
        self.assertTrue(all(e["path"].startswith("nas://webdav/") for e in body["entries"]))
        note = next(e for e in body["entries"] if e["name"] == "notes.txt")
        self.assertEqual(note["kind"], "text")
        self.assertEqual(note["size"], len(self.state.files["/notes.txt"]))
        self.assertGreater(note["modified_ms"], 0)

        hidden = self.client.get(
            "/api/fs/list", params={"path": "nas://webdav/", "show_hidden": "true"}
        ).json()
        self.assertIn(".hidden", [e["name"] for e in hidden["entries"]])
        self.assertEqual(hidden["total"], 6)

        sub = self.client.get("/api/fs/list", params={"path": "nas://webdav/Movies"}).json()
        self.assertEqual(sub["parent"], "nas://webdav/")
        self.assertEqual([e["name"] for e in sub["entries"]], ["Test Clip.mp4"])
        self.assertEqual(sub["entries"][0]["path"], "nas://webdav/Movies/Test Clip.mp4")

        page1 = self.client.get(
            "/api/fs/list", params={"path": "nas://webdav/", "limit": 2}
        ).json()
        self.assertEqual(len(page1["entries"]), 2)
        self.assertEqual(page1["total"], 5)
        self.assertEqual(page1["next_cursor"], "2")
        page2 = self.client.get(
            "/api/fs/list",
            params={"path": "nas://webdav/", "limit": 2, "cursor": page1["next_cursor"]},
        ).json()
        self.assertEqual(len(page2["entries"]), 2)
        self.assertEqual(page2["next_cursor"], "4")
        page3 = self.client.get(
            "/api/fs/list",
            params={"path": "nas://webdav/", "limit": 2, "cursor": page2["next_cursor"]},
        ).json()
        self.assertEqual(len(page3["entries"]), 1)
        self.assertIsNone(page3["next_cursor"])
        all_names = [e["name"] for p in (page1, page2, page3) for e in p["entries"]]
        self.assertEqual(len(set(all_names)), 5)

        bad_cursor = self.client.get(
            "/api/fs/list", params={"path": "nas://webdav/", "cursor": "abc"}
        )
        self.assertEqual(bad_cursor.status_code, 400)

    def test_nas_list_rejects_traversal_archive_and_bad_providers(self):
        cases = [
            ("nas://webdav/../secret", 400, "traversal"),
            ("nas://webdav/Movies/..\\secret", 400, "traversal"),
            ("nas://webdav/Movies::inner", 400, "Archive"),
            ("nas://../x", 400, "provider"),
            ("nas://webdav/\x00bad", 400, "Invalid NAS path"),
            ("ns://webdav/", 400, "absolute"),
            ("nas://ghost/", 404, "not configured"),
            ("nas://google_drive/", 400, "not a WebDAV NAS"),
            ("nas://empty_nas/", 503, "offline"),
        ]
        for path, status, needle in cases:
            r = self.client.get("/api/fs/list", params={"path": path})
            self.assertEqual(r.status_code, status, f"path={path!r} body={r.text}")
            self.assertIn(needle.lower(), r.json()["detail"].lower())
        self.assertEqual(
            self.client.get(
                "/api/fs/list", params={"path": "nas://webdav/Movies/Test Clip.mp4"}
            ).status_code,
            400,
        )

    def test_nas_list_offline_and_remote_errors_fail_fast(self):
        start = time.perf_counter()
        off = self.client.get("/api/fs/list", params={"path": "nas://offline_nas/"})
        elapsed = time.perf_counter() - start
        self.assertEqual(off.status_code, 503)
        self.assertIn("NAS offline", off.json()["detail"])
        self.assertLess(elapsed, 4.5)

        missing = self.client.get("/api/fs/list", params={"path": "nas://webdav/Missing"})
        self.assertEqual(missing.status_code, 404)
        self.assertIn("Folder not found on NAS", missing.json()["detail"])

        self.state.expected_auth = "Basic wrong"
        denied = self.client.get("/api/fs/list", params={"path": "nas://webdav/"})
        self.assertEqual(denied.status_code, 502)
        self.assertIn("NAS error", denied.json()["detail"])
        self.state.expected_auth = AUTH_OK

        self.state.huge = True
        huge = self.client.get("/api/fs/list", params={"path": "nas://webdav/"})
        self.assertEqual(huge.status_code, 502)
        self.assertIn("2 MiB", huge.json()["detail"])
        self.state.huge = False

    def test_nas_stat_roots_and_nested_entries(self):
        root = self.client.get("/api/fs/stat", params={"path": "nas://webdav/"})
        self.assertEqual(root.status_code, 200)
        rb = root.json()
        self.assertTrue(rb["is_dir"])
        self.assertEqual(rb["name"], "Lab NAS")
        self.assertEqual(rb["path"], "nas://webdav/")
        self.assertEqual(rb["kind"], "folder")
        self.assertEqual(rb["child_count"], 0)

        clip = self.client.get(
            "/api/fs/stat", params={"path": "nas://webdav/Movies/Test Clip.mp4"}
        )
        self.assertEqual(clip.status_code, 200)
        cb = clip.json()
        self.assertFalse(cb["is_dir"])
        self.assertEqual(cb["name"], "Test Clip.mp4")
        self.assertEqual(cb["size"], len(self.state.files["/Movies/Test Clip.mp4"]))
        self.assertEqual(cb["ext"], "mp4")
        self.assertEqual(cb["kind"], "video")
        self.assertGreater(cb["modified_ms"], 0)

        folder = self.client.get("/api/fs/stat", params={"path": "nas://webdav/Movies"}).json()
        self.assertTrue(folder["is_dir"])
        self.assertEqual(folder["path"], "nas://webdav/Movies")

        missing = self.client.get(
            "/api/fs/stat", params={"path": "nas://webdav/Movies/Nope.mp4"}
        )
        self.assertEqual(missing.status_code, 404)
        self.assertIn("Path not found on NAS", missing.json()["detail"])

        missing_parent = self.client.get(
            "/api/fs/stat", params={"path": "nas://webdav/Missing/file.txt"}
        )
        self.assertEqual(missing_parent.status_code, 404)
        self.assertIn("Folder not found on NAS", missing_parent.json()["detail"])

        self.assertEqual(
            self.client.get("/api/fs/stat", params={"path": "nas://webdav/../x"}).status_code,
            400,
        )
        start = time.perf_counter()
        off = self.client.get("/api/fs/stat", params={"path": "nas://offline_nas/"})
        elapsed = time.perf_counter() - start
        self.assertEqual(off.status_code, 503)
        self.assertIn("NAS offline", off.json()["detail"])
        self.assertLess(elapsed, 4.5)

    def test_nas_raw_streaming_and_range_passthrough(self):
        expected = self.state.files["/Movies/Test Clip.mp4"]
        full = self.client.get(
            "/api/fs/raw", params={"path": "nas://webdav/Movies/Test Clip.mp4"}
        )
        self.assertEqual(full.status_code, 200)
        self.assertEqual(full.content, expected)
        self.assertEqual(full.headers.get("accept-ranges"), "bytes")
        self.assertEqual(full.headers.get("x-content-type-options"), "nosniff")
        self.assertEqual(full.headers.get("content-type"), "video/mp4")

        ranged = self.client.get(
            "/api/fs/raw",
            params={"path": "nas://webdav/Movies/Test Clip.mp4"},
            headers={"Range": "bytes=0-3"},
        )
        self.assertEqual(ranged.status_code, 206)
        self.assertEqual(ranged.content, expected[:4])
        self.assertEqual(ranged.headers.get("content-range"), f"bytes 0-3/{len(expected)}")
        self.assertEqual(ranged.headers.get("content-length"), "4")

        self.assertEqual(
            self.client.get("/api/fs/raw", params={"path": "nas://webdav/"}).status_code, 400
        )
        missing = self.client.get(
            "/api/fs/raw", params={"path": "nas://webdav/Missing.mp4"}
        )
        self.assertEqual(missing.status_code, 404)
        self.assertIn("File not found", missing.json()["detail"])

        self.state.expected_auth = "Basic wrong"
        denied = self.client.get(
            "/api/fs/raw", params={"path": "nas://webdav/notes.txt"}
        )
        self.assertEqual(denied.status_code, 502)
        self.assertIn("Remote server returned HTTP 401", denied.json()["detail"])
        self.state.expected_auth = AUTH_OK

        start = time.perf_counter()
        off = self.client.get("/api/fs/raw", params={"path": "nas://offline_nas/notes.txt"})
        elapsed = time.perf_counter() - start
        self.assertEqual(off.status_code, 503)
        self.assertIn("NAS offline", off.json()["detail"])
        self.assertLess(elapsed, 4.5)

    def test_nas_text_preview_bounded_and_binary(self):
        notes = self.client.get("/api/fs/text", params={"path": "nas://webdav/notes.txt"})
        self.assertEqual(notes.status_code, 200)
        nb = notes.json()
        self.assertEqual(nb["content"], "hello from nas")
        self.assertFalse(nb["truncated"])
        self.assertFalse(nb["binary"])
        self.assertEqual(nb["name"], "notes.txt")
        self.assertEqual(nb["size"], len(b"hello from nas"))

        big = self.client.get(
            "/api/fs/text", params={"path": "nas://webdav/big.txt", "max_bytes": 1024}
        ).json()
        self.assertTrue(big["truncated"])
        self.assertEqual(len(big["content"]), 1024)
        self.assertEqual(big["size"], 2500)

        binary = self.client.get("/api/fs/text", params={"path": "nas://webdav/blob.bin"}).json()
        self.assertTrue(binary["binary"])
        self.assertEqual(binary["content"], "")

        self.assertEqual(
            self.client.get("/api/fs/text", params={"path": "nas://webdav/"}).status_code, 400
        )
        self.assertEqual(
            self.client.get("/api/fs/text", params={"path": "nas://webdav/Missing.txt"}).status_code,
            404,
        )
        start = time.perf_counter()
        off = self.client.get("/api/fs/text", params={"path": "nas://offline_nas/notes.txt"})
        elapsed = time.perf_counter() - start
        self.assertEqual(off.status_code, 503)
        self.assertIn("NAS offline", off.json()["detail"])
        self.assertLess(elapsed, 4.5)

    # ---- bounded concurrent small-file transfer queue ----

    def test_transfer_upload_download_and_memory_roundtrip(self):
        src = self.root / "src"
        src.mkdir()
        payloads = {}
        upload_items = []
        for i in range(3):
            local = src / f"u{i}.txt"
            data = f"upload-payload-{i}".encode()
            local.write_bytes(data)
            remote = f"/Movies/u{i}.txt"
            payloads[remote] = data
            upload_items.append({"local_path": str(local), "remote_path": remote})

        self.state.delay = 0.05
        r = self.client.post(
            "/api/cloud/transfer",
            json={
                "provider": "webdav",
                "direction": "upload",
                "items": upload_items,
                "concurrency": 2,
            },
        )
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertTrue(body["success"])
        self.assertEqual(body["direction"], "upload")
        self.assertEqual(body["total"], 3)
        self.assertEqual(body["succeeded"], 3)
        self.assertEqual(body["failed"], 0)
        self.assertFalse(body["offline"])
        self.assertLessEqual(self.state.max_active, 2)
        self.assertGreaterEqual(self.state.max_active, 1)
        for remote, data in payloads.items():
            self.assertEqual(self.state.files[remote], data)
            res = next(x for x in body["results"] if x["remote_path"] == remote)
            self.assertTrue(res["success"])
            self.assertEqual(res["size"], len(data))
            self.assertEqual(res["filename"], Path(remote).name)

        # Download round-trip: dict with dest folder + plain string path into uploads
        self.state.delay = 0.0
        dl_items = []
        for remote in payloads:
            dl_items.append({"remote_path": remote, "dest": str(self.dest)})
        extra_remote = "/extra-download.txt"
        self.state.files[extra_remote] = b"extra-bytes"
        dl_items.append(extra_remote)
        r = self.client.post(
            "/api/cloud/transfer",
            json={
                "provider": "webdav",
                "direction": "download",
                "items": dl_items,
                "concurrency": 4,
            },
        )
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertTrue(body["success"])
        self.assertEqual(body["total"], 4)
        self.assertEqual(body["succeeded"], 4)
        for remote, data in payloads.items():
            name = Path(remote).name
            self.assertEqual((self.dest / name).read_bytes(), data)
        self.assertEqual((self.uploads / "extra-download.txt").read_bytes(), b"extra-bytes")

    def test_transfer_concurrency_is_capped_at_four(self):
        src = self.root / "cap"
        src.mkdir()
        items = []
        for i in range(8):
            local = src / f"c{i}.txt"
            local.write_bytes(f"cap-{i}".encode())
            items.append({"local_path": str(local), "remote_path": f"/cap/c{i}.txt"})
        self.state.delay = 0.08
        r = self.client.post(
            "/api/cloud/transfer",
            json={
                "provider": "webdav",
                "direction": "upload",
                "items": items,
                "concurrency": 99,
            },
        )
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertEqual(body["succeeded"], 8)
        self.assertLessEqual(self.state.max_active, 4)
        self.assertGreaterEqual(self.state.max_active, 2)

    def test_transfer_validations_and_per_item_failures(self):
        for payload, status in (
            ({"provider": "../bad", "direction": "upload", "items": []}, 400),
            ({"provider": "webdav", "direction": "sideways", "items": []}, 400),
            ({"provider": "webdav", "direction": "upload", "items": "nope"}, 400),
            (
                {
                    "provider": "webdav",
                    "direction": "download",
                    "items": [f"/x{i}.txt" for i in range(201)],
                },
                400,
            ),
            ({"provider": "ghost", "direction": "download", "items": []}, 404),
        ):
            r = self.client.post("/api/cloud/transfer", json=payload)
            self.assertEqual(r.status_code, status, f"payload={payload!r} body={r.text}")

        # Per-item validation failures never raise; aggregate reports them.
        local_dummy = self.root / "dummy10.bin"
        local_dummy.write_bytes(b"0123456789")
        big_local = self.root / "big.bin"
        big_local.write_bytes(b"Z" * 64)
        r = self.client.post(
            "/api/cloud/transfer",
            json={
                "provider": "webdav",
                "direction": "upload",
                "items": [
                    "not-a-dict",
                    {"local_path": "relative.txt", "remote_path": "/rel.txt"},
                    {"local_path": str(self.root / "missing.txt"), "remote_path": "/missing.txt"},
                    {"local_path": str(local_dummy), "remote_path": "../escape.txt"},
                ],
            },
        )
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertFalse(body["success"])
        self.assertEqual(body["failed"], 4)
        self.assertEqual(body["succeeded"], 0)
        messages = [x["message"] for x in body["results"]]
        self.assertIn("Upload items require local_path", messages[0])
        self.assertIn("Invalid local path", messages[1])
        self.assertIn("Local file unavailable", messages[2])
        self.assertIn("Invalid remote path", messages[3])

        # Download failures: traversal, missing dest, missing remote
        r = self.client.post(
            "/api/cloud/transfer",
            json={
                "provider": "webdav",
                "direction": "download",
                "items": [
                    "/MissingFile.txt",
                    {"remote_path": "/notes.txt", "dest": "relative/dest"},
                    "../escape.txt",
                ],
            },
        )
        body = r.json()
        self.assertFalse(body["success"])
        self.assertEqual(body["failed"], 3)
        self.assertIn("404", body["results"][0]["message"])
        self.assertIn("Invalid destination folder", body["results"][1]["message"])
        self.assertIn("Invalid remote path", body["results"][2]["message"])
        self.assertFalse((self.uploads / "notes.txt").exists())

        # Non-WebDAV provider fails per item
        body = self.client.post(
            "/api/cloud/transfer",
            json={
                "provider": "google_drive",
                "direction": "download",
                "items": ["/a.txt"],
            },
        ).json()
        self.assertFalse(body["success"])
        self.assertIn("not a configured WebDAV NAS", body["results"][0]["message"])

        # Upload size cap (patched low so the test stays small)
        with patch.object(cloud_svc, "MAX_CLOUD_UPLOAD_BYTES", 8):
            body = self.client.post(
                "/api/cloud/transfer",
                json={
                    "provider": "webdav",
                    "direction": "upload",
                    "items": [{"local_path": str(local_dummy), "remote_path": "/cap.txt"}],
                },
            ).json()
        self.assertFalse(body["success"])
        self.assertIn("256 MiB upload queue limit", body["results"][0]["message"])
        self.assertNotIn("/cap.txt", self.state.files)

        # Offline provider fails fast and aggregates offline=true
        start = time.perf_counter()
        body = self.client.post(
            "/api/cloud/transfer",
            json={
                "provider": "offline_nas",
                "direction": "download",
                "items": ["/notes.txt", "/Movies/Test Clip.mp4"],
                "concurrency": 2,
            },
        ).json()
        elapsed = time.perf_counter() - start
        self.assertFalse(body["success"])
        self.assertEqual(body["failed"], 2)
        self.assertTrue(body["offline"])
        self.assertTrue(all(x["offline"] for x in body["results"]))
        self.assertLess(elapsed, 4.5)


if __name__ == "__main__":
    unittest.main()
