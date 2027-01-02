"use client";

import { createContext, useContext, useCallback, useEffect, type ReactNode } from "react";
import { createPersistedStore } from "./clientEnv";
import { useAppStore } from "./appStore";

type Theme = "dark" | "light";

interface ThemeContextValue {
  theme: Theme;
  setTheme: (t: Theme) => void;
  toggle: () => void;
}

const themeStore = createPersistedStore<Theme>(
  "amdl_theme",
  "dark",
  (value): value is Theme => value === "light" || value === "dark",
);

const ThemeContext = createContext<ThemeContextValue>({
  theme: "dark",
  setTheme: () => {},
  toggle: () => {},
});

export function useTheme() {
  return useContext(ThemeContext);
}

export function ThemeProvider({ children }: { children: ReactNode }) {
  // Always start from the server default so hydration matches; the stored
  // preference is switched in immediately after hydration via an external
  // store (the inline script in layout.tsx already sets `data-theme` before
  // first paint to avoid a flash).
  const theme = themeStore.useValue();
  const setStoredTheme = themeStore.useSetter();

  const { settings, updateSetting } = useAppStore();

  // Follow the shared settings store instead of issuing a separate
  // `/api/settings` request on mount.
  useEffect(() => {
    if (settings.theme === "light" || settings.theme === "dark") {
      themeStore.set(settings.theme);
    }
  }, [settings.theme]);

  const setTheme = useCallback((t: Theme) => {
    setStoredTheme(t);
    updateSetting("theme", t);
  }, [setStoredTheme, updateSetting]);

  const toggle = useCallback(() => {
    setTheme(theme === "dark" ? "light" : "dark");
  }, [theme, setTheme]);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  return (
    <ThemeContext.Provider value={{ theme, setTheme, toggle }}>
      {children}
    </ThemeContext.Provider>
  );
}
