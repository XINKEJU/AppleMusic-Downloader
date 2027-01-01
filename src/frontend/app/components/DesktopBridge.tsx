"use client";

import { useEffect, useRef } from "react";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";
import { usePlayer } from "../player";
import { useToast } from "./Toast";
import {
  MENU_ACTION,
  MENU_EVENT,
  navigateTo,
  notifyLocalLibraryChanged,
  pickAudioFiles,
  pickOutputDir,
  setMenuLocale,
  setMenuState,
  useFolderActions,
  type DesktopPage,
  type MenuAction,
} from "../desktop";
import { exportLocalSongs, fetchLocalTracks, importLocalPaths } from "../service";

/**
 * Invisible bridge connecting the native macOS menu bar to the React app.
 * Menu clicks arrive as `amdl-menu` CustomEvents (dispatched by the Tauri
 * shell) and are routed through `MENU_ACTION` to navigation, player, theme,
 * folder opening and local song import/export.
 */
export default function DesktopBridge({ active }: { active: DesktopPage }) {
  const { t, locale } = useI18n();
  const { toggle: toggleTheme } = useTheme();
  const player = usePlayer();
  const toast = useToast();
  const { openFolder } = useFolderActions();

  async function handleImportSongs() {
    try {
      const paths = await pickAudioFiles();
      if (!paths || paths.length === 0) return;
      const res = await importLocalPaths(paths);
      notifyLocalLibraryChanged();
      if (activeRef.current !== "local") navigateTo("local");
      if (res.added > 0) {
        toast.success(t("local.import_done", { count: res.added, skipped: res.skipped }));
      } else {
        toast.info(t("local.import_none_new", { count: res.skipped }));
      }
      if (res.errors.length > 0) {
        toast.error(t("local.import_some_failed", { detail: res.errors.slice(0, 2).join("; ") }));
      }
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      toast.error(t("local.import_failed", { detail }));
    }
  }

  async function handleExportSongs() {
    try {
      const dir = await pickOutputDir();
      if (!dir) return;
      const res = await exportLocalSongs(undefined, dir);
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
      const detail = err instanceof Error ? err.message : String(err);
      toast.error(t("local.export_failed", { detail }));
    }
  }

  const activeRef = useRef<DesktopPage>(active);
  const handlerRef = useRef<(action: string) => void>(() => {});
  const keyRef = useRef<(event: KeyboardEvent) => void>(() => {});

  // Keep the latest render's callbacks in refs so the window listeners are
  // registered once for the whole session instead of re-binding on every
  // playback state change. Refs are synced in an effect, never during render.
  useEffect(() => {
    activeRef.current = active;
    keyRef.current = (event: KeyboardEvent) => {
    const target = event.target as HTMLElement | null;
    const editing = !!target?.closest("input, textarea, select, [contenteditable='true']");
    const mod = event.metaKey || event.ctrlKey;
    const key = event.key.toLowerCase();

    if (mod && key === "f" && !editing) {
      const input = document.querySelector<HTMLInputElement>("[data-search-input]");
      if (input) {
        event.preventDefault();
        input.focus();
        input.select();
      }
      return;
    }
    if (editing) return;
    if (mod && key === "l") {
      if (player.hasLyrics) {
        event.preventDefault();
        player.setLyricsOpen(!player.lyricsOpen);
      }
      return;
    }
    if (!player.track) return;
    if (event.code === "Space" && !mod) {
      event.preventDefault();
      player.toggle();
    } else if (mod && event.key === "ArrowLeft") {
      event.preventDefault();
      player.prev();
    } else if (mod && event.key === "ArrowRight") {
      event.preventDefault();
      player.next();
    } else if (!mod && event.key === "ArrowLeft") {
      event.preventDefault();
      player.seekBy(-5);
    } else if (!mod && event.key === "ArrowRight") {
      event.preventDefault();
      player.seekBy(5);
    }
  };

    handlerRef.current = (action: string) => {
      switch (action) {
      case MENU_ACTION.OPEN_DOWNLOADS:
        void openFolder();
        break;
      case MENU_ACTION.LOCAL_MUSIC:
        navigateTo("local");
        break;
      case MENU_ACTION.LIBRARY:
        navigateTo("library");
        break;
      case MENU_ACTION.QUEUE:
        navigateTo("queue");
        break;
      case MENU_ACTION.SETTINGS:
        navigateTo("settings");
        break;
      case MENU_ACTION.INSTALL_GUIDE:
        navigateTo("how-to-install");
        break;
      case MENU_ACTION.PLAY_PAUSE:
        if (player.track) player.toggle();
        break;
      case MENU_ACTION.PREVIOUS:
        if (player.track) player.prev();
        break;
      case MENU_ACTION.NEXT:
        if (player.track) player.next();
        break;
      case MENU_ACTION.TOGGLE_LYRICS:
        if (player.hasLyrics) player.setLyricsOpen(!player.lyricsOpen);
        break;
      case MENU_ACTION.TOGGLE_THEME:
        toggleTheme();
        break;
      case MENU_ACTION.SEEK_FORWARD:
        if (player.track) player.seekBy(5);
        break;
      case MENU_ACTION.SEEK_BACKWARD:
        if (player.track) player.seekBy(-5);
        break;
      case MENU_ACTION.IMPORT_SONGS:
        void handleImportSongs();
        break;
      case MENU_ACTION.EXPORT_SONGS:
        void handleExportSongs();
        break;
      default:
        if (process.env.NODE_ENV === "development") {
          console.warn("[amdl] unknown native menu action:", action);
        }
        break;
      }
    };
  });

  useEffect(() => {
    const onMenu = (event: Event) => {
      const detail = (event as CustomEvent<MenuAction | string>).detail;
      if (typeof detail === "string" && detail) handlerRef.current(detail);
    };
    window.addEventListener(MENU_EVENT, onMenu);
    return () => window.removeEventListener(MENU_EVENT, onMenu);
  }, []);

  // Apple Music-like keyboard shortcuts; the ref keeps one listener for the
  // whole session instead of re-binding on every playback state change.
  // Finder drag-and-drop is imported by the Rust shell; this event refreshes
  // the library UI and plays the first added file when nothing is playing.
  useEffect(() => {
    const onDropped = (event: Event) => {
      const detail = (event as CustomEvent<{ added?: number; skipped?: number; errors?: string[]; play?: boolean }>).detail;
      if (!detail) return;
      notifyLocalLibraryChanged();
      if (activeRef.current !== "local") navigateTo("local");
      if (detail.added && detail.added > 0) {
        toast.success(t("local.import_done", { count: detail.added, skipped: detail.skipped ?? 0 }));
        if (detail.play && !player.track) {
          fetchLocalTracks()
            .then((res) => {
              const first = res.tracks.find((x) => !!x.audio_url);
              if (first) player.playTrack(first, res.tracks);
            })
            .catch(() => {});
        }
      }
      if (detail.errors?.length) {
        toast.error(t("local.import_some_failed", { detail: detail.errors.slice(0, 2).join("; ") }));
      }
    };
    window.addEventListener("amdl-dropped-files", onDropped);
    return () => window.removeEventListener("amdl-dropped-files", onDropped);
  }, [player, t, toast]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => keyRef.current(event);
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // The Rust shell seeds its menu from the persisted `ui_language`, so the
  // initial render does not need a redundant rebuild; changes do.
  const initialLocaleRef = useRef(locale);
  useEffect(() => {
    if (locale === initialLocaleRef.current) return;
    void setMenuLocale(locale);
  }, [locale]);

  const hasTrack = !!player.track;
  useEffect(() => {
    void setMenuState(hasTrack, player.hasLyrics);
  }, [hasTrack, player.hasLyrics]);

  return null;
}
