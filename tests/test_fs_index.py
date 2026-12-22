import os
import time
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app
from backend.services import fs_index


class TestFsIndexSearch(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        self.index_dir = self.root / "idx"
        self.env = patch.dict(os.environ, {"FASTMOJO_FS_INDEX_DIR": str(self.index_dir)})
        self.env.start()
        # Ensure clean in-memory state for this index directory.
        with fs_index._STATE_LOCK:
            fs_index._STATE.update({"dir": None, "building": False, "error": None})
        self.data = self.root / "data"
        self.data.mkdir()
        (self.data / "report.pdf").write_bytes(b"%PDF-1.4 hello")
        (self.data / "movie.mkv").write_bytes(b"x" * 2048)
        (self.data / "notes.txt").write_text("alpha secret needle omega", encoding="utf-8")
        (self.data / "other.md").write_text("nothing here", encoding="utf-8")
        sub = self.data / "clips"
        sub.mkdir()
        (sub / "clip.mp4").write_bytes(b"v" * 4096)
        (sub / "large.bin").write_bytes(b"z" * 200_000)
        old = self.data / "old.txt"
        old.write_text("old file", encoding="utf-8")
        old_time = time.time() - 86400 * 400
        os.utime(old, (old_time, old_time))
        self.client = TestClient(fastmojo_app.app)

    def tearDown(self):
        # Wait for any background build to finish before cleanup.
        deadline = time.time() + 5
        while fs_index.index_status().get("building") and time.time() < deadline:
            time.sleep(0.02)
        self.env.stop()
        self.tmp.cleanup()

    def _wait_index(self, timeout=8.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            status = fs_index.index_status()
            if status.get("db_ready") and not status.get("building"):
                return status
            time.sleep(0.03)
        self.fail(f"index did not finish: {fs_index.index_status()}")

    def test_parse_query_structured_filters(self):
        f = fs_index.parse_query(
            'type:video ext:mkv size:>100mb modified:today review "two words" content:needle'
        )
        self.assertEqual(f["types"], ["video"])
        self.assertEqual(f["exts"], ["mkv"])
        self.assertEqual(f["sizes"], [[">", 100 * 1024 ** 2]])
        self.assertEqual(len(f["modified"]), 1)
        self.assertEqual(f["modified"][0][0], ">=")
        self.assertEqual(f["terms"], ["review", "two words"])
        self.assertEqual(f["content"], ["needle"])
        # Quoted term stays one token.
        f2 = fs_index.parse_query('name:"two words"')
        self.assertIn("two words", f2["terms"])

    def test_live_scan_fallback_filters_and_missing_root(self):
        r = self.client.get("/api/fs/search", params={"q": "report", "root": str(self.data)})
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertEqual(body["source"], "scan")
        self.assertEqual([e["name"] for e in body["entries"]], ["report.pdf"])

        r = self.client.get("/api/fs/search", params={"q": "type:video", "root": str(self.data)})
        names = sorted(e["name"] for e in r.json()["entries"])
        self.assertEqual(names, ["clip.mp4", "movie.mkv"])

        r = self.client.get("/api/fs/search", params={"q": "ext:mkv", "root": str(self.data)})
        self.assertEqual([e["name"] for e in r.json()["entries"]], ["movie.mkv"])

        r = self.client.get("/api/fs/search", params={"q": "size:>100kb", "root": str(self.data)})
        self.assertEqual([e["name"] for e in r.json()["entries"]], ["large.bin"])

        r = self.client.get("/api/fs/search", params={"q": "modified:today", "root": str(self.data)})
        names = {e["name"] for e in r.json()["entries"]}
        self.assertIn("report.pdf", names)
        self.assertNotIn("old.txt", names)

        r = self.client.get("/api/fs/search", params={"q": "content:needle", "root": str(self.data)})
        self.assertEqual([e["name"] for e in r.json()["entries"]], ["notes.txt"])

    def test_live_scan_rejects_missing_and_virtual_paths(self):
        missing = self.data / "does_not_exist"
        r = self.client.get("/api/fs/search", params={"q": "x", "root": str(missing)})
        self.assertEqual(r.status_code, 404)
        self.assertIn("not found", r.json()["detail"].lower())
        r = self.client.get("/api/fs/search", params={"q": "x", "root": str(self.data) + "::inner"})
        self.assertEqual(r.status_code, 400)
        r = self.client.get("/api/fs/search", params={"q": "x", "root": "nas://casaos_nas/"})
        self.assertEqual(r.status_code, 400)

    def test_index_config_rebuild_search_and_incremental_refresh(self):
        status = self.client.get("/api/fs/index/status")
        self.assertEqual(status.status_code, 200)
        self.assertFalse(status.json()["enabled"])

        cfg = self.client.post(
            "/api/fs/index/config",
            json={"enabled": True, "roots": [str(self.data)], "content_search": True},
        )
        self.assertEqual(cfg.status_code, 200, cfg.text)
        self.assertTrue(cfg.json()["enabled"])
        self._wait_index()
        status = self.client.get("/api/fs/index/status").json()
        self.assertTrue(status["db_ready"])
        self.assertEqual(status["entry_count"], 8)
        self.assertGreater(status["db_bytes"], 0)

        # Indexed search no longer needs root and reports source=index.
        r = self.client.get("/api/fs/search", params={"q": "type:video"})
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertEqual(body["source"], "index")
        self.assertEqual(sorted(e["name"] for e in body["entries"]), ["clip.mp4", "movie.mkv"])
        self.assertEqual(body["total"], 2)

        # Root-scoped query stays inside the requested folder.
        r = self.client.get(
            "/api/fs/search", params={"q": "type:video", "root": str(self.data / "clips")}
        )
        self.assertEqual([e["name"] for e in r.json()["entries"]], ["clip.mp4"])

        # Content search on indexed entries is bounded and works.
        r = self.client.get("/api/fs/search", params={"q": "content:needle"})
        self.assertEqual([e["name"] for e in r.json()["entries"]], ["notes.txt"])

        # Incremental refresh after mutation (debounced background flush).
        new_file = self.data / "fresh_needle.txt"
        new_file.write_text("fresh needle content", encoding="utf-8")
        fs_index.notify_paths_changed([new_file])
        deadline = time.time() + 4
        found = []
        while time.time() < deadline:
            res = fs_index.search("ext:txt", root=str(self.data))
            if any(e["name"] == "fresh_needle.txt" for e in res["entries"]):
                found = res["entries"]
                break
            time.sleep(0.1)
        self.assertTrue(any(e["name"] == "fresh_needle.txt" for e in found))

        # Deletion removes the entry.
        new_file.unlink()
        fs_index.notify_paths_changed([new_file])
        deadline = time.time() + 4
        remaining = True
        while time.time() < deadline:
            res = fs_index.search("fresh_needle", root=str(self.data))
            remaining = any(e["name"] == "fresh_needle.txt" for e in res["entries"])
            if not remaining:
                break
            time.sleep(0.1)
        self.assertFalse(remaining)

        # Explicit rebuild endpoint restarts the scan.
        rebuilt = self.client.post("/api/fs/index/rebuild", json={})
        self.assertEqual(rebuilt.status_code, 200, rebuilt.text)
        self.assertTrue(rebuilt.json()["success"])
        self._wait_index()
        self.assertEqual(fs_index.index_status()["entry_count"], 8)

    def test_index_rejects_invalid_roots_and_no_root_search(self):
        r = self.client.get("/api/fs/search", params={"q": "anything"})
        self.assertEqual(r.status_code, 400)
        bad = self.client.post("/api/fs/index/config", json={"enabled": True, "roots": ["relative/path"]})
        self.assertIn(bad.status_code, (400, 404))
        bad2 = self.client.post("/api/fs/index/config", json={"enabled": True, "roots": [str(self.data) + "::x"]})
        self.assertEqual(bad2.status_code, 400)
        missing = self.client.post("/api/fs/index/config", json={"enabled": True, "roots": [str(self.root / "nope")]})
        self.assertEqual(missing.status_code, 404)

    def test_search_and_index_routes_blocked_for_remote_lan_clients(self):
        remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))
        calls = [
            ("get", "/api/fs/search", {"params": {"q": "x", "root": str(self.data)}}),
            ("get", "/api/fs/index/status", {}),
            ("post", "/api/fs/index/rebuild", {"json": {"roots": [str(self.data)]}}),
            ("post", "/api/fs/index/config", {"json": {"enabled": True, "roots": [str(self.data)]}}),
        ]
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with patch("app.get_settings", return_value={"lan_full_access": False}), patch(
                "backend.routers.fs_manager.get_settings", return_value={"lan_full_access": False}
            ):
                for method, url, kwargs in calls:
                    r = getattr(remote, method)(url, **kwargs)
                    self.assertEqual(r.status_code, 403, f"{url} should be locked for remote clients")


if __name__ == "__main__":
    unittest.main()
