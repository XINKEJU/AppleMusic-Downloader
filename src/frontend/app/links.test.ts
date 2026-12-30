import test from "node:test";
import assert from "node:assert/strict";
import {
  extractAppleMusicLinks,
  isValidAppleMusicHost,
  linksToM3u8,
  linksToText,
  mergeLinkText,
  splitLinkLines,
} from "./links.ts";

const SONG = "https://music.apple.com/cn/song/a/1234567890";

test("host whitelist rejects lookalikes and accepts subdomains", () => {
  assert.equal(isValidAppleMusicHost("music.apple.com"), true);
  assert.equal(isValidAppleMusicHost("MUSIC.APPLE.COM."), true);
  assert.equal(isValidAppleMusicHost("listen.music.apple.com"), true);
  assert.equal(isValidAppleMusicHost("notmusic.apple.com"), false);
  assert.equal(isValidAppleMusicHost("music.apple.com.evil.example"), false);
});

test("extracts links from TXT, CSV, M3U8 and prose while trimming CJK punctuation", () => {
  const input = [
    "#EXTM3U",
    "#EXTINF:210,Artist - Title",
    SONG,
    `"https://music.apple.com/us/album/b/222,Album,Artist"`,
    `听听这首 ${SONG}。`,
    `${SONG}，然后听下一首`,
    `(${SONG})`,
    `music.apple.com/cn/song/c/333`,
    `https://notmusic.apple.com/cn/song/evil/444`,
    `https://music.apple.com.evil.example/cn/song/evil/555`,
    "",
  ].join("\n");
  assert.deepEqual(extractAppleMusicLinks(input), [
    SONG,
    "https://music.apple.com/us/album/b/222",
    "https://music.apple.com/cn/song/c/333",
  ]);
});

test("normalizes scheme and host case, de-duplicates preserving order", () => {
  assert.deepEqual(
    extractAppleMusicLinks(
      "HTTP://MUSIC.APPLE.COM/cn/song/a/1\nhttps://music.apple.com/cn/song/a/1\n",
    ),
    ["https://music.apple.com/cn/song/a/1"],
  );
});

test("merge, split and serialize keep order and avoid duplicates", () => {
  assert.deepEqual(splitLinkLines(`  ${SONG}\n\n  https://music.apple.com/cn/song/b/2  `), [
    SONG,
    "https://music.apple.com/cn/song/b/2",
  ]);
  const merged = mergeLinkText(SONG, [SONG, "https://music.apple.com/cn/song/b/2"]);
  assert.equal(merged.added, 1);
  assert.equal(merged.total, 2);
  assert.equal(merged.text, `${SONG}\nhttps://music.apple.com/cn/song/b/2`);
  assert.equal(linksToM3u8([SONG]), `#EXTM3U\n#PLAYLIST:Apple Music Downloader\n${SONG}\n`);
  assert.equal(linksToText([SONG]), `${SONG}\n`);
});
