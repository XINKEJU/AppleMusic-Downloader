from __future__ import annotations

import os
import tempfile
import unittest
from pathlib import Path

from amdl import task_manager


class TaskPathResolutionTests(unittest.TestCase):
    def test_relative_output_path_never_anchors_to_read_only_root(self) -> None:
        """Reproduce the packaged .app cwd='/' scenario."""
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "Application Support"
            home = Path(tmp) / "home"
            data_dir.mkdir()
            home.mkdir()

            original_cwd = os.getcwd()
            try:
                os.chdir("/")
                out = task_manager._resolve_task_path(
                    "output_path", "./Apple Music", data_dir, home=home
                )
                temp = task_manager._resolve_task_path(
                    "temp_path", "./temp", data_dir, home=home
                )
            finally:
                os.chdir(original_cwd)

            self.assertEqual(out, (home / "Music" / "Apple Music").resolve())
            self.assertEqual(temp, (data_dir / "temp").resolve())
            self.assertNotEqual(out, Path("/Apple Music"))
            self.assertNotEqual(temp, Path("/temp"))

    def test_absolute_paths_are_preserved(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "My Music"
            resolved = task_manager._resolve_task_path(
                "output_path", str(target), Path(tmp) / "data"
            )
            self.assertEqual(resolved, target)

    def test_existing_relative_path_uses_cwd(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            original_cwd = os.getcwd()
            try:
                os.chdir(tmp)
                (Path(tmp) / "Existing Music").mkdir()
                resolved = task_manager._resolve_task_path(
                    "output_path", "Existing Music", Path(tmp) / "data"
                )
            finally:
                os.chdir(original_cwd)
            self.assertEqual(resolved, (Path(tmp) / "Existing Music").resolve())


if __name__ == "__main__":
    unittest.main()
