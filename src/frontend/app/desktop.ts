"use client";

import { useCallback } from "react";
import { isTauri, tauriInvoke } from "./service";
import { useI18n } from "./i18n";
import { useToast } from "./components/Toast";
import { linksToM3u8, linksToText } from "./links";

// ── 事件与存储键 ──────────────────────────────────────────────

export const NAVIGATE_EVENT = "amdl-navigate";
export const MENU_EVENT = "amdl-menu";
/** Emitted when a download finishes or the local song library changes. */
export const LOCAL_LIBRARY_CHANGED_EVENT = "amdl-local-library-changed";
/** Crash-recovery cache for unsent link lines; not a cross-page message bus. */
export const PENDING_URLS_KEY = "amdl_pending_urls";

export type DesktopPage = "local" | "download" | "library" | "queue" | "settings" | "how-to-install";

/** Mirrors `MENU_ACTION_*` in `rust/crates/amdl-app/src/menu.rs`. */
export const MENU_ACTION = {
  OPEN_DOWNLOADS: "open_downloads",
  NEW_DOWNLOAD: "new_download",
  IMPORT_URLS: "import_urls",
  IMPORT_SONGS: "import_songs",
  EXPORT_SONGS: "export_songs",
  LOCAL_MUSIC: "local_music",
  LIBRARY: "library",
  QUEUE: "queue",
  SETTINGS: "settings",
  PLAY_PAUSE: "play_pause",
  PREVIOUS: "previous",
  NEXT: "next",
  TOGGLE_LYRICS: "toggle_lyrics",
  TOGGLE_THEME: "toggle_theme",
  INSTALL_GUIDE: "install_guide",
} as const;

export const MENU_ACTIONS: readonly string[] = Object.values(MENU_ACTION);
export type MenuAction = (typeof MENU_ACTION)[keyof typeof MENU_ACTION];

export function navigateTo(page: DesktopPage): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent<string>(NAVIGATE_EVENT, { detail: page }));
}

export function notifyLocalLibraryChanged(): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent(LOCAL_LIBRARY_CHANGED_EVENT));
}

// ── Tauri 命令封装 ────────────────────────────────────────────

export interface ImportedTextFile {
  path: string;
  content: string;
}

/** Open the downloads folder (or an explicit folder) in Finder / Explorer. */
export async function openOutputFolder(path?: string | null): Promise<string> {
  const raw = typeof path === "string" && path.trim() ? path.trim() : null;
  return tauriInvoke<string>("open_output_folder", { path: raw });
}

/** Reveal a file in Finder / Explorer (opens its folder when missing). */
export async function revealPath(path: string): Promise<string> {
  return tauriInvoke<string>("reveal_path", { path });
}

/** Native picker for TXT / CSV / M3U8 playlists; null when cancelled or not in Tauri. */
export async function pickImportFile(): Promise<ImportedTextFile | null> {
  if (!isTauri()) return null;
  return (await tauriInvoke<ImportedTextFile | null>("pick_import_file")) ?? null;
}

/** Native folder picker (used for folder import and song export). */
export async function pickOutputDir(): Promise<string | null> {
  if (!isTauri()) return null;
  try {
    return (await tauriInvoke<string | null>("pick_output_dir")) ?? null;
  } catch {
    return null;
  }
}

/** Native multi-select picker for local audio files; null when cancelled. */
export async function pickAudioFiles(): Promise<string[] | null> {
  if (!isTauri()) return null;
  return (await tauriInvoke<string[] | null>("pick_audio_files")) ?? null;
}

/** Native save dialog; returns the chosen path or null. */
export async function pickSavePath(
  defaultName: string,
  extensions: string[],
): Promise<string | null> {
  if (!isTauri()) return null;
  try {
    return (await tauriInvoke<string | null>("pick_save_path", {
      defaultName,
      extensions,
    })) ?? null;
  } catch {
    return null;
  }
}

/** Native save dialog + UTF-8 write as one command (no arbitrary-path write primitive). */
export async function saveTextFile(
  defaultName: string,
  extensions: string[],
  content: string,
): Promise<string | null> {
  if (!isTauri()) return null;
  return (await tauriInvoke<string | null>("save_text_file", {
    defaultName,
    extensions,
    content,
  })) ?? null;
}

/** Refresh the native macOS menu labels for the active UI language ("zh" / "en"). */
export async function setMenuLocale(locale: string): Promise<void> {
  if (!isTauri()) return;
  try {
    await tauriInvoke("set_menu_locale", {
      locale: locale.trim().toLowerCase().startsWith("zh") ? "zh" : "en",
    });
  } catch {
    /* menu refresh is best-effort */
  }
}

/** Enable/disable native playback menu items to match the current player. */
export async function setMenuState(hasTrack: boolean, hasLyrics: boolean): Promise<void> {
  if (!isTauri()) return;
  try {
    await tauriInvoke("set_menu_state", { hasTrack, hasLyrics });
  } catch {
    /* menu refresh is best-effort */
  }
}

function browserDownload(filename: string, content: string, mime: string): void {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** Save the link list as `.m3u8` or `.txt` (native dialog in desktop app). */
export async function saveLinkFile(
  kind: "m3u8" | "txt",
  urls: string[],
): Promise<{ path: string; browser: boolean } | null> {
  const date = new Date().toISOString().slice(0, 10);
  const filename = `apple-music-links-${date}.${kind}`;
  const content = kind === "m3u8" ? linksToM3u8(urls) : linksToText(urls);
  if (isTauri()) {
    const path = await saveTextFile(filename, [kind], content);
    return path ? { path, browser: false } : null;
  }
  browserDownload(filename, content, kind === "m3u8" ? "audio/x-mpegurl" : "text/plain");
  return { path: filename, browser: true };
}

function errorText(err: unknown): string {
  if (err instanceof Error) return err.message;
  return typeof err === "string" ? err : String(err);
}

// ── 文件夹操作 Hook（带 Toast 反馈） ──────────────────────────

export function useFolderActions() {
  const { t } = useI18n();
  const toast = useToast();

  /** Open the downloads folder (or `path`) and report where it opened. */
  const openFolder = useCallback(
    async (path?: string | null): Promise<string | null> => {
      if (!isTauri()) {
        toast.info(t("common.desktop_only"));
        return null;
      }
      try {
        const opened = await openOutputFolder(path);
        toast.success(t("common.opened_folder", { path: opened }));
        return opened;
      } catch (err) {
        toast.error(t("common.open_folder_failed", { detail: errorText(err) }));
        return null;
      }
    },
    [t, toast],
  );

  /** Select `path` inside Finder / Explorer. */
  const revealFile = useCallback(
    async (path: string | null | undefined): Promise<void> => {
      if (!path) return;
      if (!isTauri()) {
        toast.info(t("common.desktop_only"));
        return;
      }
      try {
        const shown = await revealPath(path);
        toast.success(t("common.revealed", { path: shown }));
      } catch (err) {
        toast.error(t("common.reveal_failed", { detail: errorText(err) }));
      }
    },
    [t, toast],
  );

  return { openFolder, revealFile };
}
