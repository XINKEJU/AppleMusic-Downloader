"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { ACCOUNT_CHANGED_EVENT, DEFAULT_FORM, apiUrl, type FormState } from "./service";

interface AppStoreValue {
  /** Persisted backend settings shared across all pages. */
  settings: FormState;
  loaded: boolean;
  /** Update one setting; changes are debounced and POSTed to `/api/settings`. */
  updateSetting: (key: keyof FormState, value: FormState[keyof FormState]) => void;
  refreshSettings: () => Promise<void>;
}

const AppStoreContext = createContext<AppStoreValue | null>(null);

export function useAppStore(): AppStoreValue {
  const ctx = useContext(AppStoreContext);
  if (!ctx) throw new Error("useAppStore must be used inside <AppStoreProvider>");
  return ctx;
}

/** Single application store for backend settings. */
export function AppStoreProvider({ children }: { children: ReactNode }) {
  const [settings, setSettings] = useState<FormState>(DEFAULT_FORM);
  const [loaded, setLoaded] = useState(false);
  const loadedRef = useRef(false);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const refreshSettings = useCallback(async () => {
    try {
      const res = await fetch(apiUrl("/api/settings"));
      const data = await res.json();
      if (data && typeof data === "object" && Object.keys(data).length > 0) {
        setSettings({ ...DEFAULT_FORM, ...data, urls: "" });
      }
    } catch {
      /* keep current settings when offline */
    } finally {
      loadedRef.current = true;
      setLoaded(true);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    void Promise.resolve().then(() => {
      if (!cancelled) void refreshSettings();
    });
    return () => {
      cancelled = true;
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    };
  }, [refreshSettings]);

  // A login/logout on another page may update cookies_path in settings.json.
  useEffect(() => {
    const onAccount = () => { void refreshSettings(); };
    window.addEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
    return () => window.removeEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
  }, [refreshSettings]);

  const updateSetting = useCallback(
    (key: keyof FormState, value: FormState[keyof FormState]) => {
      setSettings((prev) => ({ ...prev, [key]: value }));
    },
    [],
  );

  // Debounced settings persistence: legacy `urls` is never written to disk.
  useEffect(() => {
    if (!loadedRef.current) return;
    if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    saveTimerRef.current = setTimeout(() => {
      const { urls: _unused, ...rest } = settings;
      void _unused;
      fetch(apiUrl("/api/settings"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(rest),
      }).catch(() => {});
    }, 300);
    return () => {
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    };
  }, [settings]);

  return (
    <AppStoreContext.Provider
      value={{ settings, loaded, updateSetting, refreshSettings }}
    >
      {children}
    </AppStoreContext.Provider>
  );
}
