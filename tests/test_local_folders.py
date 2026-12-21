import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app
import desktop
from backend import config as cfg
from backend.services import media as media_service


class TestLocalFolders(unittest.TestCase):
    def setUp(self):
        self.client = TestClient(fastmojo_app.app)
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        movies = self.root / "Movies"
        movies.mkdir()
        self.sample_video = movies / "sample.mp4"
        self.sample_video.write_bytes(b"0123456789ABCDEF" * 4)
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

    def test_direct_open_local_item_and_tracks_and_boot_splash(self):
        url, title = desktop.resolve_initial_launch(8123, [str(self.sample_video)])
        self.assertIn("/media?open_local=f_", url)
        self.assertIn("sample.mp4", title)
        item_id = url.split("open_local=", 1)[1]

        r_meta = self.client.get(f"/api/media/local-item/{item_id}")
        self.assertEqual(r_meta.status_code, 200)
        self.assertEqual(r_meta.json()["name"], "sample.mp4")
        self.assertNotIn(str(self.root), r_meta.text)

        fake_tracks = [
            {"audio_index": 0, "stream_index": 1, "language": "eng", "title": "English", "codec": "AAC", "channels": 2},
            {"audio_index": 1, "stream_index": 2, "language": "tel", "title": "Telugu", "codec": "AC3", "channels": 6},
        ]
        with patch.object(media_service, "_probe_audio_tracks_for_path", return_value=fake_tracks):
            r_tracks = self.client.get(f"/api/media/local-tracks/{item_id}")
            self.assertEqual(r_tracks.status_code, 200)
            self.assertEqual(len(r_tracks.json()["tracks"]), 2)
            self.assertEqual(r_tracks.json()["tracks"][1]["language"], "tel")

        remuxed = self.root / "remuxed.mp4"
        remuxed.write_bytes(b"REMUXED_AUDIO_1")
        with patch.object(media_service, "_ensure_audio_track_mp4", return_value=remuxed) as mocked_remux:
            r_tr = self.client.get(f"/api/media/local-stream/{item_id}?audio_track=1")
            self.assertEqual(r_tr.status_code, 200)
            self.assertEqual(r_tr.content, b"REMUXED_AUDIO_1")
            mocked_remux.assert_called_once()

        aud_m4a = self.root / "aud_track0.m4a"
        aud_m4a.write_bytes(b"M4A_TRACK_ZERO_ATMOS_CONVERTED")
        with patch.object(media_service, "_ensure_audio_only_m4a", return_value=aud_m4a) as mocked_aud:
            r_a0 = self.client.get(f"/api/media/local-audio-stream/{item_id}?track=0")
            self.assertEqual(r_a0.status_code, 200)
            self.assertEqual(r_a0.content, b"M4A_TRACK_ZERO_ATMOS_CONVERTED")
            mocked_aud.assert_called_once()

        # Verify live multi-track audio switching endpoint (`live=1&t=...`) with real FFmpeg when available
        ffmpeg_bin = media_service.find_bundled_binary("ffmpeg")
        if ffmpeg_bin:
            multi_mkv = self.root / "multi_audio_test.mkv"
            subprocess.run(
                [
                    ffmpeg_bin, "-y",
                    "-f", "lavfi", "-i", "color=c=black:s=64x64:d=2",
                    "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
                    "-f", "lavfi", "-i", "sine=frequency=880:duration=2",
                    "-map", "0:v:0", "-map", "1:a:0", "-map", "2:a:0",
                    "-c:v", "libx264", "-c:a:0", "aac", "-c:a:1", "aac",
                    str(multi_mkv),
                ],
                capture_output=True,
                check=False,
            )
            if multi_mkv.exists() and multi_mkv.stat().st_size > 0:
                picked = self.client.post("/api/media/open-local-file", json={"path": str(multi_mkv)})
                if picked.status_code == 200:
                    mkv_id = picked.json()["item"]["id"]
                    r_live = self.client.get(f"/api/media/local-audio-stream/{mkv_id}?track=1&t=0.5&live=1")
                    self.assertEqual(r_live.status_code, 200)
                    self.assertEqual(r_live.headers.get("content-type"), "audio/mpeg")
                    self.assertGreater(len(r_live.content), 200)

        self.assertEqual(self.client.get("/api/media/local-audio-stream/bad").status_code, 400)

        # No-arg launch stays on Home
        home_url, _home_title = desktop.resolve_initial_launch(8123, [])
        self.assertEqual(home_url, "http://127.0.0.1:8123/")

        # Invalid local-item / local-tracks rejected
        self.assertEqual(self.client.get("/api/media/local-item/bad").status_code, 400)
        self.assertEqual(self.client.get("/api/media/local-tracks/bad").status_code, 400)

        # Boot splash uses logo glow + startup chime instead of linear loading bar
        injected = fastmojo_app._inject_boot_splash("<html><head></head><body><div id=\"main\"></div></body></html>")
        self.assertIn("fma-boot-logo-wrap", injected)
        self.assertIn("fma-boot-chime", injected)
        self.assertNotIn("fma-boot-bar", injected)

        # Windows builds must suppress transient console windows on subprocesses
        with patch.object(cfg.sys, "platform", "win32"):
            kw = cfg.hidden_subprocess_kwargs()
            if hasattr(cfg.subprocess, "CREATE_NO_WINDOW"):
                self.assertEqual(kw.get("creationflags"), cfg.subprocess.CREATE_NO_WINDOW)


if __name__ == "__main__":
    unittest.main()
