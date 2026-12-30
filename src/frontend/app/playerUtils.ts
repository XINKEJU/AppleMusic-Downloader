/**
 * Pure player helpers: formatting, LRC parsing, storage and colour derivation.
 * Kept free of React/Tauri dependencies so they are directly unit-testable.
 */

import type { LyricsResponse } from "./service";

export type PlayerTrack = import("./service").LibrarySong & {
  /** Set for downloaded/imported files served directly from disk. */
  audio_url?: string;
  path?: string;
  format?: string;
  size_bytes?: number;
};

export const STORAGE_KEY = "amdl_player_v1";
export const RECENT_KEY = "amdl_recent_v1";
export const RECENT_MAX = 8;
export const MAX_PREVIEW_SECONDS = 30;
export const LYRICS_CACHE_KEY = "amdl_lyrics_v1";
export const LYRICS_CACHE_TTL_MS = 7 * 24 * 3600 * 1000;
export const LYRICS_CACHE_MAX = 80;

const TRACK_TINTS: Array<[string, string]> = [
  ["#fa233b", "#ff6482"],
  ["#0a84ff", "#64d2ff"],
  ["#ff7a1a", "#ffb340"],
  ["#7c5cff", "#bf9bff"],
  ["#14b8a6", "#5eead4"],
  ["#db2777", "#f472b6"],
  ["#f59e0b", "#fbbf24"],
];

export interface PersistedPlayer {
  track?: PlayerTrack | null;
  queue?: PlayerTrack[];
  position?: number;
  volume?: number;
  lyricsOpen?: boolean;
}

export interface PersistedLyricsEntry {
  ts: number;
  data: LyricsResponse;
}

export interface SyncedLine {
  /** Start time in seconds. */
  time: number;
  text: string;
}

export function catalogIdFor(track: PlayerTrack | null | undefined): string | null {
  if (!track) return null;
  const catalogId = track.catalog_id?.trim();
  if (catalogId && /^\d{1,32}$/.test(catalogId)) return catalogId;
  const id = track.id?.trim() ?? "";
  return /^\d{1,32}$/.test(id) ? id : null;
}

/** True when the track is a local audio file that needs no online preparation. */
export function isLocalTrack(value: PlayerTrack | null | undefined): boolean {
  return typeof value?.audio_url === "string" && value.audio_url.startsWith("/api/local/audio/");
}

/** Whether a track can be played: a local file, a catalog id, or a preview URL. */
export function canPlayTrack(value: PlayerTrack | null | undefined): value is PlayerTrack {
  if (!value || typeof value.id !== "string") return false;
  return isLocalTrack(value) || !!catalogIdFor(value) || !!value.preview_url;
}

export function readPersisted(): PersistedPlayer {
  if (typeof window === "undefined") return {};
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const data = JSON.parse(raw) as PersistedPlayer;
    return data && typeof data === "object" ? data : {};
  } catch {
    return {};
  }
}

/** Recently played tracks for the sidebar's Apple Music-style quick list. */
export function readRecentTracks(): PlayerTrack[] {
  if (typeof localStorage === "undefined") return [];
  try {
    const raw = localStorage.getItem(RECENT_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter(canPlayTrack).slice(0, RECENT_MAX) : [];
  } catch {
    return [];
  }
}

export function pushRecentTrack(track: PlayerTrack): PlayerTrack[] {
  if (!canPlayTrack(track)) return readRecentTracks();
  const next = [track, ...readRecentTracks().filter((x) => x.id !== track.id)].slice(0, RECENT_MAX);
  if (typeof localStorage !== "undefined") {
    try {
      localStorage.setItem(RECENT_KEY, JSON.stringify(next));
    } catch {
      /* storage unavailable — keep in-memory list */
    }
  }
  return next;
}

export function uniquePlayable(list: PlayerTrack[]): PlayerTrack[] {
  const seen = new Set<string>();
  const out: PlayerTrack[] = [];
  for (const item of list) {
    if (!canPlayTrack(item) || seen.has(item.id)) continue;
    seen.add(item.id);
    out.push(item);
  }
  return out;
}

export function fmtTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "0:00";
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m}:${String(s).padStart(2, "0")}`;
}

export function hashString(value: string): number {
  let hash = 0;
  for (let i = 0; i < value.length; i++) {
    hash = (hash * 31 + value.charCodeAt(i)) >>> 0;
  }
  return hash;
}

export function trackTints(track: PlayerTrack): [string, string] {
  const key = `${track.id}|${track.title}|${track.artist}`;
  return TRACK_TINTS[hashString(key) % TRACK_TINTS.length];
}

export function readLyricsStore(): Record<string, PersistedLyricsEntry> {
  if (typeof window === "undefined") return {};
  try {
    const raw = localStorage.getItem(LYRICS_CACHE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as Record<string, PersistedLyricsEntry>;
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch {
    return {};
  }
}

export function readCachedLyrics(id: string): LyricsResponse | null {
  const entry = readLyricsStore()[id];
  if (!entry || typeof entry.ts !== "number" || !entry.data) return null;
  if (Date.now() - entry.ts > LYRICS_CACHE_TTL_MS) return null;
  return entry.data;
}

export function writeCachedLyrics(id: string, data: LyricsResponse): void {
  // Only positive results are cached: "no lyrics" is often transient.
  if (!data.has_lyrics) return;
  if (typeof window === "undefined") return;
  try {
    const store = readLyricsStore();
    store[id] = { ts: Date.now(), data };
    const kept = Object.entries(store)
      .sort((a, b) => b[1].ts - a[1].ts)
      .slice(0, LYRICS_CACHE_MAX);
    localStorage.setItem(LYRICS_CACHE_KEY, JSON.stringify(Object.fromEntries(kept)));
  } catch {
    /* quota exceeded — memory cache still works for this session */
  }
}

/** Strip LRC timestamps when only synced lyrics are available. */
export function lrcToPlain(synced: string): string {
  return synced
    .split(/\r?\n/)
    .map((line) => line.replace(/^(\[[^\]]+\])+/g, "").trim())
    .join("\n")
    .trim();
}

/** Parse `[mm:ss.xx]text` LRC lines into timed entries (order preserved). */
export function parseLrc(synced: string): SyncedLine[] {
  const out: SyncedLine[] = [];
  for (const raw of synced.split(/\r?\n/)) {
    const match = raw.match(/^\[(\d+):(\d{1,2})(?:[.:](\d{1,3}))?\](.*)$/);
    if (!match) continue;
    const text = match[4].trim();
    if (!text) continue;
    const fractionRaw = match[3] ?? "";
    const fraction = fractionRaw ? Number(fractionRaw) / 10 ** fractionRaw.length : 0;
    out.push({ time: Number(match[1]) * 60 + Number(match[2]) + fraction, text });
  }
  return out;
}
