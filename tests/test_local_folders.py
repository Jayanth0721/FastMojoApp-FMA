import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app
from backend.services import media as media_service


class TestLocalFolders(unittest.TestCase):
    def setUp(self):
        self.client = TestClient(fastmojo_app.app)
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        movies = self.root / "Movies"
        movies.mkdir()
        (movies / "sample.mp4").write_bytes(b"0123456789ABCDEF" * 4)
        (movies / "ignore.txt").write_text("not media", encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def test_list_folders_items_range_stream_and_invalid_ids(self):
        with patch.object(media_service, "_local_scan_roots", return_value=[self.root]):
            r_folders = self.client.get("/api/media/local-folders")
            self.assertEqual(r_folders.status_code, 200)
            body = r_folders.json()
            self.assertTrue(body["supported"])
            self.assertFalse(body["permission_required"])
            self.assertEqual(len(body["folders"]), 1)
            folder = body["folders"][0]
            self.assertEqual(folder["name"], "Movies")
            self.assertEqual(folder["count"], 1)
            self.assertEqual(folder["total_size"], 64)

            r_items = self.client.get(f"/api/media/local-folders/{folder['id']}")
            self.assertEqual(r_items.status_code, 200)
            items = r_items.json()["items"]
            self.assertEqual(len(items), 1)
            item = items[0]
            self.assertEqual(item["name"], "sample.mp4")

            # Byte-range streaming works and sets nosniff
            r_range = self.client.get(
                item["url"],
                headers={"Range": "bytes=0-15"},
            )
            self.assertEqual(r_range.status_code, 206)
            self.assertEqual(r_range.content, b"0123456789ABCDEF")
            self.assertEqual(r_range.headers.get("x-content-type-options"), "nosniff")
            self.assertEqual(r_range.headers.get("content-range"), "bytes 0-15/64")

            # Traversal / raw-path IDs rejected cleanly
            self.assertEqual(self.client.get("/api/media/local-folders/bad-id").status_code, 400)
            self.assertEqual(self.client.get("/api/media/local-stream/not_a_valid_id").status_code, 400)


if __name__ == "__main__":
    unittest.main()
