"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import {
  apiUrl,
  fetchLyrics,
  preparePlayback,
  type LibrarySong,
  type LyricsResponse,
} from "./service";
import { useI18n } from "./i18n";
import { useToast } from "./components/Toast";

/**
 * Global player.
 *
 * The <audio> element lives here (outside the page components) so playback
 * keeps running when the user switches pages, refreshes the library or
 * starts downloads. Full tracks are prepared on demand through the server's
 * decrypted playback cache (`/api/playback/prepare` -> `/api/playback/audio`),
 * falling back to the 30-second preview when preparation fails. Track, queue,
 * position, volume and lyrics-panel state are persisted to localStorage so an
 * app/webview reload restores the session.
 */

export type PlayerTrack = LibrarySong;
export type PlaybackSource = "full" | "preview";

const STORAGE_KEY = "amdl_player_v1";
const MAX_PREVIEW_SECONDS = 30;
const LYRICS_CACHE_KEY = "amdl_lyrics_v1";
const LYRICS_CACHE_TTL_MS = 7 * 24 * 3600 * 1000;
const LYRICS_CACHE_MAX = 80;

interface PlayerContextValue {
  track: PlayerTrack | null;
  queue: PlayerTrack[];
  isPlaying: boolean;
  /** True while the full track is being downloaded/decrypted for playback. */
  preparing: boolean;
  /** Which audio source is loaded; null while nothing is loaded (yet). */
  source: PlaybackSource | null;
  currentTime: number;
  duration: number;
  volume: number;
  lyricsOpen: boolean;
  hasLyrics: boolean;
  lyrics: LyricsResponse | null;
  lyricsLoading: boolean;
  lyricsError: string | null;
  /** Play `track`, or toggle pause when it is already the current track. */
  playTrack: (track: PlayerTrack, queue?: PlayerTrack[]) => void;
  toggle: () => void;
  seek: (seconds: number) => void;
  next: () => void;
  prev: () => void;
  close: () => void;
  setVolume: (volume: number) => void;
  setLyricsOpen: (open: boolean) => void;
}

const PlayerContext = createContext<PlayerContextValue | null>(null);

export function usePlayer(): PlayerContextValue {
  const ctx = useContext(PlayerContext);
  if (!ctx) throw new Error("usePlayer must be used inside <PlayerProvider>");
  return ctx;
}

/** Catalog song id usable for full-track preparation and lyrics lookup. */
function catalogIdFor(track: PlayerTrack | null | undefined): string | null {
  if (!track) return null;
  const catalogId = track.catalog_id?.trim();
  if (catalogId && /^\d{1,32}$/.test(catalogId)) return catalogId;
  const id = track.id?.trim() ?? "";
  return /^\d{1,32}$/.test(id) ? id : null;
}

/**
 * Whether a track can be played at all: either its catalog id (full track via
 * the playback cache) or a 30-second preview URL is available.
 */
export function canPlayTrack(value: PlayerTrack | null | undefined): value is PlayerTrack {
  if (!value || typeof value.id !== "string") return false;
  return !!catalogIdFor(value) || !!value.preview_url;
}

interface PersistedPlayer {
  track?: PlayerTrack | null;
  queue?: PlayerTrack[];
  position?: number;
  volume?: number;
  lyricsOpen?: boolean;
}

