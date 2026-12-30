"""Tests for the Cleaner (Space Analyzer) endpoints."""

import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app


class TestCleaner(unittest.TestCase):
    def setUp(self):
        self.client = TestClient(fastmojo_app.app)
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        self.env = patch.dict(
            os.environ,
            {"FMA_FS_TRASH_BACKEND": "internal", "FMA_FS_TRASH_DIR": str(self.root / "_trash")},
        )
        self.env.start()

        (self.root / "alpha.bin").write_bytes(b"a" * 4000)
        (self.root / ".secret").write_bytes(b"s" * 50)
        folder_a = self.root / "FolderA"
        (folder_a / "nested").mkdir(parents=True)
        (folder_a / "nested" / "inside.txt").write_text("hello", encoding="utf-8")
        (folder_a / "empty").mkdir()
        folder_b = self.root / "FolderB"
        folder_b.mkdir()
        dup = b"duplicate-content-" * 128
        (folder_b / "dup1.bin").write_bytes(dup)
        (folder_b / "dup2.bin").write_bytes(dup)
        (folder_b / "app.apk").write_bytes(b"k" * 300)
        (folder_b / "bundle.zip").write_bytes(b"z" * 400)
        (folder_b / "screenrecord-2026.mp4").write_bytes(b"v" * 500)
        (folder_b / "notes.tmp").write_bytes(b"t" * 100)

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def test_scan_reports_sizes_junk_and_empty_folders(self):
        r = self.client.get("/api/cleaner/scan", params={"path": str(self.root), "limit": 10})
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        expected_total = 4000 + 5 + 2 * len(b"duplicate-content-" * 128) + 300 + 400 + 500 + 100
        self.assertEqual(body["total_bytes"], expected_total)
        self.assertEqual(body["file_count"], 8)
        self.assertFalse(body["truncated"])
        self.assertEqual(body["path"], str(self.root))

        names = [f["name"] for f in body["top_folders"]]
        self.assertEqual(names[0], "FolderB")
        sizes = [f["size"] for f in body["top_folders"]]
        self.assertEqual(sizes, sorted(sizes, reverse=True))
        folder_b = body["top_folders"][0]
        self.assertEqual(folder_b["size"], 2 * len(b"duplicate-content-" * 128) + 300 + 400 + 500 + 100)

        top_file_names = [f["name"] for f in body["top_files"]]
        self.assertEqual(top_file_names[0], "alpha.bin")
        self.assertNotIn(".secret", top_file_names)
        top_sizes = [f["size"] for f in body["top_files"]]
        self.assertEqual(top_sizes, sorted(top_sizes, reverse=True))

        self.assertEqual(body["junk"]["apk"], {"count": 1, "bytes": 300})
        self.assertEqual(body["junk"]["archives"], {"count": 1, "bytes": 400})
        self.assertEqual(body["junk"]["screen_recordings"], {"count": 1, "bytes": 500})
        self.assertEqual(body["junk"]["temp"], {"count": 1, "bytes": 100})
        self.assertEqual(body["junk"]["installers"], {"count": 0, "bytes": 0})
        junk_names = {f["name"] for f in body["junk_files"]}
        self.assertEqual(junk_names, {"app.apk", "bundle.zip", "screenrecord-2026.mp4", "notes.tmp"})
        self.assertEqual(body["junk_files"][0]["name"], "screenrecord-2026.mp4")

        self.assertIn(str(self.root / "FolderA" / "empty"), body["empty_folders"])
        self.assertEqual(body["empty_folders_total"], 1)

    def test_scan_include_hidden(self):
        r = self.client.get(
            "/api/cleaner/scan",
            params={"path": str(self.root), "include_hidden": "true"},
        )
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        names = {f["name"] for f in body["top_files"]}
        self.assertIn(".secret", names)
        self.assertEqual(body["file_count"], 9)

    def test_duplicates_finds_size_and_hash_matches(self):
        r = self.client.get(
            "/api/cleaner/duplicates",
            params={"path": str(self.root), "min_size": 100},
        )
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertEqual(body["total_groups"], 1)
        self.assertEqual(len(body["groups"]), 1)
        group = body["groups"][0]
        self.assertEqual(group["count"], 2)
        self.assertEqual(group["size"], len(b"duplicate-content-" * 128))
        self.assertEqual(group["wasted_bytes"], len(b"duplicate-content-" * 128))
        self.assertEqual(body["total_wasted_bytes"], len(b"duplicate-content-" * 128))
        self.assertEqual(len(group["hash"]), 64)
        self.assertEqual(
            {item["name"] for item in group["items"]},
            {"dup1.bin", "dup2.bin"},
        )
        self.assertFalse(body["truncated"])

    def test_duplicates_respects_min_size(self):
        r = self.client.get(
            "/api/cleaner/duplicates",
            params={"path": str(self.root), "min_size": 1024 * 1024},
        )
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertEqual(body["total_groups"], 0)
        self.assertEqual(body["groups"], [])
        self.assertEqual(body["candidate_files"], 0)

    def test_scan_errors(self):
        r = self.client.get("/api/cleaner/scan", params={"path": str(self.root / "missing")})
        self.assertEqual(r.status_code, 404)
        r = self.client.get("/api/cleaner/scan", params={"path": str(self.root / "alpha.bin")})
        self.assertEqual(r.status_code, 400)
        r = self.client.get("/api/cleaner/scan", params={"path": "nas://share/docs"})
        self.assertEqual(r.status_code, 400)
        r = self.client.get("/api/cleaner/duplicates", params={"path": str(self.root / "missing")})
        self.assertEqual(r.status_code, 404)
        r = self.client.get("/api/cleaner/scan", params={"path": "relative/path"})
        self.assertEqual(r.status_code, 400)


if __name__ == "__main__":
    unittest.main()
