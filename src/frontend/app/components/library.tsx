"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useI18n } from "../i18n";
import { useToast } from "./Toast";
import { canPlayTrack, usePlayer } from "../player";
import {
  ACCOUNT_CHANGED_EVENT,
  DEFAULT_FORM,
  apiUrl,
  classifyLoginError,
  clearCatalogHistory,
  exportLibrary,
  fetchAccount,
  fetchCatalogHistory,
  fetchLibrary,
  isTauri,
  loginWithAppleId,
  logoutAppleId,
  searchCatalog,
  storefrontName,
  tauriInvoke,
  useSubmitTask,
  type AccountStatus,
  type CatalogHistoryItem,
  type FormState,
  type LibrarySong,
} from "../service";

type SortKey = "default" | "title" | "artist" | "album" | "duration";
type SortDir = "asc" | "desc";
type Mode = "library" | "catalog";

const PAGE_SIZE = 100;
/** Songs requested per catalog search page (server fetches 25-item Apple chunks). */
const CATALOG_PAGE_SIZE = 50;
const VIEW_KEY = "amdl_library_view_v1";
const LIB_CACHE_KEY = "amdl_library_cache_v1";
const SORT_KEYS: SortKey[] = ["default", "title", "artist", "album", "duration"];

interface SavedView {
  mode?: Mode;
  search?: string;
  catalogQuery?: string;
  sortBy?: SortKey;
  sortDir?: SortDir;
  selected?: string[];
  catalogSelected?: string[];
}

function readView(): SavedView {
  if (typeof window === "undefined") return {};
  try {
    const raw = localStorage.getItem(VIEW_KEY);
    if (!raw) return {};
    const data = JSON.parse(raw) as SavedView;
    return data && typeof data === "object" ? data : {};
  } catch {
    return {};
  }
}

interface LibraryCache {
  songs: LibrarySong[];
  storefront: string;
}

/** Last successfully loaded library, shown instantly on next visit. */
function readLibraryCache(): LibraryCache | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = localStorage.getItem(LIB_CACHE_KEY);
    if (!raw) return null;
    const data = JSON.parse(raw) as Partial<LibraryCache>;
    if (!Array.isArray(data.songs)) return null;
    return { songs: data.songs, storefront: typeof data.storefront === "string" ? data.storefront : "" };
  } catch {
    return null;
  }
}

function writeLibraryCache(cache: LibraryCache) {
  try {
    localStorage.setItem(LIB_CACHE_KEY, JSON.stringify(cache));
  } catch {
    /* quota exceeded — in-memory list still works */
  }
}

function isSortKey(value: unknown): value is SortKey {
  return typeof value === "string" && (SORT_KEYS as string[]).includes(value);
}

function fmtTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "0:00";
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m}:${String(s).padStart(2, "0")}`;
}

function canDownload(song: LibrarySong): boolean {
  return !!(song.catalog_id && song.url);
}

function SongArtwork({ song, size = 34 }: { song: LibrarySong; size?: number }) {
  return (
    <div className="art-thumb" style={{ width: size, height: size }}>
      {song.artwork_url ? (
        // eslint-disable-next-line @next/next/no-img-element
        <img
          src={song.artwork_url}
          alt=""
          loading="lazy"
          className="h-full w-full object-cover"
          onError={(e) => {
            e.currentTarget.style.display = "none";
          }}
        />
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
  );
}

function RowSkeleton({ rows = 6 }: { rows?: number }) {
  return (
    <section className="panel">
      {Array.from({ length: rows }).map((_, i) => (
        <div
          key={i}
          className="flex items-center gap-3 px-3 py-3"
          style={{ borderTop: i ? "1px solid var(--panel-border)" : undefined }}
        >
          <div className="h-3.5 w-3.5 rounded" style={{ background: "var(--control-bg)" }} />
          <div className="h-[34px] w-[34px] rounded-[7px]" style={{ background: "var(--control-bg)" }} />
          <div className="flex-1 space-y-1.5">
            <div className="h-2.5 w-1/2 rounded" style={{ background: "var(--control-bg)" }} />
            <div className="h-2 w-1/3 rounded" style={{ background: "var(--control-bg)" }} />
          </div>
        </div>
      ))}
    </section>
  );
}

export default function Library({ onNavigate }: { onNavigate?: (id: string) => void }) {
  const { t, locale } = useI18n();
  const toast = useToast();
  const submitTask = useSubmitTask();
  const player = usePlayer();

  // ── account ──
  const [account, setAccount] = useState<AccountStatus | null>(null);
  const [loggingIn, setLoggingIn] = useState(false);
  const [loggingOut, setLoggingOut] = useState(false);

  // ── library (hydrated from the last cached snapshot when available) ──
  const initialLibRef = useRef<LibraryCache | null | undefined>(undefined);
  if (initialLibRef.current === undefined) initialLibRef.current = readLibraryCache();
  const initialLib = initialLibRef.current;
  const [songs, setSongs] = useState<LibrarySong[]>(initialLib?.songs ?? []);
  const [storefront, setStorefront] = useState(initialLib?.storefront ?? "");
  const [libLoading, setLibLoading] = useState(false);
  const [libError, setLibError] = useState<string | null>(null);

  // ── persisted view state ──
  const savedRef = useRef<SavedView | null>(null);
  if (savedRef.current === null) savedRef.current = readView();
  const saved = savedRef.current;
  const savedCatalogQuery = typeof saved.catalogQuery === "string" ? saved.catalogQuery : "";

  // ── catalog search (pages cached in the server's SQLite store) ──
  const [catalogSongs, setCatalogSongs] = useState<LibrarySong[]>([]);
  const [catalogLoading, setCatalogLoading] = useState(false);
  const [catalogLoadingMore, setCatalogLoadingMore] = useState(false);
  const [catalogHasMore, setCatalogHasMore] = useState(false);
  const [catalogNextOffset, setCatalogNextOffset] = useState(0);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const [catalogNonce, setCatalogNonce] = useState(0);
  const [catalogHistory, setCatalogHistory] = useState<CatalogHistoryItem[]>([]);

  const [mode, setMode] = useState<Mode>(saved.mode === "catalog" ? "catalog" : "library");
  const [search, setSearch] = useState(typeof saved.search === "string" ? saved.search : "");
  const [catalogQuery, setCatalogQuery] = useState(savedCatalogQuery);
  const [sortBy, setSortBy] = useState<SortKey>(isSortKey(saved.sortBy) ? saved.sortBy : "default");
  const [sortDir, setSortDir] = useState<SortDir>(saved.sortDir === "desc" ? "desc" : "asc");
  const [selected, setSelected] = useState<Set<string>>(
    () => new Set(Array.isArray(saved.selected) ? saved.selected : []),
  );
  const [catalogSelected, setCatalogSelected] = useState<Set<string>>(
    () => new Set(Array.isArray(saved.catalogSelected) ? saved.catalogSelected : []),
  );
  const [visibleCount, setVisibleCount] = useState(PAGE_SIZE);
  const [exporting, setExporting] = useState<"csv" | "m3u8" | null>(null);
  const [downloading, setDownloading] = useState(false);

  // Persist view state (search, sort, selection, mode) across navigation/reload.
  useEffect(() => {
    try {
      const payload: SavedView = {
        mode,
        search,
        catalogQuery,
        sortBy,
        sortDir,
        selected: [...selected],
        catalogSelected: [...catalogSelected],
      };
      localStorage.setItem(VIEW_KEY, JSON.stringify(payload));
    } catch {
      /* ignore */
    }
  }, [mode, search, catalogQuery, sortBy, sortDir, selected, catalogSelected]);

  const loadLibrary = useCallback(async (refresh: boolean) => {
    setLibLoading(true);
    setLibError(null);
    try {
      const data = await fetchLibrary(refresh);
      setSongs(data.songs);
      setStorefront(data.storefront);
      writeLibraryCache({ songs: data.songs, storefront: data.storefront });
    } catch (err) {
      setSongs([]);
      setLibError(err instanceof Error ? err.message : String(err));
    } finally {
      setLibLoading(false);
    }
  }, []);

  const refreshAccount = useCallback(async () => {
    const status = await fetchAccount();
    setAccount(status);
    if (status.logged_in) {
      await loadLibrary(false);
    } else {
      setSongs([]);
      setStorefront("");
      setSelected(new Set());
      try {
        localStorage.removeItem(LIB_CACHE_KEY);
      } catch {
        /* ignore */
      }
    }
  }, [loadLibrary]);

  useEffect(() => {
    refreshAccount();
    const onChange = () => {
      refreshAccount();
    };
    window.addEventListener(ACCOUNT_CHANGED_EVENT, onChange);
    return () => window.removeEventListener(ACCOUNT_CHANGED_EVENT, onChange);
  }, [refreshAccount]);

  // Persisted account snapshots render instantly; poll briefly until the
  // background revalidation returns a definitive (non-cached) answer so an
  // expired session still lands on the sign-in panel.
  const accountRetryRef = useRef(0);
  useEffect(() => {
    if (account && !account.cached) {
      accountRetryRef.current = 0;
      return;
    }
    if (!account?.logged_in || !account.cached || accountRetryRef.current >= 4) return;
    const timer = window.setTimeout(() => {
      accountRetryRef.current += 1;
      refreshAccount();
    }, 2500);
    return () => window.clearTimeout(timer);
  }, [account, refreshAccount]);

  // Recent catalog searches live in SQLite; refresh whenever the tab opens or
  // a new first page is recorded.
  const loadCatalogHistory = useCallback(async () => {
    try {
      const data = await fetchCatalogHistory(8);
      setCatalogHistory(data.items);
    } catch {
      /* history is a convenience; search itself still works */
    }
  }, []);

  useEffect(() => {
    if (mode === "catalog") loadCatalogHistory();
  }, [mode, loadCatalogHistory]);

  // Keep the live query reachable from async "load more" callbacks.
  const catalogQueryRef = useRef(catalogQuery);
  useEffect(() => {
    catalogQueryRef.current = catalogQuery;
  }, [catalogQuery]);

  // Catalog search: debounced, cancels stale responses. The server persists
  // pages in SQLite, so repeated queries and reloads are answered locally.
  useEffect(() => {
    if (mode !== "catalog") return;
    const term = catalogQuery.trim();
    if (!term) {
      setCatalogSongs([]);
      setCatalogError(null);
      setCatalogLoading(false);
      setCatalogHasMore(false);
      setCatalogNextOffset(0);
      return;
    }
    let cancelled = false;
    setCatalogLoading(true);
    setCatalogError(null);
    setCatalogHasMore(false);
    setCatalogNextOffset(0);
    const timer = setTimeout(() => {
      searchCatalog(term, CATALOG_PAGE_SIZE, 0)
        .then((data) => {
          if (cancelled) return;
          setCatalogSongs(data.songs);
          setCatalogHasMore(data.has_more);
          setCatalogNextOffset(data.next_offset);
          loadCatalogHistory();
        })
        .catch((err) => {
          if (cancelled) return;
          setCatalogSongs([]);
          setCatalogHasMore(false);
          setCatalogError(err instanceof Error ? err.message : String(err));
        })
        .finally(() => {
          if (!cancelled) setCatalogLoading(false);
        });
    }, 350);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [mode, catalogQuery, catalogNonce, loadCatalogHistory]);

  const loadMoreCatalog = useCallback(async () => {
    const term = catalogQueryRef.current.trim();
    if (!term || catalogLoading || catalogLoadingMore || !catalogHasMore) return;
    setCatalogLoadingMore(true);
    try {
      const data = await searchCatalog(term, CATALOG_PAGE_SIZE, catalogNextOffset);
      if (catalogQueryRef.current.trim() !== term) return;
      setCatalogSongs((prev) => {
        const seen = new Set(prev.map((s) => s.id));
        return [...prev, ...data.songs.filter((s) => !seen.has(s.id))];
      });
      setCatalogHasMore(data.has_more);
      setCatalogNextOffset(data.next_offset);
    } catch (err) {
      if (catalogQueryRef.current.trim() !== term) return;
      const detail = err instanceof Error ? err.message : String(err);
      toast.error(t("library.catalog_error", { detail }));
    } finally {
      setCatalogLoadingMore(false);
    }
  }, [
    catalogLoading,
    catalogLoadingMore,
    catalogHasMore,
    catalogNextOffset,
    t,
    toast,
  ]);

  const handleClearCatalogHistory = useCallback(async () => {
    try {
      await clearCatalogHistory();
      setCatalogHistory([]);
    } catch {
      /* ignore — history remains visible if clearing failed */
    }
  }, []);

  // Prune selection when the underlying list changes (after it has loaded).
  useEffect(() => {
    if (songs.length === 0) return;
    setSelected((prev) => {
      if (prev.size === 0) return prev;
      const ids = new Set(songs.map((s) => s.id));
      const next = new Set<string>();
      prev.forEach((id) => {
        if (ids.has(id)) next.add(id);
      });
      return next.size === prev.size ? prev : next;
    });
  }, [songs]);

  useEffect(() => {
    if (catalogSongs.length === 0) return;
    setCatalogSelected((prev) => {
      if (prev.size === 0) return prev;
      const ids = new Set(catalogSongs.map((s) => s.id));
      const next = new Set<string>();
      prev.forEach((id) => {
        if (ids.has(id)) next.add(id);
      });
      return next.size === prev.size ? prev : next;
    });
  }, [catalogSongs]);

  useEffect(() => {
    setVisibleCount(PAGE_SIZE);
  }, [search, catalogQuery, sortBy, sortDir, mode]);

  const handleLogin = useCallback(async () => {
    if (!isTauri()) {
      toast.info(t("account.login.browser_only"));
      return;
    }
    setLoggingIn(true);
    try {
      await loginWithAppleId();
    } catch (err) {
      const { key, detail } = classifyLoginError(err);
      toast.error(t(key, detail ? { detail } : undefined));
    } finally {
      setLoggingIn(false);
    }
  }, [t, toast]);

  const handleLogout = useCallback(async () => {
    setLoggingOut(true);
    try {
      await logoutAppleId();
      setAccount({ logged_in: false, reason: "not_configured" });
      setSongs([]);
      setStorefront("");
      setSelected(new Set());
      try {
        localStorage.removeItem(LIB_CACHE_KEY);
      } catch {
        /* ignore */
      }
      toast.success(t("account.logout_done"));
    } finally {
      setLoggingOut(false);
    }
  }, [t, toast]);

  // ── derived lists ──
  const sourceList = mode === "library" ? songs : catalogSongs;

  const filtered = useMemo(() => {
    let list = sourceList;
    if (mode === "library") {
      const q = search.trim().toLowerCase();
      if (q) {
        list = list.filter(
          (s) =>
            s.title.toLowerCase().includes(q) ||
            s.artist.toLowerCase().includes(q) ||
            s.album.toLowerCase().includes(q),
        );
      }
    }
    if (sortBy !== "default") {
      const collator = new Intl.Collator(locale === "zh" ? "zh-CN" : "en", { sensitivity: "base" });
      const dir = sortDir === "desc" ? -1 : 1;
      list = [...list].sort((a, b) => {
        const cmp =
          sortBy === "duration"
            ? a.duration_ms - b.duration_ms
            : collator.compare(a[sortBy] || "", b[sortBy] || "");
        return cmp * dir;
      });
    }
    return list;
  }, [sourceList, mode, search, sortBy, sortDir, locale]);

  // Catalog pages are already paged by the server (up to 200 rows); library
  // mode keeps its own local page size for very large collections.
  const visible = useMemo(
    () => (mode === "catalog" ? filtered : filtered.slice(0, visibleCount)),
    [mode, filtered, visibleCount],
  );
  const playableFiltered = useMemo(() => filtered.filter(canPlayTrack), [filtered]);

  const activeSelected = mode === "library" ? selected : catalogSelected;
  const activeSelectedSongs = useMemo(
    () => sourceList.filter((s) => activeSelected.has(s.id)),
    [sourceList, activeSelected],
  );

  const allFilteredSelected = filtered.length > 0 && filtered.every((s) => activeSelected.has(s.id));
  const someSelected = activeSelected.size > 0;

  const updateSelection = useCallback(
    (updater: (prev: Set<string>) => Set<string>) => {
      if (mode === "library") setSelected(updater);
      else setCatalogSelected(updater);
    },
    [mode],
  );

  const toggleSelectAll = () => {
    updateSelection((prev) => {
      const next = new Set(prev);
      if (allFilteredSelected) filtered.forEach((s) => next.delete(s.id));
      else filtered.forEach((s) => next.add(s.id));
      return next;
    });
  };

  const toggleOne = (id: string) => {
    updateSelection((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const clearSelection = () => updateSelection(() => new Set<string>());

  // ── playback (global player keeps running across pages/downloads) ──
  const playSong = useCallback(
    (song: LibrarySong) => {
      if (!canPlayTrack(song)) {
        toast.info(t("library.preview_unavailable"));
        return;
      }
      player.playTrack(song, playableFiltered);
    },
    [player, playableFiltered, t, toast],
  );

  const handlePlaySelected = () => {
    const first = activeSelectedSongs.find(canPlayTrack);
    if (!first) {
      toast.info(t("library.preview_unavailable"));
      return;
    }
    player.playTrack(first, playableFiltered);
  };

  // ── actions ──
  const handleDownload = useCallback(
    async (list: LibrarySong[]) => {
      const urls = list.filter(canDownload).map((s) => s.url as string);
      if (urls.length === 0) {
        toast.error(t("library.download_none"));
        return;
      }
      setDownloading(true);
      try {
        let settings: Record<string, unknown> = {};
        try {
          const res = await fetch(apiUrl("/api/settings"));
          if (res.ok) settings = await res.json();
        } catch {
          /* fall back to defaults */
        }
        const form: FormState = {
          ...DEFAULT_FORM,
          ...(settings as Partial<FormState>),
          urls: urls.join("\n"),
        };
        await submitTask(form);
        // Stay on the current page: playback and list state remain intact.
        toast.success(t("library.download_submitted", { count: urls.length }));
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        const detail = msg === "NETWORK_ERROR" ? t("download.failed.backend") : msg;
        toast.error(t("library.download_failed", { detail }));
      } finally {
        setDownloading(false);
      }
    },
    [submitTask, t, toast],
  );

  const handleExport = useCallback(
    async (format: "csv" | "m3u8", ids?: string[]) => {
      if (!isTauri()) {
        toast.error(t("library.export_desktop_only"));
        return;
      }
      setExporting(format);
      try {
        const date = new Date().toISOString().slice(0, 10);
        const target = await tauriInvoke<string | null>("pick_save_path", {
          defaultName: `apple-music-library-${date}.${format}`,
          extensions: [format],
        });
        if (!target) return;
        const res = await exportLibrary(format, target, ids);
        toast.success(t("library.export_done", { count: res.count, path: res.path }));
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        toast.error(t("library.export_failed", { detail: msg }));
      } finally {
        setExporting(null);
      }
    },
    [t, toast],
  );

  const errorText = (code: string | null) => {
    if (!code) return "";
    if (code === "no_cookies" || code === "cookies_missing") return t("account.reason.not_configured");
    if (code === "invalid_cookies" || code.toLowerCase().includes("media-user-token")) {
      return t("account.reason.invalid_cookies");
    }
    return code;
  };

  const loggedIn = !!account?.logged_in;
  const hasCachedLibrary = songs.length > 0;
  // Show the cached library immediately while the account check runs in the
  // background; only fall back to the sign-in panel when it confirms logged out.
  const libraryVisible = loggedIn || hasCachedLibrary;
  const showLoginPanel = mode === "library" && account !== null && !loggedIn && !hasCachedLibrary;
  const exportIds = someSelected && mode === "library" ? activeSelectedSongs.map((s) => s.id) : undefined;
  const queryValue = mode === "library" ? search : catalogQuery;
  const setQueryValue = mode === "library" ? setSearch : setCatalogQuery;
  const searchPlaceholder = mode === "library" ? t("library.search") : t("library.search_catalog");
  const catalogTermEmpty = catalogQuery.trim().length === 0;
  const showListTools = mode === "catalog" || (mode === "library" && libraryVisible);

  const renderSongRow = (song: LibrarySong) => {
    const isCurrent = player.track?.id === song.id;
    const playingThis = isCurrent && player.isPlaying;
    return (
      <div key={song.id} className="song-row" data-current={isCurrent}>
        <input
          type="checkbox"
          checked={activeSelected.has(song.id)}
          onChange={() => toggleOne(song.id)}
          aria-label={song.title}
        />
        <SongArtwork song={song} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5">
            <span className="truncate text-[12.5px] font-medium" style={{ color: "var(--text-body)" }} title={song.title}>
              {song.title}
            </span>
            {playingThis && (
              <span className="equalizer shrink-0">
                <span /><span /><span />
              </span>
            )}
          </div>
          <div className="truncate text-[10.5px]" style={{ color: "var(--text-muted)" }} title={`${song.artist}${song.album ? ` — ${song.album}` : ""}`}>
            {song.artist}{song.album ? ` · ${song.album}` : ""}
          </div>
        </div>
        <span className="w-[36px] shrink-0 text-right text-[10.5px] tabular-nums" style={{ color: "var(--text-muted)" }}>
          {fmtTime(song.duration_ms / 1000)}
        </span>
        <button
          className={`icon-btn shrink-0 ${isCurrent ? "is-active" : ""}`}
          disabled={!canPlayTrack(song)}
          title={canPlayTrack(song) ? (playingThis ? t("library.pause") : t("library.play")) : t("library.preview_unavailable")}
          onClick={() => playSong(song)}
        >
          {playingThis ? (
            <svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor">
              <rect x="6" y="4" width="4" height="16" rx="1" />
              <rect x="14" y="4" width="4" height="16" rx="1" />
            </svg>
          ) : (
            <svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor">
              <polygon points="6 4 20 12 6 20 6 4" />
            </svg>
          )}
        </button>
        <button
          className="icon-btn shrink-0"
          disabled={!canDownload(song) || downloading}
          title={canDownload(song) ? t("library.download_selected") : t("library.unavailable")}
          onClick={() => handleDownload([song])}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
            <path d="M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4" />
            <polyline points="7 10 12 15 17 10" />
            <line x1="12" y1="15" x2="12" y2="3" />
          </svg>
        </button>
      </div>
    );
  };

  // ── render ──
  return (
    <div className="flex flex-1 flex-col overflow-y-auto content-surface">
      <div className="mx-auto flex w-full max-w-[720px] flex-1 flex-col px-6 py-6">
        {/* Header */}
        <div className="page-header">
          <div className="min-w-0">
            <div className="eyebrow mb-1.5">Apple Music</div>
            <h2 className="page-title">{t("library.title")}</h2>
            <p className="page-subtitle">
              {mode === "catalog"
                ? t("library.catalog_subtitle")
                : songs.length > 0
                  ? t("library.subtitle", { count: songs.length })
                  : t("library.need_login_desc")}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <div className="segmented" role="tablist">
              <button
                role="tab"
                aria-selected={mode === "library"}
                data-active={mode === "library"}
                onClick={() => setMode("library")}
              >
                {t("library.tab.library")}
              </button>
              <button
                role="tab"
                aria-selected={mode === "catalog"}
                data-active={mode === "catalog"}
                onClick={() => setMode("catalog")}
              >
                {t("library.tab.catalog")}
              </button>
            </div>
            {mode === "library" && libraryVisible && (
              <button className="btn-sm" onClick={() => loadLibrary(true)} disabled={libLoading}>
                <svg className={libLoading ? "spin" : ""} width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M21 12a9 9 0 11-2.64-6.36" />
                  <polyline points="21 3 21 9 15 9" />
                </svg>
                {t("library.refresh")}
              </button>
            )}
          </div>
        </div>

        {/* Account strip */}
        {loggedIn && (
          <section className="panel mb-3 flex items-center gap-2.5 px-3.5 py-2.5">
            <span className="h-2 w-2 shrink-0 rounded-full" style={{ background: "var(--success)", boxShadow: "0 0 0 3px var(--success-soft)" }} />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <span className="truncate text-[12px] font-semibold" style={{ color: "var(--text-body)" }}>
                  Apple ID · {storefrontName(account?.storefront || storefront, locale)}
                </span>
                <span className={`badge ${account?.subscription_active ? "badge-success" : "badge-muted"}`}>
                  {account?.subscription_active ? t("account.sub_active") : t("account.sub_inactive")}
                </span>
              </div>
            </div>
            <button className="link-btn" onClick={handleLogout} disabled={loggingOut}>
              {loggingOut ? "…" : t("account.logout")}
            </button>
          </section>
        )}

        {/* Not signed in (library mode only) */}
        {showLoginPanel && (
          <section className="panel px-6 py-9 text-center">
            <div
              className="mx-auto mb-4 flex h-12 w-12 items-center justify-center rounded-2xl"
              style={{ background: "var(--accent-soft)", color: "var(--accent)" }}
            >
              <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
                <path d="M20 21v-2a4 4 0 00-4-4H8a4 4 0 00-4 4v2" />
                <circle cx="12" cy="7" r="4" />
              </svg>
            </div>
            <h3 className="text-[14px] font-semibold" style={{ color: "var(--text-heading)" }}>
              {t("library.need_login_title")}
            </h3>
            <p className="mx-auto mt-2 max-w-[420px] text-[11.5px] leading-relaxed" style={{ color: "var(--text-muted)" }}>
              {t("account.login.intro")}
            </p>
            {account.reason && account.reason !== "not_configured" && (
              <div className="mt-3 flex justify-center">
                <span className="badge badge-warn">
                  {account.reason === "cookies_missing" || account.reason === "invalid_cookies" || account.reason === "backend_unreachable"
                    ? t(`account.reason.${account.reason}`)
                    : t("account.reason.not_configured")}
                </span>
              </div>
            )}
            <div className="mt-5 flex items-center justify-center gap-2.5">
              <button
                className="btn-primary flex items-center gap-2 px-5 py-[9px] text-[12.5px]"
                onClick={handleLogin}
                disabled={loggingIn}
              >
                {loggingIn ? (
                  <>
                    <svg className="spin" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round">
                      <path d="M21 12a9 9 0 11-6.22-8.56" />
                    </svg>
                    {t("account.logging_in")}
                  </>
                ) : (
                  <>
                    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M15 3h4a2 2 0 012 2v14a2 2 0 01-2 2h-4" />
                      <polyline points="10 17 15 12 10 7" />
                      <line x1="15" y1="12" x2="3" y2="12" />
                    </svg>
                    {t("account.login")}
                  </>
                )}
              </button>
              <button className="btn-sm" style={{ height: 34 }} onClick={() => onNavigate?.("settings")}>
                {t("library.settings_cookies")}
              </button>
            </div>
            <p className="mt-3.5 text-[10.5px]" style={{ color: "var(--text-muted)" }}>
              {account && account.cookies_path ? t("library.using_cookies", { path: account.cookies_path }) : t("account.login.hint")}
            </p>
          </section>
        )}

        {/* Toolbar (library when signed in, or catalog mode which works anonymously) */}
        {showListTools && (
          <section className="mb-3 space-y-2.5">
            <div className="flex items-center gap-2">
              <div className="search-box">
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <circle cx="11" cy="11" r="7" />
                  <line x1="21" y1="21" x2="16.65" y2="16.65" />
                </svg>
                <input
                  className="input"
                  value={queryValue}
                  onChange={(e) => setQueryValue(e.target.value)}
                  placeholder={searchPlaceholder}
                  autoFocus={mode === "catalog" && !queryValue}
                />
              </div>
              <select
                className="input sort-select"
                value={sortBy}
                onChange={(e) => setSortBy(e.target.value as SortKey)}
                aria-label="sort"
              >
                <option value="default">{t("library.sort.default")}</option>
                <option value="title">{t("library.sort.title")}</option>
                <option value="artist">{t("library.sort.artist")}</option>
                <option value="album">{t("library.sort.album")}</option>
                <option value="duration">{t("library.sort.duration")}</option>
              </select>
              <button
                className="icon-btn shrink-0"
                disabled={sortBy === "default"}
                onClick={() => setSortDir((d) => (d === "asc" ? "desc" : "asc"))}
                title={`${t("library.sort.toggle")} · ${sortDir === "asc" ? t("library.sort.asc") : t("library.sort.desc")}`}
                aria-label={t("library.sort.toggle")}
              >
                {sortDir === "asc" ? (
                  <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                    <line x1="12" y1="19" x2="12" y2="5" />
                    <polyline points="6 11 12 5 18 11" />
                  </svg>
                ) : (
                  <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                    <line x1="12" y1="5" x2="12" y2="19" />
                    <polyline points="6 13 12 19 18 13" />
                  </svg>
                )}
              </button>
            </div>

            <div className="flex items-center gap-2">
              <label className="flex cursor-pointer items-center gap-2 select-none">
                <input
                  type="checkbox"
                  checked={allFilteredSelected}
                  ref={(el) => {
                    if (el) el.indeterminate = someSelected && !allFilteredSelected;
                  }}
                  onChange={toggleSelectAll}
                />
                <span className="text-[11.5px]" style={{ color: "var(--text-dim)" }}>
                  {someSelected
                    ? t("library.selected", { count: activeSelected.size })
                    : `${t("library.select_all")} · ${filtered.length}`}
                </span>
              </label>
              {someSelected && (
                <button className="link-btn" onClick={clearSelection}>
                  {t("library.clear_selection")}
                </button>
              )}

              <div className="ml-auto flex items-center gap-1.5">
                {someSelected && (
                  <>
                    <button className="btn-sm" onClick={handlePlaySelected}>
                      <svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor">
                        <polygon points="6 4 20 12 6 20 6 4" />
                      </svg>
                      {t("library.preview_selected")}
                    </button>
                    <button
                      className="btn-sm is-primary"
                      onClick={() => handleDownload(activeSelectedSongs)}
                      disabled={downloading}
                    >
                      <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round">
                        <path d="M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4" />
                        <polyline points="7 10 12 15 17 10" />
                        <line x1="12" y1="15" x2="12" y2="3" />
                      </svg>
                      {t("library.download_selected")}
                    </button>
                  </>
                )}
                {mode === "library" && (
                  <>
                    <button
                      className="btn-sm"
                      onClick={() => handleExport("csv", exportIds)}
                      disabled={exporting !== null || songs.length === 0}
                      title={someSelected ? t("library.export_selected") : t("library.export_all")}
                    >
                      {exporting === "csv" ? "…" : "CSV"}
                    </button>
                    <button
                      className="btn-sm"
                      onClick={() => handleExport("m3u8", exportIds)}
                      disabled={exporting !== null || songs.length === 0}
                      title={someSelected ? t("library.export_selected") : t("library.export_all")}
                    >
                      {exporting === "m3u8" ? "…" : "M3U8"}
                    </button>
                  </>
                )}
              </div>
            </div>
          </section>
        )}

        {/* ── Library mode body ── */}
        {mode === "library" && libraryVisible && (
          <>
            {libError && (
              <section className="panel mb-3 flex items-center gap-3 px-4 py-3" style={{ borderColor: "rgba(239,68,68,0.25)" }}>
                <span className="min-w-0 flex-1 text-[11.5px]" style={{ color: "var(--accent)" }}>
                  {errorText(libError)}
                </span>
                {libError.includes("cookies") || libError.includes("token") ? (
                  <button className="btn-sm" onClick={handleLogin} disabled={loggingIn}>
                    {t("account.login")}
                  </button>
                ) : (
                  <button className="btn-sm" onClick={() => loadLibrary(true)}>{t("library.refresh")}</button>
                )}
              </section>
            )}

            {libLoading && songs.length === 0 && !libError && (
              <>
                <RowSkeleton />
                <div className="px-4 py-3 text-center text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("library.loading")}
                </div>
              </>
            )}

            {/* Keep cached songs on screen while a background refresh runs. */}
            {songs.length > 0 && (
              filtered.length === 0 ? (
                <div className="panel px-6 py-12 text-center text-[12px]" style={{ color: "var(--text-muted)" }}>
                  {t("library.no_match")}
                </div>
              ) : (
                <section className="panel">
                  {visible.map(renderSongRow)}
                  {visible.length < filtered.length && (
                    <div className="flex justify-center px-4 py-3" style={{ borderTop: "1px solid var(--panel-border)" }}>
                      <button className="btn-sm" onClick={() => setVisibleCount((n) => n + PAGE_SIZE)}>
                        {t("library.load_more")} · {visible.length}/{filtered.length}
                      </button>
                    </div>
                  )}
                </section>
              )
            )}

            {!libLoading && !libError && songs.length === 0 && (
              <div className="panel px-6 py-12 text-center text-[12px]" style={{ color: "var(--text-muted)" }}>
                {t("library.empty")}
              </div>
            )}
          </>
        )}

        {/* ── Catalog mode body ── */}
        {mode === "catalog" && (
          <>
            {catalogTermEmpty && catalogHistory.length > 0 && (
              <section className="panel mb-3 px-4 py-3">
                <div className="mb-2 flex items-center justify-between">
                  <span className="text-[11px] font-medium" style={{ color: "var(--text-dim)" }}>
                    {t("library.catalog_recent")}
                  </span>
                  <button className="link-btn" onClick={handleClearCatalogHistory}>
                    {t("library.catalog_clear_recent")}
                  </button>
                </div>
                <div className="history-chips">
                  {catalogHistory.map((item) => (
                    <button
                      key={item.term}
                      className="chip-btn"
                      title={item.term}
                      onClick={() => setCatalogQuery(item.term)}
                    >
                      {item.term}
                    </button>
                  ))}
                </div>
              </section>
            )}

            {catalogTermEmpty && (
              <div className="panel px-6 py-12 text-center text-[12px] leading-relaxed" style={{ color: "var(--text-muted)" }}>
                {t("library.catalog_hint")}
              </div>
            )}

            {!catalogTermEmpty && catalogError && (
              <section className="panel mb-3 flex items-center gap-3 px-4 py-3" style={{ borderColor: "rgba(239,68,68,0.25)" }}>
                <span className="min-w-0 flex-1 text-[11.5px]" style={{ color: "var(--accent)" }}>
                  {t("library.catalog_error", { detail: catalogError })}
                </span>
                <button className="btn-sm" onClick={() => setCatalogNonce((n) => n + 1)}>
                  {t("library.refresh")}
                </button>
              </section>
            )}

            {!catalogTermEmpty && !catalogError && catalogLoading && catalogSongs.length === 0 && (
              <>
                <RowSkeleton rows={5} />
                <div className="px-4 py-3 text-center text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("library.catalog_searching")}
                </div>
              </>
            )}

            {!catalogTermEmpty && !catalogError && !(catalogLoading && catalogSongs.length === 0) && catalogSongs.length === 0 && (
              <div className="panel px-6 py-12 text-center text-[12px]" style={{ color: "var(--text-muted)" }}>
                {t("library.catalog_empty")}
              </div>
            )}

            {!catalogTermEmpty && catalogSongs.length > 0 && (
              filtered.length === 0 ? (
                <div className="panel px-6 py-12 text-center text-[12px]" style={{ color: "var(--text-muted)" }}>
                  {t("library.no_match")}
                </div>
              ) : (
                <section className="panel" aria-busy={catalogLoading || catalogLoadingMore}>
                  {visible.map(renderSongRow)}
                  <div className="flex items-center justify-center gap-3 px-4 py-3" style={{ borderTop: "1px solid var(--panel-border)" }}>
                    <span className="text-[11px] tabular-nums" style={{ color: "var(--text-muted)" }}>
                      {t("library.catalog_shown", { count: visible.length })}
                    </span>
                    {catalogHasMore && (
                      <button
                        className="btn-sm"
                        onClick={loadMoreCatalog}
                        disabled={catalogLoadingMore || catalogLoading}
                      >
                        {catalogLoadingMore ? (
                          <>
                            <svg className="spin" width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round">
                              <path d="M21 12a9 9 0 11-6.22-8.56" />
                            </svg>
                            {t("library.catalog_loading_more")}
                          </>
                        ) : (
                          t("library.catalog_load_more")
                        )}
                      </button>
                    )}
                  </div>
                </section>
              )
            )}
          </>
        )}
      </div>
    </div>
  );
}
