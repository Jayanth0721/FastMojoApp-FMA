import io
import os
import shutil
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app


class TestFsArchives(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        self.client = TestClient(fastmojo_app.app)
        self.zip_path = self.root / "bundle.zip"
        with zipfile.ZipFile(self.zip_path, "w", zipfile.ZIP_DEFLATED) as zf:
            zf.writestr("notes.txt", "hello from zip\nneedle content")
            zf.writestr("clips/", b"")
            zf.writestr("clips/a.txt", "alpha")
            zf.writestr("clips/deep/b.txt", "beta")
            zf.writestr("../evil.txt", "should never appear")
            zf.writestr("/abs_evil.txt", "should never appear")
            # Symlink entry should be skipped during extraction.
            link = zipfile.ZipInfo("clips/link.txt")
            link.external_attr = (0o120777 << 16)
            zf.writestr(link, "target")
        self.tar_path = self.root / "bundle.tar.gz"
        with tarfile.open(self.tar_path, "w:gz") as tf:
            data = b"tar-folder-content"
            info = tarfile.TarInfo("folder/inner.txt")
            info.size = len(data)
            info.mtime = 1700000000
            tf.addfile(info, io.BytesIO(data))
            dir_info = tarfile.TarInfo("folder")
            dir_info.type = tarfile.DIRTYPE
            tf.addfile(dir_info)
            evil = tarfile.TarInfo("../tar_evil.txt")
            evil.size = 4
            tf.addfile(evil, io.BytesIO(b"evil"))
        self.dest = self.root / "dest"
        self.dest.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_zip_browse_nested_listing_sort_and_pagination(self):
        z = f"{self.zip_path}::"
        r = self.client.get("/api/fs/list", params={"path": z})
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertEqual(body["path"], z)
        self.assertEqual(body["parent"], str(self.root))
        names = [e["name"] for e in body["entries"]]
        # Folders first; unsafe absolute/traversal entries were skipped.
        self.assertEqual(names[0], "clips")
        self.assertIn("notes.txt", names)
        self.assertNotIn("evil.txt", names)
        self.assertNotIn("abs_evil.txt", names)
        by_name = {e["name"]: e for e in body["entries"]}
        self.assertTrue(by_name["clips"]["is_dir"])
        self.assertEqual(by_name["notes.txt"]["size"], len("hello from zip\nneedle content"))
        self.assertEqual(by_name["notes.txt"]["path"], f"{self.zip_path}::notes.txt")
        self.assertEqual(by_name["notes.txt"]["kind"], "text")

        # Nested directory list + parent link returns virtual path.
        nested = self.client.get("/api/fs/list", params={"path": f"{self.zip_path}::clips"})
        self.assertEqual(nested.status_code, 200, nested.text)
        nb = nested.json()
        self.assertEqual(nb["parent"], z)
        self.assertEqual(nb["path"], f"{self.zip_path}::clips")
        nnames = [e["name"] for e in nb["entries"]]
        self.assertEqual(nnames, ["deep", "a.txt", "link.txt"])

        # Pagination + sorting.
        p1 = self.client.get("/api/fs/list", params={"path": z, "limit": 1}).json()
        self.assertEqual(len(p1["entries"]), 1)
        self.assertIsNotNone(p1["next_cursor"])
        p2 = self.client.get(
            "/api/fs/list", params={"path": z, "limit": 1, "cursor": p1["next_cursor"]}
        ).json()
        self.assertNotEqual(p1["entries"][0]["name"], p2["entries"][0]["name"])
        desc = self.client.get(
            "/api/fs/list", params={"path": f"{self.zip_path}::clips", "order": "desc"}
        ).json()
        self.assertEqual(desc["entries"][0]["name"], "deep")

    def test_archive_raw_text_stat_and_invalid_paths(self):
        raw = self.client.get("/api/fs/raw", params={"path": f"{self.zip_path}::notes.txt"})
        self.assertEqual(raw.status_code, 200, raw.text)
        self.assertEqual(raw.content, b"hello from zip\nneedle content")
        self.assertTrue(raw.headers["content-type"].startswith("text/plain"))
        self.assertEqual(raw.headers.get("accept-ranges"), "bytes")

        ranged = self.client.get(
            "/api/fs/raw",
            params={"path": f"{self.zip_path}::notes.txt"},
            headers={"Range": "bytes=0-4"},
        )
        self.assertEqual(ranged.status_code, 206)
        self.assertEqual(ranged.content, b"hello")
        self.assertEqual(ranged.headers["content-range"], "bytes 0-4/29")

        txt = self.client.get("/api/fs/text", params={"path": f"{self.zip_path}::notes.txt"})
        self.assertEqual(txt.status_code, 200, txt.text)
        self.assertEqual(txt.json()["content"], "hello from zip\nneedle content")
        self.assertEqual(txt.json()["name"], "notes.txt")

        stat = self.client.get("/api/fs/stat", params={"path": f"{self.zip_path}::clips", "recursive": True})
        self.assertEqual(stat.status_code, 200, stat.text)
        self.assertTrue(stat.json()["is_dir"])
        self.assertGreaterEqual(stat.json()["size"], len(b"alpha") + len(b"beta"))
        stat_missing = self.client.get("/api/fs/stat", params={"path": f"{self.zip_path}::nope"})
        self.assertEqual(stat_missing.status_code, 404)

        missing = self.client.get("/api/fs/raw", params={"path": f"{self.zip_path}::missing.txt"})
        self.assertEqual(missing.status_code, 404)
        trav = self.client.get("/api/fs/list", params={"path": f"{self.zip_path}::../"})
        self.assertEqual(trav.status_code, 400)
        trav2 = self.client.get("/api/fs/raw", params={"path": f"{self.zip_path}::clips/../../x"})
        self.assertEqual(trav2.status_code, 400)
        nul = self.client.get("/api/fs/raw", params={"path": f"{self.zip_path}::notes.txt\x00"})
        self.assertIn(nul.status_code, (400, 422))
        not_archive = self.root / "plain.txt"
        not_archive.write_text("x", encoding="utf-8")
        unsupported = self.client.get("/api/fs/list", params={"path": f"{not_archive}::"})
        self.assertEqual(unsupported.status_code, 400)
        absent = self.client.get("/api/fs/list", params={"path": str(self.root / "missing.zip") + "::"})
        self.assertEqual(absent.status_code, 404)

    def test_tar_gz_browse_raw_and_extract(self):
        t = f"{self.tar_path}::"
        r = self.client.get("/api/fs/list", params={"path": t})
        self.assertEqual(r.status_code, 200, r.text)
        entries = r.json()["entries"]
        self.assertEqual([e["name"] for e in entries], ["folder"])
        inner = self.client.get("/api/fs/list", params={"path": f"{t}folder"})
        self.assertEqual([e["name"] for e in inner.json()["entries"]], ["inner.txt"])
        raw = self.client.get("/api/fs/raw", params={"path": f"{t}folder/inner.txt"})
        self.assertEqual(raw.status_code, 200)
        self.assertEqual(raw.content, b"tar-folder-content")
        out = self.root / "tar_out"
        out.mkdir()
        ex = self.client.post("/api/fs/archive/extract", json={"path": t, "dest": str(out)})
        self.assertEqual(ex.status_code, 200, ex.text)
        self.assertEqual((out / "folder" / "inner.txt").read_bytes(), b"tar-folder-content")
        self.assertFalse((self.root / "tar_evil.txt").exists())
        self.assertFalse((out.parent / "tar_evil.txt").exists())

    def test_extract_all_selected_collision_and_traversal_rejection(self):
        ex = self.client.post(
            "/api/fs/archive/extract", json={"path": f"{self.zip_path}::", "dest": str(self.dest)}
        )
        self.assertEqual(ex.status_code, 200, ex.text)
        body = ex.json()
        self.assertTrue(body["success"])
        self.assertGreaterEqual(body["count"], 3)
        self.assertEqual((self.dest / "notes.txt").read_text(), "hello from zip\nneedle content")
        self.assertEqual((self.dest / "clips" / "deep" / "b.txt").read_text(), "beta")
        self.assertFalse((self.root / "evil.txt").exists())
        self.assertFalse((self.root / "abs_evil.txt").exists())
        self.assertFalse((self.dest / "clips" / "link.txt").is_symlink())

        # Extracting again must not overwrite; creates a unique sibling name.
        ex2 = self.client.post(
            "/api/fs/archive/extract", json={"path": f"{self.zip_path}::", "dest": str(self.dest)}
        )
        self.assertEqual(ex2.status_code, 200, ex2.text)
        self.assertTrue((self.dest / "notes (1).txt").exists())
        self.assertTrue((self.dest / "notes.txt").exists())

        # Extract one selected nested entry into a fresh folder.
        selected_out = self.root / "selected_out"
        selected_out.mkdir()
        ex3 = self.client.post(
            "/api/fs/archive/extract",
            json={
                "path": f"{self.zip_path}::clips/a.txt",
                "dest": str(selected_out),
                "entries": ["clips/a.txt"],
            },
        )
        self.assertEqual(ex3.status_code, 200, ex3.text)
        self.assertEqual((selected_out / "clips" / "a.txt").read_text(), "alpha")
        self.assertFalse((selected_out / "notes.txt").exists())

        # Traversal in requested entry list is rejected.
        bad = self.client.post(
            "/api/fs/archive/extract",
            json={"path": f"{self.zip_path}::", "dest": str(self.dest), "entries": ["../evil.txt"]},
        )
        self.assertEqual(bad.status_code, 400)
        missing_dest = self.root / "no_dest"
        bad_dest = self.client.post(
            "/api/fs/archive/extract", json={"path": f"{self.zip_path}::", "dest": str(missing_dest)}
        )
        self.assertEqual(bad_dest.status_code, 404)

    @unittest.skipUnless(shutil.which("tar"), "system bsdtar not available")
    def test_external_7z_listing_extraction(self):
        work = self.root / "src7z"
        work.mkdir()
        (work / "seven.txt").write_text("7z payload", encoding="utf-8")
        archive = self.root / "sample.7z"
        proc = __import__("subprocess").run(
            [shutil.which("tar"), "--format=7zip", "-cf", str(archive), "seven.txt"],
            cwd=str(work),
            capture_output=True,
            timeout=20,
        )
        if proc.returncode != 0 or not archive.is_file():
            self.skipTest("bsdtar cannot create 7z archives")
        r = self.client.get("/api/fs/list", params={"path": f"{archive}::"})
        self.assertEqual(r.status_code, 200, r.text)
        names = [e["name"] for e in r.json()["entries"]]
        self.assertEqual(names, ["seven.txt"])
        out = self.root / "out7z"
        out.mkdir()
        ex = self.client.post(
            "/api/fs/archive/extract", json={"path": f"{archive}::", "dest": str(out)}
        )
        self.assertEqual(ex.status_code, 200, ex.text)
        self.assertEqual((out / "seven.txt").read_text(encoding="utf-8"), "7z payload")

    def test_archive_routes_blocked_for_remote_lan_clients(self):
        remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with patch("app.get_settings", return_value={"lan_full_access": False}), patch(
                "backend.routers.fs_manager.get_settings", return_value={"lan_full_access": False}
            ):
                r = remote.post(
                    "/api/fs/archive/extract",
                    json={"path": f"{self.zip_path}::", "dest": str(self.dest)},
                )
                self.assertEqual(r.status_code, 403)
                r2 = remote.get("/api/fs/list", params={"path": f"{self.zip_path}::"})
                self.assertEqual(r2.status_code, 403)


if __name__ == "__main__":
    unittest.main()
