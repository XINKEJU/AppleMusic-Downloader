"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useI18n } from "../i18n";
import { useToast } from "./Toast";
import {
  ACCOUNT_CHANGED_EVENT,
  DEFAULT_FORM,
  apiUrl,
  classifyLoginError,
  exportLibrary,
  fetchAccount,
  fetchLibrary,
  isTauri,
  loginWithAppleId,
  logoutAppleId,
  storefrontName,
  tauriInvoke,
  useSubmitTask,
  type AccountStatus,
  type FormState,
  type LibrarySong,
} from "../service";

type SortKey = "default" | "title" | "artist" | "album" | "duration";
const PAGE_SIZE = 100;

function fmtTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "0:00";
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m}:${String(s).padStart(2, "0")}`;
}

function canDownload(song: LibrarySong): boolean {
  return !!(song.catalog_id && song.url);
}

export default function Library({ onNavigate }: { onNavigate?: (id: string) => void }) {
  const { t, locale } = useI18n();
  const toast = useToast();
  const submitTask = useSubmitTask();

  // ── account ──
  const [account, setAccount] = useState<AccountStatus | null>(null);
  const [loggingIn, setLoggingIn] = useState(false);
  const [loggingOut, setLoggingOut] = useState(false);

  // ── library ──
  const [songs, setSongs] = useState<LibrarySong[]>([]);
  const [storefront, setStorefront] = useState("");
  const [libLoading, setLibLoading] = useState(false);
  const [libError, setLibError] = useState<string | null>(null);

  // ── view state ──
  const [search, setSearch] = useState("");
  const [sortBy, setSortBy] = useState<SortKey>("default");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [visibleCount, setVisibleCount] = useState(PAGE_SIZE);
  const [exporting, setExporting] = useState<"csv" | "m3u8" | null>(null);
  const [downloading, setDownloading] = useState(false);

  // ── player ──
  const audioRef = useRef<HTMLAudioElement>(null);
  const [playingId, setPlayingId] = useState<string | null>(null);
  const [isPlaying, setIsPlaying] = useState(false);
  const [currentTime, setCurrentTime] = useState(0);
  const [duration, setDuration] = useState(0);

  const loadLibrary = useCallback(async (refresh: boolean) => {
    setLibLoading(true);
    setLibError(null);
    try {
      const data = await fetchLibrary(refresh);
      setSongs(data.songs);
      setStorefront(data.storefront);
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
      setSelected(new Set());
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

  // Prune selection when the song list changes (e.g. refresh).
  useEffect(() => {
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
    setVisibleCount(PAGE_SIZE);
  }, [search, sortBy]);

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
      setSelected(new Set());
      setPlayingId(null);
      setIsPlaying(false);
      toast.success(t("account.logout_done"));
    } finally {
      setLoggingOut(false);
    }
  }, [t, toast]);

  // ── derived list ──
  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    let list = songs;
    if (q) {
      list = list.filter(
        (s) =>
          s.title.toLowerCase().includes(q) ||
          s.artist.toLowerCase().includes(q) ||
          s.album.toLowerCase().includes(q),
      );
    }
    if (sortBy !== "default") {
      const collator = new Intl.Collator(locale === "zh" ? "zh-CN" : "en", { sensitivity: "base" });
      list = [...list].sort((a, b) => {
        if (sortBy === "duration") return a.duration_ms - b.duration_ms;
        return collator.compare(a[sortBy] || "", b[sortBy] || "");
      });
    }
    return list;
  }, [songs, search, sortBy, locale]);

  const filteredRef = useRef<LibrarySong[]>([]);
  filteredRef.current = filtered;

  const visible = useMemo(() => filtered.slice(0, visibleCount), [filtered, visibleCount]);
  const selectedSongs = useMemo(() => songs.filter((s) => selected.has(s.id)), [songs, selected]);

  const allFilteredSelected =
    filtered.length > 0 && filtered.every((s) => selected.has(s.id));
  const someSelected = selected.size > 0;

  const toggleSelectAll = () => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (allFilteredSelected) {
        filtered.forEach((s) => next.delete(s.id));
      } else {
        filtered.forEach((s) => next.add(s.id));
      }
      return next;
    });
  };

  const toggleOne = (id: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  // ── player logic ──
  const playingSong = useMemo(
    () => (playingId ? songs.find((s) => s.id === playingId) ?? null : null),
    [songs, playingId],
  );

  useEffect(() => {
    const audio = audioRef.current;
    if (!audio) return;
    if (!playingId) {
      audio.pause();
      return;
    }
    setCurrentTime(0);
    const playPromise = audio.play();
    if (playPromise && typeof playPromise.catch === "function") {
      playPromise.catch(() => {
        setIsPlaying(false);
        toast.error(t("library.preview_unavailable"));
      });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [playingId]);

  const togglePlay = useCallback(
    (song: LibrarySong) => {
      if (!song.preview_url) {
        toast.info(t("library.preview_unavailable"));
        return;
      }
      if (playingId === song.id) {
        const audio = audioRef.current;
        if (!audio) return;
        if (audio.paused) {
          audio.play().catch(() => setIsPlaying(false));
        } else {
          audio.pause();
        }
        return;
      }
      setPlayingId(song.id);
    },
    [playingId, t, toast],
  );

  const handlePlaySelected = () => {
    const first = selectedSongs.find((s) => !!s.preview_url);
    if (!first) {
      toast.info(t("library.preview_unavailable"));
      return;
    }
    setPlayingId(first.id);
  };

  const handleEnded = useCallback(() => {
    const list = filteredRef.current.filter((s) => !!s.preview_url);
    if (list.length === 0 || !playingId) {
      setIsPlaying(false);
      return;
    }
    const idx = list.findIndex((s) => s.id === playingId);
    const next = list[(idx + 1) % list.length];
    if (next && next.id !== playingId) {
      setPlayingId(next.id);
    } else {
      setIsPlaying(false);
    }
  }, [playingId]);

  const closePlayer = () => {
    const audio = audioRef.current;
    if (audio) audio.pause();
    setPlayingId(null);
    setIsPlaying(false);
    setCurrentTime(0);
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
        toast.success(t("library.download_submitted", { count: urls.length }));
        onNavigate?.("queue");
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        const detail = msg === "NETWORK_ERROR" ? t("download.failed.backend") : msg;
        toast.error(t("library.download_failed", { detail }));
      } finally {
        setDownloading(false);
      }
    },
    [onNavigate, submitTask, t, toast],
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
  const exportIds = someSelected ? selectedSongs.map((s) => s.id) : undefined;

  // ── render ──
  return (
    <div className="flex flex-1 flex-col overflow-y-auto content-surface">
      <audio
        ref={audioRef}
        src={playingSong?.preview_url ?? undefined}
        preload="none"
        onTimeUpdate={(e) => setCurrentTime(e.currentTarget.currentTime)}
        onLoadedMetadata={(e) => setDuration(e.currentTarget.duration || 0)}
        onPlay={() => setIsPlaying(true)}
        onPause={() => setIsPlaying(false)}
        onEnded={handleEnded}
      />

      <div className="mx-auto flex w-full max-w-[720px] flex-1 flex-col px-6 py-6">
        {/* Header */}
        <div className="page-header">
          <div>
            <div className="eyebrow mb-1.5">Apple Music</div>
            <h2 className="page-title">{t("library.title")}</h2>
            <p className="page-subtitle">
              {loggedIn && songs.length > 0
                ? t("library.subtitle", { count: songs.length })
                : t("library.need_login_desc")}
            </p>
          </div>
          {loggedIn && (
            <div className="flex items-center gap-2">
              <button
                className="btn-sm"
                onClick={() => loadLibrary(true)}
                disabled={libLoading}
              >
                <svg className={libLoading ? "spin" : ""} width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M21 12a9 9 0 11-2.64-6.36" />
                  <polyline points="21 3 21 9 15 9" />
                </svg>
                {t("library.refresh")}
              </button>
            </div>
          )}
        </div>

        {/* Not signed in */}
        {account && !loggedIn && (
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

        {/* Signed in */}
        {loggedIn && (
          <>
            {/* Account strip */}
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

            {/* Toolbar */}
            <section className="mb-3 space-y-2.5">
              <div className="flex items-center gap-2">
                <div className="search-box">
                  <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                    <circle cx="11" cy="11" r="7" />
                    <line x1="21" y1="21" x2="16.65" y2="16.65" />
                  </svg>
                  <input
                    className="input"
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                    placeholder={t("library.search")}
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
                      ? t("library.selected", { count: selected.size })
                      : `${t("library.select_all")} · ${filtered.length}`}
                  </span>
                </label>
                {someSelected && (
                  <button
                    className="link-btn"
                    onClick={() => setSelected(new Set())}
                  >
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
                        {locale === "zh" ? "试听" : "Preview"}
                      </button>
                      <button
                        className="btn-sm is-primary"
                        onClick={() => handleDownload(selectedSongs)}
                        disabled={downloading}
                      >
                        <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round">
                          <path d="M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4" />
                          <polyline points="7 10 12 15 17 10" />
                          <line x1="12" y1="15" x2="12" y2="3" />
                        </svg>
                        {locale === "zh" ? "下载所选" : "Download"}
                      </button>
                    </>
                  )}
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
                </div>
              </div>
            </section>

            {/* Error banner */}
            {libError && (
              <section
                className="panel mb-3 flex items-center gap-3 px-4 py-3"
                style={{ borderColor: "rgba(239,68,68,0.25)" }}
              >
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

            {/* Loading skeleton */}
            {libLoading && songs.length === 0 && !libError && (
              <section className="panel">
                {Array.from({ length: 6 }).map((_, i) => (
                  <div key={i} className="flex items-center gap-3 px-3 py-3" style={{ borderTop: i ? "1px solid var(--panel-border)" : undefined }}>
                    <div className="h-3.5 w-3.5 rounded" style={{ background: "var(--control-bg)" }} />
                    <div className="h-[34px] w-[34px] rounded-[7px]" style={{ background: "var(--control-bg)" }} />
                    <div className="flex-1 space-y-1.5">
                      <div className="h-2.5 w-1/2 rounded" style={{ background: "var(--control-bg)" }} />
                      <div className="h-2 w-1/3 rounded" style={{ background: "var(--control-bg)" }} />
                    </div>
                  </div>
                ))}
                <div className="px-4 py-3 text-center text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("library.loading")}
                </div>
              </section>
            )}

            {/* Song list */}
            {!libLoading && songs.length > 0 && (
              filtered.length === 0 ? (
                <div className="panel px-6 py-12 text-center text-[12px]" style={{ color: "var(--text-muted)" }}>
                  {t("library.no_match")}
                </div>
              ) : (
                <section className="panel">
                  {visible.map((song) => {
                    const isCurrent = playingId === song.id;
                    return (
                      <div key={song.id} className="song-row" data-current={isCurrent}>
                        <input
                          type="checkbox"
                          checked={selected.has(song.id)}
                          onChange={() => toggleOne(song.id)}
                          aria-label={song.title}
                        />
                        <div className="art-thumb">
                          {song.artwork_url ? (
                            // eslint-disable-next-line @next/next/no-img-element
                            <img
                              src={song.artwork_url}
                              alt=""
                              loading="lazy"
                              className="h-full w-full object-cover"
                              onError={(e) => { e.currentTarget.style.display = "none"; }}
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
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5">
                            <span className="truncate text-[12.5px] font-medium" style={{ color: "var(--text-body)" }} title={song.title}>
                              {song.title}
                            </span>
                            {isCurrent && isPlaying && (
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
                          disabled={!song.preview_url}
                          title={song.preview_url ? (isCurrent && isPlaying ? t("library.pause") : t("library.play")) : t("library.preview_unavailable")}
                          onClick={() => togglePlay(song)}
                        >
                          {isCurrent && isPlaying ? (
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
                  })}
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

            {/* Empty library */}
            {!libLoading && !libError && songs.length === 0 && (
              <div className="panel px-6 py-12 text-center text-[12px]" style={{ color: "var(--text-muted)" }}>
                {t("library.empty")}
              </div>
            )}

            {/* Preview player */}
            {playingSong && (
              <div className="sticky bottom-0 z-10 mt-3 pb-1">
                <div className="player-bar">
                  <div className="art-thumb">
                    {playingSong.artwork_url ? (
                      // eslint-disable-next-line @next/next/no-img-element
                      <img src={playingSong.artwork_url} alt="" className="h-full w-full object-cover" />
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
                      {playingSong.title}
                    </div>
                    <div className="truncate text-[10px]" style={{ color: "var(--text-muted)" }}>
                      {t("library.now_playing")} · {playingSong.artist}
                    </div>
                  </div>
                  <span className="shrink-0 text-[10px] tabular-nums" style={{ color: "var(--text-muted)" }}>
                    {fmtTime(currentTime)}
                  </span>
                  <input
                    type="range"
                    className="progress-range w-[120px] shrink-0"
                    min={0}
                    max={duration > 0 ? duration : 30}
                    step={0.1}
                    value={Math.min(currentTime, duration > 0 ? duration : 30)}
                    onChange={(e) => {
                      const audio = audioRef.current;
                      const value = Number(e.target.value);
                      if (audio) audio.currentTime = value;
                      setCurrentTime(value);
                    }}
                    aria-label="seek"
                  />
                  <span className="shrink-0 text-[10px] tabular-nums" style={{ color: "var(--text-muted)" }}>
                    {fmtTime(duration)}
                  </span>
                  <button
                    className="icon-btn is-active shrink-0"
                    onClick={() => togglePlay(playingSong)}
                    title={isPlaying ? t("library.pause") : t("library.play")}
                  >
                    {isPlaying ? (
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
                  <button className="icon-btn shrink-0" onClick={closePlayer} title={t("library.close_player")}>
                    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                      <line x1="18" y1="6" x2="6" y2="18" />
                      <line x1="6" y1="6" x2="18" y2="18" />
                    </svg>
                  </button>
                </div>
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
