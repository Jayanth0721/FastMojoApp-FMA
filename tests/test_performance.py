"""Tests for Performance (Task Manager) Phase 1 snapshot endpoint."""

import os
import time
import unittest
from unittest.mock import patch

from fastapi.testclient import TestClient

import app as fastmojo_app
from backend.services import performance


class TestPerformanceParsers(unittest.TestCase):
    def test_parse_proc_stat_line(self):
        idle, total = performance.parse_proc_stat_line(
            "cpu  100 20 30 400 50 6 7 8 9 10"
        )
        self.assertEqual(idle, 450)
        self.assertEqual(total, 100 + 20 + 30 + 400 + 50 + 6 + 7 + 8)
        self.assertIsNone(performance.parse_proc_stat_line("intr 123"))
        self.assertIsNone(performance.parse_proc_stat_line("cpu 1 2"))

    def test_parse_proc_meminfo_available_and_fallback(self):
        text = (
            "MemTotal:       1000 kB\n"
            "MemFree:         100 kB\n"
            "MemAvailable:    250 kB\n"
            "Buffers:          10 kB\n"
            "Cached:           40 kB\n"
        )
        self.assertEqual(performance.parse_proc_meminfo(text), (1000 * 1024, 250 * 1024))
        fallback = (
            "MemTotal: 1000 kB\n"
            "MemFree: 100 kB\n"
            "Buffers: 10 kB\n"
            "Cached: 40 kB\n"
        )
        self.assertEqual(performance.parse_proc_meminfo(fallback), (1000 * 1024, 150 * 1024))

    def test_parse_proc_net_dev_skips_loopback(self):
        text = (
            "Inter-|   Receive                                                |  Transmit\n"
            " face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n"
            "    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0\n"
            "  eth0: 1200 3 0 0 0 0 0 0 800 2 0 0 0 0 0 0\n"
            " wlan0: 300 1 0 0 0 0 0 0 200 1 0 0 0 0 0 0\n"
        )
        self.assertEqual(performance.parse_proc_net_dev(text), (1500, 1000))

    def test_rate_delta(self):
        prev = {"cpu_idle": 100, "cpu_total": 400, "net_rx": 1000, "net_tx": 500}
        cur = {"cpu_idle": 150, "cpu_total": 500, "net_rx": 2000, "net_tx": 900}
        rates = performance.compute_rate_delta(prev, cur, 2.0)
        self.assertEqual(rates["cpu_percent"], 50.0)
        self.assertEqual(rates["rx_bytes_per_sec"], 500)
        self.assertEqual(rates["tx_bytes_per_sec"], 200)
        zero = performance.compute_rate_delta(prev, prev, 0.0)
        self.assertEqual(zero["cpu_percent"], 0.0)
        self.assertEqual(zero["rx_bytes_per_sec"], 0)


class TestPerformanceEndpoint(unittest.TestCase):
    def setUp(self):
        self.client = TestClient(fastmojo_app.app)
        self.remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))
        performance.reset_sampler()

    def tearDown(self):
        performance.reset_sampler()

    def test_snapshot_shape_and_categories(self):
        r = self.client.get("/api/performance/snapshot")
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertTrue(body["supported"])
        self.assertIsInstance(body["platform"], str)
        self.assertIn("usage_percent", body["cpu"])
        self.assertGreaterEqual(body["cpu"]["logical_cores"], 1)
        self.assertIsInstance(body["cpu"]["usage_percent"], (int, float))
        self.assertGreaterEqual(body["cpu"]["usage_percent"], 0)
        self.assertLessEqual(body["cpu"]["usage_percent"], 100)

        mem = body["memory"]
        self.assertGreater(mem["total_bytes"], 0)
        self.assertGreaterEqual(mem["used_bytes"], 0)
        self.assertGreaterEqual(mem["available_bytes"], 0)
        self.assertGreaterEqual(mem["usage_percent"], 0)
        self.assertLessEqual(mem["usage_percent"], 100)

        self.assertIsInstance(body["disks"], list)
        for disk in body["disks"]:
            self.assertIn("mount", disk)
            self.assertIn("label", disk)
            self.assertGreater(disk["total_bytes"], 0)
            self.assertGreaterEqual(disk["used_bytes"], 0)
            self.assertGreaterEqual(disk["free_bytes"], 0)

        net = body["network"]
        self.assertIn("rx_bytes_per_sec", net)
        self.assertIn("tx_bytes_per_sec", net)
        self.assertIn("total_rx_bytes", net)
        self.assertIn("total_tx_bytes", net)
        self.assertIsInstance(net["available"], bool)

        self.assertIn("battery", body)
        if body["battery"] is not None:
            self.assertIn("present", body["battery"])
            self.assertIn("charging", body["battery"])
            self.assertIn("plugged_in", body["battery"])
        self.assertIn("temperature_c", body)

    def test_snapshot_uses_cached_sampler_between_rapid_calls(self):
        first = self.client.get("/api/performance/snapshot")
        self.assertEqual(first.status_code, 200, first.text)
        time.sleep(0.08)
        second = self.client.get("/api/performance/snapshot")
        self.assertEqual(second.status_code, 200, second.text)
        self.assertLess(second.json()["sample_ms"], 80)

    def test_remote_lan_guard_blocks_snapshot(self):
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with patch(
                "backend.routers.cleaner.get_settings", return_value={"lan_full_access": False}
            ):
                r = self.remote.get("/api/performance/snapshot")
                self.assertEqual(r.status_code, 403)
                local = self.client.get("/api/performance/snapshot")
                self.assertEqual(local.status_code, 200, local.text)


