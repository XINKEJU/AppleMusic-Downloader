import test from "node:test";
import assert from "node:assert/strict";
import { canPlayTrack, catalogIdFor, fmtTime, lrcToPlain, parseLrc, uniquePlayable } from "./playerUtils.ts";
import { artGradient, canDownload, fmtTime as fmtSongTime, isSortKey } from "./libraryUtils.ts";
import type { LibrarySong } from "./service.ts";

const song = (id: string, extra: Partial<LibrarySong> = {}): LibrarySong => ({
  id,
  catalog_id: "1234567890",
  title: "Song " + id,
  artist: "Artist",
  album: "Album",
  duration_ms: 180000,
  artwork_url: null,
  preview_url: "https://audio-ssl.itunes.apple.com/preview.m4a",
  url: "https://music.apple.com/cn/song/a/1234567890",
  has_lyrics: true,
  ...extra,
});

test("player parsing: catalog id, playability, dedupe, time formatting", () => {
  assert.equal(catalogIdFor(song("a")), "1234567890");
  assert.equal(catalogIdFor(song("a", { catalog_id: "not-numeric" })), null);
  assert.equal(canPlayTrack(song("a", { catalog_id: null, preview_url: null })), false);
  assert.equal(canPlayTrack(null), false);
  assert.equal(uniquePlayable([song("a"), song("a"), song("b")]).length, 2);
  assert.equal(fmtTime(125.7), "2:05");
  assert.equal(fmtTime(-1), "0:00");
});

test("LRC parsing and plain-text conversion", () => {
  const lrc = "[00:01.25]First line\n[00:03]Second line\nnot a line";
  assert.deepEqual(parseLrc(lrc), [
    { time: 1.25, text: "First line" },
    { time: 3, text: "Second line" },
  ]);
  assert.equal(lrcToPlain(lrc), "First line\nSecond line\nnot a line");
});

test("library helpers: sort keys, downloadability, gradients, duration", () => {
  assert.equal(isSortKey("title"), true);
  assert.equal(isSortKey("evil"), false);
  assert.equal(canDownload(song("a")), true);
  assert.equal(canDownload(song("a", { catalog_id: null })), false);
  assert.equal(canDownload(song("a", { url: null })), false);
  assert.equal(fmtSongTime(95), "1:35");
  assert.ok(artGradient(song("a")).startsWith("linear-gradient("));
  assert.equal(artGradient(song("a")), artGradient(song("a")));
});
