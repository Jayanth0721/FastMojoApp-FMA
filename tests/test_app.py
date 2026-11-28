"""Integration and security tests for FastMojoApp FastAPI backend."""

import io
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from fastapi.testclient import TestClient

from app import app
import backend.config as cfg
import backend.services.converter as conv_svc
import backend.services.media as media_svc
import backend.services.vault as vault_svc


class FastMojoAppTests(unittest.TestCase):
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

        cls._patches = [
            mock.patch.object(cfg, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(cfg, "CONVERT_DIR", cls.convert_dir),
            mock.patch.object(cfg, "VAULT_DIR", cls.vault_dir),
            mock.patch.object(media_svc, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(conv_svc, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(conv_svc, "CONVERT_DIR", cls.convert_dir),
            mock.patch.object(vault_svc, "VAULT_DIR", cls.vault_dir),
        ]
        for p in cls._patches:
            p.start()

        cls.client = TestClient(app)

    @classmethod
    def tearDownClass(cls) -> None:
        for p in reversed(cls._patches):
            p.stop()
        cls._tmp.cleanup()

    def test_health_endpoints(self) -> None:
        for path in ("/health", "/api/health"):
            resp = self.client.get(path)
            self.assertEqual(resp.status_code, 200)
            data = resp.json()
            self.assertEqual(data["status"], "ok")
            self.assertIn("capabilities", data)
            self.assertIn("storage", data)
            self.assertEqual(set(data["features"]), {"media", "convert", "vault"})

    def test_spa_routes_and_api_404(self) -> None:
        for route in ("/", "/media", "/convert", "/vault", "/tutorial", "/settings"):
            resp = self.client.get(route)
            self.assertEqual(resp.status_code, 200)
            self.assertIn("text/html", resp.headers.get("content-type", ""))

        missing_api = self.client.get("/api/nonexistent/route")
        self.assertEqual(missing_api.status_code, 404)

        css_resp = self.client.get("/assets/app.css")
        self.assertEqual(css_resp.status_code, 200)
        self.assertIn("text/css", css_resp.headers.get("content-type", ""))

        missing_asset = self.client.get("/assets/nonexistent_file.css")
        self.assertEqual(missing_asset.status_code, 404)

        logo_resp = self.client.get("/assets/logo.jpeg")
        self.assertEqual(logo_resp.status_code, 200)
        self.assertIn("image/jpeg", logo_resp.headers.get("content-type", ""))

    def test_media_crud_and_range_request(self) -> None:
        filename = "sample_clip.mp4"
        payload = b"0123456789ABCDEF" * 4

        upload = self.client.post(
            "/api/media/upload",
            files=[("files", (filename, io.BytesIO(payload), "video/mp4"))],
        )
        self.assertEqual(upload.status_code, 200)
        self.assertEqual(upload.json()["files"][0]["filename"], filename)

        listed = self.client.get("/api/media/list")
        self.assertEqual(listed.status_code, 200)
        names = [item["name"] for item in listed.json()["video"]]
        self.assertIn(filename, names)

        partial = self.client.get(
            f"/uploads/{filename}",
            headers={"Range": "bytes=0-15"},
        )
        self.assertEqual(partial.status_code, 206)
        self.assertEqual(partial.content, payload[:16])
        self.assertEqual(partial.headers.get("content-type"), "video/mp4")
        self.assertEqual(
            partial.headers.get("content-range"), f"bytes 0-15/{len(payload)}"
        )

        renamed = "renamed_clip.mp4"
        rename_resp = self.client.post(
            f"/api/media/rename/{filename}",
            data={"new_name": renamed},
        )
        self.assertEqual(rename_resp.status_code, 200)

        delete_resp = self.client.delete(f"/api/media/delete/{renamed}")
        self.assertEqual(delete_resp.status_code, 200)
        self.assertFalse((self.upload_dir / renamed).exists())

    def test_vault_crud_and_traversal_guard(self) -> None:
        folder = "projects"
        note = f"{folder}/sample.md"
        renamed_note = f"{folder}/renamed.md"

        resp_folder = self.client.post(
            "/api/vault/create",
            data={"path": folder, "type": "folder"},
        )
        self.assertEqual(resp_folder.status_code, 200)

        resp_note = self.client.post(
            "/api/vault/create",
            data={"path": note, "content": "# Hello\n[[welcome]]", "type": "file"},
        )
        self.assertEqual(resp_note.status_code, 200)

        read_resp = self.client.get("/api/vault/read", params={"path": note})
        self.assertEqual(read_resp.status_code, 200)
        self.assertIn("[[welcome]]", read_resp.json()["content"])

        write_resp = self.client.post(
            "/api/vault/write",
            data={"path": note, "content": "# Updated\nBody"},
        )
        self.assertEqual(write_resp.status_code, 200)

        rename_resp = self.client.post(
            "/api/vault/rename",
            data={"oldPath": note, "newPath": renamed_note},
        )
        self.assertEqual(rename_resp.status_code, 200)

        traversal = self.client.get("/api/vault/read", params={"path": "../app.py"})
        self.assertEqual(traversal.status_code, 400)

        del_resp = self.client.post("/api/vault/delete", data={"path": folder})
        self.assertEqual(del_resp.status_code, 200)
        self.assertFalse((self.vault_dir / folder).exists())

    def test_convert_validation_and_traversal_guard(self) -> None:
        bad = self.client.post(
            "/api/convert",
            files={"file": ("notes.xyz", io.BytesIO(b"hello"), "application/octet-stream")},
        )
        self.assertEqual(bad.status_code, 200)
        self.assertFalse(bad.json()["success"])

        # Check supported formats endpoint
        fmt_resp = self.client.get("/api/convert/formats")
        self.assertEqual(fmt_resp.status_code, 200)
        fmts = fmt_resp.json().get("formats", {})
        self.assertIn("pdf", fmts)
        self.assertIn("docx", fmts)
        self.assertIn("txt", fmts)
        self.assertIn("png", fmts)
        self.assertIn("pptx", fmts)

        # Successful conversion test: txt -> pptx
        pptx_resp = self.client.post(
            "/api/convert",
            data={"target_format": "pptx"},
            files={"file": ("slides.txt", io.BytesIO(b"# Introduction\nSlide bullet 1\nSlide bullet 2"), "text/plain")},
        )
        self.assertEqual(pptx_resp.status_code, 200)
        self.assertTrue(pptx_resp.json()["success"])
        self.assertTrue(pptx_resp.json()["filename"].endswith(".pptx"))

        # Successful conversion test: txt -> pdf
        conv_resp = self.client.post(
            "/api/convert",
            data={"target_format": "pdf"},
            files={"file": ("test_doc.txt", io.BytesIO(b"Hello world Filee conversion!"), "text/plain")},
        )
        self.assertEqual(conv_resp.status_code, 200)
        conv_data = conv_resp.json()
        self.assertTrue(conv_data["success"])
        self.assertTrue(conv_data["filename"].endswith(".pdf"))

        # Successful conversion test: csv -> xlsx
        csv_resp = self.client.post(
            "/api/convert",
            data={"target_format": "xlsx"},
            files={"file": ("records.csv", io.BytesIO(b"Name,Age,Role\nAlice,30,Developer\nBob,40,Architect"), "text/csv")},
        )
        self.assertEqual(csv_resp.status_code, 200)
        self.assertTrue(csv_resp.json()["success"])
        self.assertTrue(csv_resp.json()["filename"].endswith(".xlsx"))

        # Test batch zip download
        zip_resp = self.client.get("/api/convert/batch-zip")
        self.assertEqual(zip_resp.status_code, 200)
        self.assertEqual(zip_resp.headers.get("content-type"), "application/zip")

        listed = self.client.get("/api/convert/list")
        self.assertEqual(listed.status_code, 200)
        self.assertIn("files", listed.json())

        traversal = self.client.get("/api/convert/download/..%2Fapp.py")
        self.assertIn(traversal.status_code, (400, 404))

    def test_cloud_endpoints(self) -> None:
        configs_resp = self.client.get("/api/cloud/configs")
        self.assertEqual(configs_resp.status_code, 200)
        configs = configs_resp.json()["configs"]
        self.assertTrue(any(c["provider"] == "casaos_nas" for c in configs))

        browse_resp = self.client.get("/api/cloud/browse/casaos_nas")
        self.assertEqual(browse_resp.status_code, 200)
        self.assertIn("files", browse_resp.json())

        import_resp = self.client.post(
            "/api/cloud/import",
            json={"provider": "casaos_nas", "remote_path": "/Movies/SampleMovie.mp4"},
        )
        self.assertEqual(import_resp.status_code, 200)
        self.assertTrue(import_resp.json()["success"])


if __name__ == "__main__":
    unittest.main()