function readPersisted(): PersistedPlayer {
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

function uniquePlayable(list: PlayerTrack[]): PlayerTrack[] {
  const seen = new Set<string>();
  const out: PlayerTrack[] = [];
  for (const item of list) {
    if (!canPlayTrack(item) || seen.has(item.id)) continue;
    seen.add(item.id);
    out.push(item);
  }
  return out;
}

function fmtTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "0:00";
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m}:${String(s).padStart(2, "0")}`;
}

// ── artwork tints (Apple Music style colour pairs derived from the track) ──

const TRACK_TINTS: Array<[string, string]> = [
  ["#fa233b", "#ff6482"],
  ["#0a84ff", "#64d2ff"],
  ["#ff7a1a", "#ffb340"],
  ["#7c5cff", "#bf9bff"],
  ["#14b8a6", "#5eead4"],
  ["#db2777", "#f472b6"],
  ["#f59e0b", "#fbbf24"],
];

function hashString(value: string): number {
  let hash = 0;
  for (let i = 0; i < value.length; i++) {
    hash = (hash * 31 + value.charCodeAt(i)) >>> 0;
  }
  return hash;
}

function trackTints(track: PlayerTrack): [string, string] {
  const key = `${track.id}|${track.title}|${track.artist}`;
  return TRACK_TINTS[hashString(key) % TRACK_TINTS.length];
}

function TrackArtwork({
  track,
  className,
  iconSize = 18,
}: {
  track: PlayerTrack;
  className?: string;
  iconSize?: number;
}) {
  const [failed, setFailed] = useState(false);
  const [a, b] = trackTints(track);
  const showImg = !!track.artwork_url && !failed;
  return (
    <div
      className={className}
      style={{ background: showImg ? undefined : `linear-gradient(145deg, ${b}, ${a})` }}
    >
      {showImg ? (
        // eslint-disable-next-line @next/next/no-img-element
        <img
          src={track.artwork_url as string}
          alt=""
          className="h-full w-full object-cover"
          onError={() => setFailed(true)}
        />
      ) : (
        <span className="art-fallback">
          <svg width={iconSize} height={iconSize} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
            <path d="M9 18V5l12-2v13" />
            <circle cx="6" cy="18" r="3" />
            <circle cx="18" cy="16" r="3" />
          </svg>
        </span>
      )}
    </div>
  );
}

// ── persistent lyrics cache (localStorage, LRU-capped) ────────────────────

interface PersistedLyricsEntry {
  ts: number;
  data: LyricsResponse;
}

function readLyricsStore(): Record<string, PersistedLyricsEntry> {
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

function readCachedLyrics(id: string): LyricsResponse | null {
  const entry = readLyricsStore()[id];
  if (!entry || typeof entry.ts !== "number" || !entry.data) return null;
  if (Date.now() - entry.ts > LYRICS_CACHE_TTL_MS) return null;
  return entry.data;
}

function writeCachedLyrics(id: string, data: LyricsResponse) {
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
function lrcToPlain(synced: string): string {
  return synced
    .split(/\r?\n/)
    .map((line) => line.replace(/^(\[[^\]]+\])+/g, "").trim())
    .join("\n")
    .trim();
}

interface SyncedLine {
  /** Start time in seconds. */
  time: number;
  text: string;
}

/** Parse `[mm:ss.xx]text` LRC lines into timed entries (order preserved). */
function parseLrc(synced: string): SyncedLine[] {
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

export function PlayerProvider({ children }: { children: ReactNode }) {
  const { t } = useI18n();
  const toast = useToast();

  const audioRef = useRef<HTMLAudioElement | null>(null);
  const loadedUrlRef = useRef<string>("");
  const pendingSeekRef = useRef<number>(0);
  const lastPersistRef = useRef<number>(0);
  const restoredRef = useRef(false);
  const lyricsCacheRef = useRef<Map<string, LyricsResponse>>(new Map());
  const lyricsBodyRef = useRef<HTMLDivElement | null>(null);
  const lyricLineRefs = useRef<Map<number, HTMLElement>>(new Map());
  const userScrollAtRef = useRef(0);

  const [track, setTrack] = useState<PlayerTrack | null>(null);
  const [queue, setQueue] = useState<PlayerTrack[]>([]);
  const [isPlaying, setIsPlaying] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [source, setSource] = useState<PlaybackSource | null>(null);
  const [currentTime, setCurrentTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [volume, setVolumeState] = useState(0.9);
  const [lyricsOpen, setLyricsOpenState] = useState(false);
  const [lyrics, setLyrics] = useState<LyricsResponse | null>(null);
  const [lyricsLoading, setLyricsLoading] = useState(false);
  const [lyricsError, setLyricsError] = useState<string | null>(null);

  const trackRef = useRef<PlayerTrack | null>(null);
  const queueRef = useRef<PlayerTrack[]>([]);
  const timeRef = useRef(0);
  const durationRef = useRef(0);
  const volumeRef = useRef(0.9);
  const lyricsOpenRef = useRef(false);
  const preparingRef = useRef(false);
  const sourceRef = useRef<PlaybackSource | null>(null);
  const prepareAbortRef = useRef<AbortController | null>(null);
  const playSeqRef = useRef(0);

  const persist = useCallback(() => {
    try {
      const payload: PersistedPlayer = {
        track: trackRef.current,
        queue: queueRef.current,
        position: timeRef.current,
        volume: volumeRef.current,
        lyricsOpen: lyricsOpenRef.current,
      };
      localStorage.setItem(STORAGE_KEY, JSON.stringify(payload));
    } catch {
      /* storage unavailable — playback still works in memory */
    }
  }, []);

  /** Point the single audio element at `url` (or clear it on null). */
  const loadUrlIntoAudio = useCallback((url: string | null, autoplay: boolean) => {
    const audio = audioRef.current;
    if (!audio) return;
    if (!url) {
      audio.pause();
      audio.removeAttribute("src");
      audio.load();
      loadedUrlRef.current = "";
      return;
    }
    if (loadedUrlRef.current !== url) {
      loadedUrlRef.current = url;
      audio.src = url;
      audio.load();
    }
    if (autoplay) {
      const promise = audio.play();
      if (promise && typeof promise.catch === "function") {
        promise.catch(() => setIsPlaying(false));
      }
    }
  }, []);

  /**
   * Start audio for `next`: prefer the full decrypted track from the playback
   * cache; while it is being prepared show the "preparing" state; fall back to
   * the 30-second preview when preparation fails (or no catalog id exists).
   */
  const beginPlayback = useCallback(
    (next: PlayerTrack, autoplay: boolean, startAt = 0, opts?: { silent?: boolean }) => {
      const seq = ++playSeqRef.current;
      prepareAbortRef.current?.abort();
      prepareAbortRef.current = null;

      const startPreview = (reason?: string) => {
        if (seq !== playSeqRef.current) return;
        preparingRef.current = false;
        setPreparing(false);
        const preview = next.preview_url ?? null;
        if (preview) {
          sourceRef.current = "preview";
          setSource("preview");
          pendingSeekRef.current = Math.min(startAt, MAX_PREVIEW_SECONDS);
          loadUrlIntoAudio(preview, autoplay);
          if (reason && !opts?.silent) {
            toast.info(t("player.fallback_preview"));
          }
        } else {
          sourceRef.current = null;
          setSource(null);
          loadUrlIntoAudio(null, false);
          if (!opts?.silent) {
            toast.error(t("player.prepare_failed", { detail: reason ?? "" }));
          }
        }
      };

      const fullId = catalogIdFor(next);
      if (!fullId) {
        startPreview();
        return;
      }

      const ctrl = new AbortController();
      prepareAbortRef.current = ctrl;
      preparingRef.current = true;
      setPreparing(true);
      sourceRef.current = null;
      setSource(null);
      // Stop any previous track immediately rather than letting it play on
      // while the new full track is being prepared.
      loadUrlIntoAudio(null, false);
      setCurrentTime(0);
      timeRef.current = 0;

      preparePlayback(fullId, ctrl.signal)
        .then((res) => {
          if (seq !== playSeqRef.current) return;
          prepareAbortRef.current = null;
          preparingRef.current = false;
          setPreparing(false);
          sourceRef.current = "full";
          setSource("full");
          pendingSeekRef.current = startAt > 0 ? startAt : 0;
          loadUrlIntoAudio(apiUrl(res.url), autoplay);
        })
        .catch((err) => {
          if (seq !== playSeqRef.current) return;
          if (err instanceof DOMException && err.name === "AbortError") return;
          startPreview(err instanceof Error ? err.message : String(err));
        });
    },
    [loadUrlIntoAudio, t, toast],
  );

  const startTrack = useCallback(
    (next: PlayerTrack, autoplay: boolean, startAt = 0, opts?: { silent?: boolean }) => {
      trackRef.current = next;
      setTrack(next);
      pendingSeekRef.current = startAt;
      timeRef.current = 0;
      setCurrentTime(0);
      durationRef.current = 0;
      setDuration(0);
      setLyricsError(null);
      setLyricsLoading(false);
      beginPlayback(next, autoplay, startAt, opts);
      persist();
    },
    [beginPlayback, persist],
  );

  const playTrack = useCallback(
    (next: PlayerTrack, list?: PlayerTrack[]) => {
      if (!canPlayTrack(next)) {
        toast.info(t("library.preview_unavailable"));
        return;
      }
      const current = trackRef.current;
      if (current && current.id === next.id) {
        // Same track: keep the new queue context (e.g. switched search result
        // list) and toggle play/pause.
        if (list && list.length > 0) {
          const q = uniquePlayable(list);
          if (q.length > 0) {
            queueRef.current = q;
            setQueue(q);
          }
        }
        if (preparingRef.current) {
          persist();
          return;
        }
        const audio = audioRef.current;
        if (!audio) return;
        if (audio.paused) {
          if (!loadedUrlRef.current) {
            beginPlayback(next, true);
          } else {
            const promise = audio.play();
            if (promise && typeof promise.catch === "function") {
              promise.catch(() => setIsPlaying(false));
            }
          }
        } else {
          audio.pause();
        }
        persist();
        return;
      }
      const base = uniquePlayable(list && list.length > 0 ? list : [next]);
      const q = base.some((x) => x.id === next.id) ? base : [next, ...base];
      queueRef.current = q;
      setQueue(q);
      startTrack(next, true);
    },
    [beginPlayback, persist, startTrack, t, toast],
  );

  const toggle = useCallback(() => {
    const audio = audioRef.current;
    const current = trackRef.current;
    if (!audio || !current) return;
    if (preparingRef.current) return;
    if (audio.paused) {
      if (!loadedUrlRef.current) {
        beginPlayback(current, true);
        return;
      }
      const promise = audio.play();
      if (promise && typeof promise.catch === "function") {
        promise.catch(() => setIsPlaying(false));
      }
    } else {
      audio.pause();
    }
  }, [beginPlayback]);

  const stepTrack = useCallback(
    (direction: 1 | -1) => {
      const current = trackRef.current;
      const list = queueRef.current.filter(canPlayTrack);
      if (!current || list.length === 0) return;
      const index = list.findIndex((x) => x.id === current.id);
      const next = list[(index + direction + list.length) % list.length];
      if (!next) return;
      if (next.id === current.id) {
        beginPlayback(next, true);
      } else {
        startTrack(next, true);
      }
    },
    [beginPlayback, startTrack],
  );

  const next = useCallback(() => stepTrack(1), [stepTrack]);
  const prev = useCallback(() => stepTrack(-1), [stepTrack]);

  const seek = useCallback((seconds: number) => {
    const audio = audioRef.current;
    if (!audio || !loadedUrlRef.current) return;
    const max =
      durationRef.current > 0
        ? durationRef.current
        : sourceRef.current === "preview"
          ? MAX_PREVIEW_SECONDS
          : 0;
    if (max <= 0) return;
    const value = Math.max(0, Math.min(seconds, max));
    try {
      audio.currentTime = value;
    } catch {
      /* metadata may not be ready yet */
    }
    timeRef.current = value;
    setCurrentTime(value);
  }, []);

  const close = useCallback(() => {
    playSeqRef.current += 1;
    prepareAbortRef.current?.abort();
    prepareAbortRef.current = null;
    preparingRef.current = false;
    setPreparing(false);
    sourceRef.current = null;
    setSource(null);
    const audio = audioRef.current;
    if (audio) {
      audio.pause();
      audio.removeAttribute("src");
      audio.load();
    }
    loadedUrlRef.current = "";
    trackRef.current = null;
    queueRef.current = [];
    timeRef.current = 0;
    durationRef.current = 0;
    pendingSeekRef.current = 0;
    setTrack(null);
    setQueue([]);
    setCurrentTime(0);
    setDuration(0);
    setIsPlaying(false);
    setLyricsOpenState(false);
    lyricsOpenRef.current = false;
    setLyrics(null);
    setLyricsError(null);
    setLyricsLoading(false);
    try {
      localStorage.removeItem(STORAGE_KEY);
    } catch {
      /* ignore */
    }
  }, []);

  const setLyricsOpen = useCallback(
    (open: boolean) => {
      lyricsOpenRef.current = open;
      setLyricsOpenState(open);
      persist();
    },
    [persist],
  );

  const setVolume = useCallback(
    (value: number) => {
      const clamped = Math.max(0, Math.min(1, value));
      volumeRef.current = clamped;
      setVolumeState(clamped);
      persist();
    },
    [persist],
  );

  // ── restore persisted session (paused, at the saved position) ──
  useEffect(() => {
    if (restoredRef.current) return;
    restoredRef.current = true;
    const saved = readPersisted();
    if (typeof saved.volume === "number" && saved.volume >= 0 && saved.volume <= 1) {
      volumeRef.current = saved.volume;
      setVolumeState(saved.volume);
    }
    const savedTrack = canPlayTrack(saved.track) ? saved.track : null;
    const savedQueue = Array.isArray(saved.queue)
      ? uniquePlayable(saved.queue.filter((item): item is PlayerTrack => !!item))
      : [];
    if (saved.lyricsOpen) {
      lyricsOpenRef.current = true;
      setLyricsOpenState(true);
    }
    if (!savedTrack) return;
    const q = savedQueue.some((x) => x.id === savedTrack.id)
      ? savedQueue
      : [savedTrack, ...savedQueue];
    const position =
      typeof saved.position === "number" && Number.isFinite(saved.position)
        ? Math.max(0, saved.position)
        : 0;
    queueRef.current = q;
    trackRef.current = savedTrack;
    timeRef.current = position;
    pendingSeekRef.current = position;
    setQueue(q);
    setTrack(savedTrack);
    setCurrentTime(position);
    beginPlayback(savedTrack, false, position, { silent: true });
  }, [beginPlayback]);

  // Mirror state into refs + persistence when the structural state changes.
  useEffect(() => {
    trackRef.current = track;
    queueRef.current = queue;
    persist();
  }, [track, queue, persist]);

  useEffect(() => {
    const audio = audioRef.current;
    if (audio) audio.volume = volume;
  }, [volume]);

  useEffect(() => {
    const onHide = () => persist();
    window.addEventListener("pagehide", onHide);
    window.addEventListener("beforeunload", onHide);
    return () => {
      window.removeEventListener("pagehide", onHide);
      window.removeEventListener("beforeunload", onHide);
    };
  }, [persist]);

  // ── lyrics: prefetched as soon as a track becomes current ──
  const lyricsCatalogId = catalogIdFor(track);
  useEffect(() => {
    setLyricsError(null);
    if (!lyricsCatalogId) {
      // Nothing to look up (e.g. restored session for an unmatched song):
      // close the panel instead of showing a misleading "no lyrics" state.
      setLyrics(null);
      setLyricsLoading(false);
      if (lyricsOpenRef.current) {
        lyricsOpenRef.current = false;
        setLyricsOpenState(false);
        persist();
      }
      return;
    }
    const mem = lyricsCacheRef.current.get(lyricsCatalogId);
    if (mem) {
      setLyrics(mem);
      setLyricsLoading(false);
      return;
    }
    const local = readCachedLyrics(lyricsCatalogId);
    if (local) {
      lyricsCacheRef.current.set(lyricsCatalogId, local);
      setLyrics(local);
      setLyricsLoading(false);
      return;
    }
    let cancelled = false;
    setLyrics(null);
    setLyricsLoading(true);
    fetchLyrics(lyricsCatalogId)
      .then((res) => {
        if (cancelled) return;
        lyricsCacheRef.current.set(lyricsCatalogId, res);
        writeCachedLyrics(lyricsCatalogId, res);
        setLyrics(res);
      })
      .catch((err) => {
        if (cancelled) return;
        setLyricsError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled) setLyricsLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [lyricsCatalogId, persist]);

  // Warm up the next queue item's lyrics after the current one settles, so
  // opening the drawer on the following track is instant as well.
  useEffect(() => {
    if (!track) return;
    const list = queue.filter(canPlayTrack);
    if (list.length <= 1) return;
    const index = list.findIndex((item) => item.id === track.id);
    if (index < 0) return;
    const upcoming = list[(index + 1) % list.length];
    const nextId = catalogIdFor(upcoming);
    if (!nextId || nextId === lyricsCatalogId || lyricsCacheRef.current.has(nextId)) return;
    const local = readCachedLyrics(nextId);
    if (local) {
      lyricsCacheRef.current.set(nextId, local);
      return;
    }
    let cancelled = false;
    const timer = setTimeout(() => {
      fetchLyrics(nextId)
        .then((res) => {
          if (cancelled) return;
          lyricsCacheRef.current.set(nextId, res);
          writeCachedLyrics(nextId, res);
        })
        .catch(() => {
          /* warm-up is best effort */
        });
    }, 1200);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [track, queue, lyricsCatalogId]);

  const syncedLines = useMemo<SyncedLine[]>(
    () => (lyrics?.synced ? parseLrc(lyrics.synced) : []),
    [lyrics],
  );

  const lyricsText = useMemo(() => {
    if (!lyrics) return "";
    if (lyrics.plain && lyrics.plain.trim()) return lyrics.plain.trim();
    if (lyrics.synced && lyrics.synced.trim()) return lrcToPlain(lyrics.synced);
    return "";
  }, [lyrics]);

  const hasLyricsContent = syncedLines.length > 0 || !!lyricsText;

  // Index of the line currently being sung (-1 before the first timestamp).
  const activeLine = useMemo(() => {
    if (syncedLines.length === 0) return -1;
    let idx = -1;
    for (let i = 0; i < syncedLines.length; i++) {
      if (syncedLines[i].time <= currentTime + 0.15) idx = i;
      else break;
    }
    return idx;
  }, [syncedLines, currentTime]);

  // Keep the active line centred in the drawer; pause auto-scroll briefly
  // while the user is manually browsing the lyrics.
  useEffect(() => {
    if (!lyricsOpen || syncedLines.length === 0 || activeLine < 0) return;
    const container = lyricsBodyRef.current;
    const line = lyricLineRefs.current.get(activeLine);
    if (!container || !line) return;
    if (Date.now() - userScrollAtRef.current < 2500) return;
    const target = line.offsetTop - container.clientHeight / 2 + line.clientHeight / 2;
    container.scrollTo({ top: Math.max(0, target), behavior: "smooth" });
  }, [activeLine, lyricsOpen, syncedLines, lyrics]);

  const value = useMemo<PlayerContextValue>(
    () => ({
      track,
      queue,
      isPlaying,
      preparing,
      source,
      currentTime,
      duration,
      volume,
      lyricsOpen,
      hasLyrics: !!lyricsCatalogId,
      lyrics,
      lyricsLoading,
      lyricsError,
      playTrack,
      toggle,
      seek,
      next,
      prev,
      close,
      setVolume,
      setLyricsOpen,
    }),
    [
      track,
      queue,
      isPlaying,
      preparing,
      source,
      currentTime,
      duration,
      volume,
      lyricsOpen,
      lyricsCatalogId,
      lyrics,
      lyricsLoading,
      lyricsError,
      playTrack,
      toggle,
      seek,
      next,
      prev,
      close,
      setVolume,
      setLyricsOpen,
    ],
  );

  return (
    <PlayerContext.Provider value={value}>
      {children}
      <audio
        ref={audioRef}
        preload="metadata"
        style={{ display: "none" }}
        onTimeUpdate={(e) => {
          const audio = e.currentTarget;
          const time = audio.currentTime || 0;
          timeRef.current = time;
          setCurrentTime(time);
          const now = Date.now();
          if (now - lastPersistRef.current > 2000) {
            lastPersistRef.current = now;
            persist();
          }
        }}
        onLoadedMetadata={(e) => {
          const audio = e.currentTarget;
          const total = Number.isFinite(audio.duration) ? audio.duration : 0;
          durationRef.current = total;
          setDuration(total);
          if (pendingSeekRef.current > 0 && total > 0) {
            const target = Math.min(pendingSeekRef.current, Math.max(0, total - 0.25));
            try {
              audio.currentTime = target;
            } catch {
              /* ignore */
            }
            timeRef.current = target;
            setCurrentTime(target);
            pendingSeekRef.current = 0;
          }
        }}
        onPlay={() => setIsPlaying(true)}
        onPause={() => {
          setIsPlaying(false);
          persist();
        }}
        onEnded={() => {
          const current = trackRef.current;
          const list = queueRef.current.filter(canPlayTrack);
          if (!current || list.length <= 1) {
            setIsPlaying(false);
            return;
          }
          const index = list.findIndex((x) => x.id === current.id);
          const upcoming = list[(index + 1) % list.length];
          if (upcoming && upcoming.id !== current.id) {
            startTrack(upcoming, true);
          } else {
            setIsPlaying(false);
          }
        }}
        onError={() => {
          if (!loadedUrlRef.current) return;
          setIsPlaying(false);
          toast.error(t("library.preview_unavailable"));
        }}
      />
      {lyricsOpen && track && (
        <aside className="lyrics-drawer" aria-label={t("lyrics.title")}>
          <div
            className="lyrics-glow"
            aria-hidden="true"
            style={{
              background: `radial-gradient(130% 55% at 50% 0%, ${trackTints(track)[0]} 0%, transparent 65%)`,
            }}
          />
          <div className="lyrics-header">
            <div className="flex min-w-0 items-center gap-2">
              <span className="eyebrow">{t("lyrics.title")}</span>
            </div>
            <button
              className="icon-btn shrink-0"
              onClick={() => setLyricsOpen(false)}
              title={t("lyrics.close")}
              aria-label={t("lyrics.close")}
            >
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                <line x1="18" y1="6" x2="6" y2="18" />
                <line x1="6" y1="6" x2="18" y2="18" />
              </svg>
            </button>
          </div>
          <div
            className="lyrics-body thin-scroll"
            ref={lyricsBodyRef}
            onWheel={() => {
              userScrollAtRef.current = Date.now();
            }}
            onTouchMove={() => {
              userScrollAtRef.current = Date.now();
            }}
          >
            <div className="lyrics-hero">
              <TrackArtwork key={track.id} track={track} className="lyrics-hero-art" iconSize={26} />
              <div className="min-w-0">
                <div className="lyrics-hero-title" title={track.title}>{track.title}</div>
                <div className="lyrics-hero-artist" title={`${track.artist}${track.album ? ` — ${track.album}` : ""}`}>
                  {track.artist}
                  {track.album ? ` · ${track.album}` : ""}
                </div>
              </div>
            </div>
            {lyricsLoading && (
              <div className="lyrics-state">
                {t("lyrics.loading")}
              </div>
            )}
            {!lyricsLoading && lyricsError && (
              <div className="lyrics-state is-error">
                {t("lyrics.failed", { detail: lyricsError })}
              </div>
            )}
            {!lyricsLoading && !lyricsError && !hasLyricsContent && (
              <div className="lyrics-state">
                {t("lyrics.empty")}
              </div>
            )}
            {!lyricsLoading && !lyricsError && syncedLines.length > 0 && (
              <div>
                {syncedLines.map((line, index) => (
                  <p
                    key={`${index}-${line.time}`}
                    ref={(el) => {
                      if (el) lyricLineRefs.current.set(index, el);
                      else lyricLineRefs.current.delete(index);
                    }}
                    className={`lyrics-line is-sync${index === activeLine ? " is-active" : ""}`}
                    data-time={line.time}
                  >
                    {line.text}
                  </p>
                ))}
              </div>
            )}
            {!lyricsLoading && !lyricsError && syncedLines.length === 0 && lyricsText && (
              <div>
                {lyricsText.split("\n").map((line, index) =>
                  line.trim() ? (
                    <p key={index} className="lyrics-line">
                      {line}
                    </p>
                  ) : (
                    <div key={index} className="lyrics-gap" />
                  ),
                )}
              </div>
            )}
          </div>
        </aside>
      )}
    </PlayerContext.Provider>
  );
}

/** Bottom playback dock, rendered once per window below sidebar and content. */
export function PlayerBar() {
  const { t } = useI18n();
  const player = usePlayer();
  const track = player.track;
  if (!track) return null;

  const total =
    player.duration > 0
      ? player.duration
      : player.source === "preview"
        ? MAX_PREVIEW_SECONDS
        : 0;
  const playableCount = player.queue.filter(canPlayTrack).length;
  const canStep = playableCount > 1;
  const [tintA, tintB] = trackTints(track);
  const progressPct =
    total > 0 ? Math.max(0, Math.min(100, (Math.min(player.currentTime, total) / total) * 100)) : 0;
  const progressStyle = { "--range-pct": `${progressPct}%` } as React.CSSProperties;
  const volumeStyle = { "--range-pct": `${Math.round(player.volume * 100)}%` } as React.CSSProperties;

  return (
    <div className="player-dock">
      <div
        className="player-dock-bg"
        aria-hidden="true"
        style={{
          background: `linear-gradient(100deg, ${tintA}40 0%, transparent 44%, ${tintB}33 100%)`,
        }}
      />
      <div className="player-track">
        <TrackArtwork key={track.id} track={track} className="player-art" iconSize={20} />
        <div className="min-w-0">
          <div className="player-title" title={track.title}>{track.title}</div>
          <div className="player-sub" title={track.artist}>
            {player.preparing ? t("player.preparing") : track.artist}
          </div>
        </div>
      </div>

      <div className="player-center">
        <div className="player-controls">
          <button
            className="icon-btn shrink-0"
            onClick={player.prev}
            disabled={!canStep}
            title={t("player.prev")}
            aria-label={t("player.prev")}
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor">
              <polygon points="19 5 9 12 19 19 19 5" />
              <rect x="5" y="5" width="2.4" height="14" rx="1" />
            </svg>
          </button>
          <button
            className="player-play-btn shrink-0"
            onClick={player.toggle}
            disabled={player.preparing}
            title={
              player.preparing
                ? t("player.preparing")
                : player.isPlaying
                  ? t("library.pause")
                  : t("library.play")
            }
            aria-label={player.isPlaying ? t("library.pause") : t("library.play")}
          >
            {player.preparing ? (
              <span className="spinner" aria-hidden="true" />
            ) : player.isPlaying ? (
              <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor">
                <rect x="6" y="4" width="4" height="16" rx="1" />
                <rect x="14" y="4" width="4" height="16" rx="1" />
              </svg>
            ) : (
              <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor" style={{ marginLeft: 2 }}>
                <polygon points="6 4 20 12 6 20 6 4" />
              </svg>
            )}
          </button>
          <button
            className="icon-btn shrink-0"
            onClick={player.next}
            disabled={!canStep}
            title={t("player.next")}
            aria-label={t("player.next")}
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor">
              <polygon points="5 5 15 12 5 19 5 5" />
              <rect x="16.6" y="5" width="2.4" height="14" rx="1" />
            </svg>
          </button>
        </div>
        <div className="player-progress">
          <span className="player-time">{fmtTime(player.currentTime)}</span>
          <input
            type="range"
            className="progress-range player-dock-range"
            style={progressStyle}
            min={0}
            max={total > 0 ? total : 1}
            step={0.1}
            value={Math.min(player.currentTime, total)}
            onChange={(e) => player.seek(Number(e.target.value))}
            disabled={player.preparing || total <= 0}
            aria-label="seek"
          />
          <span className="player-time is-total">{player.preparing ? "--:--" : fmtTime(total)}</span>
        </div>
      </div>

      <div className="player-right">
        {player.source === "preview" && (
          <span className="badge badge-muted player-badge shrink-0">
            {t("player.preview_badge")}
          </span>
        )}
        {player.source === "full" && (
          <span className="badge badge-muted player-badge shrink-0">
            {t("player.full_badge")}
          </span>
        )}
        <span className="icon-btn player-volume-icon" aria-hidden="true" style={{ pointerEvents: "none" }}>
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
            <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" fill="currentColor" stroke="none" />
            <path d="M15.5 8.5a5 5 0 010 7" />
            <path d="M18.5 5.5a9 9 0 010 13" />
          </svg>
        </span>
        <input
          type="range"
          className="progress-range player-volume"
          style={volumeStyle}
          min={0}
          max={1}
          step={0.01}
          value={player.volume}
          onChange={(e) => player.setVolume(Number(e.target.value))}
          aria-label={t("player.volume")}
          title={t("player.volume")}
        />
        <button
          className={`icon-btn shrink-0 ${player.lyricsOpen ? "is-active" : ""}`}
          onClick={() => player.setLyricsOpen(!player.lyricsOpen)}
          disabled={!player.hasLyrics}
          title={player.hasLyrics ? t("player.lyrics") : t("lyrics.empty")}
          aria-label={t("player.lyrics")}
        >
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
            <path d="M4 6h16" />
            <path d="M4 11h12" />
            <path d="M4 16h9" />
          </svg>
        </button>
        <button
          className="icon-btn shrink-0"
          onClick={player.close}
          title={t("library.close_player")}
          aria-label={t("library.close_player")}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round">
            <line x1="18" y1="6" x2="6" y2="18" />
            <line x1="6" y1="6" x2="18" y2="18" />
          </svg>
        </button>
      </div>
    </div>
  );
}
