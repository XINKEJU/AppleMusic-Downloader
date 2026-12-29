# -*- mode: python ; coding: utf-8 -*-
"""Hand-maintained PyInstaller spec for AppleMusic Downloader.

Invoked by ``scripts/build.sh``; platform behaviour is driven by env vars so
the same spec serves macOS (onedir .app), Windows and Linux (onefile):

  AMDL_PLATFORM            macos | windows | linux
  AMDL_BINARY_FLAG         "<src><sep><dest>" for N_m3u8DL-RE (optional)
  AMDL_CODESIGN_IDENTITY   macOS codesign identity (default "-")
  AMDL_ICON                icon file for Windows / Linux (optional)

Size policy: only ship what the desktop app actually imports. The yt-dlp
extractor package (~970 modules) and the Pillow plugins other than JPEG/PNG
are excluded; see the comment blocks below before adding new exclusions.
"""

import importlib.util
import os
import re
import sys
from pathlib import Path

from PyInstaller.utils.hooks import collect_dynamic_libs, collect_submodules

ROOT = Path(SPECPATH).resolve()
PLATFORM = os.environ.get("AMDL_PLATFORM") or (
    "windows" if sys.platform == "win32" else "macos" if sys.platform == "darwin" else "linux"
)
ONEFILE = PLATFORM in ("windows", "linux")
WINDOWED = PLATFORM in ("macos", "windows")


def _app_version() -> str:
    init_py = ROOT / "src" / "amdl" / "__init__.py"
    match = re.search(r'__version__\s*=\s*"([^"]+)"', init_py.read_text(encoding="utf-8"))
    return match.group(1) if match else "0.0.0"


# ── datas / binaries ──────────────────────────────────────────────
datas = [
    (str(ROOT / "src" / "frontend" / "out"), "frontend_out"),
    (str(ROOT / "icon.ico"), "."),
    (str(ROOT / "icon.png"), "."),
    (str(ROOT / "icon.icns"), "."),
]

# gamdl ships its decrypt/mux engine as the native ``gamdl._ammuxer`` extension.
binaries = collect_dynamic_libs("gamdl")

binary_flag = os.environ.get("AMDL_BINARY_FLAG", "").strip()
if binary_flag:
    sep = ";" if PLATFORM == "windows" else ":"
    src, dest = binary_flag.split(sep, 1)
    binaries.append((str(ROOT / src), dest))

# ── hidden imports ────────────────────────────────────────────────
hiddenimports = [
    "amdl.dependency_manager",
    "gamdl._ammuxer",
    "gamdl.api.apple_music",
    "gamdl.downloader.song",
    # yt-dlp is only used through HlsFD / HttpFD with a pre-resolved stream
    # URL (YoutubeDL is created with auto_init=False). These modules are
    # reached through yt_dlp.compat.compat_utils.passthrough_module, which
    # is dynamic and therefore invisible to static analysis.
    "yt_dlp.extractor.extractors",
    "yt_dlp.extractor.common",
    "yt_dlp.extractor.openload",
    "yt_dlp.extractor.adobepass",
    "yt_dlp.downloader.hls",
    "yt_dlp.downloader.http",
]

# gamdl is pure Python; include its submodules but not the CLI package.
hiddenimports += [m for m in collect_submodules("gamdl") if not m.startswith("gamdl.cli")]

# ── excludes ──────────────────────────────────────────────────────
excludes = [
    # Desktop bundle has no CLI entry points: drop the Click / prompt_toolkit
    # stack that gamdl.cli (and amdl.cli) would otherwise pull in.
    "amdl.cli",
    "gamdl.cli",
    "inquirerpy",
    "prompt_toolkit",
    "wcwidth",
    # Stdlib / packaging tools not used at runtime.
    "sqlite3",
    "unittest",
    "pydoc",
    "doctest",
    "lib2to3",
    "ensurepip",
    "idlelib",
    "tkinter",
    "turtle",
]

# yt-dlp ships ~970 extractor modules. Only the lazy placeholder module and
# the helpers imported by YoutubeDL at import time are required.
_ytdlp_spec = importlib.util.find_spec("yt_dlp")
if _ytdlp_spec and _ytdlp_spec.submodule_search_locations:
    _extractor_dir = Path(next(iter(_ytdlp_spec.submodule_search_locations))) / "extractor"
    # afreecatv is imported at module scope by yt_dlp.downloader.soop,
    # which yt_dlp.downloader.__init__ imports eagerly.
    _KEEP_EXTRACTORS = {
        "__init__", "extractors", "lazy_extractors", "common", "openload", "adobepass", "afreecatv",
    }
    for _entry in sorted(_extractor_dir.iterdir()):
        if _entry.name == "__pycache__":
            continue
        if _entry.is_dir() and (_entry / "__init__.py").is_file():
            if _entry.name not in _KEEP_EXTRACTORS:
                excludes.append(f"yt_dlp.extractor.{_entry.name}")
        elif _entry.suffix == ".py" and _entry.stem not in _KEEP_EXTRACTORS:
            excludes.append(f"yt_dlp.extractor.{_entry.stem}")

# Pillow: covers are only decoded as JPEG / PNG. Excluding the other plugins
# also drops their private codecs (libavif, libwebp, ...).
_PIL_KEEP = {"PIL.JpegImagePlugin", "PIL.PngImagePlugin"}
for _mod in collect_submodules("PIL", filter=lambda name: "ImagePlugin" in name):
    if _mod not in _PIL_KEEP:
        excludes.append(_mod)

a = Analysis(
    [str(ROOT / "src" / "amdl" / "desktop_entry.py")],
    pathex=[],
    binaries=binaries,
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=excludes,
    noarchive=False,
    optimize=0,
)
pyz = PYZ(a.pure)

if ONEFILE:
    exe = EXE(
        pyz,
        a.scripts,
        a.binaries,
        a.datas,
        [],
        name="AppleMusicDownloader",
        debug=False,
        bootloader_ignore_signals=False,
        strip=False,
        upx=False,
        upx_exclude=[],
        runtime_tmpdir=None,
        console=not WINDOWED,
        disable_windowed_traceback=False,
        argv_emulation=False,
        target_arch=None,
        codesign_identity=None,
        entitlements_file=None,
        icon=os.environ.get("AMDL_ICON") or None,
    )
else:
    exe = EXE(
        pyz,
        a.scripts,
        [],
        exclude_binaries=True,
        name="AppleMusicDownloader",
        debug=False,
        bootloader_ignore_signals=False,
        strip=False,
        upx=False,
        console=False,
        disable_windowed_traceback=False,
        argv_emulation=False,
        target_arch=None,
        codesign_identity=os.environ.get("AMDL_CODESIGN_IDENTITY") or "-",
        entitlements_file=None,
    )
    coll = COLLECT(
        exe,
        a.binaries,
        a.datas,
        strip=False,
        upx=False,
        upx_exclude=[],
        name="AppleMusicDownloader",
    )
    if PLATFORM == "macos":
        app = BUNDLE(
            coll,
            name="AppleMusicDownloader.app",
            icon=None,
            bundle_identifier=None,
            version=_app_version(),
        )
