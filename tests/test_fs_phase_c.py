import io
import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient
from PIL import Image

import app as fastmojo_app
from backend.config import find_bundled_binary


class TestFsThumbnails(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        self.cache = self.root / "thumb_cache"
        self.env = patch.dict(os.environ, {"FASTMOJO_THUMB_CACHE_DIR": str(self.cache)})
        self.env.start()
        self.client = TestClient(fastmojo_app.app)
        self.img_path = self.root / "sample.png"
        Image.new("RGB", (400, 200), (200, 40, 40)).save(self.img_path)

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def _get(self, path, size=None):
        params = {"path": str(path)}
        if size is not None:
            params["size"] = size
        return self.client.get("/api/fs/thumbnail", params=params)

    def test_image_thumbnail_is_disk_cached_and_invalidates_on_change(self):
        r1 = self._get(self.img_path, 128)
        self.assertEqual(r1.status_code, 200, r1.text)
        self.assertEqual(r1.headers.get("content-type"), "image/jpeg")
        self.assertEqual(r1.headers.get("x-thumb-cache"), "miss")
        self.assertTrue(r1.content.startswith(b"\xff\xd8"))
        self.assertEqual(len(list(self.cache.glob("*.jpg"))), 1)
        with Image.open(self.img_path) as src, Image.open(io.BytesIO(r1.content)) as out:
            self.assertLessEqual(out.width, 128)
            self.assertLessEqual(out.height, 128)
            self.assertAlmostEqual(out.width / out.height, src.width / src.height, delta=0.05)

        r2 = self._get(self.img_path, 128)
        self.assertEqual(r2.status_code, 200)
        self.assertEqual(r2.headers.get("x-thumb-cache"), "hit")
        self.assertEqual(r2.content, r1.content)

        Image.new("RGB", (200, 400), (20, 90, 220)).save(self.img_path)
        future = time.time() + 5
        os.utime(self.img_path, (future, future))
        r3 = self._get(self.img_path, 128)
        self.assertEqual(r3.status_code, 200)
        self.assertEqual(r3.headers.get("x-thumb-cache"), "miss")
        self.assertNotEqual(r3.content, r1.content)
        self.assertEqual(len(list(self.cache.glob("*.jpg"))), 2)

    def test_size_is_clamped_and_non_media_is_rejected(self):
        r_small = self._get(self.img_path, 1)
        self.assertEqual(r_small.status_code, 200)
        with Image.open(io.BytesIO(r_small.content)) as out:
            self.assertLessEqual(max(out.size), 48)

        # .txt now renders a document thumbnail (Low Impact roadmap item).
        txt = self.root / "notes.txt"
        txt.write_text("hello", encoding="utf-8")
        r_txt = self._get(txt, 128)
        self.assertEqual(r_txt.status_code, 200)
        with Image.open(io.BytesIO(r_txt.content)) as out:
            self.assertLessEqual(max(out.size), 128)

        # Truly non-media file types are still rejected.
        zipf = self.root / "archive.zip"
        zipf.write_bytes(b"PK\x03\x04")
        r_zip = self._get(zipf, 128)
        self.assertEqual(r_zip.status_code, 415)

        r_dir = self._get(self.root, 128)
        self.assertEqual(r_dir.status_code, 400)

        r_missing = self._get(self.root / "missing.png", 128)
        self.assertEqual(r_missing.status_code, 404)

    def test_rejects_traversal_null_byte_and_missing_path(self):
        other = self.root.parent / "outside_secret.png"
        Image.new("RGB", (24, 24), (1, 2, 3)).save(other)
        try:
            r = self._get(str(self.root / ".." / other.name), 128)
            self.assertEqual(r.status_code, 400)
            r_null = self._get(str(self.img_path) + "\x00x", 128)
            self.assertEqual(r_null.status_code, 400)
            r_empty = self.client.get("/api/fs/thumbnail")
            self.assertEqual(r_empty.status_code, 422)
        finally:
            other.unlink(missing_ok=True)

    def test_thumbnail_route_is_blocked_for_remote_lan_clients(self):
        remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))
        params = {"path": str(self.img_path), "size": 128}
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with patch("app.get_settings", return_value={"lan_full_access": False}), patch(
                "backend.routers.fs_manager.get_settings", return_value={"lan_full_access": False}
            ):
                self.assertEqual(remote.get("/api/fs/thumbnail", params=params).status_code, 403)
            with patch("app.get_settings", return_value={"lan_full_access": True}), patch(
                "backend.routers.fs_manager.get_settings", return_value={"lan_full_access": True}
            ):
                self.assertEqual(remote.get("/api/fs/thumbnail", params=params).status_code, 200)
        local = TestClient(fastmojo_app.app, client=("127.0.0.1", 51000))
        self.assertEqual(local.get("/api/fs/thumbnail", params=params).status_code, 200)

    @unittest.skipUnless(find_bundled_binary("ffmpeg"), "ffmpeg not available")
    def test_video_poster_frame_is_cached(self):
        ffmpeg = find_bundled_binary("ffmpeg")
        video = self.root / "clip.mp4"
        proc = subprocess.run(
            [
                ffmpeg, "-y", "-hide_banner", "-loglevel", "error",
                "-f", "lavfi", "-i", "testsrc=size=160x90:rate=10", "-t", "1",
                "-pix_fmt", "yuv420p", str(video),
            ],
            capture_output=True,
            timeout=20,
            check=False,
        )
        if proc.returncode != 0 or not video.is_file():
            self.skipTest("could not synthesize test video with ffmpeg")
        r1 = self._get(video, 128)
        self.assertEqual(r1.status_code, 200, r1.text)
        self.assertEqual(r1.headers.get("x-thumb-cache"), "miss")
        self.assertTrue(r1.content.startswith(b"\xff\xd8"))
        with Image.open(io.BytesIO(r1.content)) as out:
            self.assertLessEqual(out.width, 128)
            self.assertLessEqual(out.height, 128)
            self.assertGreater(out.width, 0)
        r2 = self._get(video, 128)
        self.assertEqual(r2.headers.get("x-thumb-cache"), "hit")
        self.assertEqual(r2.content, r1.content)


if __name__ == "__main__":
    unittest.main()
