import test from "node:test";
import assert from "node:assert/strict";
import { canPlayTrack, catalogIdFor, isLocalTrack, pushRecentTrack, readRecentTracks, RECENT_MAX, uniquePlayable, type PlayerTrack } from "./playerUtils.ts";

const localTrack: PlayerTrack = {
  id: "a1b2c3d4e5f60718293a4b5c",
  catalog_id: null,
  title: "晴天",
  artist: "周杰伦",
  album: "叶惠美",
  duration_ms: 269000,
  artwork_url: "/api/local/artwork/a1b2c3d4e5f60718293a4b5c",
  preview_url: null,
  url: null,
  has_lyrics: false,
  audio_url: "/api/local/audio/a1b2c3d4e5f60718293a4b5c",
  path: "/Users/test/Music/周杰伦/叶惠美/03 晴天.m4a",
  format: "m4a",
  size_bytes: 9_000_000,
};

const catalogTrack: PlayerTrack = {
  id: "535824738",
  catalog_id: "535824738",
  title: "晴天",
  artist: "周杰伦",
  album: "叶惠美",
  duration_ms: 269000,
  artwork_url: "https://is1-ssl.mzstatic.com/image/thumb/1",
  preview_url: "https://audio-ssl.itunes.apple.com/preview.m4a",
  url: "https://music.apple.com/cn/song/535824738",
  has_lyrics: true,
};

test("local tracks are recognized and playable without catalog id or preview", () => {
  assert.equal(isLocalTrack(localTrack), true);
  assert.equal(canPlayTrack(localTrack), true);
  assert.equal(isLocalTrack(catalogTrack), false);
  assert.equal(canPlayTrack(catalogTrack), true);
  assert.equal(catalogIdFor(localTrack), null, "24-hex local id must not be read as a catalog id");
  assert.equal(catalogIdFor(catalogTrack), "535824738");
});

test("uniquePlayable keeps local and catalog tracks and drops duplicates", () => {
  const list = uniquePlayable([localTrack, catalogTrack, localTrack, null as unknown as PlayerTrack]);
  assert.equal(list.length, 2);
  assert.equal(list[0].id, localTrack.id);
  assert.equal(list[1].id, catalogTrack.id);
});

test("tracks without local audio, catalog id or preview are not playable", () => {
  const unplayable: PlayerTrack = {
    ...localTrack,
    audio_url: undefined,
  };
  assert.equal(canPlayTrack(unplayable), false);
});

test("recent tracks are deduplicated, most-recent-first and capped", () => {
  const store = new Map<string, string>();
  (globalThis as unknown as { localStorage: Storage }).localStorage = {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => { store.set(k, v); },
    removeItem: (k: string) => { store.delete(k); },
    clear: () => store.clear(),
    key: (i: number) => [...store.keys()][i] ?? null,
    get length() { return store.size; },
  } as Storage;

  for (let i = 0; i < RECENT_MAX + 3; i++) {
    pushRecentTrack({ ...catalogTrack, id: String(100 + i), title: `Song ${i}` });
  }
  pushRecentTrack(catalogTrack);
  const recent = readRecentTracks();
  assert.equal(recent.length, RECENT_MAX);
  assert.equal(recent[0].id, catalogTrack.id);
  assert.equal(new Set(recent.map((x) => x.id)).size, RECENT_MAX);
  assert.equal(recent.some((x) => x.id === "100"), false, "oldest entry was evicted");
  delete (globalThis as unknown as { localStorage?: Storage }).localStorage;
});
