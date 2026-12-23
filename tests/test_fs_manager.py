import os
import struct
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app
from backend.services import fs_manager


class TestFsManager(unittest.TestCase):
    def setUp(self):
        fs_manager.reset_journal()
        self.client = TestClient(fastmojo_app.app)
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        self.trash_dir = self.root / "_trash"
        self.env = patch.dict(
            os.environ,
            {"FMA_FS_TRASH_BACKEND": "internal", "FMA_FS_TRASH_DIR": str(self.trash_dir)},
        )
        self.env.start()
        (self.root / "alpha.txt").write_text("alpha", encoding="utf-8")
        (self.root / "Beta.md").write_text("# Beta", encoding="utf-8")
        (self.root / ".secret").write_text("hidden", encoding="utf-8")
        (self.root / "FolderA").mkdir()
        (self.root / "FolderA" / "inside.txt").write_text("inside", encoding="utf-8")
        (self.root / "dest").mkdir()
        time.sleep(0.01)

    def tearDown(self):
        self.env.stop()
        fs_manager.reset_journal()
        self.tmp.cleanup()

    def _list(self, **params):
        q = {"path": str(self.root), **params}
        return self.client.get("/api/fs/list", params=q)

    # ---- roots ----

    def test_roots_lists_workspace_and_default(self):
        r = self.client.get("/api/fs/roots")
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertIn("roots", body)
        self.assertIn("default_path", body)
        kinds = {root["kind"] for root in body["roots"]}
        self.assertIn("workspace", kinds)
        for root in body["roots"]:
            if root["kind"] == "nas":
                self.assertTrue(root["path"].startswith("nas://"))
            else:
                self.assertTrue(Path(root["path"]).is_absolute())
            self.assertIn("name", root)
            self.assertIn("id", root)

    def test_category_counts_scans_device_roots(self):
        (self.root / "photo.jpg").write_bytes(b"1234")
        (self.root / "clip.mp4").write_bytes(b"12345")
        (self.root / "song.mp3").write_bytes(b"123")
        with patch.object(fs_manager, "_device_category_roots", return_value=[self.root]):
            r = self.client.get("/api/fs/category-counts")
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertEqual(body["image"], {"count": 1, "bytes": 4})
        self.assertEqual(body["video"], {"count": 1, "bytes": 5})
        self.assertEqual(body["audio"], {"count": 1, "bytes": 3})
        self.assertEqual(body["document"], {"count": 3, "bytes": 17})
        self.assertEqual(body["scanned_files"], 6)
        self.assertFalse(body["truncated"])

    # ---- list ----

    def test_list_sorted_folders_first_and_hidden_filtered(self):
        r = self._list()
        self.assertEqual(r.status_code, 200)
        body = r.json()
        names = [e["name"] for e in body["entries"]]
        self.assertEqual(names[:2], ["dest", "FolderA"])  # folders first, sorted case-insensitively
        self.assertNotIn(".secret", names)
        self.assertIn("alpha.txt", names)
        self.assertIn("Beta.md", names)
        self.assertEqual(body["total"], 4)
        self.assertIsNone(body["next_cursor"])
        self.assertEqual(body["path"], str(self.root))
        self.assertEqual(body["parent"], str(self.root.parent))

        entry = next(e for e in body["entries"] if e["name"] == "alpha.txt")
        self.assertEqual(entry["size"], 5)
        self.assertFalse(entry["is_dir"])
        self.assertEqual(entry["ext"], "txt")
        self.assertEqual(entry["kind"], "text")
        self.assertGreater(entry["modified_ms"], 0)
        self.assertIn("mime", entry)
        self.assertIn("hidden", entry)

        hidden = self._list(show_hidden="true").json()
        self.assertIn(".secret", [e["name"] for e in hidden["entries"]])

    def test_list_sorting_and_pagination(self):
        desc = self._list(sort="name", order="desc").json()
        file_names = [e["name"] for e in desc["entries"] if not e["is_dir"]]
        self.assertEqual(file_names, sorted(file_names, key=str.lower, reverse=True))
        self.assertTrue(desc["entries"][0]["is_dir"])

        by_size = self._list(sort="size", order="asc").json()
        self.assertTrue(by_size["entries"][0]["is_dir"])
        self.assertTrue(by_size["entries"][1]["is_dir"])
        # Files sorted by size ascending: alpha.txt (5) then Beta.md (6)
        self.assertEqual([e["name"] for e in by_size["entries"][2:]], ["alpha.txt", "Beta.md"])

        page1 = self._list(limit=2).json()
        self.assertEqual(len(page1["entries"]), 2)
        self.assertEqual(page1["total"], 4)
        self.assertIsNotNone(page1["next_cursor"])
        page2 = self._list(limit=2, cursor=page1["next_cursor"]).json()
        self.assertEqual(len(page2["entries"]), 2)
        self.assertIsNone(page2["next_cursor"])
        combined = [e["name"] for e in page1["entries"] + page2["entries"]]
        self.assertEqual(len(set(combined)), 4)

    def test_large_folder_listing_stays_fast_and_paginated(self):
        large = self.root / "large"
        large.mkdir()
        for i in range(10_000):
            (large / f"item_{i:05d}.txt").touch()
        start = time.perf_counter()
        r = self.client.get(
            "/api/fs/list",
            params={"path": str(large), "limit": 500, "sort": "name", "order": "asc"},
        )
        elapsed = time.perf_counter() - start
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertEqual(body["total"], 10_000)
        self.assertEqual(len(body["entries"]), 500)
        self.assertEqual(body["entries"][0]["name"], "item_00000.txt")
        self.assertIsNotNone(body["next_cursor"])
        self.assertLess(elapsed, 2.0)

        start = time.perf_counter()
        page2 = self.client.get(
            "/api/fs/list",
            params={
                "path": str(large),
                "limit": 500,
                "sort": "size",
                "order": "desc",
                "cursor": body["next_cursor"],
            },
        )
        elapsed = time.perf_counter() - start
        self.assertEqual(page2.status_code, 200)
        self.assertEqual(len(page2.json()["entries"]), 500)
        self.assertLess(elapsed, 2.0)

    def test_list_and_stat_validation_errors(self):
        # Traversal, relative, null-byte, missing, non-directory
        for bad in (str(self.root / ".." / "etc"), "relative/path", "alpha\x00.txt", ""):
            r = self.client.get("/api/fs/list", params={"path": bad})
            self.assertEqual(r.status_code, 400, f"expected 400 for {bad!r}")
        self.assertEqual(
            self.client.get("/api/fs/list", params={"path": str(self.root / "missing")}).status_code,
            404,
        )
        self.assertEqual(
            self.client.get("/api/fs/list", params={"path": str(self.root / "alpha.txt")}).status_code,
            400,
        )
        self.assertEqual(
            self.client.get("/api/fs/stat", params={"path": str(self.root / "missing")}).status_code,
            404,
        )
        self.assertEqual(
            self.client.get("/api/fs/stat", params={"path": "relative"}).status_code, 400
        )
        self.assertEqual(
            self._list(cursor="not-a-number").status_code, 400
        )

    def test_stat_file_and_folder(self):
        r = self.client.get("/api/fs/stat", params={"path": str(self.root / "alpha.txt")})
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertEqual(body["name"], "alpha.txt")
        self.assertEqual(body["size"], 5)
        self.assertFalse(body["is_dir"])

        folder = self.root / "FolderA"
        r2 = self.client.get("/api/fs/stat", params={"path": str(folder), "recursive": "true"})
        self.assertEqual(r2.status_code, 200)
        fb = r2.json()
        self.assertTrue(fb["is_dir"])
        self.assertEqual(fb["child_count"], 1)
        self.assertTrue(fb["recursive_size"])
        self.assertEqual(fb["size"], 6)

    # ---- mkdir / rename ----

    def test_mkdir_and_collision(self):
        r = self.client.post("/api/fs/mkdir", json={"parent": str(self.root), "name": "NewFolder"})
        self.assertEqual(r.status_code, 200)
        self.assertTrue((self.root / "NewFolder").is_dir())
        self.assertTrue(r.json()["can_undo"])
        self.assertEqual(
            self.client.post("/api/fs/mkdir", json={"parent": str(self.root), "name": "NewFolder"}).status_code,
            409,
        )
        for bad in ("a/b", "..", "", "bad\\name"):
            self.assertEqual(
                self.client.post("/api/fs/mkdir", json={"parent": str(self.root), "name": bad}).status_code,
                400,
            )

    def test_rename_and_collision(self):
        src = self.root / "alpha.txt"
        r = self.client.post("/api/fs/rename", json={"path": str(src), "new_name": "renamed.txt"})
        self.assertEqual(r.status_code, 200)
        self.assertFalse(src.exists())
        self.assertEqual((self.root / "renamed.txt").read_text(encoding="utf-8"), "alpha")

        # Collision with existing item
        r_col = self.client.post(
            "/api/fs/rename",
            json={"path": str(self.root / "renamed.txt"), "new_name": "Beta.md"},
        )
        self.assertEqual(r_col.status_code, 409)
        self.assertTrue((self.root / "renamed.txt").exists())
        self.assertTrue((self.root / "Beta.md").exists())

        self.assertEqual(
            self.client.post("/api/fs/rename", json={"path": str(self.root / "nope"), "new_name": "x"}).status_code,
            404,
        )

    # ---- copy / move ----

    def test_copy_file_and_folder_preserve_contents(self):
        dest = self.root / "dest"
        r = self.client.post(
            "/api/fs/copy",
            json={"sources": [str(self.root / "alpha.txt"), str(self.root / "FolderA")], "dest": str(dest)},
        )
        self.assertEqual(r.status_code, 200)
        self.assertEqual(r.json()["count"], 2)
        self.assertEqual((dest / "alpha.txt").read_text(encoding="utf-8"), "alpha")
        self.assertEqual((dest / "FolderA" / "inside.txt").read_text(encoding="utf-8"), "inside")
        # Originals remain
        self.assertTrue((self.root / "alpha.txt").exists())
        self.assertTrue((self.root / "FolderA").is_dir())

    def test_copy_rejects_collision_and_self_nesting(self):
        dest = self.root / "dest"
        (dest / "alpha.txt").write_text("existing", encoding="utf-8")
        r = self.client.post(
            "/api/fs/copy",
            json={"sources": [str(self.root / "Beta.md"), str(self.root / "alpha.txt")], "dest": str(dest)},
        )
        self.assertEqual(r.status_code, 409)
        self.assertFalse((dest / "Beta.md").exists())
        self.assertEqual((dest / "alpha.txt").read_text(encoding="utf-8"), "existing")

        r2 = self.client.post(
            "/api/fs/copy",
            json={"sources": [str(self.root / "FolderA")], "dest": str(self.root / "FolderA")},
        )
        self.assertEqual(r2.status_code, 400)

        r3 = self.client.post("/api/fs/copy", json={"sources": [], "dest": str(dest)})
        self.assertEqual(r3.status_code, 400)

    def test_move_and_collision(self):
        dest = self.root / "dest"
        r = self.client.post(
            "/api/fs/move",
            json={"sources": [str(self.root / "alpha.txt")], "dest": str(dest)},
        )
        self.assertEqual(r.status_code, 200)
        self.assertFalse((self.root / "alpha.txt").exists())
        self.assertEqual((dest / "alpha.txt").read_text(encoding="utf-8"), "alpha")

        (dest / "Beta.md").write_text("taken", encoding="utf-8")
        r_col = self.client.post(
            "/api/fs/move",
            json={"sources": [str(self.root / "Beta.md")], "dest": str(dest)},
        )
        self.assertEqual(r_col.status_code, 409)
        self.assertTrue((self.root / "Beta.md").exists())
        self.assertEqual((dest / "Beta.md").read_text(encoding="utf-8"), "taken")

    # ---- delete / trash ----

    def test_permanent_delete(self):
        r = self.client.post(
            "/api/fs/delete",
            json={"paths": [str(self.root / "alpha.txt"), str(self.root / "FolderA")], "trash": False},
        )
        self.assertEqual(r.status_code, 200)
        self.assertFalse((self.root / "alpha.txt").exists())
        self.assertFalse((self.root / "FolderA").exists())
        self.assertFalse(r.json()["can_undo"])
        self.assertEqual(
            self.client.post("/api/fs/delete", json={"paths": [str(self.root / "missing")], "trash": False}).status_code,
            404,
        )

    def test_trash_and_undo_redo(self):
        r = self.client.post(
            "/api/fs/delete",
            json={"paths": [str(self.root / "alpha.txt")], "trash": True},
        )
        self.assertEqual(r.status_code, 200)
        self.assertTrue(r.json()["trashed"])
        self.assertFalse((self.root / "alpha.txt").exists())
        self.assertTrue(r.json()["can_undo"])

        undo = self.client.post("/api/fs/undo")
        self.assertEqual(undo.status_code, 200)
        self.assertEqual(undo.json()["action"], "trash")
        self.assertEqual((self.root / "alpha.txt").read_text(encoding="utf-8"), "alpha")
        self.assertTrue(undo.json()["can_redo"])

        redo = self.client.post("/api/fs/redo")
        self.assertEqual(redo.status_code, 200)
        self.assertFalse((self.root / "alpha.txt").exists())

        # Undo again restores content
        self.assertEqual(self.client.post("/api/fs/undo").status_code, 200)
        self.assertEqual((self.root / "alpha.txt").read_text(encoding="utf-8"), "alpha")

    # ---- undo / redo across op kinds ----

    def test_undo_redo_rename_move_copy_mkdir(self):
        # mkdir
        self.assertEqual(
            self.client.post("/api/fs/mkdir", json={"parent": str(self.root), "name": "EmptyDir"}).status_code, 200
        )
        # rename
        self.assertEqual(
            self.client.post("/api/fs/rename", json={"path": str(self.root / "Beta.md"), "new_name": "Gamma.md"}).status_code,
            200,
        )
        # copy
        dest = self.root / "dest"
        self.assertEqual(
            self.client.post("/api/fs/copy", json={"sources": [str(self.root / "alpha.txt")], "dest": str(dest)}).status_code,
            200,
        )
        # move
        self.assertEqual(
            self.client.post("/api/fs/move", json={"sources": [str(self.root / "Gamma.md")], "dest": str(dest)}).status_code,
            200,
        )

        # Undo move
        self.assertEqual(self.client.post("/api/fs/undo").status_code, 200)
        self.assertTrue((self.root / "Gamma.md").exists())
        self.assertFalse((dest / "Gamma.md").exists())
        # Undo copy
        self.assertEqual(self.client.post("/api/fs/undo").status_code, 200)
        self.assertFalse((dest / "alpha.txt").exists())
        self.assertTrue((self.root / "alpha.txt").exists())
        # Undo rename
        self.assertEqual(self.client.post("/api/fs/undo").status_code, 200)
        self.assertTrue((self.root / "Beta.md").exists())
        self.assertFalse((self.root / "Gamma.md").exists())
        # Undo mkdir
        self.assertEqual(self.client.post("/api/fs/undo").status_code, 200)
        self.assertFalse((self.root / "EmptyDir").exists())
        self.assertEqual(self.client.post("/api/fs/undo").status_code, 409)

        # Redo everything back
        for _ in range(4):
            self.assertEqual(self.client.post("/api/fs/redo").status_code, 200)
        self.assertTrue((self.root / "EmptyDir").is_dir())
        self.assertTrue((dest / "Gamma.md").exists())
        self.assertEqual((dest / "alpha.txt").read_text(encoding="utf-8"), "alpha")
        self.assertEqual(self.client.post("/api/fs/redo").status_code, 409)

    def test_new_operation_clears_redo_and_mkdir_undo_requires_empty(self):
        self.client.post("/api/fs/mkdir", json={"parent": str(self.root), "name": "D1"})
        self.client.post("/api/fs/undo")
        self.assertTrue(self.client.get("/api/fs/journal").json()["can_redo"])
        self.client.post("/api/fs/mkdir", json={"parent": str(self.root), "name": "D2"})
        self.assertFalse(self.client.get("/api/fs/journal").json()["can_redo"])

        # Non-empty folder cannot be undone
        self.client.post("/api/fs/copy", json={"sources": [str(self.root / "alpha.txt")], "dest": str(self.root / "D2")})
        # Undo copy, then undo mkdir D2 should fail because file still exists? copy undo removes it, so test direct:
        fs_manager.reset_journal()
        self.client.post("/api/fs/mkdir", json={"parent": str(self.root), "name": "D3"})
        (self.root / "D3" / "child.txt").write_text("x", encoding="utf-8")
        r = self.client.post("/api/fs/undo")
        self.assertEqual(r.status_code, 409)
        self.assertTrue(self.client.get("/api/fs/journal").json()["can_undo"])

    # ---- raw streaming / text preview ----

    def test_raw_file_range_and_text_preview(self):
        raw = self.root / "alpha.txt"
        r = self.client.get("/api/fs/raw", params={"path": str(raw)}, headers={"Range": "bytes=1-3"})
        self.assertEqual(r.status_code, 206)
        self.assertEqual(r.content, b"lph")
        self.assertEqual(r.headers.get("content-range"), "bytes 1-3/5")
        self.assertEqual(r.headers.get("x-content-type-options"), "nosniff")

        full = self.client.get("/api/fs/raw", params={"path": str(raw)})
        self.assertEqual(full.status_code, 200)
        self.assertEqual(full.content, b"alpha")

        self.assertEqual(self.client.get("/api/fs/raw", params={"path": str(self.root / "missing")}).status_code, 404)
        self.assertEqual(self.client.get("/api/fs/raw", params={"path": str(self.root / "FolderA")}).status_code, 400)

        text = self.client.get("/api/fs/text", params={"path": str(self.root / "Beta.md")})
        self.assertEqual(text.status_code, 200)
        body = text.json()
        self.assertEqual(body["content"], "# Beta")
        self.assertFalse(body["truncated"])
        self.assertFalse(body["binary"])

        small = self.client.get("/api/fs/text", params={"path": str(raw), "max_bytes": 1024})
        self.assertEqual(small.json()["content"], "alpha")
        binary = self.root / "blob.bin"
        binary.write_bytes(b"\x00\x01\x02")
        b = self.client.get("/api/fs/text", params={"path": str(binary)}).json()
        self.assertTrue(b["binary"])
        self.assertEqual(b["content"], "")

    # ---- LAN lock / timeout ----

    def test_lan_lock_blocks_remote_fs_routes(self):
        remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with patch("backend.services.storage_db.get_settings", return_value={"lan_full_access": False}):
                for method, url, kwargs in (
                    ("get", "/api/fs/roots", {}),
                    ("get", "/api/fs/category-counts", {}),
                    ("get", "/api/fs/list", {"params": {"path": str(self.root)}}),
                    ("get", "/api/fs/stat", {"params": {"path": str(self.root / "alpha.txt")}}),
                    ("get", "/api/fs/raw", {"params": {"path": str(self.root / "alpha.txt")}}),
                    ("get", "/api/fs/text", {"params": {"path": str(self.root / "alpha.txt")}}),
                    ("post", "/api/fs/mkdir", {"json": {"parent": str(self.root), "name": "Nope"}}),
                    ("get", "/api/cloud/configs", {}),
                    ("post", "/api/cloud/test/google_drive", {}),
                    ("get", "/api/cloud/browse/google_drive", {}),
                    ("post", "/api/cloud/import", {"json": {"provider": "google_drive", "remote_path": "/x.mp4"}}),
                    ("post", "/api/cloud/transfer", {"json": {"provider": "google_drive", "direction": "download", "items": []}}),
                ):
                    r = getattr(remote, method)(url, **kwargs)
                    self.assertEqual(r.status_code, 403, f"{url} should be locked for remote clients")
                # Local client still allowed
                local = TestClient(fastmojo_app.app, client=("127.0.0.1", 51000))
                self.assertEqual(local.get("/api/fs/roots").status_code, 200)
                self.assertEqual(local.get("/api/cloud/configs").status_code, 200)

    def test_list_timeout_returns_fast_504(self):
        def slow_list(*_args, **_kwargs):
            time.sleep(0.5)
            return {"entries": []}

        with patch.object(fs_manager, "FS_OP_TIMEOUT_SEC", 0.05), patch.object(
            fs_manager, "list_directory", side_effect=slow_list
        ):
            r = self.client.get("/api/fs/list", params={"path": str(self.root)})
            self.assertEqual(r.status_code, 504)
            self.assertIn("timed out", r.json()["detail"])

    def test_open_local_file_endpoint_registers_media(self):
        video = self.root / "clip.mp4"
        video.write_bytes(b"0123456789ABCDEF" * 2)
        r = self.client.post("/api/media/open-local-file", json={"path": str(video)})
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertTrue(body["success"])
        self.assertTrue(body["item"]["id"].startswith("f_"))
        self.assertEqual(body["item"]["category"], "video")
        self.assertEqual(
            self.client.post("/api/media/open-local-file", json={"path": str(self.root / "alpha.txt")}).status_code,
            400,
        )


    def test_windows_recycle_bin_restore_moves_payload_and_cleans_info(self):
        original = self.root / "restored.txt"
        bin_dir = self.root / "_fake_recycle_bin"
        bin_dir.mkdir()
        payload = bin_dir / "$RABC123.txt"
        payload.write_text("recycled", encoding="utf-8")
        encoded = str(original).encode("utf-16-le") + b"\x00\x00"
        info = bin_dir / "$IABC123.txt"
        info.write_bytes(
            struct.pack("<QQQI", 2, 8, 133_000_000_000_000_000, len(encoded) // 2) + encoded
        )
        self.assertEqual(
            fs_manager._parse_recycle_info(info),
            (str(original), 133_000_000_000_000_000),
        )
        with patch.object(fs_manager.os, "name", "nt"), patch.object(
            fs_manager, "_windows_recycle_bin_dirs", return_value=[bin_dir]
        ):
            fs_manager._restore_windows_recycle_bin([{"path": str(original), "backend": "recycle_bin"}])
        self.assertEqual(original.read_text(encoding="utf-8"), "recycled")
        self.assertFalse(payload.exists())
        self.assertFalse(info.exists())
        # Missing Recycle Bin metadata is a structured 409 rather than a crash.
        with patch.object(fs_manager.os, "name", "nt"), patch.object(
            fs_manager, "_windows_recycle_bin_dirs", return_value=[bin_dir]
        ):
            with self.assertRaises(Exception) as ctx:
                fs_manager._restore_windows_recycle_bin([{"path": str(self.root / "gone.txt"), "backend": "recycle_bin"}])
            self.assertEqual(getattr(ctx.exception, "status_code", None), 409)


if __name__ == "__main__":
    unittest.main()