class TestPerformancePorts(unittest.TestCase):
    def setUp(self):
        self.client = TestClient(fastmojo_app.app)
        self.remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))

    def test_ports_endpoint_shape(self):
        r = self.client.get("/api/performance/ports")
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertIn("platform", body)
        self.assertIn("supported", body)
        self.assertIn("message", body)
        self.assertIn("ports", body)
        self.assertIn("total", body)
        self.assertIsInstance(body["ports"], list)
        self.assertIsInstance(body["total"], int)
        for port in body["ports"]:
            self.assertIn("protocol", port)
            self.assertIn("local_address", port)
            self.assertIn("local_port", port)
            self.assertIn("pid", port)
            self.assertIn("process_name", port)
            self.assertIn("exe_path", port)
            self.assertIn("state", port)
            self.assertIn(port["protocol"], ("TCP", "UDP"))

    def test_remote_lan_guard_blocks_ports(self):
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with patch(
                "backend.routers.cleaner.get_settings", return_value={"lan_full_access": False}
            ):
                r = self.remote.get("/api/performance/ports")
                self.assertEqual(r.status_code, 403)
                local = self.client.get("/api/performance/ports")
                self.assertEqual(local.status_code, 200, local.text)


class TestPerformanceLocks(unittest.TestCase):
    def setUp(self):
        self.client = TestClient(fastmojo_app.app)
        self.remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))

    def test_locks_requires_path(self):
        r = self.client.get("/api/performance/locks")
        self.assertEqual(r.status_code, 400, r.text)

    def test_locks_endpoint_shape(self):
        r = self.client.get("/api/performance/locks?path=/nonexistent/file.txt")
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertIn("platform", body)
        self.assertIn("supported", body)
        self.assertIn("message", body)
        self.assertIn("path", body)
        self.assertIn("locked", body)
        self.assertIn("locks", body)
        self.assertIsInstance(body["locks"], list)
        self.assertIsInstance(body["locked"], bool)
        for lock in body["locks"]:
            self.assertIn("process_name", lock)
            self.assertIn("pid", lock)
            self.assertIn("app_name", lock)
            self.assertIn("exe_path", lock)
            self.assertIn("status", lock)

    def test_remote_lan_guard_blocks_locks(self):
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with patch(
                "backend.routers.cleaner.get_settings", return_value={"lan_full_access": False}
            ):
                r = self.remote.get("/api/performance/locks?path=foo.txt")
                self.assertEqual(r.status_code, 403)
                local = self.client.get("/api/performance/locks?path=foo.txt")
                self.assertEqual(local.status_code, 200, local.text)


class TestPerformanceStartup(unittest.TestCase):
    def setUp(self):
        self.client = TestClient(fastmojo_app.app)
        self.remote = TestClient(fastmojo_app.app, client=("192.168.1.50", 51000))

    def test_startup_endpoint_shape(self):
        r = self.client.get("/api/performance/startup")
        self.assertEqual(r.status_code, 200, r.text)
        body = r.json()
        self.assertIn("platform", body)
        self.assertIn("supported", body)
        self.assertIn("message", body)
        self.assertIn("items", body)
        self.assertIn("total", body)
        self.assertIsInstance(body["items"], list)
        self.assertIsInstance(body["total"], int)
        for item in body["items"]:
            self.assertIn("name", item)
            self.assertIn("location", item)
            self.assertIn("command", item)
            self.assertIn("enabled", item)
            self.assertIn("scope", item)
            self.assertIn("entry_type", item)
            self.assertIn(item["scope"], ("user", "system"))
            self.assertIn(item["entry_type"], ("registry", "startup_folder"))

    def test_remote_lan_guard_blocks_startup(self):
        with patch.dict(os.environ, {"FASTMOJO_DESKTOP_LAN_LOCK": "1"}):
            with patch(
                "backend.routers.cleaner.get_settings", return_value={"lan_full_access": False}
            ):
                r = self.remote.get("/api/performance/startup")
                self.assertEqual(r.status_code, 403)
                local = self.client.get("/api/performance/startup")
                self.assertEqual(local.status_code, 200, local.text)


if __name__ == "__main__":
    unittest.main()
