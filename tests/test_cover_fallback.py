from __future__ import annotations

import asyncio
import logging
import unittest
from types import SimpleNamespace

from gamdl.downloader import AppleMusicSongDownloader
from gamdl.interface import AppleMusicBaseInterface, CoverFormat, SyncedLyricsFormat
from gamdl.interface.types import AppleMusicMedia

from amdl import core_downloader


class _BaseStub:
    cover_size = 1200
    format_cover = staticmethod(AppleMusicBaseInterface.format_cover)

    def __init__(self, cover_format: CoverFormat = CoverFormat.JPG) -> None:
        self.cover_format = cover_format
        self.interface = SimpleNamespace(
            song=SimpleNamespace(synced_lyrics_format=SyncedLyricsFormat.LRC)
        )

    def get_final_path(self, tags, extension, playlist_tags):
        return f"/tmp/Apple Music/CoverRegression{extension}"

    def get_temp_path(self, media_id, uuid_, suffix, extension):
        return f"/tmp/Apple Music/{media_id}.{suffix}{extension}"


class CoverFallbackTests(unittest.TestCase):
    def test_none_cover_reproduces_gamdl_attribute_error(self) -> None:
        """Guard: proves the test hits the exact crash path from the bug report."""
        song_dl = AppleMusicSongDownloader(base=_BaseStub())
        media = AppleMusicMedia(
            media_id="1878870267",
            partial=False,
            cover=None,
            media_metadata={"id": "1878870267", "type": "songs"},
        )

        with self.assertRaises(AttributeError) as ctx:
            asyncio.run(song_dl.get_download_item(media))
        self.assertIn("file_extension", str(ctx.exception))

    def test_fallback_cover_without_artwork_allows_download_item(self) -> None:
        song_dl = AppleMusicSongDownloader(base=_BaseStub())
        metadata = {"id": "1878870267", "type": "songs", "attributes": {}}
        base = _BaseStub()

        media = AppleMusicMedia(
            media_id="1878870267",
            partial=False,
            cover=core_downloader._fallback_cover(metadata, base),
            media_metadata=metadata,
        )
        item = asyncio.run(song_dl.get_download_item(media))

        self.assertEqual(media.cover.file_extension, ".jpg")
        self.assertEqual(media.cover.url, "")
        self.assertEqual(item.cover_path, "/tmp/Apple Music/Cover.jpg")

    def test_fallback_cover_uses_artwork_template_when_raw_mode_fails(self) -> None:
        template = "https://is1-ssl.mzstatic.com/image/thumb/foo/{w}x{h}bb.jpg"
        metadata = {
            "id": "1878870267",
            "type": "songs",
            "attributes": {"artwork": {"url": template}},
        }
        base = _BaseStub(cover_format=CoverFormat.RAW)

        cover = core_downloader._fallback_cover(metadata, base)
        self.assertEqual(cover.file_extension, ".jpg")
        self.assertEqual(
            cover.url,
            "https://is1-ssl.mzstatic.com/image/thumb/foo/1200x1200bb.jpg",
        )

        song_dl = AppleMusicSongDownloader(base=_BaseStub())
        media = AppleMusicMedia(
            media_id="1878870267", partial=False, cover=cover, media_metadata=metadata
        )
        item = asyncio.run(song_dl.get_download_item(media))
        self.assertEqual(item.cover_path, "/tmp/Apple Music/Cover.jpg")

    def test_safe_cover_bytes_swallows_empty_url_and_network_errors(self) -> None:
        calls = []

        async def _flaky_get_cover_bytes(url: str):
            calls.append(url)
            if url == "https://bad.example/cover.jpg":
                raise RuntimeError("network unreachable")
            return b"jpeg-bytes"

        base = SimpleNamespace(get_cover_bytes=_flaky_get_cover_bytes)
        core_downloader._install_safe_cover_bytes(base, logging.getLogger("test.cover"))

        self.assertIsNone(asyncio.run(base.get_cover_bytes("")))
        self.assertIsNone(asyncio.run(base.get_cover_bytes(None)))
        self.assertIsNone(asyncio.run(base.get_cover_bytes("https://bad.example/cover.jpg")))
        self.assertEqual(
            asyncio.run(base.get_cover_bytes("https://good.example/cover.jpg")),
            b"jpeg-bytes",
        )
        self.assertEqual(len(calls), 2)


class ResolveCoverTests(unittest.TestCase):
    """End-to-end guard for the reported AttributeError path."""

    def _run_failure_case(self, cover_format: CoverFormat, error: Exception | None, metadata: dict):
        base = _BaseStub(cover_format=cover_format)

        async def _broken_get_cover(_metadata):
            if error is not None:
                raise error
            return None

        base.get_cover = _broken_get_cover
        log = logging.getLogger("test.resolve_cover")

        cover = asyncio.run(core_downloader._resolve_cover(metadata, base, log))
        song_dl = AppleMusicSongDownloader(base=_BaseStub())
        media = AppleMusicMedia(
            media_id=metadata["id"], partial=False, cover=cover, media_metadata=metadata
        )
        return asyncio.run(song_dl.get_download_item(media)), cover

    def test_keyerror_artwork_does_not_crash_parse(self) -> None:
        metadata = {"id": "1878870267", "type": "songs", "attributes": {}}
        item, cover = self._run_failure_case(
            CoverFormat.JPG, KeyError("artwork"), metadata
        )
        self.assertEqual(cover.file_extension, ".jpg")
        self.assertEqual(item.cover_path, "/tmp/Apple Music/Cover.jpg")

    def test_none_cover_from_get_cover_does_not_crash_parse(self) -> None:
        metadata = {"id": "1878870267", "type": "songs", "attributes": {}}
        item, cover = self._run_failure_case(CoverFormat.JPG, None, metadata)
        self.assertEqual(cover.file_extension, ".jpg")
        self.assertEqual(item.cover_path, "/tmp/Apple Music/Cover.jpg")

    def test_raw_mode_cdn_failure_falls_back_to_artwork_template(self) -> None:
        template = "https://is1-ssl.mzstatic.com/image/thumb/foo/{w}x{h}bb.jpg"
        metadata = {
            "id": "1878870267",
            "type": "songs",
            "attributes": {"artwork": {"url": template}},
        }
        item, cover = self._run_failure_case(
            CoverFormat.RAW, RuntimeError("cover CDN unreachable"), metadata
        )
        self.assertEqual(cover.file_extension, ".jpg")
        self.assertEqual(
            cover.url,
            "https://is1-ssl.mzstatic.com/image/thumb/foo/1200x1200bb.jpg",
        )
        self.assertEqual(item.cover_path, "/tmp/Apple Music/Cover.jpg")


if __name__ == "__main__":
    unittest.main()
