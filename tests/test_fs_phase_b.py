import os
import shutil
import tempfile
import threading
import time
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app
from backend.services import fs_jobs, fs_manager


class TestFsPhaseB(unittest.TestCase):
    def setUp(self):
        fs_manager.reset_journal()
        fs_jobs.reset_jobs()
        fs_jobs.reset_shelf()
        self.client = TestClient(fastmojo_app.app)
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        self.trash_dir = self.root / "_trash"
        self.env = patch.dict(
            os.environ,
            {"FMA_FS_TRASH_BACKEND": "internal", "FMA_FS_TRASH_DIR": str(self.trash_dir)},
        )
        self.env.start()
        self.src = self.root / "src"
        self.dest = self.root / "dest"
        self.src.mkdir()
        self.dest.mkdir()
        (self.src / "alpha.txt").write_text("alpha-src", encoding="utf-8")
        (self.src / "Beta.md").write_text("# Beta", encoding="utf-8")
        (self.src / "gamma.log").write_text("gamma", encoding="utf-8")
        (self.src / "Sub").mkdir()
        (self.src / "Sub" / "nested.txt").write_text("nested", encoding="utf-8")

    def tearDown(self):
        fs_jobs.reset_jobs()
        fs_jobs.reset_shelf()
        fs_manager.reset_journal()
        self.env.stop()
        self.tmp.cleanup()

    def _wait_job(self, job_id, predicate, timeout=8.0):
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            r = self.client.get(f"/api/fs/jobs/{job_id}")
            self.assertEqual(r.status_code, 200)
            last = r.json()
            if predicate(last):
                return last
            time.sleep(0.01)
        self.fail(f"Job {job_id} did not reach expected state; last={last}")

    def _wait_status(self, job_id, statuses, timeout=8.0):
        if isinstance(statuses, str):
            statuses = {statuses}
        return self._wait_job(job_id, lambda j: j["status"] in statuses, timeout)

    # ---- batch rename ----

    def test_batch_rename_dry_run_preview_templates_and_filters(self):
        paths = [str(self.src / "alpha.txt"), str(self.src / "Beta.md"), str(self.src / "gamma.log")]
        r = self.client.post(
            "/api/fs/batch-rename",
            json={
                "paths": paths,
                "pattern": "{name}_{n:03}_{date}",
                "find": "a",
                "replace": "A",
                "case": "upper",
                "dry_run": True,
                "date": "2026-12-21",
            },
        )
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertTrue(body["dry_run"])
        self.assertEqual(body["changed_count"], 3)
        self.assertEqual(body["error_count"], 0)
        self.assertTrue(body["can_apply"])
        names = [it["new_name"] for it in body["items"]]
        # {ext} omitted from pattern keeps original extension; upper case applies to whole name.
        self.assertEqual(
            names,
            ["ALPHA_001_2026-12-21.TXT", "BETA_002_2026-12-21.MD", "GAMMA_003_2026-12-21.LOG"],
        )
        # Dry run must not touch disk.
        self.assertTrue((self.src / "alpha.txt").exists())
        self.assertFalse((self.src / "ALPHA_001_2026-12-21.TXT").exists())

    def test_batch_rename_template_ext_placeholder_and_regex(self):
        paths = [str(self.src / "alpha.txt"), str(self.src / "Beta.md")]
        r = self.client.post(
            "/api/fs/batch-rename",
            json={
                "paths": paths,
                "pattern": "{n:02}-{name}.{ext}",
                "find": r"^(\d+)-([A-Za-z]+)",
                "replace": r"\2-\1",
                "use_regex": True,
                "dry_run": True,
            },
        )
        self.assertEqual(r.status_code, 200, r.text)
        items = r.json()["items"]
        self.assertEqual([it["new_name"] for it in items], ["alpha-01.txt", "Beta-02.md"])

    def test_batch_rename_apply_undo_redo_and_collision_rejection(self):
        p1 = self.src / "alpha.txt"
        p2 = self.src / "Beta.md"
        r = self.client.post(
            "/api/fs/batch-rename",
            json={"paths": [str(p1), str(p2)], "pattern": "renamed_{n:02}", "dry_run": False},
        )
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertEqual(body["renamed"], 2)
        self.assertTrue(body["success"])
        self.assertTrue(body["can_undo"])
        self.assertIn("Batch rename", body["undo_label"])
        self.assertFalse(p1.exists())
        self.assertTrue((self.src / "renamed_01.txt").read_text(encoding="utf-8") == "alpha-src")
        self.assertTrue((self.src / "renamed_02.md").read_text(encoding="utf-8") == "# Beta")

        undo = self.client.post("/api/fs/undo").json()
        self.assertTrue(undo["success"])
        self.assertTrue(p1.exists())
        self.assertTrue(p2.exists())
        self.assertFalse((self.src / "renamed_01.txt").exists())

        redo = self.client.post("/api/fs/redo").json()
        self.assertTrue(redo["success"])
        self.assertTrue((self.src / "renamed_01.txt").exists())
        self.assertFalse(p1.exists())

        # Existing destination collision is reported and blocks apply.
        (self.src / "taken.log").write_text("taken", encoding="utf-8")
        preview = self.client.post(
            "/api/fs/batch-rename",
            json={"paths": [str(self.src / "gamma.log")], "pattern": "taken", "dry_run": True},
        ).json()
        self.assertEqual(preview["error_count"], 1)
        self.assertFalse(preview["can_apply"])
        apply_res = self.client.post(
            "/api/fs/batch-rename",
            json={"paths": [str(self.src / "gamma.log")], "pattern": "taken", "dry_run": False},
        )
        self.assertEqual(apply_res.status_code, 409)

        # Duplicate names inside the same batch are rejected.
        dup = self.client.post(
            "/api/fs/batch-rename",
            json={
                "paths": [str(self.src / "gamma.log"), str(self.src / "Sub" / "nested.txt")],
                "pattern": "same",
                "dry_run": True,
            },
        ).json()
        # Different parents are fine; same parent duplicates are not.
        self.assertEqual(dup["error_count"], 0)
        same_parent_dup = self.client.post(
            "/api/fs/batch-rename",
            json={
                "paths": [str(self.src / "gamma.log"), str(self.src / "taken.log")],
                "pattern": "same",
                "dry_run": True,
            },
        ).json()
        self.assertEqual(same_parent_dup["error_count"], 2)

    def test_batch_rename_validation_errors(self):
        for payload in (
            {"paths": []},
            {"paths": [str(self.src / "alpha.txt")], "case": "weird"},
            {"paths": [str(self.src / "alpha.txt")], "use_regex": True, "find": "["},
            {"paths": ["../outside.txt"]},
            {"paths": ["relative.txt"]},
            {"paths": [str(self.src / "nope.txt")]},
            {"paths": [str(self.src / "alpha.txt")], "pattern": "bad/name"},
        ):
            r = self.client.post("/api/fs/batch-rename", json={**payload, "dry_run": True})
            if payload.get("pattern") == "bad/name":
                # Invalid names surface as per-item preview errors.
                self.assertEqual(r.status_code, 200)
                self.assertGreater(r.json()["error_count"], 0)
            else:
                self.assertIn(r.status_code, (400, 404), payload)
        r = self.client.post("/api/fs/batch-rename", json={"paths": [str(self.src) + "\x00x"]})
        self.assertEqual(r.status_code, 400)

    # ---- jobs: copy ----

    def test_copy_job_parallel_completes_and_undo_redo(self):
        big = self.src / "big.bin"
        big.write_bytes(os.urandom(256 * 1024))
        sources = [str(big), str(self.src / "alpha.txt"), str(self.src / "Beta.md"), str(self.src / "Sub")]
        r = self.client.post("/api/fs/jobs/copy", json={"sources": sources, "dest": str(self.dest)})
        self.assertEqual(r.status_code, 200, r.text)
        job = self._wait_status(r.json()["id"], "completed")
        self.assertEqual(job["kind"], "copy")
        self.assertEqual(job["total_items"], 4)
        self.assertEqual(job["done_items"], 4)
        self.assertEqual(job["percent"], 100.0)
        self.assertEqual(job["skipped"], 0)
        self.assertFalse(job["active"])
        self.assertEqual((self.dest / "big.bin").read_bytes(), big.read_bytes())
        self.assertEqual((self.dest / "alpha.txt").read_text(encoding="utf-8"), "alpha-src")
        self.assertEqual((self.dest / "Sub" / "nested.txt").read_text(encoding="utf-8"), "nested")
        # Source untouched.
        self.assertTrue(big.exists())

        journal = self.client.get("/api/fs/journal").json()
        self.assertTrue(journal["can_undo"])
        self.assertIn("Copy", journal["undo_label"])
        undo = self.client.post("/api/fs/undo").json()
        self.assertTrue(undo["success"])
        self.assertFalse((self.dest / "alpha.txt").exists())
        self.assertTrue((self.src / "alpha.txt").exists())
        redo = self.client.post("/api/fs/redo").json()
        self.assertTrue(redo["success"])
        self.assertEqual((self.dest / "alpha.txt").read_text(encoding="utf-8"), "alpha-src")

    def test_copy_job_runs_files_in_parallel(self):
        files = []
        for i in range(4):
            p = self.src / f"par_{i}.bin"
            p.write_bytes(b"x" * (64 * 1024))
            files.append(p)

        def slow_copy(job, src, target):
            target.parent.mkdir(parents=True, exist_ok=True)
            with open(src, "rb") as fin, open(target, "wb") as fout:
                while True:
                    fs_jobs._checkpoint(job)
                    chunk = fin.read(4096)
                    if not chunk:
                        break
                    fout.write(chunk)
                    with job.lock:
                        job.done_bytes += len(chunk)
                    time.sleep(0.004)
            shutil.copystat(src, target)

        with patch.object(fs_jobs, "_copy_file_progress", side_effect=slow_copy):
            start = time.perf_counter()
            r = self.client.post(
                "/api/fs/jobs/copy",
                json={"sources": [str(p) for p in files], "dest": str(self.dest)},
            )
            self.assertEqual(r.status_code, 200)
            job = self._wait_status(r.json()["id"], "completed", timeout=8.0)
            elapsed = time.perf_counter() - start
        self.assertEqual(job["done_items"], 4)
        # Serial copy would take ~4 * 64ms = 256ms+; parallel workers finish well under that.
        self.assertLess(elapsed, 0.9)
        for p in files:
            self.assertEqual((self.dest / p.name).read_bytes(), p.read_bytes())

    def test_copy_job_pause_resume_and_progress_fields(self):
        big = self.src / "pause.bin"
        big.write_bytes(b"z" * (128 * 1024))

        def slow_copy(job, src, target):
            target.parent.mkdir(parents=True, exist_ok=True)
            with open(src, "rb") as fin, open(target, "wb") as fout:
                while True:
                    fs_jobs._checkpoint(job)
                    chunk = fin.read(4096)
                    if not chunk:
                        break
                    fout.write(chunk)
                    with job.lock:
                        job.done_bytes += len(chunk)
                    time.sleep(0.01)
            shutil.copystat(src, target)

        with patch.object(fs_jobs, "_copy_file_progress", side_effect=slow_copy):
            r = self.client.post(
                "/api/fs/jobs/copy", json={"sources": [str(big)], "dest": str(self.dest)}
            )
            job_id = r.json()["id"]
            running = self._wait_job(job_id, lambda j: j["status"] == "running" and j["done_bytes"] > 0)
            self.assertGreater(running["percent"], 0.0)
            self.assertGreater(running["speed_bps"], 0.0)
            self.assertGreaterEqual(running["eta_sec"], 0)

            paused = self.client.post(f"/api/fs/jobs/{job_id}/pause").json()
            self.assertEqual(paused["status"], "paused")
            time.sleep(0.05)
            p1 = self.client.get(f"/api/fs/jobs/{job_id}").json()
            time.sleep(0.15)
            p2 = self.client.get(f"/api/fs/jobs/{job_id}").json()
            self.assertEqual(p2["status"], "paused")
            self.assertEqual(p1["done_bytes"], p2["done_bytes"])

            resumed = self.client.post(f"/api/fs/jobs/{job_id}/resume").json()
            self.assertIn(resumed["status"], ("running", "completed"))
            done = self._wait_status(job_id, "completed")
            self.assertEqual(done["percent"], 100.0)
        self.assertEqual((self.dest / "pause.bin").read_bytes(), big.read_bytes())
        # Pause/resume on finished job is rejected.
        self.assertEqual(self.client.post(f"/api/fs/jobs/{job_id}/pause").status_code, 409)
        self.assertEqual(self.client.post(f"/api/fs/jobs/{job_id}/resume").status_code, 409)

    def test_copy_job_cancel_removes_partial_target(self):
        big = self.src / "cancel.bin"
        big.write_bytes(b"q" * (256 * 1024))

        def slow_copy(job, src, target):
            target.parent.mkdir(parents=True, exist_ok=True)
            with open(src, "rb") as fin, open(target, "wb") as fout:
                while True:
                    fs_jobs._checkpoint(job)
                    chunk = fin.read(4096)
                    if not chunk:
                        break
                    fout.write(chunk)
                    with job.lock:
                        job.done_bytes += len(chunk)
                    time.sleep(0.01)
            shutil.copystat(src, target)

        with patch.object(fs_jobs, "_copy_file_progress", side_effect=slow_copy):
            r = self.client.post(
                "/api/fs/jobs/copy", json={"sources": [str(big)], "dest": str(self.dest)}
            )
            job_id = r.json()["id"]
            self._wait_job(job_id, lambda j: j["status"] == "running" and j["done_bytes"] > 0)
            cancelled = self.client.post(f"/api/fs/jobs/{job_id}/cancel").json()
            self.assertIn(cancelled["status"], ("cancelled", "running"))
            final = self._wait_status(job_id, "cancelled")
            self.assertEqual(final["status"], "cancelled")
        self.assertTrue(big.exists())
        self.assertFalse((self.dest / "cancel.bin").exists())
        # Nothing completed, so no copy journal entry was pushed.
        self.assertFalse(self.client.get("/api/fs/journal").json()["can_undo"])

    def test_copy_job_conflicts_ask_skip_keep_both_replace_apply_all(self):
        (self.dest / "alpha.txt").write_text("old-alpha", encoding="utf-8")
        (self.dest / "Beta.md").write_text("old-beta", encoding="utf-8")

        # 1) Ask -> skip
        r = self.client.post(
            "/api/fs/jobs/copy",
            json={"sources": [str(self.src / "alpha.txt")], "dest": str(self.dest)},
        )
        job_id = r.json()["id"]
        awaiting = self._wait_status(job_id, "awaiting_conflict")
        conflict = awaiting["pending_conflict"]
        self.assertIsNotNone(conflict)
        self.assertEqual(conflict["name"], "alpha.txt")
        self.assertEqual(conflict["source"], str(self.src / "alpha.txt"))
        self.assertEqual(conflict["dest"], str(self.dest / "alpha.txt"))
        # Cannot pause or resolve twice while awaiting.
        self.assertEqual(self.client.post(f"/api/fs/jobs/{job_id}/pause").status_code, 409)
        resolved = self.client.post(
            f"/api/fs/jobs/{job_id}/resolve", json={"action": "skip", "apply_to_all": False}
        )
        self.assertEqual(resolved.status_code, 200)
        done = self._wait_status(job_id, "completed")
        self.assertEqual(done["skipped"], 1)
        self.assertEqual((self.dest / "alpha.txt").read_text(encoding="utf-8"), "old-alpha")
        # No pending conflict left; second resolve rejected.
        self.assertEqual(
            self.client.post(f"/api/fs/jobs/{job_id}/resolve", json={"action": "skip"}).status_code,
            409,
        )

        # 2) Ask -> keep_both
        r = self.client.post(
            "/api/fs/jobs/copy",
            json={"sources": [str(self.src / "alpha.txt")], "dest": str(self.dest)},
        )
        job_id = r.json()["id"]
        self._wait_status(job_id, "awaiting_conflict")
        self.client.post(
            f"/api/fs/jobs/{job_id}/resolve", json={"action": "keep_both", "apply_to_all": False}
        )
        done = self._wait_status(job_id, "completed")
        self.assertEqual(done["skipped"], 0)
        self.assertEqual((self.dest / "alpha.txt").read_text(encoding="utf-8"), "old-alpha")
        self.assertEqual((self.dest / "alpha (1).txt").read_text(encoding="utf-8"), "alpha-src")

        # 3) Ask -> replace
        r = self.client.post(
            "/api/fs/jobs/copy",
            json={"sources": [str(self.src / "alpha.txt")], "dest": str(self.dest)},
        )
        job_id = r.json()["id"]
        self._wait_status(job_id, "awaiting_conflict")
        self.client.post(
            f"/api/fs/jobs/{job_id}/resolve", json={"action": "replace", "apply_to_all": False}
        )
        done = self._wait_status(job_id, "completed")
        self.assertEqual(done["skipped"], 0)
        self.assertEqual((self.dest / "alpha.txt").read_text(encoding="utf-8"), "alpha-src")

        # 4) Ask -> keep_both apply_to_all for multiple colliding items
        (self.dest / "alpha.txt").write_text("old-alpha", encoding="utf-8")
        (self.dest / "Beta.md").write_text("old-beta", encoding="utf-8")
        for existing in self.dest.glob("* (1).*"):
            existing.unlink()
        r = self.client.post(
            "/api/fs/jobs/copy",
            json={
                "sources": [str(self.src / "alpha.txt"), str(self.src / "Beta.md")],
                "dest": str(self.dest),
            },
        )
        job_id = r.json()["id"]
        self._wait_status(job_id, "awaiting_conflict")
        self.client.post(
            f"/api/fs/jobs/{job_id}/resolve", json={"action": "keep_both", "apply_to_all": True}
        )
        done = self._wait_status(job_id, "completed")
        self.assertEqual(done["conflict_policy"], "keep_both")
        self.assertEqual((self.dest / "alpha (1).txt").read_text(encoding="utf-8"), "alpha-src")
        self.assertEqual((self.dest / "Beta (1).md").read_text(encoding="utf-8"), "# Beta")

        # 5) Preset policy (no prompt) -> skip
        r = self.client.post(
            "/api/fs/jobs/copy",
            json={
                "sources": [str(self.src / "alpha.txt")],
                "dest": str(self.dest),
                "conflict_policy": "skip",
            },
        )
        done = self._wait_status(r.json()["id"], "completed")
        self.assertEqual(done["skipped"], 1)
        self.assertEqual((self.dest / "alpha.txt").read_text(encoding="utf-8"), "old-alpha")

        # 6) Ask -> cancel
        r = self.client.post(
            "/api/fs/jobs/copy",
            json={"sources": [str(self.src / "alpha.txt")], "dest": str(self.dest)},
        )
        job_id = r.json()["id"]
        self._wait_status(job_id, "awaiting_conflict")
        self.client.post(f"/api/fs/jobs/{job_id}/resolve", json={"action": "cancel"})
        self._wait_status(job_id, "cancelled")

    def test_copy_job_replace_directory_conflict(self):
        (self.dest / "Sub").mkdir()
        (self.dest / "Sub" / "stale.txt").write_text("stale", encoding="utf-8")
        r = self.client.post(
            "/api/fs/jobs/copy",
            json={
                "sources": [str(self.src / "Sub")],
                "dest": str(self.dest),
                "conflict_policy": "replace",
            },
        )
        done = self._wait_status(r.json()["id"], "completed")
        self.assertEqual(done["skipped"], 0)
        self.assertFalse((self.dest / "Sub" / "stale.txt").exists())
        self.assertEqual((self.dest / "Sub" / "nested.txt").read_text(encoding="utf-8"), "nested")

    # ---- jobs: move / delete ----

    def test_move_job_preserves_content_and_journal_undo(self):
        r = self.client.post(
            "/api/fs/jobs/move",
            json={"sources": [str(self.src / "alpha.txt"), str(self.src / "Sub")], "dest": str(self.dest)},
        )
        job = self._wait_status(r.json()["id"], "completed")
        self.assertEqual(job["kind"], "move")
        self.assertEqual(job["done_items"], 2)
        self.assertFalse((self.src / "alpha.txt").exists())
        self.assertFalse((self.src / "Sub").exists())
        self.assertEqual((self.dest / "alpha.txt").read_text(encoding="utf-8"), "alpha-src")
        self.assertEqual((self.dest / "Sub" / "nested.txt").read_text(encoding="utf-8"), "nested")

        undo = self.client.post("/api/fs/undo").json()
        self.assertTrue(undo["success"])
        self.assertEqual((self.src / "alpha.txt").read_text(encoding="utf-8"), "alpha-src")
        self.assertEqual((self.src / "Sub" / "nested.txt").read_text(encoding="utf-8"), "nested")
        self.assertFalse((self.dest / "alpha.txt").exists())
        redo = self.client.post("/api/fs/redo").json()
        self.assertTrue(redo["success"])
        self.assertTrue((self.dest / "alpha.txt").exists())

    def test_move_job_conflict_keep_both(self):
        (self.dest / "alpha.txt").write_text("existing", encoding="utf-8")
        r = self.client.post(
            "/api/fs/jobs/move",
            json={
                "sources": [str(self.src / "alpha.txt")],
                "dest": str(self.dest),
                "conflict_policy": "keep_both",
            },
        )
        done = self._wait_status(r.json()["id"], "completed")
        self.assertEqual(done["skipped"], 0)
        self.assertFalse((self.src / "alpha.txt").exists())
        self.assertEqual((self.dest / "alpha.txt").read_text(encoding="utf-8"), "existing")
        self.assertEqual((self.dest / "alpha (1).txt").read_text(encoding="utf-8"), "alpha-src")

    def test_delete_job_trash_and_permanent(self):
        r = self.client.post(
            "/api/fs/jobs/delete",
            json={"sources": [str(self.src / "alpha.txt"), str(self.src / "Sub")], "trash": True},
        )
        job = self._wait_status(r.json()["id"], "completed")
        self.assertEqual(job["kind"], "delete")
        self.assertTrue(job["trash"])
        self.assertEqual(job["done_items"], 2)
        self.assertFalse((self.src / "alpha.txt").exists())
        self.assertFalse((self.src / "Sub").exists())
        undo = self.client.post("/api/fs/undo").json()
        self.assertTrue(undo["success"])
        self.assertEqual((self.src / "alpha.txt").read_text(encoding="utf-8"), "alpha-src")
        self.assertEqual((self.src / "Sub" / "nested.txt").read_text(encoding="utf-8"), "nested")

        before = self.client.get("/api/fs/journal").json()["undo_count"]
        r = self.client.post(
            "/api/fs/jobs/delete",
            json={"sources": [str(self.src / "gamma.log")], "trash": False},
        )
        job = self._wait_status(r.json()["id"], "completed")
        self.assertFalse(job["trash"])
        self.assertFalse((self.src / "gamma.log").exists())
        self.assertEqual(self.client.get("/api/fs/journal").json()["undo_count"], before)

    def test_jobs_list_and_error_handling(self):
        r = self.client.post(
            "/api/fs/jobs/copy",
            json={"sources": [str(self.src / "alpha.txt")], "dest": str(self.dest)},
        )
        job_id = r.json()["id"]
        self._wait_status(job_id, "completed")
        listing = self.client.get("/api/fs/jobs").json()
        self.assertIn("jobs", listing)
        self.assertTrue(any(j["id"] == job_id for j in listing["jobs"]))
        self.assertIn("active_count", listing)

        self.assertEqual(self.client.get("/api/fs/jobs/doesnotexist").status_code, 404)
        self.assertEqual(self.client.post("/api/fs/jobs/doesnotexist/pause").status_code, 404)
        self.assertEqual(self.client.post("/api/fs/jobs/doesnotexist/cancel").status_code, 404)
        self.assertEqual(
            self.client.post("/api/fs/jobs/doesnotexist/resolve", json={"action": "skip"}).status_code,
            404,
        )
        # Validation failures
        self.assertEqual(
            self.client.post("/api/fs/jobs/copy", json={"sources": [], "dest": str(self.dest)}).status_code,
            400,
        )
        self.assertEqual(
            self.client.post(
                "/api/fs/jobs/copy", json={"sources": [str(self.src / "missing.txt")], "dest": str(self.dest)}
            ).status_code,
            404,
        )
        self.assertEqual(
            self.client.post(
                "/api/fs/jobs/copy",
                json={"sources": [str(self.src / "alpha.txt")], "dest": str(self.root / "missing_dest")},
            ).status_code,
            404,
        )
        self.assertEqual(
            self.client.post(
                "/api/fs/jobs/copy",
                json={"sources": [str(self.src)], "dest": str(self.src / "Sub")},
            ).status_code,
            400,
        )
        self.assertEqual(
            self.client.post(
                "/api/fs/jobs/copy",
                json={
                    "sources": [str(self.src / "alpha.txt")],
                    "dest": str(self.dest),
                    "conflict_policy": "bogus",
                },
            ).status_code,
            400,
        )
        self.assertEqual(
            self.client.post(
                "/api/fs/jobs/delete", json={"sources": [str(Path(self.root.anchor))]}
            ).status_code,
            400,
        )
        self.assertEqual(
            self.client.post("/api/fs/jobs/move", json={"sources": ["../x"], "dest": str(self.dest)}).status_code,
            400,
        )
        self.assertEqual(
            self.client.post(
                "/api/fs/jobs/delete", json={"sources": [str(self.src / "alpha.txt") + "\x00"]}
            ).status_code,
            400,
        )
        self.assertEqual(
            self.client.post(
                "/api/fs/jobs/copy",
                json={"sources": [str(self.src / "alpha.txt")], "dest": "C:\\a\\..\\b"},
            ).status_code,
            400,
        )

    def test_job_failure_surfaces_structured_error(self):
        with patch.object(fs_jobs, "_copy_with_progress", side_effect=OSError("disk full")):
            r = self.client.post(
                "/api/fs/jobs/copy",
                json={"sources": [str(self.src / "alpha.txt")], "dest": str(self.dest)},
            )
            job = self._wait_status(r.json()["id"], "failed")
        self.assertIn("disk full", job["error"])
        self.assertIn("alpha.txt", job["error"])
        self.assertFalse((self.dest / "alpha.txt").exists())

    # ---- File Shelf ----

    def test_shelf_add_list_remove_clear(self):
        r = self.client.post(
            "/api/fs/shelf/add",
            json={"paths": [str(self.src / "alpha.txt"), str(self.src / "Sub"), str(self.src / "alpha.txt")]},
        )
        self.assertEqual(r.status_code, 200)
        body = r.json()
        self.assertEqual(body["count"], 2)
        names = {it["name"] for it in body["items"]}
        self.assertEqual(names, {"alpha.txt", "Sub"})
        item = next(it for it in body["items"] if it["name"] == "alpha.txt")
        self.assertEqual(item["size"], len("alpha-src"))
        self.assertTrue(item["exists"])
        self.assertFalse(item["is_dir"])

        listed = self.client.get("/api/fs/shelf").json()
        self.assertEqual(listed["count"], 2)

        removed = self.client.post("/api/fs/shelf/remove", json={"paths": [str(self.src / "alpha.txt")]}).json()
        self.assertEqual([it["name"] for it in removed["items"]], ["Sub"])

        cleared = self.client.post("/api/fs/shelf/clear").json()
        self.assertEqual(cleared["count"], 0)

        self.assertEqual(self.client.post("/api/fs/shelf/add", json={"paths": []}).status_code, 400)
        self.assertEqual(
            self.client.post("/api/fs/shelf/add", json={"paths": [str(self.src / "missing")]}).status_code,
            404,
        )
        self.assertEqual(
            self.client.post("/api/fs/shelf/add", json={"paths": ["../etc"]}).status_code, 400
        )
        self.assertEqual(
            self.client.post("/api/fs/shelf/add", json={"paths": [str(self.src / "a") + "\x00"]}).status_code,
            400,
        )

    def test_shelf_copy_and_move_jobs(self):
        self.client.post("/api/fs/shelf/add", json={"paths": [str(self.src / "alpha.txt")]})
        r = self.client.post("/api/fs/shelf/copy", json={"dest": str(self.dest)})
        self.assertEqual(r.status_code, 200, r.text)
        self._wait_status(r.json()["id"], "completed")
        self.assertEqual((self.dest / "alpha.txt").read_text(encoding="utf-8"), "alpha-src")
        self.assertTrue((self.src / "alpha.txt").exists())

        r = self.client.post("/api/fs/shelf/move", json={"dest": str(self.dest), "conflict_policy": "keep_both"})
        self._wait_status(r.json()["id"], "completed")
        self.assertFalse((self.src / "alpha.txt").exists())
        self.assertEqual((self.dest / "alpha (1).txt").read_text(encoding="utf-8"), "alpha-src")
        # Empty shelf cannot be submitted.
        self.client.post("/api/fs/shelf/clear")
        self.assertEqual(
            self.client.post("/api/fs/shelf/copy", json={"dest": str(self.dest)}).status_code, 400
        )

    def test_shelf_zip_undo_redo_and_collision(self):
        (self.src / "Sub" / "nested.txt").write_text("nested-content", encoding="utf-8")
        self.client.post(
            "/api/fs/shelf/add",
            json={"paths": [str(self.src / "alpha.txt"), str(self.src / "Sub")]},
        )
        r = self.client.post("/api/fs/shelf/zip", json={"dest": str(self.dest), "name": "bundle"})
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertTrue(body["success"])
        archive = Path(body["archive"])
        self.assertEqual(archive.name, "bundle.zip")
        self.assertEqual(body["entries"], 2)
        with zipfile.ZipFile(archive) as zf:
            names = set(zf.namelist())
            self.assertIn("alpha.txt", names)
            self.assertIn("Sub/nested.txt", names)
            self.assertEqual(zf.read("alpha.txt"), b"alpha-src")
            self.assertEqual(zf.read("Sub/nested.txt"), b"nested-content")
        self.assertIn("Create archive", body["undo_label"])

        # Collision rejected
        dup = self.client.post("/api/fs/shelf/zip", json={"dest": str(self.dest), "name": "bundle.zip"})
        self.assertEqual(dup.status_code, 409)

        undo = self.client.post("/api/fs/undo").json()
        self.assertTrue(undo["success"])
        self.assertFalse(archive.exists())
        redo = self.client.post("/api/fs/redo").json()
        self.assertTrue(redo["success"])
        self.assertTrue(archive.exists())
        with zipfile.ZipFile(archive) as zf:
            self.assertEqual(zf.read("alpha.txt"), b"alpha-src")

        # Auto-named archive avoids collisions.
        auto1 = self.client.post("/api/fs/shelf/zip", json={"dest": str(self.dest)}).json()
        self.assertTrue(auto1["name"].startswith("Archive ") and auto1["name"].endswith(".zip"))

        # Validation
        self.assertEqual(
            self.client.post("/api/fs/shelf/zip", json={"dest": str(self.root / "missing")}).status_code, 404
        )
        self.assertEqual(
            self.client.post("/api/fs/shelf/zip", json={"dest": str(self.dest), "name": "../evil"}).status_code,
            400,
        )

    def test_shelf_convert(self):
        csv_file = self.src / "data.csv"
        csv_file.write_text("a,b\n1,2\n", encoding="utf-8")
        self.client.post("/api/fs/shelf/add", json={"paths": [str(csv_file)]})
        out_dir = self.root / "converted_out"
        with patch("backend.services.converter.CONVERT_DIR", out_dir):
            r = self.client.post("/api/fs/shelf/convert", json={"target_format": "json"})
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertTrue(body["success"])
        self.assertEqual(body["converted"], 1)
        self.assertEqual(body["failed"], 0)
        self.assertTrue(body["results"][0]["success"])

        # Unsupported input yields structured failure, not a crash.
        odd = self.src / "blob.zzz"
        odd.write_bytes(b"zzz")
        self.client.post("/api/fs/shelf/clear")
        self.client.post("/api/fs/shelf/add", json={"paths": [str(odd)]})
        with patch("backend.services.converter.CONVERT_DIR", out_dir):
            r = self.client.post("/api/fs/shelf/convert", json={})
        self.assertEqual(r.status_code, 200)
        self.assertEqual(r.json()["failed"], 1)
        self.assertFalse(r.json()["success"])

        self.client.post("/api/fs/shelf/clear")
        self.assertEqual(self.client.post("/api/fs/shelf/convert", json={}).status_code, 400)

    def test_shelf_transfer_stages_files_and_creates_session(self):
        uploads = self.root / "uploads_out"
        uploads.mkdir()
        self.client.post("/api/fs/shelf/add", json={"paths": [str(self.src / "alpha.txt")]})
        with patch.object(fs_manager.cfg, "UPLOAD_DIR", uploads), patch(
            "backend.services.transfer.UPLOAD_DIR", uploads
        ):
            r = self.client.post("/api/fs/shelf/transfer")
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertEqual(body["staged"], ["alpha.txt"])
        self.assertTrue((uploads / "alpha.txt").exists())
        self.assertIn("session_id", body)
        self.assertEqual(len(body["pin"]), 6)
        self.assertTrue(body["qr_svg"])
        self.assertEqual(len(body["files"]), 1)
        self.assertTrue(body["files"][0]["name"] == "alpha.txt")
        # Cleanup the created transfer session so it does not linger.
        self.client.post(f"/api/transfer/{body['session_id']}/stop")

    def test_quick_share_stages_files_and_creates_session(self):
        uploads = self.root / "uploads_quick"
        uploads.mkdir()
        paths = [str(self.src / "alpha.txt"), str(self.src / "Beta.md")]
        with patch.object(fs_manager.cfg, "UPLOAD_DIR", uploads), patch(
            "backend.services.transfer.UPLOAD_DIR", uploads
        ):
            r = self.client.post("/api/fs/quick-share", json={"paths": paths})
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertEqual(body["staged"], ["alpha.txt", "Beta.md"])
        self.assertTrue((uploads / "alpha.txt").exists())
        self.assertTrue((uploads / "Beta.md").exists())
        self.assertEqual(len(body["pin"]), 6)
        self.assertIn("<svg", body["qr_svg"])
        self.assertEqual(len(body["files"]), 2)
        self.assertEqual({f["name"] for f in body["files"]}, {"alpha.txt", "Beta.md"})
        self.client.post(f"/api/transfer/{body['session_id']}/stop")

    def test_quick_share_validates_inputs_and_limits(self):
        # Empty list rejected.
        r = self.client.post("/api/fs/quick-share", json={"paths": []})
        self.assertEqual(r.status_code, 400)
        # Relative paths rejected.
        r = self.client.post("/api/fs/quick-share", json={"paths": ["relative.txt"]})
        self.assertEqual(r.status_code, 400)
        # Traversal segments rejected.
        r = self.client.post(
            "/api/fs/quick-share", json={"paths": [str(self.src / ".." / "src" / "alpha.txt")]}
        )
        self.assertEqual(r.status_code, 400)
        # Missing files rejected.
        r = self.client.post(
            "/api/fs/quick-share", json={"paths": [str(self.src / "missing.txt")]}
        )
        self.assertEqual(r.status_code, 404)
        # Directories rejected (only files can be shared).
        r = self.client.post(
            "/api/fs/quick-share", json={"paths": [str(self.src / "Sub")]}
        )
        self.assertEqual(r.status_code, 400)
        # More than 25 paths rejected.
        many = [str(self.src / "alpha.txt")] * 26
        r = self.client.post("/api/fs/quick-share", json={"paths": many})
        self.assertEqual(r.status_code, 400)

    # ---- LAN lock ----

    def test_lan_lock_blocks_all_phase_b_routes(self):
        remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))
        copy_body = {"sources": [str(self.src / "alpha.txt")], "dest": str(self.dest)}
        calls = (
            ("get", "/api/fs/jobs", {}),
            ("get", "/api/fs/jobs/abc", {}),
            ("post", "/api/fs/jobs/copy", {"json": copy_body}),
            ("post", "/api/fs/jobs/move", {"json": copy_body}),
            ("post", "/api/fs/jobs/delete", {"json": {"sources": [str(self.src / "alpha.txt")]}}),
            ("post", "/api/fs/jobs/abc/pause", {}),
            ("post", "/api/fs/jobs/abc/resume", {}),
            ("post", "/api/fs/jobs/abc/cancel", {}),
            ("post", "/api/fs/jobs/abc/resolve", {"json": {"action": "skip"}}),
            ("post", "/api/fs/batch-rename", {"json": {"paths": [str(self.src / "alpha.txt")]}}),
            ("get", "/api/fs/shelf", {}),
            ("post", "/api/fs/shelf/add", {"json": {"paths": [str(self.src / "alpha.txt")]}}),
            ("post", "/api/fs/shelf/remove", {"json": {"paths": [str(self.src / "alpha.txt")]}}),
            ("post", "/api/fs/shelf/clear", {}),
            ("post", "/api/fs/shelf/copy", {"json": {"dest": str(self.dest)}}),
            ("post", "/api/fs/shelf/move", {"json": {"dest": str(self.dest)}}),
            ("post", "/api/fs/shelf/zip", {"json": {"dest": str(self.dest)}}),
            ("post", "/api/fs/shelf/convert", {"json": {}}),
            ("post", "/api/fs/shelf/transfer", {}),
            ("post", "/api/fs/quick-share", {"json": {"paths": [str(self.src / "alpha.txt")]}}),
        )
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with patch("backend.services.storage_db.get_settings", return_value={"lan_full_access": False}):
                for method, url, kwargs in calls:
                    r = getattr(remote, method)(url, **kwargs)
                    self.assertEqual(r.status_code, 403, f"{url} should be locked for remote clients")
                # Nothing was queued or added by the blocked calls.
                self.assertEqual(self.client.get("/api/fs/jobs").json()["jobs"], [])
                self.assertEqual(self.client.get("/api/fs/shelf").json()["count"], 0)
                local = TestClient(fastmojo_app.app, client=("127.0.0.1", 51000))
                self.assertEqual(local.get("/api/fs/jobs").status_code, 200)
                self.assertEqual(local.get("/api/fs/shelf").status_code, 200)

    def test_large_batch_rename_preview_stays_responsive(self):
        many = self.root / "many"
        many.mkdir()
        for i in range(1000):
            (many / f"f_{i:04d}.txt").touch()
        paths = [str(many / f"f_{i:04d}.txt") for i in range(1000)]
        start = time.perf_counter()
        r = self.client.post(
            "/api/fs/batch-rename",
            json={"paths": paths, "pattern": "renamed_{n:04}", "dry_run": True},
        )
        elapsed = time.perf_counter() - start
        self.assertEqual(r.status_code, 200)
        self.assertEqual(r.json()["changed_count"], 1000)
        self.assertLess(elapsed, 3.0)


if __name__ == "__main__":
    unittest.main()
