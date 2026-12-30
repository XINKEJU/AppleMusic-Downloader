"use client";

import { useCallback } from "react";
import { isTauri, tauriInvoke } from "./service";
import { useI18n } from "./i18n";
import { useToast } from "./components/Toast";

// ── 事件与存储键 ──────────────────────────────────────────────

export const NAVIGATE_EVENT = "amdl-navigate";
export const MENU_EVENT = "amdl-menu";
export const IMPORT_URLS_EVENT = "amdl-import-urls";
/** Cross-page notice shown by the download page after a menu-triggered import. */
export const IMPORT_NOTICE_KEY = "amdl_import_notice";
/** Shared with the download page: unsent link lines. */
export const PENDING_URLS_KEY = "amdl_pending_urls";

export type DesktopPage = "download" | "library" | "queue" | "settings" | "how-to-install";

export function navigateTo(page: DesktopPage): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent<string>(NAVIGATE_EVENT, { detail: page }));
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

export async function writeTextFile(path: string, content: string): Promise<string> {
  return tauriInvoke<string>("write_text_file", { path, content });
}

/** Refresh the native macOS menu labels for the active UI language. */
export async function setMenuLocale(locale: string): Promise<void> {
  if (!isTauri()) return;
  try {
    await tauriInvoke("set_menu_locale", { locale: locale === "zh" ? "zh-CN" : "en-US" });
  } catch {
    /* menu refresh is best-effort */
  }
}

// ── 链接提取与合并（纯函数） ──────────────────────────────────

const APPLE_MUSIC_URL_RE = /(?:https?:\/\/)?music\.apple\.com\/[^\s"'<>]+/gi;
const TRAILING_PUNCTUATION_RE = /[),.;\]}]+$/;

/**
 * Extract Apple Music links from arbitrary text: plain TXT lines, CSV rows
 * (quoted cells included), M3U/M3U8 playlists and prose. Comments (`#EXTM3U`,
 * `#EXTINF`, …) are ignored; duplicates are removed while order is preserved.
 */
export function extractAppleMusicLinks(text: string): string[] {
  if (!text) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    const matches = line.match(APPLE_MUSIC_URL_RE);
    if (!matches) continue;
    for (const match of matches) {
      let url = match.replace(TRAILING_PUNCTUATION_RE, "").replace(/["']+$/, "");
      if (!url) continue;
      if (!/^https?:\/\//i.test(url)) url = `https://${url}`;
      url = url.replace(/^https?:\/\/music\.apple\.com/i, (scheme) => scheme.toLowerCase());
      if (seen.has(url)) continue;
      seen.add(url);
      out.push(url);
    }
  }
  return out;
}

export function splitLinkLines(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

/** Merge incoming links into an existing newline list, keeping order and de-duplicating. */
export function mergeLinkText(
  existing: string,
  incoming: string[],
): { text: string; added: number; total: number } {
  const lines = splitLinkLines(existing);
  const seen = new Set(lines);
  let added = 0;
  for (const item of incoming) {
    const url = item.trim();
    if (!url || seen.has(url)) continue;
    seen.add(url);
    lines.push(url);
    added += 1;
  }
  return { text: lines.join("\n"), added, total: lines.length };
}

export function linksToM3u8(urls: string[]): string {
  return ["#EXTM3U", "#PLAYLIST:Apple Music Downloader", ...urls, ""].join("\n");
}

export function linksToText(urls: string[]): string {
  return [...urls, ""].join("\n");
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

/**
 * Save the link list as `.m3u8` or `.txt`. In the desktop app this uses the
 * native save dialog + `write_text_file`; in a browser it falls back to a
 * regular file download, so the button still does something useful.
 */
export async function saveLinkFile(
  kind: "m3u8" | "txt",
  urls: string[],
): Promise<{ path: string; browser: boolean } | null> {
  const date = new Date().toISOString().slice(0, 10);
  const filename = `apple-music-links-${date}.${kind}`;
  const content = kind === "m3u8" ? linksToM3u8(urls) : linksToText(urls);
  if (isTauri()) {
    const target = await pickSavePath(filename, [kind]);
    if (!target) return null;
    const path = await writeTextFile(target, content);
    return { path, browser: false };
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
