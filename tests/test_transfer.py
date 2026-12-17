"""Integration and security tests for direct LAN Wi-Fi File Transfer (QR / 6-digit PIN)."""

import io
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from fastapi.testclient import TestClient

from app import app
import backend.config as cfg
import backend.services.transfer as transfer_svc


class TransferTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory()
        cls.upload_dir = Path(cls._tmp.name) / "uploads"
        cls.upload_dir.mkdir()
        cls._patches = [
            mock.patch.object(cfg, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(transfer_svc, "UPLOAD_DIR", cls.upload_dir),
        ]
        for p in cls._patches:
            p.start()
        cls.client = TestClient(app)

    @classmethod
    def tearDownClass(cls) -> None:
        for p in reversed(cls._patches):
            p.stop()
        cls._tmp.cleanup()

    def test_qr_pin_transfer_lifecycle_and_traversal_guard(self) -> None:
        created = self.client.post("/api/transfer/create", json={"files": []})
        self.assertEqual(created.status_code, 200)
        data = created.json()
        sid = data["session_id"]
        pin = data["pin"]
        tok = data["session_token"]
        self.assertEqual(len(pin), 6)
        self.assertIn("<svg", data["qr_svg"])

        info = self.client.get(f"/api/transfer/{sid}/info")
        self.assertEqual(info.status_code, 200)
        self.assertFalse(info.json()["authorized"])
        self.assertNotIn("pin", info.json())

        # Peer joins using 6-digit PIN
        joined = self.client.post(f"/api/transfer/{sid}/join", json={"pin": pin})
        self.assertEqual(joined.status_code, 200)
        self.assertTrue(joined.json()["authorized"])
        self.assertEqual(joined.json()["session_token"], tok)

        # Upload with traversal attempt gets stripped strictly into UPLOAD_DIR
        payload = b"hello-wifi-transfer"
        up = self.client.post(
            f"/api/transfer/{sid}/upload?tk={tok}",
            files=[("files", ("../../evil.txt", io.BytesIO(payload), "text/plain"))],
        )
        self.assertEqual(up.status_code, 200)
        entry = up.json()["uploaded"][0]
        self.assertNotIn("..", entry["name"])
        self.assertTrue((self.upload_dir / entry["name"]).is_file())

        dl = self.client.get(f"/api/transfer/{sid}/download/{entry['id']}?tk={tok}")
        self.assertEqual(dl.status_code, 200)
        self.assertEqual(dl.content, payload)
        self.assertEqual(dl.headers.get("x-content-type-options"), "nosniff")

        stopped = self.client.post(f"/api/transfer/{sid}/stop")
        self.assertEqual(stopped.status_code, 200)
        after = self.client.get(f"/api/transfer/{sid}/files?tk={tok}")
        self.assertEqual(after.status_code, 410)

    def test_pin_bruteforce_locks_session(self) -> None:
        sid = self.client.post("/api/transfer/create", json={"files": []}).json()["session_id"]
        for _ in range(4):
            r = self.client.post(f"/api/transfer/{sid}/join", json={"pin": "000000"})
            self.assertEqual(r.status_code, 401)
        locked = self.client.post(f"/api/transfer/{sid}/join", json={"pin": "000000"})
        self.assertEqual(locked.status_code, 429)


if __name__ == "__main__":
    unittest.main()
