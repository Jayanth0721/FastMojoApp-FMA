"""Unit tests for weekly GitHub Releases update-check logic."""

import unittest
from unittest.mock import patch

from backend.routers.system import (
    build_update_payload,
    check_update,
    is_newer_version,
    parse_version_tuple,
)


class TestUpdateChecker(unittest.TestCase):
    def test_version_parsing_and_comparison(self) -> None:
        self.assertEqual(parse_version_tuple("v3.2.4.0"), (3, 2, 4))
        self.assertTrue(is_newer_version("v3.2.4.0", "3.2.3.1"))
        self.assertTrue(is_newer_version("3.10.0", "3.2.4.0"))
        self.assertFalse(is_newer_version("v3.2.4", "3.2.4.0"))
        self.assertFalse(is_newer_version("3.2.3.1", "3.2.4.0"))

    def test_payload_picks_platform_asset_and_blocks_http(self) -> None:
        release = {
            "tag_name": "v3.3.0.0",
            "name": "FastMojoApp v3.3.0.0",
            "html_url": "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/tag/v3.3.0.0",
            "body": "x" * 900,
            "assets": [
                {
                    "name": "FastMojoApp-Setup.exe",
                    "browser_download_url": "http://insecure.example/FastMojoApp-Setup.exe",
                },
                {
                    "name": "FastMojoApp-Windows-x64.zip",
                    "browser_download_url": "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/download/v3.3.0.0/FastMojoApp-Windows-x64.zip",
                },
                {
                    "name": "FastMojoApp-Android-arm64.apk",
                    "browser_download_url": "https://github.com/Jayanth0721/FastMojoApp-FMA/releases/download/v3.3.0.0/FastMojoApp-Android-arm64.apk",
                },
            ],
        }
        win = build_update_payload(release, current_version="3.2.4.0", platform_name="windows")
        self.assertTrue(win["checked_ok"])
        self.assertTrue(win["update_available"])
        self.assertEqual(win["asset_name"], "FastMojoApp-Windows-x64.zip")
        self.assertTrue(win["download_url"].startswith("https://"))
        self.assertLessEqual(len(win["release_notes"]), 800)

        and_res = build_update_payload(release, current_version="3.2.4.0", platform_name="android")
        self.assertEqual(and_res["asset_name"], "FastMojoApp-Android-arm64.apk")

    def test_offline_failure_returns_quiet_fallback(self) -> None:
        with patch("backend.routers.system.urllib.request.urlopen", side_effect=OSError("offline")):
            res = check_update()
        self.assertFalse(res["checked_ok"])
        self.assertFalse(res["update_available"])
        self.assertTrue(res["download_url"].startswith("https://"))


if __name__ == "__main__":
    unittest.main()
