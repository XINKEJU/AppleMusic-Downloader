"use client";

import { useEffect, useRef } from "react";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";
import { usePlayer } from "../player";
import { useToast } from "./Toast";
import {
  MENU_EVENT,
  IMPORT_URLS_EVENT,
  IMPORT_NOTICE_KEY,
  PENDING_URLS_KEY,
  setMenuLocale,
  navigateTo,
  mergeLinkText,
  extractAppleMusicLinks,
  pickImportFile,
  useFolderActions,
  type DesktopPage,
} from "../desktop";

/**
 * Invisible bridge that connects the native macOS menu bar to the React app:
 * menu clicks arrive as `amdl-menu` CustomEvents (dispatched by the Tauri
 * shell) and are routed to navigation, the player, theme, folder opening and
 * link importing. It also keeps the native menu labels in sync with the UI
 * language.
 */
export default function DesktopBridge({ active }: { active: DesktopPage }) {
  const { t, locale } = useI18n();
  const { toggle: toggleTheme } = useTheme();
  const player = usePlayer();
  const toast = useToast();
  const { openFolder } = useFolderActions();

  const activeRef = useRef<DesktopPage>(active);
  activeRef.current = active;

  // Always route menu events through the latest render's handlers, but keep
  // the window listener registered exactly once (player state ticks often).
  const handlerRef = useRef<(action: string) => void>(() => {});

  handlerRef.current = (action: string) => {
    switch (action) {
      case "open_downloads":
        void openFolder();
        break;
      case "new_download":
        navigateTo("download");
        break;
      case "library":
        navigateTo("library");
        break;
      case "queue":
        navigateTo("queue");
        break;
      case "settings":
        navigateTo("settings");
        break;
      case "install_guide":
        navigateTo("how-to-install");
        break;
      case "play_pause":
        player.toggle();
        break;
      case "previous":
        player.prev();
        break;
      case "next":
        player.next();
        break;
      case "toggle_lyrics":
        if (player.hasLyrics) player.setLyricsOpen(!player.lyricsOpen);
        break;
      case "toggle_theme":
        toggleTheme();
        break;
      case "import_urls":
        void handleImportFromMenu();
        break;
      default:
        break;
    }
  };

  async function handleImportFromMenu() {
    try {
      const file = await pickImportFile();
      if (!file) return;
      const links = extractAppleMusicLinks(file.content);
      if (links.length === 0) {
        toast.error(t("download.import_empty"));
        return;
      }
      let existing = "";
      try {
        existing = sessionStorage.getItem(PENDING_URLS_KEY) || "";
      } catch {
        /* ignore */
      }
      const merged = mergeLinkText(existing, links);
      try {
        sessionStorage.setItem(PENDING_URLS_KEY, merged.text);
      } catch {
        /* ignore */
      }
      if (merged.added > 0) {
        toast.success(t("download.import_done", { count: merged.added }));
      } else {
        toast.info(t("download.import_none_new", { count: links.length - merged.added }));
      }
      if (activeRef.current === "download") {
        // The download page is already mounted: let it pick up the merged text.
        window.dispatchEvent(
          new CustomEvent(IMPORT_URLS_EVENT, { detail: { text: merged.text } }),
        );
      } else {
        // Navigating mounts the download page, so leave it a notice to toast.
        try {
          sessionStorage.setItem(
            IMPORT_NOTICE_KEY,
            JSON.stringify({ added: merged.added, found: links.length }),
          );
        } catch {
          /* ignore */
        }
        navigateTo("download");
      }
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      toast.error(t("download.import_failed", { detail }));
    }
  }

  useEffect(() => {
    const onMenu = (event: Event) => {
      const detail = (event as CustomEvent<string>).detail;
      if (typeof detail === "string" && detail) handlerRef.current(detail);
    };
    window.addEventListener(MENU_EVENT, onMenu);
    return () => window.removeEventListener(MENU_EVENT, onMenu);
  }, []);

  // Rebuild the native menu whenever the UI language changes.
  useEffect(() => {
    void setMenuLocale(locale);
  }, [locale]);

  return null;
}
