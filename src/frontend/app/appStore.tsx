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
import { useI18n } from "./i18n";
import { useToast } from "./components/Toast";
import { PENDING_URLS_KEY } from "./desktop";
import { extractAppleMusicLinks, mergeLinkText } from "./links";

interface ImportResult {
  found: number;
  added: number;
  total: number;
}

interface AppStoreValue {
  /** Persisted backend settings (shared by Download and Settings pages). */
  settings: FormState;
  loaded: boolean;
  /** Update one setting; changes are debounced and POSTed to `/api/settings`. */
  updateSetting: (key: keyof FormState, value: FormState[keyof FormState]) => void;
  refreshSettings: () => Promise<void>;
  /** Unsent Apple Music link lines; only cached to sessionStorage for crash recovery. */
  pendingUrls: string;
  setPendingUrls: (text: string) => void;
  clearPendingUrls: () => void;
  /** Extract, normalize and merge links from imported file text. */
  importFromText: (content: string) => ImportResult | null;
}

const AppStoreContext = createContext<AppStoreValue | null>(null);

export function useAppStore(): AppStoreValue {
  const ctx = useContext(AppStoreContext);
  if (!ctx) throw new Error("useAppStore must be used inside <AppStoreProvider>");
  return ctx;
}

function readPendingUrls(): string {
  if (typeof window === "undefined") return "";
  try {
    return sessionStorage.getItem(PENDING_URLS_KEY) || "";
  } catch {
    return "";
  }
}

function writePendingUrls(text: string): void {
  if (typeof window === "undefined") return;
  try {
    if (text) sessionStorage.setItem(PENDING_URLS_KEY, text);
    else sessionStorage.removeItem(PENDING_URLS_KEY);
  } catch {
    /* private browsing / storage quota */
  }
}

/** Single application store for backend settings and pending download links. */
export function AppStoreProvider({ children }: { children: ReactNode }) {
  const { t } = useI18n();
  const toast = useToast();
  const [settings, setSettings] = useState<FormState>(DEFAULT_FORM);
  const [pendingUrls, setPendingUrlsState] = useState<string>("");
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
    setPendingUrlsState(readPendingUrls());
    void refreshSettings();
    return () => {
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

  // Debounced settings persistence: only `urls` is excluded.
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

  const setPendingUrls = useCallback((text: string) => {
    setPendingUrlsState(text);
    writePendingUrls(text);
  }, []);

  const clearPendingUrls = useCallback(() => {
    setPendingUrlsState("");
    writePendingUrls("");
  }, []);

  const importFromText = useCallback(
    (content: string): ImportResult | null => {
      const links = extractAppleMusicLinks(content);
      if (links.length === 0) {
        toast.error(t("download.import_empty"));
        return null;
      }
      const merged = mergeLinkText(pendingUrls, links);
      if (merged.added === 0) {
        toast.info(t("download.import_none_new", { count: links.length }));
        return { found: links.length, added: 0, total: merged.total };
      }
      setPendingUrls(merged.text);
      toast.success(t("download.import_done", { count: merged.added }));
      return { found: links.length, added: merged.added, total: merged.total };
    },
    [pendingUrls, setPendingUrls, t, toast],
  );

  return (
    <AppStoreContext.Provider
      value={{
        settings,
        loaded,
        updateSetting,
        refreshSettings,
        pendingUrls,
        setPendingUrls,
        clearPendingUrls,
        importFromText,
      }}
    >
      {children}
    </AppStoreContext.Provider>
  );
}
