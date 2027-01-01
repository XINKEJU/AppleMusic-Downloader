"use client";

import { createContext, useContext, useCallback, useEffect, type ReactNode } from "react";
import { createPersistedStore } from "./clientEnv";
import { apiUrl } from "./service";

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

  // 启动时以后端设置为准
  useEffect(() => {
    let cancelled = false;
    fetch(apiUrl("/api/settings"))
      .then((r) => r.json())
      .then((data) => {
        if (cancelled) return;
        if (data?.theme === "light" || data?.theme === "dark") {
          themeStore.set(data.theme);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  const setTheme = useCallback((t: Theme) => {
    setStoredTheme(t);
    fetch(apiUrl("/api/settings"), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ theme: t }),
    }).catch(() => {});
  }, [setStoredTheme]);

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
