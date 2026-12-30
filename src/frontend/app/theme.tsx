"use client";

import { createContext, useContext, useState, useCallback, useEffect, type ReactNode } from "react";
import { apiUrl } from "./service";

type Theme = "dark" | "light";

interface ThemeContextValue {
  theme: Theme;
  setTheme: (t: Theme) => void;
  toggle: () => void;
}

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
  // preference is applied after mount (the inline script in layout.tsx
  // already sets `data-theme` before first paint to avoid a flash).
  const [theme, setThemeState] = useState<Theme>("dark");

  // 启动时恢复 theme：先读 localStorage，再以后端设置为准
  useEffect(() => {
    if (typeof window === "undefined") return;
    let stored: Theme = "dark";
    try {
      const raw = localStorage.getItem("amdl_theme");
      if (raw === "light" || raw === "dark") stored = raw;
    } catch {
      /* ignore */
    }
    setThemeState(stored);
    let cancelled = false;
    fetch(apiUrl("/api/settings"))
      .then((r) => r.json())
      .then((data) => {
        if (cancelled) return;
        if (data?.theme === "light" || data?.theme === "dark") {
          setThemeState(data.theme);
          try {
            localStorage.setItem("amdl_theme", data.theme);
          } catch {
            /* ignore */
          }
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  const setTheme = useCallback((t: Theme) => {
    setThemeState(t);
    try {
      localStorage.setItem("amdl_theme", t);
    } catch {
      /* ignore */
    }
    fetch(apiUrl("/api/settings"), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ theme: t }),
    }).catch(() => {});
  }, []);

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