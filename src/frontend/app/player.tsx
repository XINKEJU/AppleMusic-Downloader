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
import { fetchLyrics, type LibrarySong, type LyricsResponse } from "./service";
import { useI18n } from "./i18n";
import { useToast } from "./components/Toast";

/**
 * Global preview player.
 *
 * The <audio> element lives here (outside the page components) so playback
 * keeps running when the user switches pages, refreshes the library or
 * starts downloads. Track, queue, position, volume and lyrics-panel state are
 * persisted to localStorage so an app/webview reload restores the session.
 */

export type PlayerTrack = LibrarySong;

const STORAGE_KEY = "amdl_player_v1";
const MAX_PREVIEW_SECONDS = 30;

interface PlayerContextValue {
  track: PlayerTrack | null;
  queue: PlayerTrack[];
  isPlaying: boolean;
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

function isPlayable(value: PlayerTrack | null | undefined): value is PlayerTrack {
  return !!value && typeof value.id === "string" && !!value.preview_url;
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
    if (!isPlayable(item) || seen.has(item.id)) continue;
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

/** Song id usable for lyrics lookup; falls back to a numeric track id. */
function lyricsIdFor(track: PlayerTrack | null): string | null {
  if (!track) return null;
  const catalogId = track.catalog_id?.trim();
  if (catalogId) return catalogId;
  const id = track.id?.trim() ?? "";
  return /^\d{1,32}$/.test(id) ? id : null;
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

  const loadIntoAudio = useCallback(
    (next: PlayerTrack | null, autoplay: boolean) => {
      const audio = audioRef.current;
      if (!audio) return;
      if (!isPlayable(next)) {
        audio.pause();
        audio.removeAttribute("src");
        audio.load();
        loadedUrlRef.current = "";
        return;
      }
      const url = next.preview_url as string;
      if (loadedUrlRef.current !== url) {
        loadedUrlRef.current = url;
        audio.src = url;
        audio.load();
      }
      if (autoplay) {
        const promise = audio.play();
        if (promise && typeof promise.catch === "function") {
          promise.catch(() => {
            setIsPlaying(false);
            toast.error(t("library.preview_unavailable"));
          });
        }
      }
    },
    [t, toast],
  );

  const startTrack = useCallback(
    (next: PlayerTrack, autoplay: boolean) => {
      trackRef.current = next;
      setTrack(next);
      pendingSeekRef.current = 0;
      timeRef.current = 0;
      setCurrentTime(0);
      durationRef.current = 0;
      setDuration(0);
      setLyrics(null);
      setLyricsError(null);
      setLyricsLoading(false);
      loadIntoAudio(next, autoplay);
      persist();
    },
    [loadIntoAudio, persist],
  );

  const playTrack = useCallback(
    (next: PlayerTrack, list?: PlayerTrack[]) => {
      if (!isPlayable(next)) {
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
        const audio = audioRef.current;
        if (!audio) return;
        if (audio.paused) {
          if (loadedUrlRef.current !== next.preview_url) {
            loadIntoAudio(next, true);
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
    [loadIntoAudio, persist, startTrack, t, toast],
  );

  const toggle = useCallback(() => {
    const audio = audioRef.current;
    const current = trackRef.current;
    if (!audio || !current) return;
    if (audio.paused) {
      if (loadedUrlRef.current !== current.preview_url) {
        loadIntoAudio(current, true);
      } else {
        const promise = audio.play();
        if (promise && typeof promise.catch === "function") {
          promise.catch(() => setIsPlaying(false));
        }
      }
    } else {
      audio.pause();
    }
  }, [loadIntoAudio]);

  const stepTrack = useCallback(
    (direction: 1 | -1) => {
      const current = trackRef.current;
      const list = queueRef.current.filter(isPlayable);
      if (!current || list.length === 0) return;
      const index = list.findIndex((x) => x.id === current.id);
      const next = list[(index + direction + list.length) % list.length];
      if (!next) return;
      if (next.id === current.id) {
        loadIntoAudio(next, true);
      } else {
        startTrack(next, true);
      }
    },
    [loadIntoAudio, startTrack],
  );

  const next = useCallback(() => stepTrack(1), [stepTrack]);
  const prev = useCallback(() => stepTrack(-1), [stepTrack]);

  const seek = useCallback((seconds: number) => {
    const audio = audioRef.current;
    if (!audio) return;
    const max = durationRef.current > 0 ? durationRef.current : MAX_PREVIEW_SECONDS;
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
    const savedTrack = isPlayable(saved.track) ? saved.track : null;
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
        ? Math.max(0, Math.min(saved.position, MAX_PREVIEW_SECONDS))
        : 0;
    queueRef.current = q;
    trackRef.current = savedTrack;
    timeRef.current = position;
    pendingSeekRef.current = position;
    setQueue(q);
    setTrack(savedTrack);
    setCurrentTime(position);
    loadIntoAudio(savedTrack, false);
  }, [loadIntoAudio]);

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

  // ── lyrics (lazy, cached per catalog id) ──
  const lyricsCatalogId = lyricsIdFor(track);
  useEffect(() => {
    if (!lyricsOpen) return;
    if (!lyricsCatalogId) {
      // Nothing to look up (e.g. restored session for an unmatched song):
      // close the panel instead of showing a misleading "no lyrics" state.
      lyricsOpenRef.current = false;
      setLyricsOpenState(false);
      setLyrics(null);
      setLyricsError(null);
      setLyricsLoading(false);
      persist();
      return;
    }
    const cached = lyricsCacheRef.current.get(lyricsCatalogId);
    if (cached) {
      setLyrics(cached);
      setLyricsError(null);
      setLyricsLoading(false);
      return;
    }
    let cancelled = false;
    setLyrics(null);
    setLyricsError(null);
    setLyricsLoading(true);
    fetchLyrics(lyricsCatalogId)
      .then((res) => {
        if (cancelled) return;
        lyricsCacheRef.current.set(lyricsCatalogId, res);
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
  }, [lyricsOpen, lyricsCatalogId, persist]);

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
          const list = queueRef.current.filter(isPlayable);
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
            className="flex items-center justify-between gap-2 px-5 py-3.5"
            style={{ borderBottom: "1px solid var(--panel-border)" }}
          >
            <div className="flex min-w-0 items-center gap-2">
              <span className="eyebrow">{t("lyrics.title")}</span>
              <span className="truncate text-[11px]" style={{ color: "var(--text-dim)" }}>
                {track.title}
              </span>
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
            <div className="mb-5 flex items-center gap-3">
              <div className="art-thumb" style={{ width: 54, height: 54, borderRadius: 10 }}>
                {track.artwork_url ? (
                  // eslint-disable-next-line @next/next/no-img-element
                  <img src={track.artwork_url} alt="" className="h-full w-full object-cover" />
                ) : (
                  <span className="flex h-full w-full items-center justify-center" style={{ color: "var(--text-muted)" }}>
                    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M9 18V5l12-2v13" />
                      <circle cx="6" cy="18" r="3" />
                      <circle cx="18" cy="16" r="3" />
                    </svg>
                  </span>
                )}
              </div>
              <div className="min-w-0">
                <div className="truncate text-[13px] font-semibold" style={{ color: "var(--text-heading)" }}>
                  {track.title}
                </div>
                <div className="truncate text-[11px]" style={{ color: "var(--text-dim)" }}>
                  {track.artist}
                  {track.album ? ` · ${track.album}` : ""}
                </div>
              </div>
            </div>
            {lyricsLoading && (
              <div className="text-[12px]" style={{ color: "var(--text-muted)" }}>
                {t("lyrics.loading")}
              </div>
            )}
            {!lyricsLoading && lyricsError && (
              <div className="text-[12px]" style={{ color: "var(--accent)" }}>
                {t("lyrics.failed", { detail: lyricsError })}
              </div>
            )}
            {!lyricsLoading && !lyricsError && !hasLyricsContent && (
              <div className="text-[12px]" style={{ color: "var(--text-muted)" }}>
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

/** Bottom playback dock, rendered once per window inside the main column. */
export function PlayerBar() {
  const { t } = useI18n();
  const player = usePlayer();
  const track = player.track;
  if (!track) return null;

  const total = player.duration > 0 ? player.duration : MAX_PREVIEW_SECONDS;
  const playableCount = player.queue.filter(isPlayable).length;
  const canStep = playableCount > 1;

  return (
    <div className="player-dock">
      <div className="art-thumb shrink-0" style={{ width: 36, height: 36 }}>
        {track.artwork_url ? (
          // eslint-disable-next-line @next/next/no-img-element
          <img src={track.artwork_url} alt="" className="h-full w-full object-cover" />
        ) : (
          <span className="flex h-full w-full items-center justify-center" style={{ color: "var(--text-muted)" }}>
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
              <path d="M9 18V5l12-2v13" />
              <circle cx="6" cy="18" r="3" />
              <circle cx="18" cy="16" r="3" />
            </svg>
          </span>
        )}
      </div>
      <div className="min-w-0 flex-1">
        <div className="truncate text-[11.5px] font-medium" style={{ color: "var(--text-body)" }}>
          {track.title}
        </div>
        <div className="truncate text-[10px]" style={{ color: "var(--text-muted)" }}>
          {track.artist}
          {player.isPlaying ? ` · ${t("library.now_playing")}` : ""}
        </div>
      </div>
      <button
        className="icon-btn shrink-0"
        onClick={player.prev}
        disabled={!canStep}
        title={t("player.prev")}
        aria-label={t("player.prev")}
      >
        <svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor">
          <polygon points="19 5 9 12 19 19 19 5" />
          <rect x="5" y="5" width="2.4" height="14" rx="1" />
        </svg>
      </button>
      <button
        className="icon-btn is-active shrink-0"
        onClick={player.toggle}
        title={player.isPlaying ? t("library.pause") : t("library.play")}
        aria-label={player.isPlaying ? t("library.pause") : t("library.play")}
      >
        {player.isPlaying ? (
          <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor">
            <rect x="6" y="4" width="4" height="16" rx="1" />
            <rect x="14" y="4" width="4" height="16" rx="1" />
          </svg>
        ) : (
          <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor">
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
        <svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor">
          <polygon points="5 5 15 12 5 19 5 5" />
          <rect x="16.6" y="5" width="2.4" height="14" rx="1" />
        </svg>
      </button>
      <span className="shrink-0 text-[10px] tabular-nums" style={{ color: "var(--text-muted)" }}>
        {fmtTime(player.currentTime)}
      </span>
      <input
        type="range"
        className="progress-range player-dock-range"
        min={0}
        max={total}
        step={0.1}
        value={Math.min(player.currentTime, total)}
        onChange={(e) => player.seek(Number(e.target.value))}
        aria-label="seek"
      />
      <span className="shrink-0 text-[10px] tabular-nums" style={{ color: "var(--text-muted)" }}>
        {fmtTime(player.duration || MAX_PREVIEW_SECONDS)}
      </span>
      <span className="badge badge-muted hidden shrink-0 sm:inline-flex">
        {t("player.preview_badge")}
      </span>
      <button
        className={`icon-btn shrink-0 ${player.lyricsOpen ? "is-active" : ""}`}
        onClick={() => player.setLyricsOpen(!player.lyricsOpen)}
        disabled={!player.hasLyrics}
        title={player.hasLyrics ? t("player.lyrics") : t("lyrics.empty")}
        aria-label={t("player.lyrics")}
      >
        <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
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
        <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
          <line x1="18" y1="6" x2="6" y2="18" />
          <line x1="6" y1="6" x2="18" y2="18" />
        </svg>
      </button>
    </div>
  );
}
