"""Tests for Cleaner Phase 2 Windows safe leftover scan and trash-only cleanup."""

import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app
from backend.services import cleaner_leftovers


class TestCleanerLeftovers(unittest.TestCase):
    def setUp(self):
        self.client = TestClient(fastmojo_app.app)
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        self.roaming = self.root / "Roaming"
        self.local = self.root / "Local"
        self.programdata = self.root / "ProgramData"
        for p in (self.roaming, self.local, self.programdata):
            p.mkdir()
        self.trash = self.root / "_trash"
        self.env = patch.dict(
            os.environ,
            {
                "FMA_FS_TRASH_BACKEND": "internal",
                "FMA_FS_TRASH_DIR": str(self.trash),
                "FMA_CLEANER_LEFTOVER_ROOTS": os.pathsep.join(
                    [str(self.roaming), str(self.local), str(self.programdata)]
                ),
            },
        )
        self.env.start()

        installed_dir = self.root / "Program Files" / "Acme Editor"
        installed_dir.mkdir(parents=True)
        installed_exe = installed_dir / "acme.exe"
        installed_exe.write_bytes(b"x" * 10)
        uninstaller = installed_dir / "uninstall.exe"
        uninstaller.write_bytes(b"u" * 10)
        broken_dir = self.root / "Program Files" / "BrokenTool"
        broken_dir.mkdir(parents=True)
        msi_dir = self.root / "Program Files" / "MSI App"
        msi_dir.mkdir(parents=True)

        self.entries = [
            {
                "name": "Acme Editor",
                "publisher": "Acme Corp",
                "version": "2.0",
                "install_location": str(installed_dir),
                "uninstall_string": f'"{uninstaller}" /S',
                "quiet_uninstall_string": "",
                "registry_path": r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\AcmeEditor",
            },
            {
                "name": "Acme Helper",
                "publisher": "Acme Corp",
                "version": "1.0",
                "install_location": "",
                "uninstall_string": "",
                "quiet_uninstall_string": "",
                "registry_path": r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\AcmeHelper",
            },
            {
                "name": "OrphanApp",
                "publisher": "Orphan Labs",
                "version": "3.1",
                "install_location": str(self.root / "Gone" / "OrphanApp"),
                "uninstall_string": f'"{self.root / "Gone" / "OrphanApp" / "uninstall.exe"}"',
                "quiet_uninstall_string": "",
                "registry_path": r"HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OrphanApp",
            },
            {
                "name": "BrokenTool",
                "publisher": "Broken Inc",
                "version": "1.0",
                "install_location": str(broken_dir),
                "uninstall_string": f'"{broken_dir / "missing-uninstall.exe"}"',
                "quiet_uninstall_string": "",
                "registry_path": r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\BrokenTool",
            },
            {
                "name": "MSI App",
                "publisher": "MSI Corp",
                "version": "1.0",
                "install_location": str(msi_dir),
                "uninstall_string": "MsiExec.exe /X{12345678-1234-1234-1234-123456789012}",
                "quiet_uninstall_string": "",
                "registry_path": r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\MSIApp",
            },
        ]
        self.reader_patch = patch.object(
            cleaner_leftovers, "_read_uninstall_entries", side_effect=lambda: self.entries
        )
        self.reader_patch.start()
        self.platform_patch = patch.object(
            cleaner_leftovers, "_platform_is_windows", return_value=True
        )
        self.platform_patch.start()

        (self.roaming / "Acme Editor").mkdir()
        (self.roaming / "Acme Corp").mkdir()
        (self.roaming / "OldStuff" / "nested").mkdir(parents=True)
        (self.roaming / "OldStuff" / "nested" / "old.bin").write_bytes(b"a" * 700)
        (self.roaming / "OrphanApp" / "cache").mkdir(parents=True)
        (self.roaming / "OrphanApp" / "cache" / "data.bin").write_bytes(b"b" * 300)
        (self.roaming / "Microsoft").mkdir()
        (self.roaming / "npm-cache").mkdir()
        (self.roaming / ".hidden").mkdir()
        (self.local / "OrphanApp.log").write_bytes(b"c" * 50)
        (self.local / "random.txt").write_bytes(b"d" * 80)
        (self.local / "Temp").mkdir()
        (self.programdata / "OldStuffData").mkdir()
        (self.programdata / "OldStuffData" / "left.dat").write_bytes(b"e" * 1200)
        (self.programdata / "Microsoft").mkdir()
        (self.programdata / "BrokenTool").mkdir()

    def tearDown(self):
        self.platform_patch.stop()
        self.reader_patch.stop()
        self.env.stop()
        self.tmp.cleanup()

    def test_scan_reports_candidates_orphans_and_skips_installed_protected(self):
        r = self.client.get("/api/cleaner/leftovers")
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertTrue(body["supported"])
        self.assertEqual(body["platform"], "windows")
        self.assertEqual(body["installed_apps"], 4)
        self.assertEqual(len(body["scanned_roots"]), 3)

        entries = {e["name"]: e for e in body["entries"]}
        self.assertEqual(set(entries), {"OldStuff", "OrphanApp", "OrphanApp.log", "OldStuffData"})
        self.assertEqual(body["entries_total"], 4)
        self.assertFalse(body["truncated"])

        old = entries["OldStuff"]
        self.assertEqual(old["confidence"], "review")
        self.assertEqual(old["kind"], "dir")
        self.assertEqual(old["size"], 700)
        self.assertEqual(old["root"], str(self.roaming))
        self.assertEqual(entries["OldStuffData"]["size"], 1200)
        self.assertEqual(entries["OldStuffData"]["root"], str(self.programdata))

        orphan = entries["OrphanApp"]
        self.assertEqual(orphan["confidence"], "likely")
        self.assertEqual(orphan["matched_app"], "OrphanApp")
        self.assertEqual(orphan["size"], 300)
        self.assertEqual(entries["OrphanApp.log"]["kind"], "file")
        self.assertEqual(entries["OrphanApp.log"]["confidence"], "likely")
        self.assertEqual(entries["OrphanApp.log"]["size"], 50)

        self.assertEqual(body["total_bytes"], 700 + 1200 + 300 + 50)
        confidences = [e["confidence"] for e in body["entries"]]
        self.assertEqual(confidences[:2], ["likely", "likely"])

        orphan_rows = {o["name"]: o for o in body["orphan_entries"]}
        self.assertEqual(set(orphan_rows), {"OrphanApp", "BrokenTool"})
        self.assertEqual(body["orphan_entries_total"], 2)
        self.assertIn("Install location not found", orphan_rows["OrphanApp"]["reason"])
        self.assertIn("Uninstaller not found", orphan_rows["OrphanApp"]["reason"])
        self.assertEqual(orphan_rows["BrokenTool"]["reason"], "Uninstaller not found")

    def test_delete_moves_direct_child_to_trash(self):
        target = self.roaming / "OldStuff"
        r = self.client.post(
            "/api/cleaner/leftovers/delete",
            json={"paths": [str(target)]},
        )
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertTrue(body["success"])
        self.assertTrue(body["trashed"])
        self.assertEqual(body["count"], 1)
        self.assertFalse(target.exists())
        moved = list(self.trash.iterdir())
        self.assertEqual(len(moved), 1)
        self.assertTrue(moved[0].name.endswith("__OldStuff"))

    def test_delete_rejects_protected_nested_outside_and_missing(self):
        protected = self.roaming / "Microsoft"
        r = self.client.post("/api/cleaner/leftovers/delete", json={"paths": [str(protected)]})
        self.assertEqual(r.status_code, 400)
        self.assertTrue(protected.exists())

        nested_root = self.roaming / "Nest"
        (nested_root / "inner").mkdir(parents=True)
        r = self.client.post(
            "/api/cleaner/leftovers/delete",
            json={"paths": [str(nested_root / "inner")]},
        )
        self.assertEqual(r.status_code, 400)
        self.assertTrue((nested_root / "inner").exists())

        outside = self.root / "Outside"
        outside.mkdir()
        r = self.client.post("/api/cleaner/leftovers/delete", json={"paths": [str(outside)]})
        self.assertEqual(r.status_code, 400)
        self.assertTrue(outside.exists())

        r = self.client.post(
            "/api/cleaner/leftovers/delete",
            json={"paths": [str(self.roaming / "does-not-exist")]},
        )
        self.assertEqual(r.status_code, 404)

        r = self.client.post("/api/cleaner/leftovers/delete", json={"paths": []})
        self.assertEqual(r.status_code, 400)

    def test_delete_validation_rejects_parent_traversal_and_too_many(self):
        outside = self.root / "Escape"
        outside.mkdir()
        escape = str(self.roaming / "OldStuff" / ".." / ".." / "Escape")
        r = self.client.post("/api/cleaner/leftovers/delete", json={"paths": [escape]})
        self.assertEqual(r.status_code, 400)
        self.assertTrue(outside.exists())
        self.assertTrue((self.roaming / "OldStuff").exists())

        target = self.roaming / "OldStuff"
        normalized = str(self.roaming / "OldStuff" / ".." / "OldStuff")
        r = self.client.post("/api/cleaner/leftovers/delete", json={"paths": [normalized]})
        self.assertEqual(r.status_code, 200, r.text)
        self.assertFalse(target.exists())

        many = [str(self.roaming / f"item-{i}") for i in range(cleaner_leftovers.MAX_DELETE_PATHS + 1)]
        r = self.client.post("/api/cleaner/leftovers/delete", json={"paths": many})
        self.assertEqual(r.status_code, 400)

    def test_unsupported_platform(self):
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("FMA_CLEANER_LEFTOVER_ROOTS", None)
            with patch.object(cleaner_leftovers, "_platform_is_windows", return_value=False):
                r = self.client.get("/api/cleaner/leftovers")
                self.assertEqual(r.status_code, 200, r.text)
                body = r.json()
                self.assertFalse(body["supported"])
                self.assertEqual(body["entries"], [])
                self.assertEqual(body["orphan_entries"], [])
                r = self.client.post(
                    "/api/cleaner/leftovers/delete",
                    json={"paths": [str(self.roaming / "OldStuff")]},
                )
                self.assertEqual(r.status_code, 400)

    def test_remote_lan_guard_blocks_leftovers(self):
        remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            r = remote.get("/api/cleaner/leftovers")
            self.assertEqual(r.status_code, 403)
            r = remote.post(
                "/api/cleaner/leftovers/delete",
                json={"paths": [str(self.roaming / "OldStuff")]},
            )
            self.assertEqual(r.status_code, 403)
        self.assertTrue((self.roaming / "OldStuff").exists())


if __name__ == "__main__":
    unittest.main()
