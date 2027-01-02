"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useClientSnapshot, useMounted } from "../clientEnv";
import { readSnapshot, writeSnapshot } from "../snapshotStore";
import { useI18n } from "../i18n";
import { useToast } from "./Toast";
import { canPlayTrack, usePlayer } from "../player";
import {
  exportLocalSongs,
  fetchLocalTracks,
  importLocalPaths,
  isTauri,
  removeLocalTrack,
  type LocalTrack,
} from "../service";
import {
  LOCAL_LIBRARY_CHANGED_EVENT,
  pickAudioFiles,
  pickOutputDir,
  useFolderActions,
} from "../desktop";
import { ExportIcon, FolderIcon, ImportIcon } from "./icons";
import { HeroArtwork, RowSkeleton, SongArtwork } from "./LibraryBits";
import { fmtTime, type SortDir, type SortKey } from "../libraryUtils";

const VIEW_KEY = "amdl_local_view_v1";
const PAGE_SIZE = 60;

interface SavedView {
  search?: string;
  sortBy?: SortKey;
  sortDir?: SortDir;
  selected?: string[];
}

function readView(): SavedView {
  if (typeof window === "undefined") return {};
  try {
    const raw = localStorage.getItem(VIEW_KEY);
    const parsed = raw ? (JSON.parse(raw) as SavedView) : {};
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch {
    return {};
  }
}

function isSortKey(value: unknown): value is SortKey {
  return value === "default" || value === "title" || value === "artist" || value === "album" || value === "duration";
}

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** Apple Music-style local library: downloaded + imported songs, playable instantly. */
export default function LocalMusic({ onNavigate }: { onNavigate?: (id: string) => void }) {
  const { t, locale } = useI18n();
  const toast = useToast();
  const player = usePlayer();
  const { openFolder, revealFile } = useFolderActions();

  const mounted = useMounted();
  const [saved] = useState(readView);

  const tracksSnap = useClientSnapshot(
    () => readSnapshot<LocalTrack[]>("local_tracks", { maxAgeMs: 7 * 24 * 3600 * 1000 }),
    () => null,
  );
  const [liveTracks, setLiveTracks] = useState<LocalTrack[] | null>(null);
  const tracks = useMemo(() => liveTracks ?? tracksSnap?.data ?? [], [liveTracks, tracksSnap]);
  const [loadingRaw, setLoading] = useState(false);
  const loading = loadingRaw && tracks.length === 0;
  const [error, setError] = useState<string | null>(null);
  const [search, setSearch] = useState(typeof saved.search === "string" ? saved.search : "");
  const [sortBy, setSortBy] = useState<SortKey>(isSortKey(saved.sortBy) ? saved.sortBy : "default");
  const [sortDir, setSortDir] = useState<SortDir>(saved.sortDir === "desc" ? "desc" : "asc");
  const [selectedRaw, setSelected] = useState<Set<string>>(
    () => new Set(Array.isArray(saved.selected) ? saved.selected : []),
  );
  const viewKey = `${search}\u0000${sortBy}\u0000${sortDir}`;
  const [paging, setPaging] = useState<{ key: string; count: number }>({ key: viewKey, count: PAGE_SIZE });
  const visibleCount = paging.key === viewKey ? paging.count : PAGE_SIZE;
  // Prune stale selections by deriving from the current track list instead of
  // mirroring it back into state from an effect.
  const selected = useMemo(() => {
    if (tracks.length === 0 || selectedRaw.size === 0) return selectedRaw;
    const ids = new Set(tracks.map((s) => s.id));
    const next = new Set<string>();
    selectedRaw.forEach((id) => {
      if (ids.has(id)) next.add(id);
    });
    return next.size === selectedRaw.size ? selectedRaw : next;
  }, [selectedRaw, tracks]);
  const [busy, setBusy] = useState<"import" | "export" | null>(null);
  const browserInputRef = useRef<HTMLInputElement>(null);

  const load = useCallback(async (refresh = false) => {
    setLoading(true);
    setError(null);
    try {
      const data = await fetchLocalTracks(refresh);
      setLiveTracks(data.tracks);
      writeSnapshot("local_tracks", data.tracks);
    } catch (err) {
      if (tracks.length === 0) setError(errorText(err));
    } finally {
      setLoading(false);
    }
  }, [tracks.length]);

  useEffect(() => {
    let cancelled = false;
    void Promise.resolve().then(() => {
      if (!cancelled) void load(false);
    });
    const onChanged = () => { void load(false); };
    const onVisible = () => {
      if (document.visibilityState === "visible") void load(false);
    };
    window.addEventListener(LOCAL_LIBRARY_CHANGED_EVENT, onChanged);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      cancelled = true;
      window.removeEventListener(LOCAL_LIBRARY_CHANGED_EVENT, onChanged);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [load]);

  useEffect(() => {
    try {
      const payload: SavedView = {
        search,
        sortBy,
        sortDir,
        selected: [...selected],
      };
      localStorage.setItem(VIEW_KEY, JSON.stringify(payload));
    } catch {
      /* ignore */
    }
  }, [search, sortBy, sortDir, selected]);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    let list = q
      ? tracks.filter(
          (s) =>
            s.title.toLowerCase().includes(q) ||
            s.artist.toLowerCase().includes(q) ||
            s.album.toLowerCase().includes(q) ||
            s.path.toLowerCase().includes(q),
        )
      : tracks;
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
  }, [tracks, search, sortBy, sortDir, locale]);

  const visible = useMemo(() => filtered.slice(0, visibleCount), [filtered, visibleCount]);
  const playableFiltered = useMemo(() => filtered.filter(canPlayTrack), [filtered]);
  const selectedTracks = useMemo(
    () => tracks.filter((s) => selected.has(s.id)),
    [tracks, selected],
  );
  const allFilteredSelected = filtered.length > 0 && filtered.every((s) => selected.has(s.id));
  const someSelected = selected.size > 0;

  const toggleSelectAll = () => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (allFilteredSelected) filtered.forEach((s) => next.delete(s.id));
      else filtered.forEach((s) => next.add(s.id));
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

  const playSong = useCallback(
    (song: LocalTrack) => {
      if (!canPlayTrack(song)) {
        toast.info(t("library.preview_unavailable"));
        return;
      }
      player.playTrack(song, playableFiltered);
    },
    [player, playableFiltered, t, toast],
  );

  const playAll = () => {
    const first = playableFiltered[0];
    if (!first) {
      toast.info(t("local.empty_play"));
      return;
    }
    player.playTrack(first, playableFiltered);
  };

  const playSelected = () => {
    const first = selectedTracks.find(canPlayTrack);
    if (!first) return;
    player.playTrack(first, selectedTracks.filter(canPlayTrack));
  };

  const reportImportErrors = useCallback(
    (errors: string[]) => {
      if (errors.length > 0) {
        toast.error(t("local.import_some_failed", { detail: errors.slice(0, 2).join("; ") }));
      }
    },
    [t, toast],
  );

  const handleImportPaths = useCallback(
    async (paths: string[]) => {
      if (paths.length === 0 || busy) return;
      setBusy("import");
      try {
        const res = await importLocalPaths(paths);
        await load(false);
        if (res.added > 0) {
          toast.success(t("local.import_done", { count: res.added, skipped: res.skipped }));
        } else if (res.skipped > 0) {
          toast.info(t("local.import_none_new", { count: res.skipped }));
        }
        reportImportErrors(res.errors);
      } catch (err) {
        toast.error(t("local.import_failed", { detail: errorText(err) }));
      } finally {
        setBusy(null);
      }
    },
    [busy, load, reportImportErrors, t, toast],
  );

  const handleImportFiles = useCallback(async () => {
    if (!isTauri()) {
      browserInputRef.current?.click();
      return;
    }
    try {
      const paths = await pickAudioFiles();
      if (paths && paths.length > 0) await handleImportPaths(paths);
    } catch (err) {
      toast.error(t("local.import_failed", { detail: errorText(err) }));
    }
  }, [handleImportPaths, t, toast]);

  const handleImportFolder = useCallback(async () => {
    if (!isTauri()) {
      toast.info(t("common.desktop_only"));
      return;
    }
    const dir = await pickOutputDir();
    if (dir) await handleImportPaths([dir]);
  }, [handleImportPaths, t, toast]);

  const handleExport = useCallback(
    async (ids?: string[]) => {
      if (busy) return;
      if (!isTauri()) {
        toast.info(t("common.desktop_only"));
        return;
      }
      const dir = await pickOutputDir();
      if (!dir) return;
      setBusy("export");
      try {
        const res = await exportLocalSongs(ids, dir);
        if (res.count > 0) {
          toast.success(t("local.export_done", { count: res.count, path: res.directory }), {
            label: t("common.open_folder_short"),
            onClick: () => { void openFolder(res.directory); },
          });
        } else {
          toast.info(t("local.export_empty"));
        }
        if (res.errors.length > 0) {
          toast.error(t("local.export_some_failed", { detail: res.errors.slice(0, 2).join("; ") }));
        }
      } catch (err) {
        toast.error(t("local.export_failed", { detail: errorText(err) }));
      } finally {
        setBusy(null);
      }
    },
    [busy, openFolder, t, toast],
  );

  const handleRemove = async (track: LocalTrack) => {
    try {
      await removeLocalTrack(track.id);
      const next = tracks.filter((s) => s.id !== track.id);
      setLiveTracks(next);
      writeSnapshot("local_tracks", next);
      toast.success(t("local.removed", { title: track.title }));
    } catch (err) {
      toast.error(t("local.remove_failed", { detail: errorText(err) }));
    }
  };

  if (!mounted) {
    return (
      <div className="content-surface">
        <div className="page-wrap">
          <section className="hero">
            <HeroArtwork items={[]} variant="local" />
            <div className="hero-meta">
              <div className="eyebrow mb-1.5">{t("hero.eyebrow.local")}</div>
              <h1 className="hero-title">{t("nav.local")}</h1>
              <p className="hero-sub">{t("local.hero_empty_sub")}</p>
            </div>
          </section>
          <RowSkeleton rows={8} />
        </div>
      </div>
    );
  }

  const tableHead = (
    <div className="song-head">
      <span />
      <span />
      <span>{t("library.col.title")}</span>
      <span>{t("library.col.artist")}</span>
      <span className="col-album">{t("library.col.album")}</span>
      <span className="text-right">{t("library.col.time")}</span>
      <span />
    </div>
  );

  const renderRow = (song: LocalTrack) => {
    const isCurrent = player.track?.id === song.id;
    const playingThis = isCurrent && player.isPlaying;
    const playTitle = playingThis ? t("library.pause") : t("local.play");
    const fileHint = `${song.path} · ${song.format.toUpperCase()} · ${(song.size_bytes / 1024 / 1024).toFixed(1)} MB`;
    return (
      <div
        key={song.id}
        className="song-row"
        data-current={isCurrent}
        onDoubleClick={() => playSong(song)}
      >
        <input
          type="checkbox"
          checked={selected.has(song.id)}
          onChange={() => toggleOne(song.id)}
          aria-label={song.title}
        />
        <button
          type="button"
          className="art-button"
          title={playTitle}
          onClick={() => playSong(song)}
        >
          <SongArtwork song={song} />
          <span className="art-overlay" aria-hidden="true">
            {playingThis ? (
              <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor">
                <rect x="6" y="4" width="4" height="16" rx="1" />
                <rect x="14" y="4" width="4" height="16" rx="1" />
              </svg>
            ) : (
              <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor">
                <polygon points="6 4 20 12 6 20 6 4" />
              </svg>
            )}
          </span>
        </button>
        <div className="row-title-cell">
          <div className="row-title">
            <span className="row-title-text" title={fileHint}>{song.title}</span>
            {playingThis && (
              <span className="equalizer shrink-0">
                <span /><span /><span />
              </span>
            )}
          </div>
          <div className="row-artist-mobile" title={song.artist}>{song.artist}</div>
        </div>
        <div className="row-artist" title={song.artist}>{song.artist}</div>
        <div className="row-album" title={song.album}>{song.album || "—"}</div>
        <div className="row-time">{fmtTime(song.duration_ms / 1000)}</div>
        <div className="row-actions">
          <button
            className={`icon-btn ${isCurrent ? "is-active" : ""}`}
            title={playTitle}
            aria-label={playingThis ? t("library.pause") : t("local.play")}
            onClick={() => playSong(song)}
          >
            {playingThis ? (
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
            className="icon-btn"
            title={t("common.reveal_file")}
            aria-label={t("common.reveal_file")}
            onClick={() => { void revealFile(song.path); }}
          >
            <FolderIcon size={13} />
          </button>
          <button
            className="icon-btn"
            title={t("local.export_one")}
            aria-label={t("local.export_one")}
            onClick={() => { void handleExport([song.id]); }}
          >
            <ExportIcon />
          </button>
          <button
            className="icon-btn"
            title={t("local.remove")}
            aria-label={t("local.remove")}
            onClick={() => { void handleRemove(song); }}
          >
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
              <line x1="18" y1="6" x2="6" y2="18" />
              <line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        </div>
      </div>
    );
  };

  return (
    <div className="content-surface">
      <div className="page-wrap">
        <section className="hero">
          <HeroArtwork items={tracks.slice(0, 9)} variant="local" />
          <div className="hero-meta">
            <div className="eyebrow mb-1.5">{t("hero.eyebrow.local")}</div>
            <h1 className="hero-title">{t("local.title")}</h1>
            <p className="hero-sub">
              {tracks.length > 0
                ? t("local.subtitle", { count: tracks.length })
                : t("local.hero_empty_sub")}
            </p>
            <div className="hero-actions">
              <button className="btn-primary" onClick={playAll} disabled={playableFiltered.length === 0}>
                <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor">
                  <polygon points="6 4 20 12 6 20 6 4" />
                </svg>
                {t("library.play_all")}
              </button>
              <button
                className="btn-secondary"
                onClick={() => { void handleImportFiles(); }}
                disabled={busy !== null}
                title={t("local.import_files_hint")}
              >
                <ImportIcon />
                {busy === "import" ? "…" : t("local.import_files")}
              </button>
              <button
                className="btn-secondary"
                onClick={() => { void handleExport(someSelected ? [...selected] : undefined); }}
                disabled={busy !== null || tracks.length === 0}
                title={someSelected ? t("local.export_selected") : t("local.export_all")}
              >
                <ExportIcon />
                {busy === "export" ? "…" : t("local.export_songs")}
              </button>
            </div>
          </div>
          <div className="hero-side">
            <button
              type="button"
              className="btn-secondary"
              onClick={() => { void openFolder(); }}
              title={t("common.open_folder")}
            >
              <FolderIcon size={14} />
              {t("common.open_folder_short")}
            </button>
            <button
              type="button"
              className="icon-btn shrink-0"
              onClick={() => { void load(true); }}
              disabled={loading}
              title={t("library.refresh")}
              aria-label={t("library.refresh")}
            >
              <svg className={loading ? "spin" : ""} width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                <path d="M21 12a9 9 0 11-2.64-6.36" />
                <polyline points="21 3 21 9 15 9" />
              </svg>
            </button>
          </div>
        </section>

        {error && (
          <section
            className="panel mb-3 flex items-center gap-3 px-4 py-3"
            style={{ borderColor: "rgba(255, 69, 58, 0.32)" }}
          >
            <span className="min-w-0 flex-1 text-[13px]" style={{ color: "var(--accent)" }}>
              {t("local.load_failed", { detail: error })}
            </span>
            <button className="btn-sm" onClick={() => { void load(true); }}>
              {t("library.refresh")}
            </button>
          </section>
        )}

        <section className="library-toolbar">
          <div className="toolbar-row">
            <div className="search-box">
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                <circle cx="11" cy="11" r="7" />
                <line x1="21" y1="21" x2="16.65" y2="16.65" />
              </svg>
              <input
                data-search-input
                className="input"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder={t("local.search")}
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
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <line x1="12" y1="19" x2="12" y2="5" />
                  <polyline points="6 11 12 5 18 11" />
                </svg>
              ) : (
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <line x1="12" y1="5" x2="12" y2="19" />
                  <polyline points="6 13 12 19 18 13" />
                </svg>
              )}
            </button>
          </div>

          <div className="toolbar-row is-sub">
            <div className="flex items-center gap-2.5 flex-wrap">
              <label className="check-label">
                <input
                  type="checkbox"
                  checked={allFilteredSelected}
                  ref={(el) => {
                    if (el) el.indeterminate = someSelected && !allFilteredSelected;
                  }}
                  onChange={toggleSelectAll}
                />
                <span>
                  {someSelected
                    ? t("library.selected", { count: selected.size })
                    : `${t("library.select_all")} · ${filtered.length}`}
                </span>
              </label>
              {someSelected && (
                <button className="link-btn" onClick={() => setSelected(new Set())}>
                  {t("library.clear_selection")}
                </button>
              )}
            </div>

            <div className="flex items-center gap-1.5 flex-wrap">
              <button
                className="btn-sm"
                onClick={() => { void handleImportFolder(); }}
                disabled={busy !== null}
                title={t("local.import_folder_hint")}
              >
                <FolderIcon size={12} />
                {t("local.import_folder")}
              </button>
              {someSelected && (
                <>
                  <button className="btn-sm" onClick={playSelected}>
                    <svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor">
                      <polygon points="6 4 20 12 6 20 6 4" />
                    </svg>
                    {t("local.play_selected")}
                  </button>
                  <button
                    className="btn-sm is-primary"
                    onClick={() => { void handleExport([...selected]); }}
                    disabled={busy !== null}
                  >
                    <ExportIcon />
                    {t("local.export_selected")}
                  </button>
                </>
              )}
            </div>
          </div>
        </section>

        {loading && tracks.length === 0 && !error ? (
          <>
            <RowSkeleton rows={8} />
            <div className="px-4 py-4 text-center text-[12.5px]" style={{ color: "var(--text-muted)" }}>
              {t("local.loading")}
            </div>
          </>
        ) : tracks.length === 0 ? (
          <div className="empty-state">
            <div className="empty-icon is-accent">
              <svg width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                <path d="M9 18V5l12-2v13" />
                <circle cx="6" cy="18" r="3" />
                <circle cx="18" cy="16" r="3" />
              </svg>
            </div>
            <h3 className="empty-title">{t("local.empty")}</h3>
            <p className="empty-hint">{t("local.empty_hint")}</p>
            <div className="empty-actions">
              <button
                className="btn-primary"
                onClick={() => { void handleImportFiles(); }}
                disabled={busy !== null}
              >
                <ImportIcon />
                {t("local.import_files")}
              </button>
              <button className="btn-secondary" onClick={() => onNavigate?.("library")}>
                {t("nav.library")}
              </button>
            </div>
          </div>
        ) : filtered.length === 0 ? (
          <div className="empty-state">
            <div className="empty-icon">
              <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                <circle cx="11" cy="11" r="7" />
                <line x1="21" y1="21" x2="16.65" y2="16.65" />
              </svg>
            </div>
            <div className="empty-title">{t("library.no_match")}</div>
          </div>
        ) : (
          <section className="table-panel is-local">
            {tableHead}
            {visible.map(renderRow)}
            {visible.length < filtered.length && (
              <div className="song-table-footer">
                <button className="btn-sm" onClick={() => setPaging({ key: viewKey, count: visibleCount + PAGE_SIZE })}>
                  {t("library.load_more")} · {visible.length}/{filtered.length}
                </button>
              </div>
            )}
          </section>
        )}

        <input
          ref={browserInputRef}
          type="file"
          accept="audio/*,.m4a,.mp3,.flac,.wav,.aac,.ogg,.opus"
          multiple
          hidden
          onChange={(e) => {
            const files = Array.from(e.target.files ?? []);
            e.target.value = "";
            if (files.length > 0) {
              toast.info(t("common.desktop_only"));
            }
          }}
        />
      </div>
    </div>
  );
}
