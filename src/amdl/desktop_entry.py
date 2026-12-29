"""PyInstaller entry point for the desktop application bundle.

This script is the target for PyInstaller when building
standalone executables for Windows, macOS, and Linux.
"""
import logging
import os
import sys
import traceback


def _alloc_console() -> None:
    """On Windows, allocate a visible console window for real-time log output.

    PyInstaller's --windowed mode sets sys.stdout/stderr to None, which
    causes async libraries (httpx, asyncio) to hang or crash. Allocating
    a console provides valid stdout/stderr streams.
    """
    if sys.platform == "win32":
        try:
            import ctypes
            ctypes.windll.kernel32.AllocConsole()
            sys.stdin = open("CONIN$", "r", encoding="utf-8")
            sys.stdout = open("CONOUT$", "w", encoding="utf-8")
            sys.stderr = open("CONOUT$", "w", encoding="utf-8")
        except Exception:
            pass


def _selfcheck() -> int:
    """Verify that the (possibly trimmed) bundle contains every runtime need.

    Invoked with ``--selfcheck`` or ``AMDL_SELFCHECK=1``. It exercises the
    import graph and the codecs used by the desktop app without opening a
    window, so packaging changes can be validated in CI or locally.
    """
    import io
    import json

    report: dict[str, str] = {}

    def run(name: str, fn) -> None:
        fn()
        report[name] = "ok"

    def _server() -> None:
        from fastapi.testclient import TestClient

        from amdl import __version__
        from amdl.server import app

        resp = TestClient(app).get("/api/health")
        if resp.status_code != 200:
            raise RuntimeError(f"/api/health returned {resp.status_code}: {resp.text}")
        if resp.json().get("version") != __version__:
            raise RuntimeError(f"version mismatch: {resp.json()}")

    def _downloader() -> None:
        from yt_dlp import YoutubeDL
        from yt_dlp.downloader.hls import HlsFD  # noqa: F401
        from yt_dlp.downloader.http import HttpFD  # noqa: F401

        import yt_dlp.extractor as extractor_pkg

        from amdl.core_downloader import _ytdlp_options

        if not callable(getattr(extractor_pkg, "list_extractor_classes", None)):
            raise RuntimeError("yt_dlp.extractor placeholder module missing")
        with YoutubeDL(_ytdlp_options(logging.getLogger("amdl.selfcheck"))) as ydl:
            if ydl.params.get("auto_init") is not False:
                raise RuntimeError("yt-dlp auto_init is not disabled")

    def _gamdl() -> None:
        from gamdl import _ammuxer  # noqa: F401
        from gamdl.api import AppleMusicApi  # noqa: F401
        from gamdl.downloader import AppleMusicDownloader  # noqa: F401
        from gamdl.interface import AppleMusicSongInterface  # noqa: F401

    def _converter() -> None:
        from amdl import converter, task_manager  # noqa: F401

    def _cover_codec() -> None:
        from PIL import Image

        img = Image.new("RGB", (8, 8), (200, 30, 30))
        for fmt in ("JPEG", "PNG"):
            buf = io.BytesIO()
            img.save(buf, format=fmt)
            buf.seek(0)
            with Image.open(buf) as reopened:
                if reopened.format != fmt:
                    raise RuntimeError(f"cover codec {fmt} unavailable")

    checks = (
        ("server", _server),
        ("downloader", _downloader),
        ("gamdl", _gamdl),
        ("converter", _converter),
        ("cover_codec", _cover_codec),
    )
    try:
        for name, fn in checks:
            run(name, fn)
    except Exception as exc:
        report["error"] = f"{type(exc).__name__}: {exc}"
        print(json.dumps({"selfcheck": "failed", "checks": report}, ensure_ascii=False))
        traceback.print_exc()
        return 1
    print(json.dumps({"selfcheck": "ok", "checks": report}, ensure_ascii=False))
    return 0


def main() -> None:
    if "--selfcheck" in sys.argv or os.environ.get("AMDL_SELFCHECK") == "1":
        raise SystemExit(_selfcheck())

    _alloc_console()

    logging.basicConfig(
        level=logging.DEBUG,
        format="%(asctime)s [%(levelname)s] %(name)s: %(message)s",
    )
    logging.getLogger("amdl").info("=== AMDL starting ===")

    def _excepthook(exc_type, exc_value, exc_tb):
        logging.getLogger("amdl").critical(
            "Unhandled exception:\n%s",
            "".join(traceback.format_exception(exc_type, exc_value, exc_tb)),
        )
    sys.excepthook = _excepthook

    try:
        from amdl.server import run_desktop
        run_desktop()
    except Exception:
        logging.getLogger("amdl").critical("Fatal:\n%s", traceback.format_exc())
        raise


if __name__ == "__main__":
    main()
