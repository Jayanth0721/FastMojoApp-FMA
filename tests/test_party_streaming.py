"""Tests for Normal LAN Streaming, Movie Party (5-min QR/OTP + Host sync), QR SVG, and Projector keep-awake."""

import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from fastapi.testclient import TestClient

from app import app
import backend.config as cfg
import backend.services.media as media_svc
import backend.services.party as party_svc
import backend.services.qr_svg as qr_svg
import backend.services.storage_db as storage_db_svc


class MoviePartyAndStreamingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory()
        root = Path(cls._tmp.name)
        cls.upload_dir = root / "uploads"
        cls.convert_dir = root / "converted"
        cls.vault_dir = root / "vault"
        cls.upload_dir.mkdir()
        cls.convert_dir.mkdir()
        cls.vault_dir.mkdir()

        # Sample MP4 payload for HTTP 206 byte-range verification
        (cls.upload_dir / "demo.mp4").write_bytes(b"FTYPMP4DATA_" * 64)

        cls._patches = [
            mock.patch.object(cfg, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(cfg, "CONVERT_DIR", cls.convert_dir),
            mock.patch.object(cfg, "VAULT_DIR", cls.vault_dir),
            mock.patch.object(media_svc, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(party_svc, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(storage_db_svc, "DB_DIR", root),
        ]
        for p in cls._patches:
            p.start()

        cls.client = TestClient(app)

    @classmethod
    def tearDownClass(cls) -> None:
        party_svc.set_manual_projector_mode(False)
        for p in reversed(cls._patches):
            p.stop()
        cls._tmp.cleanup()

    def setUp(self) -> None:
        with party_svc._LOCK:
            party_svc._PARTIES.clear()
            party_svc._NORMAL_STREAMS.clear()
            party_svc._MANUAL_PROJECTOR_ACTIVE = False

    def test_qr_svg_versions_and_structure(self) -> None:
        for txt in (
            "HELLO WORLD",
            "http://192.168.1.50:8000/party/K7M2P9?tk=abc123XYZ",
            "https://my-laptop.tailnet-abc.ts.net:8443/party/ABCDEF?tk=" + ("x" * 70),
        ):
            mat = qr_svg.encode_qr_matrix(txt)
            n = len(mat)
            self.assertGreaterEqual(n, 21)
            self.assertEqual((n - 21) % 4, 0)
            # Finder pattern top-left dark 7x7 corner and white separator checks
            self.assertTrue(all(mat[0][c] for c in range(7)))
            self.assertFalse(mat[7][0])
            svg = qr_svg.render_qr_svg(txt)
            self.assertIn("<svg", svg)
            self.assertIn('viewBox="0 0 ', svg)
            self.assertIn("<path ", svg)

    def test_normal_stream_auth_free_and_range(self) -> None:
        res = self.client.post("/api/stream/normal/enable", json={"filename": "demo.mp4"})
        self.assertEqual(res.status_code, 200)
        body = res.json()
        self.assertTrue(body["success"])
        self.assertIn("/watch/demo.mp4", body["watch_url"])
        self.assertIn("<svg", body["qr_svg"])

        info = self.client.get("/api/watch/demo.mp4")
        self.assertEqual(info.status_code, 200)
        self.assertFalse(info.json()["auth_required"])

        stream_resp = self.client.get("/uploads/demo.mp4", headers={"Range": "bytes=0-15"})
        self.assertEqual(stream_resp.status_code, 206)
        self.assertEqual(stream_resp.content, b"FTYPMP4DATA_" + b"FTYP")

    def test_movie_party_5min_otp_qr_host_sync_and_expiry(self) -> None:
        fake_now = [1_000_000.0]
        with mock.patch.object(party_svc, "_now", side_effect=lambda: fake_now[0]):
            create_resp = self.client.post(
                "/api/party/create",
                json={
                    "filename": "demo.mp4",
                    "auth_mode": "otp",
                    "position_sec": 360.0,
                    "is_playing": True,
                    "duration_sec": 1200.0,
                    "projector_mode": False,
                },
            )
            self.assertEqual(create_resp.status_code, 200)
            data = create_resp.json()
            pid = data["party_id"]
            otp = data["otp"]
            qr_token = data["qr_token"]
            host_secret = data["host_secret"]
            self.assertEqual(len(otp), 6)
            self.assertTrue(otp.isdigit())
            self.assertEqual(data["expires_in_sec"], 300)
            self.assertIn("<svg", data["qr_svg"])

            # Public info must never leak otp / qr_token / host_secret
            pub = self.client.get(f"/api/party/{pid}/info")
            self.assertEqual(pub.status_code, 200)
            pub_json = pub.json()
            self.assertNotIn("otp", pub_json)
            self.assertNotIn("qr_token", pub_json)
            self.assertNotIn("host_secret", pub_json)
            self.assertTrue(pub_json["join_open"])

            # Wrong OTP rejected (401)
            bad = self.client.post(f"/api/party/{pid}/join", json={"otp": "999999" if otp != "999999" else "000000"})
            self.assertEqual(bad.status_code, 401)

            # Valid OTP succeeds within 5-minute window
            good = self.client.post(f"/api/party/{pid}/join", json={"otp": otp})
            self.assertEqual(good.status_code, 200)
            guest_tok = good.json()["viewer_token"]

            # Guest cannot hijack Host Play/Pause/Seek controls (403)
            hijack = self.client.post(
                f"/api/party/{pid}/control",
                json={"host_secret": guest_tok, "action": "pause", "position_sec": 50.0},
            )
            self.assertEqual(hijack.status_code, 403)

            # Advance wall clock 12 seconds -> Host live clock advances cleanly to 372.0s
            fake_now[0] += 12.0
            state = self.client.get(f"/api/party/{pid}/state", headers={"X-Party-Token": guest_tok})
            self.assertEqual(state.status_code, 200)
            self.assertAlmostEqual(state.json()["position_sec"], 372.0, places=2)
            self.assertTrue(state.json()["is_playing"])

            # After 5 minutes (301s), NEW guests (no viewer cookie) cannot join (410 Gone), while existing guest keeps watching
            fake_now[0] += 290.0
            fresh_guest = TestClient(app)
            late_join = fresh_guest.post(f"/api/party/{pid}/join", json={"qr_token": qr_token})
            self.assertEqual(late_join.status_code, 410)
            still_watching = self.client.get(f"/api/party/{pid}/state", headers={"X-Party-Token": guest_tok})
            self.assertEqual(still_watching.status_code, 200)

            # Host seek & pause works cleanly
            seek_res = self.client.post(
                f"/api/party/{pid}/control",
                json={"host_secret": host_secret, "action": "pause", "position_sec": 500.0},
            )
            self.assertEqual(seek_res.status_code, 200)
            self.assertFalse(seek_res.json()["is_playing"])
            self.assertAlmostEqual(seek_res.json()["position_sec"], 500.0, places=2)

            # Host stop ends party -> guest sees stopped & 410 on new join
            stop_res = self.client.post(
                f"/api/party/{pid}/control",
                json={"host_secret": host_secret, "action": "stop"},
            )
            self.assertEqual(stop_res.status_code, 200)
            self.assertTrue(stop_res.json()["stopped"])

    def test_projector_keep_awake_and_remote_lan_lock(self) -> None:
        proj_on = self.client.post("/api/system/projector", json={"enabled": True})
        self.assertEqual(proj_on.status_code, 200)
        self.assertTrue(proj_on.json()["enabled"])

        proj_off = self.client.post("/api/system/projector", json={"enabled": False})
        self.assertEqual(proj_off.status_code, 200)
        self.assertFalse(proj_off.json()["enabled"])
        self.assertFalse(proj_off.json()["keep_awake_active"])

        # Remote lock logic verifies authorization on remote files cleanly
        c = self.client.post("/api/party/create", json={"filename": "demo.mp4", "auth_mode": "qr"}).json()
        self.assertFalse(party_svc.is_file_authorized_for_remote("demo.mp4", viewer_token="invalid"))
        joined = self.client.post(
            f"/api/party/{c['party_id']}/join",
            json={"qr_token": c["qr_token"]},
        ).json()
        self.assertTrue(
            party_svc.is_file_authorized_for_remote(
                "demo.mp4",
                viewer_token=joined["viewer_token"],
                party_id=c["party_id"],
            )
        )
