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

    def test_local_sidecar_subtitles_scan_and_convert(self):
        movies = self.root / "Subtitled"
        movies.mkdir()
        movie = movies / "Movie.2024.mkv"
        movie.write_bytes(b"FAKE_VIDEO_DATA")
        (movies / "Movie.2024.en.srt").write_text(
            "1\n01:02:03,450 --> 01:02:05,000\nHello world\n",
            encoding="utf-8",
        )
        (movies / "Movie.2024.hi.ass").write_text(
            "[Script Info]\nTitle: Test\n\n[Events]\n"
            "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
            "Dialogue: 0,0:00:01.50,0:00:03.25,Default,,0,0,0,,{\\i1}Namaste{\\i0}\n",
            encoding="utf-8",
        )
        (movies / "Movie.2024.lrc").write_text(
            "[ar:Artist]\n[00:01.50]First line\n[00:03.00]Second line\n",
            encoding="utf-8",
        )
        (movies / "Movie.2024.smi").write_text(
            "<SAMI><BODY><SYNC Start=1000><P>Hi<br>there"
            "<SYNC Start=3000><P>Bye</BODY></SAMI>",
            encoding="utf-8",
        )
        (movies / "Movie.2024.ta.vtt").write_bytes(
            b"\xff\xfe" + "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nTamil VTT\n".encode("utf-16-le")
        )
        (movies / "Movie.srt").write_text(
            "1\n00:00:00,500 --> 00:00:01,500\nShort name\n",
            encoding="utf-8",
        )
        # Unrelated / malformed names must not be matched as sidecars.
        (movies / "Other.srt").write_text("1\n00:00:00,000 --> 00:00:01,000\nX\n", encoding="utf-8")
        (movies / "Movie.2024Extra.srt").write_text("1\n00:00:00,000 --> 00:00:01,000\nX\n", encoding="utf-8")
        (movies / ".Movie.2024.srt").write_text("1\n00:00:00,000 --> 00:00:01,000\nX\n", encoding="utf-8")
        (movies / "Movie.2024.txt").write_text("not a subtitle", encoding="utf-8")

        embedded = [
            {"sub_index": 0, "stream_index": 0, "language": "eng", "title": "Embedded", "codec": "SUBRIP"}
        ]
        with patch.object(media_service, "_local_scan_roots", return_value=[self.root]), patch.object(
            media_service, "_probe_embedded_subtitle_tracks_for_path", return_value=embedded
        ):
            folders = self.client.get("/api/media/local-folders").json()["folders"]
            folder = next(f for f in folders if f["name"] == "Subtitled")
            items = self.client.get(f"/api/media/local-folders/{folder['id']}").json()["items"]
            movie_item = next(it for it in items if it["name"] == "Movie.2024.mkv")

            tracks = self.client.get(f"/api/media/local-tracks/{movie_item['id']}").json()["subtitles"]
            self.assertEqual(len(tracks), 7)
            self.assertEqual(tracks[0]["sub_index"], 0)
            self.assertEqual(
                [(t["sub_index"], t["language"], t["title"], t["codec"]) for t in tracks[1:]],
                [
                    (1, "en", "Movie.2024.en.srt", "SRT"),
                    (2, "hi", "Movie.2024.hi.ass", "ASS"),
                    (3, "und", "Movie.2024.lrc", "LRC"),
                    (4, "und", "Movie.2024.smi", "SMI"),
                    (5, "ta", "Movie.2024.ta.vtt", "VTT"),
                    (6, "und", "Movie.srt", "SRT"),
                ],
            )

            def sub_vtt(track: int):
                r = self.client.get(f"/api/media/local-subtitles/{movie_item['id']}?track={track}")
                self.assertEqual(r.status_code, 200, f"track={track} body={r.text}")
                self.assertTrue(r.text.startswith("WEBVTT"))
                return r.text

            srt = sub_vtt(1)
            self.assertIn("01:02:03.450 --> 01:02:05.000\nHello world", srt)
            ass = sub_vtt(2)
            self.assertIn("00:00:01.500 --> 00:00:03.250\nNamaste", ass)
            lrc = sub_vtt(3)
            self.assertIn("00:00:01.500 --> 00:00:03.000\nFirst line", lrc)
            self.assertIn("00:00:03.000 --> 00:00:07.000\nSecond line", lrc)
            smi = sub_vtt(4)
            self.assertIn("00:00:01.000 --> 00:00:03.000\nHi\nthere", smi)
            self.assertIn("00:00:03.000 --> 00:00:07.000\nBye", smi)
            vtt = sub_vtt(5)
            self.assertIn("Tamil VTT", vtt)
            short_srt = sub_vtt(6)
            self.assertIn("00:00:00.500 --> 00:00:01.500\nShort name", short_srt)
            self.assertEqual(
                self.client.get(f"/api/media/local-subtitles/{movie_item['id']}?track=99").status_code,
                400,
            )


if __name__ == "__main__":
    unittest.main()
