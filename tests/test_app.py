"""Integration and security tests for FastMojoApp FastAPI backend."""

import io
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from fastapi.testclient import TestClient

from app import app
import backend.config as cfg
import backend.services.cloud as cloud_svc
import backend.services.converter as conv_svc
import backend.services.media as media_svc
import backend.services.pdf_studio as pdf_studio_svc
import backend.services.storage_db as storage_db_svc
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
            mock.patch.object(cfg, "WORKSPACE_CONFIG_PATH", root / "workspace_config.json"),
            mock.patch.object(cfg, "WORKSPACE_ROOT", str(root)),
            mock.patch.object(cfg, "SETUP_COMPLETED", False),
            mock.patch.object(media_svc, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(conv_svc, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(conv_svc, "CONVERT_DIR", cls.convert_dir),
            mock.patch.object(pdf_studio_svc, "CONVERT_DIR", cls.convert_dir),
            mock.patch.object(cloud_svc, "UPLOAD_DIR", cls.upload_dir),
            mock.patch.object(cloud_svc, "CONFIG_FILE", root / "cloud_configs.json"),
            mock.patch.object(vault_svc, "VAULT_DIR", cls.vault_dir),
            mock.patch.object(storage_db_svc, "DB_DIR", root),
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
            self.assertIn("ffmpeg", data["capabilities"])
            self.assertIn("pdf_editor", data["capabilities"])
            self.assertIn("ocr", data["capabilities"])
            self.assertIn("storage", data)
            self.assertEqual(set(data["features"]), {"media", "convert", "vault"})

        storage_get = self.client.get("/api/system/storage")
        self.assertEqual(storage_get.status_code, 200)
        self.assertIn("uploads", storage_get.json())

        custom_root = self.upload_dir.parent / "custom_ws"
        storage_post = self.client.post(
            "/api/system/storage",
            json={
                "workspace_root": str(custom_root),
                "uploads": str(custom_root / "uploads"),
                "converted": str(custom_root / "converted"),
                "vault": str(custom_root / "vault"),
                "create_missing": True,
                "setup_completed": True,
                "permissions": {
                    "local_storage": True,
                    "media_library": True,
                    "pdf_studio": True,
                    "knowledge_vault": True,
                },
            },
        )
        self.assertEqual(storage_post.status_code, 200)
        self.assertTrue(storage_post.json()["success"])
        self.assertTrue((custom_root / "uploads").is_dir())
        self.assertTrue((custom_root / "converted").is_dir())
        self.assertTrue((custom_root / "vault").is_dir())

        # Restore original temp dirs for remaining tests
        self.client.post(
            "/api/system/storage",
            json={
                "workspace_root": str(self.upload_dir.parent),
                "uploads": str(self.upload_dir),
                "converted": str(self.convert_dir),
                "vault": str(self.vault_dir),
                "create_missing": True,
                "setup_completed": False,
            },
        )

    def test_spa_routes_and_api_404(self) -> None:
        for route in ("/", "/media", "/convert", "/vault", "/tutorial", "/settings"):
            resp = self.client.get(route)
            self.assertEqual(resp.status_code, 200)
            self.assertIn("text/html", resp.headers.get("content-type", ""))
            self.assertIn("id=\"fma-boot-bg\"", resp.text)
            self.assertIn("id=\"fma-boot-splash\"", resp.text)
            self.assertIn("/assets/logo.jpeg", resp.text)

        missing_api = self.client.get("/api/nonexistent/route")
        self.assertEqual(missing_api.status_code, 404)

        css_resp = self.client.get("/assets/styles/01-base.css")
        if css_resp.status_code == 404:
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

        full = self.client.get(f"/uploads/{filename}")
        self.assertEqual(full.status_code, 200)
        self.assertEqual(full.headers.get("accept-ranges"), "bytes")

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

        # Pre-overwrite snapshot created & content search finds updated note
        search_resp = self.client.get("/api/vault/search", params={"q": "Updated"})
        self.assertEqual(search_resp.status_code, 200)
        hits = search_resp.json()["results"]
        self.assertTrue(any(h["path"] == note for h in hits))

        snaps_resp = self.client.get("/api/vault/snapshots", params={"path": note})
        self.assertEqual(snaps_resp.status_code, 200)
        snaps = snaps_resp.json()["snapshots"]
        self.assertGreaterEqual(len(snaps), 1)

        restore_resp = self.client.post(
            "/api/vault/snapshots/restore",
            data={"path": note, "snapId": snaps[0]["id"]},
        )
        self.assertEqual(restore_resp.status_code, 200)
        self.assertIn("[[welcome]]", restore_resp.json()["content"])

        # Re-write updated content before rename test proceeds
        self.client.post("/api/vault/write", data={"path": note, "content": "# Updated\nBody"})

        rename_resp = self.client.post(
            "/api/vault/rename",
            data={"oldPath": note, "newPath": renamed_note},
        )
        self.assertEqual(rename_resp.status_code, 200)

        # Plain-text (.txt) note should preserve .txt without forcing .md
        txt_note = f"{folder}/roadmap.txt"
        txt_create = self.client.post(
            "/api/vault/create",
            data={"path": txt_note, "content": "Plain text note\nLine 2", "type": "file"},
        )
        self.assertEqual(txt_create.status_code, 200)
        self.assertEqual(txt_create.json()["path"], txt_note)
        txt_read = self.client.get("/api/vault/read", params={"path": txt_note})
        self.assertEqual(txt_read.status_code, 200)
        self.assertEqual(txt_read.json()["content"], "Plain text note\nLine 2")

        # Keep-style quick notes persistence
        keep_payload = [{"id": "n1", "title": "Shopping", "body": "Milk\nCoffee", "color": "amber", "pinned": True, "updated_at": "2026-11-28"}]
        keep_save = self.client.post("/api/vault/keep", json=keep_payload)
        self.assertEqual(keep_save.status_code, 200)
        keep_get = self.client.get("/api/vault/keep")
        self.assertEqual(keep_get.status_code, 200)
        self.assertEqual(len(keep_get.json()), 1)
        self.assertEqual(keep_get.json()[0]["title"], "Shopping")

        traversal = self.client.get("/api/vault/read", params={"path": "../app.py"})
        self.assertEqual(traversal.status_code, 400)

        del_resp = self.client.post("/api/vault/delete", data={"path": folder})
        self.assertEqual(del_resp.status_code, 200)
        self.assertFalse((self.vault_dir / folder).exists())

    def test_vault_extras_settings_and_backup(self) -> None:
        # Daily note idempotency
        daily1 = self.client.post("/api/vault/daily", data={"date": "2026-12-04"})
        self.assertEqual(daily1.status_code, 200)
        self.assertTrue(daily1.json()["created"])
        daily2 = self.client.post("/api/vault/daily", data={"date": "2026-12-04"})
        self.assertEqual(daily2.status_code, 200)
        self.assertFalse(daily2.json()["created"])

        # Templates list + apply
        tpls = self.client.get("/api/vault/templates")
        self.assertEqual(tpls.status_code, 200)
        self.assertGreaterEqual(len(tpls.json()["templates"]), 4)
        applied = self.client.post(
            "/api/vault/templates/apply",
            data={"templateId": "meeting", "title": "Weekly Sync", "path": "Meetings/sync.md"},
        )
        self.assertEqual(applied.status_code, 200)
        self.assertIn("Weekly Sync", applied.json()["content"])

        # Tag extraction
        tags_resp = self.client.get("/api/vault/tags")
        self.assertEqual(tags_resp.status_code, 200)
        tag_names = {t["tag"] for t in tags_resp.json()["tags"]}
        self.assertIn("daily", tag_names)
        self.assertIn("meeting", tag_names)

        # Export HTML & PDF
        html_exp = self.client.get("/api/vault/export", params={"path": "Meetings/sync.md", "format": "html"})
        self.assertEqual(html_exp.status_code, 200)
        self.assertIn(b"Weekly Sync", html_exp.content)
        pdf_exp = self.client.get("/api/vault/export", params={"path": "Meetings/sync.md", "format": "pdf"})
        self.assertEqual(pdf_exp.status_code, 200)
        self.assertTrue(pdf_exp.content.startswith(b"%PDF"))

        # Import Evernote ENEX
        enex = (
            b'<?xml version="1.0" encoding="UTF-8"?>'
            b"<en-export><note><title>Imported Idea</title><tag>idea</tag>"
            b"<content><![CDATA[<en-note><div>Hello Evernote</div></en-note>]]></content>"
            b"</note></en-export>"
        )
        imp = self.client.post(
            "/api/vault/import",
            files={"file": ("notes.enex", io.BytesIO(enex), "application/xml")},
            data={"folder": "Imported"},
        )
        self.assertEqual(imp.status_code, 200)
        self.assertEqual(imp.json()["count"], 1)

        # SQLite settings + full app ZIP backup
        patch_res = self.client.patch("/api/settings", json={"vault_autosave": False, "ollama_model": "qwen2.5"})
        self.assertEqual(patch_res.status_code, 200)
        get_res = self.client.get("/api/settings")
        self.assertEqual(get_res.status_code, 200)
        self.assertEqual(get_res.json()["ollama_model"], "qwen2.5")

        bak = self.client.get("/api/backup/export")
        self.assertEqual(bak.status_code, 200)
        self.assertTrue(bak.content.startswith(b"PK"))

        # AI endpoint returns graceful response even when Ollama is offline
        ai = self.client.post("/api/vault/ai/ask", data={"prompt": "Summarize Weekly Sync", "notePath": "Meetings/sync.md"})
        self.assertEqual(ai.status_code, 200)
        self.assertIn("answer", ai.json())

    def test_media_audio_tracks_and_language_pref(self) -> None:
        import shutil
        import subprocess

        # Persist media_language preference via /api/settings
        res = self.client.patch("/api/settings", json={"media_language": "hin"})
        self.assertEqual(res.status_code, 200)
        self.assertEqual(self.client.get("/api/settings").json()["media_language"], "hin")

        ffmpeg_bin = shutil.which("ffmpeg")
        if not ffmpeg_bin:
            return
        multi_mp4 = self.upload_dir / "dual_audio.mp4"
        subprocess.run(
            [
                ffmpeg_bin,
                "-y",
                "-f", "lavfi", "-i", "color=c=black:s=64x64:d=0.5",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=0.5",
                "-f", "lavfi", "-i", "sine=frequency=880:duration=0.5",
                "-map", "0:v:0", "-map", "1:a:0", "-map", "2:a:0",
                "-metadata:s:a:0", "language=eng",
                "-metadata:s:a:1", "language=hin",
                "-c:v", "libx264", "-c:a", "aac", "-shortest",
                str(multi_mp4),
            ],
            capture_output=True,
            check=True,
        )
        tracks_res = self.client.get("/api/media/tracks/dual_audio.mp4")
        self.assertEqual(tracks_res.status_code, 200)
        tracks = tracks_res.json()["tracks"]
        self.assertEqual(len(tracks), 2)
        self.assertEqual(tracks[0]["language"], "eng")
        self.assertEqual(tracks[1]["language"], "hin")

        # Streaming track 1 remuxes & serves valid MP4 bytes
        stream_res = self.client.get("/uploads/dual_audio.mp4", params={"audio_track": 1})
        self.assertEqual(stream_res.status_code, 200)
        self.assertGreater(len(stream_res.content), 100)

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
        self.assertIn("jpg", fmts)
        self.assertIn("mp4a", fmts)
        self.assertIn("m4a", fmts)
        self.assertIn("pptx", fmts)

        # PNG <-> JPG conversion test
        from PIL import Image
        png_buf = io.BytesIO()
        Image.new("RGBA", (32, 32), (220, 38, 38, 128)).save(png_buf, format="PNG")
        jpg_resp = self.client.post(
            "/api/convert",
            data={"target_format": "jpg"},
            files={"file": ("sample.png", io.BytesIO(png_buf.getvalue()), "image/png")},
        )
        self.assertEqual(jpg_resp.status_code, 200)
        self.assertTrue(jpg_resp.json()["success"])
        self.assertTrue(jpg_resp.json()["filename"].endswith(".jpg"))

        jpg_bytes = self.client.get(f"/api/convert/download/{jpg_resp.json()['filename']}").content
        back_png = self.client.post(
            "/api/convert",
            data={"target_format": "png"},
            files={"file": ("sample.jpg", io.BytesIO(jpg_bytes), "image/jpeg")},
        )
        self.assertEqual(back_png.status_code, 200)
        self.assertTrue(back_png.json()["success"])
        self.assertTrue(back_png.json()["filename"].endswith(".png"))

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
        casa = next(c for c in configs if c["provider"] == "casaos_nas")
        self.assertNotIn("password", casa)
        self.assertIn("password_masked", casa)

        # Non-WebDAV demo profile keeps its sample listing without hitting the network.
        browse_resp = self.client.get("/api/cloud/browse/google_drive")
        self.assertEqual(browse_resp.status_code, 200)
        browse = browse_resp.json()
        self.assertTrue(browse["files"])
        self.assertIsNone(browse["error"])
        self.assertFalse(browse["offline"])

        import_resp = self.client.post(
            "/api/cloud/import",
            json={"provider": "google_drive", "remote_path": "/Movies/SampleMovie.mp4"},
        )
        self.assertEqual(import_resp.status_code, 200)
        self.assertTrue(import_resp.json()["success"])

        # Unknown / malformed providers and traversal paths fail cleanly.
        self.assertEqual(
            self.client.post(
                "/api/cloud/import",
                json={"provider": "ghost_drive", "remote_path": "/a.mp4"},
            ).status_code,
            404,
        )
        self.assertEqual(
            self.client.get("/api/cloud/browse/bad%20provider").status_code,
            400,
        )
        self.assertEqual(
            self.client.post(
                "/api/cloud/import",
                json={"provider": "google_drive", "remote_path": "../../evil.mp4"},
            ).status_code,
            400,
        )
        # transfer route validates direction/items before touching any provider.
        self.assertEqual(
            self.client.post(
                "/api/cloud/transfer",
                json={"provider": "google_drive", "direction": "sideways", "items": []},
            ).status_code,
            400,
        )

    def test_async_convert_job_and_media_trim_validation(self) -> None:
        import time

        sub = self.client.post(
            "/api/convert/jobs",
            files={"file": ("job_test.csv", io.BytesIO(b"a,b\n1,2\n"), "text/csv")},
            data={"target_format": "xlsx"},
        )
        self.assertEqual(sub.status_code, 200)
        self.assertTrue(sub.json()["success"])
        jid = sub.json()["job_id"]

        final = {}
        for _ in range(30):
            st = self.client.get(f"/api/convert/jobs/{jid}").json()
            final = st
            if st.get("status") in ("completed", "failed", "cancelled"):
                break
            time.sleep(0.05)
        self.assertEqual(final.get("status"), "completed")
        self.assertEqual(final.get("progress"), 100)
        self.assertTrue((final.get("filename") or "").endswith(".xlsx"))

        cancel_missing = self.client.post("/api/convert/jobs/nonexistent/cancel")
        self.assertFalse(cancel_missing.json()["success"])

        # Media trim validation (missing file -> clean error payload)
        trim_missing = self.client.post(
            "/api/media/trim",
            data={"filename": "does_not_exist.mp4", "source_area": "uploads", "start_sec": "1", "end_sec": "5"},
        )
        self.assertEqual(trim_missing.status_code, 200)
        self.assertFalse(trim_missing.json()["success"])

    def test_archive_conversion(self):
        import zipfile, tarfile

        # 1. Pack single file into ZIP
        pack_res = self.client.post(
            "/api/convert",
            files={"file": ("hello.txt", io.BytesIO(b"FastMojo Archive Test"), "text/plain")},
            data={"target_format": "zip"},
        )
        self.assertEqual(pack_res.status_code, 200)
        self.assertTrue(pack_res.json()["success"])
        self.assertEqual(pack_res.json()["filename"], "hello.zip")

        dl_zip = self.client.get("/api/convert/download/hello.zip")
        self.assertEqual(dl_zip.status_code, 200)

        # 2. Convert ZIP -> TAR.GZ
        tgz_res = self.client.post(
            "/api/convert",
            files={"file": ("hello.zip", io.BytesIO(dl_zip.content), "application/zip")},
            data={"target_format": "tar.gz"},
        )
        self.assertEqual(tgz_res.status_code, 200)
        self.assertTrue(tgz_res.json()["success"])
        self.assertEqual(tgz_res.json()["filename"], "hello.tar.gz")

        dl_tgz = self.client.get("/api/convert/download/hello.tar.gz")
        self.assertEqual(dl_tgz.status_code, 200)
        with tarfile.open(fileobj=io.BytesIO(dl_tgz.content), mode="r:gz") as tf:
            names = tf.getnames()
            self.assertIn("hello.txt", names)

        # 3. Convert TAR.GZ -> TAR.BZ2
        tbz_res = self.client.post(
            "/api/convert",
            files={"file": ("hello.tar.gz", io.BytesIO(dl_tgz.content), "application/gzip")},
            data={"target_format": "tar.bz2"},
        )
        self.assertEqual(tbz_res.status_code, 200)
        self.assertTrue(tbz_res.json()["success"])
        self.assertEqual(tbz_res.json()["filename"], "hello.tar.bz2")

    def test_structured_data_cross_conversion(self):
        sample_json = b'[{"name": "FastMojo", "version": 3}, {"name": "Vault", "version": 2}]'
        for src_name, src_bytes, tgt in [
            ("data.json", sample_json, "yaml"),
            ("data.json", sample_json, "toml"),
            ("data.json", sample_json, "xml"),
            ("data.json", sample_json, "jsonl"),
            ("data.json", sample_json, "xlsx"),
        ]:
            res = self.client.post(
                "/api/convert",
                files={"file": (src_name, io.BytesIO(src_bytes), "application/octet-stream")},
                data={"target_format": tgt},
            )
            self.assertEqual(res.status_code, 200, f"Failed {src_name}->{tgt}")
            self.assertTrue(res.json()["success"], res.json())
            out_name = res.json()["filename"]
            dl = self.client.get(f"/api/convert/download/{out_name}")
            self.assertEqual(dl.status_code, 200)
            # Round-trip back to JSON
            rt = self.client.post(
                "/api/convert",
                files={"file": (out_name, io.BytesIO(dl.content), "application/octet-stream")},
                data={"target_format": "json"},
            )
            self.assertEqual(rt.status_code, 200, f"Failed roundtrip {out_name}->json")
            self.assertTrue(rt.json()["success"], rt.json())

    def test_subtitle_and_ebook_conversion(self):
        srt_bytes = b"1\n00:00:01,000 --> 00:00:03,500\nHello FastMojo\n"
        for tgt in ("vtt", "ass", "smi", "lrc"):
            res = self.client.post(
                "/api/convert",
                files={"file": ("subs.srt", io.BytesIO(srt_bytes), "text/plain")},
                data={"target_format": tgt},
            )
            self.assertEqual(res.status_code, 200)
            self.assertTrue(res.json()["success"], res.json())
            out_name = res.json()["filename"]
            dl = self.client.get(f"/api/convert/download/{out_name}")
            self.assertEqual(dl.status_code, 200)
            self.assertIn(b"Hello FastMojo", dl.content)

            back = self.client.post(
                "/api/convert",
                files={"file": (out_name, io.BytesIO(dl.content), "text/plain")},
                data={"target_format": "srt"},
            )
            self.assertEqual(back.status_code, 200)
            self.assertTrue(back.json()["success"], back.json())

        rtf_bytes = br"{\rtf1\ansi {\b Hello RTF}\par Second line}"
        rtf_res = self.client.post(
            "/api/convert",
            files={"file": ("note.rtf", io.BytesIO(rtf_bytes), "application/rtf")},
            data={"target_format": "txt"},
        )
        self.assertEqual(rtf_res.status_code, 200)
        self.assertTrue(rtf_res.json()["success"], rtf_res.json())


if __name__ == "__main__":
    unittest.main()
