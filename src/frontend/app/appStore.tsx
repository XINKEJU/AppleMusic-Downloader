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
import {
  ACCOUNT_CHANGED_EVENT,
  DEFAULT_FORM,
  apiUrl,
  fetchAccount,
  type AccountStatus,
  type FormState,
} from "./service";

const ACCOUNT_RETRY_DELAY_MS = 2500;
const ACCOUNT_MAX_RETRIES = 3;

interface AppStoreValue {
  /** Persisted backend settings shared across all pages. */
  settings: FormState;
  loaded: boolean;
  /** Update one setting; changes are debounced and POSTed to `/api/settings`. */
  updateSetting: (key: keyof FormState, value: FormState[keyof FormState]) => void;
  refreshSettings: () => Promise<void>;
  /** Single shared Apple ID account status for sidebar and library. */
  account: AccountStatus | null;
  /** Refresh the account status with bounded backoff on transient failures. */
  refreshAccount: () => Promise<AccountStatus>;
  /** Apply an account status immediately (e.g. after logout). */
  setAccountStatus: (status: AccountStatus) => void;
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
  const [account, setAccount] = useState<AccountStatus | null>(null);
  const accountInFlightRef = useRef<Promise<AccountStatus> | null>(null);
  // Incremented whenever a login/logout invalidates an in-flight retry loop.
  const accountGenerationRef = useRef(0);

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

  // Deduplicate concurrent callers and hold back transient negative results
  // until bounded backoff retries finish. This prevents a startup race (where
  // `/api/account` is hit before backend warm-up completes) from permanently
  // sticking the sidebar on "not logged in" while the library page shows the
  // real, valid session.
  const refreshAccount = useCallback((): Promise<AccountStatus> => {
    if (accountInFlightRef.current) return accountInFlightRef.current;
    const generation = ++accountGenerationRef.current;
    const run = (async () => {
      let status = await fetchAccount();
      for (let attempt = 0; attempt < ACCOUNT_MAX_RETRIES; attempt++) {
        const retryable = status.logged_in
          ? status.cached === true
          : status.cached === true ||
            status.reason === "backend_unreachable" ||
            status.reason === "invalid_cookies";
        if (!retryable || generation !== accountGenerationRef.current) break;
        await new Promise((resolve) => setTimeout(resolve, ACCOUNT_RETRY_DELAY_MS));
        if (generation !== accountGenerationRef.current) break;
        status = await fetchAccount();
      }
      if (generation === accountGenerationRef.current) setAccount(status);
      return status;
    })();
    accountInFlightRef.current = run;
    void run.finally(() => {
      if (accountInFlightRef.current === run) accountInFlightRef.current = null;
    });
    return run;
  }, []);

  const setAccountStatus = useCallback((status: AccountStatus) => {
    accountGenerationRef.current += 1;
    setAccount(status);
  }, []);

  useEffect(() => {
    let cancelled = false;
    void Promise.resolve().then(() => {
      if (!cancelled) {
        void refreshSettings();
        void refreshAccount();
      }
    });
    return () => {
      cancelled = true;
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    };
  }, [refreshAccount, refreshSettings]);

  // A login/logout on another page may update cookies_path in settings.json;
  // invalidate any stale account retry loop before re-fetching.
  useEffect(() => {
    const onAccount = () => {
      accountGenerationRef.current += 1;
      void refreshSettings();
      void refreshAccount();
    };
    window.addEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
    return () => window.removeEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
  }, [refreshAccount, refreshSettings]);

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
      value={{
        settings,
        loaded,
        updateSetting,
        refreshSettings,
        account,
        refreshAccount,
        setAccountStatus,
      }}
    >
      {children}
    </AppStoreContext.Provider>
  );
}
