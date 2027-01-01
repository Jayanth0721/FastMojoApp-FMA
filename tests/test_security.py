"""Security regression tests for LAN lock, upload limits, path guards, and Trash safety."""

from __future__ import annotations

import io
import json
import os
import tempfile
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from fastapi import HTTPException
from fastapi.testclient import TestClient

import app as fastmojo_app
import backend.config as cfg
from backend.routers import cleaner as cleaner_router
from backend.routers import convert as convert_router
from backend.routers import fs_manager as fs_router
from backend.routers import media as media_router
from backend.routers import pdf as pdf_router
from backend.routers import system as system_router
from backend.routers import vault as vault_router
from backend.services import media as media_svc
from backend.services import storage_db as storage_db_svc
from backend.services import vault as vault_svc
from backend.services import vault_extras as vault_extras_svc


class SecurityHardeningTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        root = Path(cls._tmp.name).resolve()
        cls.root = root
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
            mock.patch.object(cfg, "WORKSPACE_CONFIG_PATH", root / "workspace_config.json"),
            mock.patch.object(cfg, "WORKSPACE_ROOT", str(root)),
            mock.patch.object(media_svc, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(vault_svc, "VAULT_DIR", cls.vault_dir),
            mock.patch.object(storage_db_svc, "DB_DIR", root),
        ]
        for patcher in cls._patches:
            patcher.start()

        cls.client = TestClient(fastmojo_app.app)
        cls.remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))
        cls.local = TestClient(fastmojo_app.app, client=("127.0.0.1", 51000))

    @classmethod
    def tearDownClass(cls) -> None:
        for patcher in reversed(cls._patches):
            patcher.stop()
        cls._tmp.cleanup()

    # ---- LAN lock / host-origin / path normalization ----

    def test_lan_lock_blocks_host_only_routes_and_traversal(self) -> None:
        with mock.patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with mock.patch.object(fastmojo_app, "get_settings", return_value={"lan_full_access": False}):
                for url in (
                    "/api/party/create",
                    "/api/party/create/",
                    "/api/party//create",
                    "/api/party/%63reate",
                ):
                    response = self.remote.post(url, json={"filename": "demo.mp4", "auth_mode": "qr"})
                    self.assertEqual(response.status_code, 403, url)
                for url in (
                    "/api/transfer/create",
                    "/api/transfer/create/",
                    "/api/transfer//create",
                    "/api/transfer/abc/stop/",
                ):
                    response = self.remote.post(url, json={"files": []})
                    self.assertEqual(response.status_code, 403, url)
                # Remote workspace routes stay locked.
                for url in ("/api/fs/roots", "/api/system/storage", "/api/media/list"):
                    self.assertEqual(self.remote.get(url).status_code, 403, url)
                # Guest streaming prefixes remain reachable (not rejected by the lock guard).
                audio_res = self.remote.get("/api/media/audio-stream/missing.mp4")
                self.assertEqual(audio_res.status_code, 403)
                self.assertEqual(audio_res.json().get("detail"), "Unauthorized stream access")
                self.assertNotEqual(self.remote.get("/api/party/missing-party/info").status_code, 403)

                # Host / Origin / fetch-site checks.
                self.assertEqual(
                    self.remote.get("/health", headers={"Host": "evil.example.com"}).status_code,
                    403,
                )
                self.assertEqual(
                    self.remote.get("/health", headers={"Origin": "http://evil.example.com"}).status_code,
                    403,
                )
                self.assertEqual(
                    self.remote.get("/health", headers={"Origin": "null"}).status_code,
                    403,
                )
                self.assertEqual(
                    self.local.get("/health", headers={"Origin": "http://evil.example.com"}).status_code,
                    403,
                )
                self.assertEqual(
                    self.remote.get("/health", headers={"Sec-Fetch-Site": "cross-site"}).status_code,
                    403,
                )
                self.assertEqual(
                    self.remote.get("/health", headers={"Origin": "http://testserver"}).status_code,
                    200,
                )
                self.assertEqual(
                    self.local.get("/health", headers={"Origin": "http://127.0.0.1:8000"}).status_code,
                    200,
                )
                self.assertEqual(self.remote.get("/health").status_code, 200)

        from app import _normalized_lock_path

        self.assertIsNone(
            _normalized_lock_path(SimpleNamespace(scope={"path": "/api/party/%2e%2e/fs/roots"}))
        )
        self.assertIsNone(
            _normalized_lock_path(SimpleNamespace(scope={"path": "/api/party/%5c..\\fs/roots"}))
        )
        self.assertEqual(
            _normalized_lock_path(SimpleNamespace(scope={"path": "/api/party/create/"})),
            "/api/party/create",
        )

    def test_cors_is_loopback_only(self) -> None:
        self.assertNotIn("null", cfg.CORS_ORIGINS)
        self.assertNotIn("file://", cfg.CORS_ORIGINS)
        self.assertNotIn("dioxus://index.html", cfg.CORS_ORIGINS)
        for origin in (
            "http://evil.example.com",
            "null",
            "http://192.168.1.50:8000",
            "http://evil.local:8000",
            "file://",
            "dioxus://index.html",
        ):
            response = self.client.get("/health", headers={"Origin": origin})
            self.assertIsNone(
                response.headers.get("access-control-allow-origin"),
                f"{origin} must not be allowed by CORS",
            )
        for origin in ("http://127.0.0.1:12345", "http://localhost:8000", "http://127.0.0.1:8000"):
            response = self.client.get("/health", headers={"Origin": origin})
            self.assertEqual(response.headers.get("access-control-allow-origin"), origin)
            self.assertEqual(response.headers.get("access-control-allow-credentials"), "true")

    def test_router_level_local_guards_when_middleware_bypassed(self) -> None:
        # Simulate the LAN lock middleware being bypassed while route guards still see lock state.
        with mock.patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with mock.patch.object(fastmojo_app, "get_settings", return_value={"lan_full_access": True}), \
                 mock.patch.object(fs_router, "get_settings", return_value={"lan_full_access": False}), \
                 mock.patch.object(media_router, "get_settings", return_value={"lan_full_access": False}), \
                 mock.patch.object(cleaner_router, "get_settings", return_value={"lan_full_access": False}):
                guarded = (
                    ("get", "/api/fs/roots", {}),
                    ("get", "/api/system/storage", {}),
                    ("post", "/api/system/storage", {"json": {}}),
                    ("get", "/api/settings", {}),
                    ("patch", "/api/settings", {"json": {}}),
                    ("get", "/api/backup/export", {}),
                    ("get", "/api/events", {}),
                    ("get", "/api/system/projector", {}),
                    ("post", "/api/system/projector", {"json": {"enabled": False}}),
                    ("get", "/api/system/check-update", {}),
                    ("get", "/api/system/download-update/status", {}),
                    ("get", "/api/cloud/configs", {}),
                    ("get", "/api/convert/formats", {}),
                    ("get", "/api/vault/list", {}),
                    ("get", "/api/media/list", {}),
                    ("get", "/api/cleaner/scan", {"params": {"path": str(self.root)}}),
                    ("post", "/api/transfer/create", {"json": {"files": []}}),
                )
                for method, url, kwargs in guarded:
                    response = getattr(self.remote, method)(url, **kwargs)
                    self.assertEqual(response.status_code, 403, f"{url} should be local-only")

                for url in (
                    "/api/fs/roots",
                    "/api/system/storage",
                    "/api/settings",
                    "/api/cloud/configs",
                    "/api/convert/formats",
                    "/api/vault/list",
                    "/api/media/list",
                    "/api/system/download-update/status",
                ):
                    self.assertEqual(self.local.get(url).status_code, 200, url)
                scan = self.local.get("/api/cleaner/scan", params={"path": str(self.root)})
                self.assertEqual(scan.status_code, 200)

    # ---- bounded uploads / imports ----

    def test_media_upload_limit_cleans_up_temp_file(self) -> None:
        for old in self.upload_dir.glob(".upload.*.tmp"):
            old.unlink(missing_ok=True)
        with mock.patch.object(media_svc, "MAX_MEDIA_UPLOAD_BYTES", 8):
            response = self.client.post(
                "/api/media/upload",
                files=[("files", ("too_big.bin", io.BytesIO(b"0123456789ABCDEF"), "application/octet-stream"))],
            )
        self.assertEqual(response.status_code, 413)
        self.assertFalse((self.upload_dir / "too_big.bin").exists())
        self.assertEqual(list(self.upload_dir.glob(".upload.*.tmp")), [])

    def test_convert_and_pdf_upload_limits_are_413(self) -> None:
        with mock.patch.object(convert_router, "MAX_CONVERT_BYTES", 4):
            response = self.client.post(
                "/api/convert",
                files={"file": ("notes.txt", io.BytesIO(b"0123456789"), "text/plain")},
            )
        self.assertEqual(response.status_code, 413)

        with mock.patch.object(pdf_router, "MAX_PDF_UPLOAD_BYTES", 4):
            inspect_res = self.client.post(
                "/api/pdf/inspect",
                files={"file": ("doc.pdf", io.BytesIO(b"%PDF-1.4 too large"), "application/pdf")},
            )
            merge_res = self.client.post(
                "/api/pdf/merge",
                files=[("files", ("doc.pdf", io.BytesIO(b"%PDF-1.4 too large"), "application/pdf"))],
            )
        self.assertEqual(inspect_res.status_code, 413)
        self.assertEqual(merge_res.status_code, 413)

        with mock.patch.object(pdf_router, "MAX_PDF_MULTI_FILES", 1):
            too_many = self.client.post(
                "/api/pdf/merge",
                files=[
                    ("files", ("a.pdf", io.BytesIO(b"%PDF-1.4"), "application/pdf")),
                    ("files", ("b.pdf", io.BytesIO(b"%PDF-1.4"), "application/pdf")),
                ],
            )
        self.assertEqual(too_many.status_code, 413)

        # Form field caps and duplicate single-file field parity with Rust.
        with mock.patch.object(pdf_router, "MAX_PDF_TEXT_FIELD_BYTES", 8):
            big_field = self.client.post(
                "/api/pdf/inspect",
                files={"file": ("doc.pdf", io.BytesIO(b"%PDF-1.4"), "application/pdf")},
                data={"password": "0123456789"},
            )
        self.assertEqual(big_field.status_code, 413)

        with mock.patch.object(pdf_router, "MAX_PDF_FIELDS", 1):
            too_many_fields = self.client.post(
                "/api/pdf/inspect",
                files={"file": ("doc.pdf", io.BytesIO(b"%PDF-1.4"), "application/pdf")},
                data={"password": "x", "extra": "y"},
            )
        self.assertEqual(too_many_fields.status_code, 400)

        duplicate_file = self.client.post(
            "/api/pdf/stamp-image",
            files=[
                ("file", ("doc.pdf", io.BytesIO(b"%PDF-1.4"), "application/pdf")),
                ("file", ("doc2.pdf", io.BytesIO(b"%PDF-1.4"), "application/pdf")),
            ],
        )
        self.assertEqual(duplicate_file.status_code, 400)

    def test_pdf_service_item_caps(self) -> None:
        from backend.services import pdf_studio

        with self.assertRaisesRegex(ValueError, "Too many new form fields"):
            pdf_studio.apply_pdf_form_ops(
                b"%PDF-1.4",
                "doc.pdf",
                new_fields_json=json.dumps(
                    [{"name": f"f{i}"} for i in range(pdf_studio.MAX_NEW_FORM_FIELDS + 1)]
                ),
            )
        with self.assertRaisesRegex(ValueError, "Too many markup items"):
            pdf_studio.apply_pdf_markup(
                b"%PDF-1.4",
                "doc.pdf",
                items_json=json.dumps(
                    [{"kind": "comment", "page": 1}] * (pdf_studio.MAX_MARKUP_ITEMS + 1)
                ),
            )
        with self.assertRaisesRegex(ValueError, "Too many pipeline steps"):
            pdf_studio.run_guided_pdf_pipeline(
                b"%PDF-1.4",
                "doc.pdf",
                steps_json=json.dumps(
                    [{"op": "compress"}] * (pdf_studio.MAX_PIPELINE_STEPS + 1)
                ),
            )

    def test_vault_import_limits_and_zip_enex_hardening(self) -> None:
        with mock.patch.object(vault_router, "MAX_VAULT_IMPORT_BYTES", 4):
            response = self.client.post(
                "/api/vault/import",
                files={"file": ("note.md", io.BytesIO(b"0123456789"), "text/markdown")},
                data={"folder": "Imported"},
            )
        self.assertEqual(response.status_code, 413)

        with mock.patch.object(vault_router, "MAX_VAULT_FOLDER_BYTES", 4):
            response = self.client.post(
                "/api/vault/import",
                files={"file": ("note.md", io.BytesIO(b"hi"), "text/markdown")},
                data={"folder": "toolong"},
            )
        self.assertEqual(response.status_code, 413)

        # Hidden / traversing folder names are rejected.
        for folder in (".hidden", "../Escape", "ok/../bad"):
            with self.assertRaises(HTTPException) as ctx:
                vault_extras_svc.import_vault_bundle("note.md", b"hi", folder=folder)
            self.assertEqual(ctx.exception.status_code, 400, folder)

        # ZIP with too many entries.
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            for idx in range(vault_extras_svc.MAX_ZIP_ENTRIES + 1):
                zf.writestr(f"note_{idx}.md", "x")
        with self.assertRaises(HTTPException) as ctx:
            vault_extras_svc.import_vault_bundle("bundle.zip", buf.getvalue(), folder="Imported")
        self.assertEqual(ctx.exception.status_code, 413)

        # ZIP per-entry and total extraction caps.
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
            zf.writestr("big.md", "A" * 200)
        with mock.patch.object(vault_extras_svc, "MAX_ZIP_ENTRY_BYTES", 10), \
             mock.patch.object(vault_extras_svc, "MAX_ZIP_TOTAL_BYTES", 1000):
            with self.assertRaises(HTTPException) as ctx:
                vault_extras_svc.import_vault_bundle("bundle.zip", buf.getvalue(), folder="Imported")
            self.assertEqual(ctx.exception.status_code, 413)
        with mock.patch.object(vault_extras_svc, "MAX_ZIP_ENTRY_BYTES", 100), \
             mock.patch.object(vault_extras_svc, "MAX_ZIP_TOTAL_BYTES", 10):
            with self.assertRaises(HTTPException) as ctx:
                vault_extras_svc.import_vault_bundle("bundle.zip", buf.getvalue(), folder="Imported")
            self.assertEqual(ctx.exception.status_code, 413)

        # Hidden ZIP segments are skipped, valid notes still import.
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr(".hidden/secret.md", "nope")
            zf.writestr("visible.md", "hello")
        result = vault_extras_svc.import_vault_bundle("bundle.zip", buf.getvalue(), folder="Imported")
        self.assertEqual(result["count"], 1)
        self.assertTrue(result["imported"][0].endswith("visible.md"))

        # ENEX DOCTYPE / internal entity declarations are rejected.
        for payload in (
            b'<?xml version="1.0"?><!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]>'
            b"<en-export><note><title>x</title><content>&xxe;</content></note></en-export>",
            b'<?xml version="1.0"?><!DOCTYPE foo><en-export></en-export>',
        ):
            with self.assertRaises(HTTPException) as ctx:
                vault_extras_svc.import_vault_bundle("notes.enex", payload, folder="Imported")
            self.assertEqual(ctx.exception.status_code, 400)

    # ---- Trash path safety / collision-safe restore ----

    def test_trash_restore_delete_direct_child_and_collisions(self) -> None:
        sandbox = Path(tempfile.mkdtemp(dir=self.root))
        trash_dir = sandbox / "trash"
        trash_dir.mkdir()
        home = sandbox / "home"
        downloads = home / "Downloads"
        downloads.mkdir(parents=True)

        direct = trash_dir / "001__taken.txt"
        direct.write_text("from-trash", encoding="utf-8")
        (downloads / "taken.txt").write_text("existing-1", encoding="utf-8")
        (downloads / "restored_taken.txt").write_text("existing-2", encoding="utf-8")

        nested_dir = trash_dir / "nested"
        nested_dir.mkdir()
        nested = nested_dir / "002__nested.txt"
        nested.write_text("nested", encoding="utf-8")

        outside = sandbox / "outside.txt"
        outside.write_text("outside", encoding="utf-8")

        env = {
            "FMA_FS_TRASH_BACKEND": "internal",
            "FMA_FS_TRASH_DIR": str(trash_dir),
        }
        with mock.patch.dict(os.environ, env), mock.patch("pathlib.Path.home", return_value=home):
            for bad in (str(nested), str(outside)):
                response = self.client.post("/api/fs/trash/restore", json={"stored": bad})
                self.assertEqual(response.status_code, 404, bad)
            self.assertTrue(nested.exists())
            self.assertTrue(outside.exists())

            restored = self.client.post("/api/fs/trash/restore", json={"stored": str(direct)})
            self.assertEqual(restored.status_code, 200)
            dest = Path(restored.json()["restored_to"])
            self.assertEqual(dest.name, "restored_2_taken.txt")
            self.assertEqual(dest.read_text(encoding="utf-8"), "from-trash")
            self.assertEqual((downloads / "taken.txt").read_text(encoding="utf-8"), "existing-1")
            self.assertEqual((downloads / "restored_taken.txt").read_text(encoding="utf-8"), "existing-2")
            self.assertFalse(direct.exists())

            deleted = self.client.post(
                "/api/fs/trash/delete",
                json={"stored": [str(nested), str(outside)]},
            )
            self.assertEqual(deleted.status_code, 200)
            self.assertEqual(deleted.json()["removed"], 0)
            self.assertTrue(nested.exists())
            self.assertTrue(outside.exists())

            deleted_direct = self.client.post(
                "/api/fs/trash/delete",
                json={"stored": [str(nested_dir)]},
            )
            self.assertEqual(deleted_direct.status_code, 200)
            self.assertEqual(deleted_direct.json()["removed"], 1)
            self.assertFalse(nested_dir.exists())

    # ---- filename validation ----

    def test_safe_filename_validation(self) -> None:
        for bad in ("", ".", "..", "../evil.txt", "dir/evil.txt", "dir\\evil.txt", "bad\x00name", "bad\x01name"):
            with self.assertRaises(HTTPException, msg=bad):
                cfg.safe_filename(bad)
        self.assertEqual(cfg.safe_filename("report..final.pdf"), "report..final.pdf")
        self.assertEqual(cfg.safe_filename(" notes (1).md "), "notes (1).md")
        if os.name == "nt":
            for bad in ("CON.txt", "nul", "COM1.md", "LPT9", "bad:name.txt", "trailing."):
                with self.assertRaises(HTTPException, msg=bad):
                    cfg.safe_filename(bad)

    # ---- update download cap ----

    def test_update_download_size_cap(self) -> None:
        sandbox = Path(tempfile.mkdtemp(dir=self.root))
        fake_home = sandbox / "home"

        class FakeResponse:
            headers = {"Content-Type": "application/octet-stream", "Content-Length": "100"}

            def __init__(self) -> None:
                self.sent = False

            def __enter__(self):
                return self

            def __exit__(self, *_exc):
                return False

            def read(self, _size: int = -1) -> bytes:
                if self.sent:
                    return b""
                self.sent = True
                return b"X" * 20

        with mock.patch.object(system_router, "_Path", wraps=Path) as patched_path:
            patched_path.home.return_value = fake_home
            with mock.patch.object(system_router, "MAX_UPDATE_DOWNLOAD_BYTES", 10), \
                 mock.patch.object(system_router.urllib.request, "urlopen", return_value=FakeResponse()):
                try:
                    system_router._run_update_download_worker(
                        "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/download/v1/app.exe",
                        "app.exe",
                    )
                finally:
                    with system_router._UPDATE_DL_LOCK:
                        state = dict(system_router._UPDATE_DL_STATE)
                    system_router._UPDATE_DL_STATE.update({"status": "idle", "error": ""})
        self.assertEqual(state["status"], "error")
        self.assertIn("size limit", state["error"])
        self.assertFalse((fake_home / "Downloads" / "FastMojoApp-Updates" / "app.exe").exists())


if __name__ == "__main__":
    unittest.main()
