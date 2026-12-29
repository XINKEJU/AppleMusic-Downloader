from __future__ import annotations

import asyncio
import logging
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import patch

from amdl import converter, core_downloader, task_manager
from amdl.options import DownloadOptions


class PathResolutionTests(unittest.TestCase):
    def test_relative_cookies_resolves_against_data_dir_under_read_only_cwd(self):
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "app_support"
            data_dir.mkdir()
            original_cwd = os.getcwd()
            try:
                os.chdir("/")
                resolved = task_manager._resolve_task_path("cookies_path", "cookies.txt", data_dir)
            finally:
                os.chdir(original_cwd)
            self.assertEqual(resolved, (data_dir / "cookies.txt").resolve())


class ConverterTests(unittest.TestCase):
    def test_convert_file_list_deletes_source_on_success_and_reports_failure(self):
        with tempfile.TemporaryDirectory() as td:
            ok_src = Path(td) / "ok.m4a"
            bad_src = Path(td) / "bad.m4a"
            ok_src.write_bytes(b"audio")
            bad_src.write_bytes(b"audio")
            target = Path(td) / "ok.mp3"

            def fake_run(cmd, **kwargs):
                if any("bad.m4a" in str(part) for part in cmd):
                    return subprocess.CompletedProcess(cmd, 1, "", "boom")
                Path(cmd[-1]).write_bytes(b"mp3")
                return subprocess.CompletedProcess(cmd, 0, "", "")

            logs = []
            converted, failed = converter.convert_file_list(
                [ok_src, bad_src], "mp3", None, "ffmpeg",
                logs.append, spawn_func=fake_run,
            )
            self.assertEqual(converted, [str(target)])
            self.assertEqual(failed, [str(bad_src)])
            self.assertFalse(ok_src.exists())
            self.assertTrue(target.exists())
            self.assertTrue(bad_src.exists())
            self.assertTrue(any("1 failed" in line for line in logs))

    def test_convert_respects_cancel_event(self):
        with tempfile.TemporaryDirectory() as td:
            src = Path(td) / "a.m4a"
            src.write_bytes(b"audio")
            cancel = threading.Event()
            cancel.set()
            called = []
            converted, failed = converter.convert_file_list(
                [src], "mp3", None, "ffmpeg", lambda _m: None,
                cancel_event=cancel, spawn_func=lambda *a, **k: called.append(1),
            )
            self.assertEqual(converted, [])
            self.assertEqual(failed, [str(src)])
            self.assertEqual(called, [])


class CancellationTests(unittest.TestCase):
    def test_ytdlp_options_cancel_hook_and_progress(self):
        cancel = threading.Event()
        updates = []
        opts = core_downloader._ytdlp_options(
            logging.getLogger("test.cancel"), cancel, updates.append
        )
        hook = opts["progress_hooks"][0]
        hook({"status": "downloading", "downloaded_bytes": 50, "total_bytes": 100})
        self.assertEqual(updates[-1]["percent"], 50.0)
        cancel.set()
        with self.assertRaises(core_downloader.DownloadCancelled):
            hook({"status": "downloading"})

    def test_terminate_active_processes_kills_tracked_child(self):
        proc = subprocess.Popen(
            [sys.executable, "-c", "import time; time.sleep(30)"],
            start_new_session=(sys.platform != "win32"),
        )
        with core_downloader._PROCESS_LOCK:
            core_downloader._ACTIVE_PROCESSES.add(proc)
        try:
            self.assertGreaterEqual(core_downloader.terminate_active_processes(), 1)
            proc.wait(timeout=5)
            self.assertIsNotNone(proc.returncode)
        finally:
            with core_downloader._PROCESS_LOCK:
                core_downloader._ACTIVE_PROCESSES.discard(proc)


class OptionsAndCliTests(unittest.TestCase):
    def test_download_options_is_single_source_of_truth(self):
        from amdl import server
        self.assertIs(server.DownloadRequest, DownloadOptions)
        with tempfile.TemporaryDirectory() as td:
            cookies = Path(td) / "cookies.txt"
            cookies.write_text("# Netscape HTTP Cookie File\n")
            opts = DownloadOptions(urls=["https://music.apple.com/us/album/x"], cookies_path=str(cookies))
            self.assertEqual(opts.max_concurrent_downloads, 2)
            self.assertEqual(opts.ffmpeg_path, "ffmpeg")
            with patch.object(core_downloader, "_download_urls_async", return_value=0) as mocked:
                result = asyncio.run(core_downloader.run_download(opts))
                self.assertEqual(result, 0)
                kwargs = mocked.call_args.kwargs
                self.assertEqual(kwargs["urls"], opts.urls)
                self.assertEqual(kwargs["max_concurrent_downloads"], 2)

    def test_install_cli_enhancements_is_idempotent(self):
        self.assertTrue(core_downloader.install_cli_enhancements())
        self.assertTrue(core_downloader.install_cli_enhancements())
