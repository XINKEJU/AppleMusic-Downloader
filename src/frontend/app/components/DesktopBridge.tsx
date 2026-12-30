"use client";

import { useEffect, useRef } from "react";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";
import { usePlayer } from "../player";
import { useToast } from "./Toast";
import { useAppStore } from "../appStore";
import {
  MENU_ACTION,
  MENU_EVENT,
  navigateTo,
  pickImportFile,
  setMenuLocale,
  setMenuState,
  useFolderActions,
  type DesktopPage,
  type MenuAction,
} from "../desktop";

/**
 * Invisible bridge connecting the native macOS menu bar to the React app.
 * Menu clicks arrive as `amdl-menu` CustomEvents (dispatched by the Tauri
 * shell) and are routed through `MENU_ACTION` to navigation, player, theme,
 * folder opening and link importing. The native menu labels and playback item
 * enabled states stay in sync with the app state.
 */
export default function DesktopBridge({ active }: { active: DesktopPage }) {
  const { t, locale } = useI18n();
  const { toggle: toggleTheme } = useTheme();
  const player = usePlayer();
  const toast = useToast();
  const { openFolder } = useFolderActions();
  const { importFromText } = useAppStore();

  const activeRef = useRef<DesktopPage>(active);
  activeRef.current = active;

  const handlerRef = useRef<(action: string) => void>(() => {});

  handlerRef.current = (action: string) => {
    switch (action) {
      case MENU_ACTION.OPEN_DOWNLOADS:
        void openFolder();
        break;
      case MENU_ACTION.NEW_DOWNLOAD:
        navigateTo("download");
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
      case MENU_ACTION.IMPORT_URLS:
        void handleImportFromMenu();
        break;
      default:
        if (process.env.NODE_ENV === "development") {
          console.warn("[amdl] unknown native menu action:", action);
        }
        break;
    }
  };

  async function handleImportFromMenu() {
    try {
      const file = await pickImportFile();
      if (!file) return;
      const result = importFromText(file.content);
      if (result && result.added > 0 && activeRef.current !== "download") {
        navigateTo("download");
      }
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      toast.error(t("download.import_failed", { detail }));
    }
  }

  useEffect(() => {
    const onMenu = (event: Event) => {
      const detail = (event as CustomEvent<MenuAction | string>).detail;
      if (typeof detail === "string" && detail) handlerRef.current(detail);
    };
    window.addEventListener(MENU_EVENT, onMenu);
    return () => window.removeEventListener(MENU_EVENT, onMenu);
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
