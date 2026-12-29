from __future__ import annotations

import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi.testclient import TestClient

from amdl import dependency_manager, server


class ApiAccessControlTests(unittest.TestCase):
    def test_non_loopback_client_denied_without_token(self):
        with patch.object(server, "_API_TOKEN", ""):
            with TestClient(server.app, client=("203.0.113.10", 50000)) as client:
                res = client.get("/api/info")
                self.assertEqual(res.status_code, 403)
                self.assertIn("AMDL_API_TOKEN", res.json()["detail"])
                # health is open for container health checks
                self.assertEqual(client.get("/api/health").status_code, 200)

    def test_token_grants_non_loopback_access(self):
        with patch.object(server, "_API_TOKEN", "s3cr3t"):
            with TestClient(server.app, client=("203.0.113.10", 50000)) as client:
                self.assertEqual(client.get("/api/info").status_code, 403)
                self.assertEqual(
                    client.get("/api/info", headers={"X-AMDL-Token": "s3cr3t"}).status_code,
                    200,
                )
                self.assertEqual(
                    client.get("/api/info", headers={"Authorization": "Bearer s3cr3t"}).status_code,
                    200,
                )
                self.assertEqual(
                    client.get("/api/info", params={"token": "s3cr3t"}).status_code,
                    200,
                )
                self.assertEqual(client.get("/api/health").status_code, 200)

    def test_dependency_probe_rejects_arbitrary_executable(self):
        with tempfile.TemporaryDirectory() as td:
            marker = Path(td) / "marker"
            script = Path(td) / "evil"
            script.write_text('#!/bin/sh\necho executed > "%s"\n' % marker)
            script.chmod(0o755)
            with TestClient(server.app) as client:
                res = client.get("/api/dependencies", params={"ffmpeg_path": str(script)})
                self.assertEqual(res.status_code, 200)
                items = {d["name"]: d for d in res.json()["dependencies"]}
                self.assertNotEqual(items["ffmpeg"]["path"], str(script))
                self.assertFalse(marker.exists())

    def test_dependencies_include_ffprobe(self):
        with TestClient(server.app) as client:
            res = client.get("/api/dependencies")
            self.assertEqual(res.status_code, 200)
            names = [d["name"] for d in res.json()["dependencies"]]
            self.assertEqual(names, ["ffmpeg", "ffprobe", "MP4Box", "N_m3u8DL-RE"])

    def test_task_list_omits_logs_by_default(self):
        with TestClient(server.app) as client:
            res = client.get("/api/tasks")
            self.assertEqual(res.status_code, 200)
            for task in res.json()["tasks"]:
                self.assertEqual(task["logs"], [])


class DataDirTests(unittest.TestCase):
    def test_override_env_var(self):
        with tempfile.TemporaryDirectory() as td:
            with patch.dict(os.environ, {"AMDL_DATA_DIR": td}):
                self.assertEqual(dependency_manager._get_data_dir(), Path(td).resolve())

    def test_installed_package_uses_user_data_dir(self):
        with tempfile.TemporaryDirectory() as td, tempfile.TemporaryDirectory() as home:
            with (
                patch.dict(os.environ, {"AMDL_DATA_DIR": "", "HOME": home}, clear=False),
                patch.object(dependency_manager, "BASE_DIR", Path(td)),
                patch.object(dependency_manager.sys, "frozen", False, create=True),
                patch.object(Path, "home", return_value=Path(home)),
            ):
                data_dir = dependency_manager._get_data_dir()
                self.assertNotEqual(data_dir, Path(td))
                self.assertIn("AppleMusicDownloader", str(data_dir))
