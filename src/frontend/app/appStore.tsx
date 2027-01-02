"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useClientSnapshot } from "./clientEnv";
import { clearSnapshot, readSnapshot, writeSnapshot } from "./snapshotStore";
import {
  ACCOUNT_CHANGED_EVENT,
  DEFAULT_FORM,
  apiUrl,
  fetchAccount,
  type AccountStatus,
  type FormState,
  type NativeStatus,
  type TaskInfo,
} from "./service";

const ACCOUNT_RETRY_DELAY_MS = 2500;
const ACCOUNT_MAX_RETRIES = 3;
const ACCOUNT_SNAPSHOT_MAX_AGE = 30 * 24 * 3600 * 1000;
const TASKS_SNAPSHOT_MAX_AGE = 6 * 3600 * 1000;
const NATIVE_SNAPSHOT_MAX_AGE = 12 * 3600 * 1000;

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
  /** Shared task list for sidebar badge and queue page (one `/api/tasks` call). */
  tasks: TaskInfo[];
  refreshTasks: () => Promise<TaskInfo[]>;
  /** Shared native-lite runtime status. */
  nativeStatus: NativeStatus | null;
  refreshNativeStatus: () => Promise<void>;
  /** Timestamp of the newest snapshot or successful sync. */
  syncedAt: number | null;
  /** True when the last background refresh failed and cached data is shown. */
  offline: boolean;
}

const AppStoreContext = createContext<AppStoreValue | null>(null);

export function useAppStore(): AppStoreValue {
  const ctx = useContext(AppStoreContext);
  if (!ctx) throw new Error("useAppStore must be used inside <AppStoreProvider>");
  return ctx;
}

/** Single application store with offline-first snapshots for every page. */
export function AppStoreProvider({ children }: { children: ReactNode }) {
  // Snapshots are visible immediately after hydration, before any network call
  // resolves. The server render always uses the deterministic fallback.
  const settingsSnap = useClientSnapshot(() => readSnapshot<FormState>("settings"), () => null);
  const cookiesKey = settingsSnap?.data?.cookies_path;
  const accountSnap = useClientSnapshot(
    () => readSnapshot<AccountStatus>("account", { key: cookiesKey, maxAgeMs: ACCOUNT_SNAPSHOT_MAX_AGE }),
    () => null,
  );
  const tasksSnap = useClientSnapshot(
    () => readSnapshot<TaskInfo[]>("tasks", { maxAgeMs: TASKS_SNAPSHOT_MAX_AGE }),
    () => null,
  );
  const nativeSnap = useClientSnapshot(
    () => readSnapshot<NativeStatus>("native", { maxAgeMs: NATIVE_SNAPSHOT_MAX_AGE }),
    () => null,
  );

  const [liveSettings, setLiveSettings] = useState<FormState | null>(null);
  const [liveAccount, setLiveAccount] = useState<AccountStatus | null>(null);
  const [liveTasks, setLiveTasks] = useState<TaskInfo[] | null>(null);
  const [liveNative, setLiveNative] = useState<NativeStatus | null>(null);
  const [liveSyncedAt, setLiveSyncedAt] = useState<number | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [offline, setOffline] = useState(false);
  const dirtyRef = useRef(false);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Incremented whenever a login/logout invalidates an in-flight retry loop.
  const accountGenerationRef = useRef(0);
  const accountInFlightRef = useRef<Promise<AccountStatus> | null>(null);

  const settings = useMemo(
    () => liveSettings ?? { ...DEFAULT_FORM, ...(settingsSnap?.data ?? {}), urls: "" },
    [liveSettings, settingsSnap],
  );
  const account = liveAccount ?? accountSnap?.data ?? null;
  const tasks = liveTasks ?? tasksSnap?.data ?? [];
  const nativeStatus = liveNative ?? nativeSnap?.data ?? null;
  const syncedAt = liveSyncedAt ?? settingsSnap?.saved_at ?? accountSnap?.saved_at ?? null;

  const refreshSettings = useCallback(async () => {
    try {
      const res = await fetch(apiUrl("/api/settings"));
      const data = await res.json();
      if (data && typeof data === "object" && Object.keys(data).length > 0) {
        const next = { ...DEFAULT_FORM, ...data, urls: "" };
        setLiveSettings(next);
        writeSnapshot("settings", next);
        setOffline(false);
        setLiveSyncedAt(Date.now());
      }
    } catch {
      setOffline(true);
      /* keep cached settings when offline */
    } finally {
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
      if (generation === accountGenerationRef.current) {
        setLiveAccount(status);
        setLiveSyncedAt(Date.now());
        if (status.logged_in) {
          writeSnapshot("account", status, status.cookies_path);
          setOffline(false);
        } else {
          clearSnapshot("account");
          if (status.reason === "backend_unreachable") setOffline(true);
        }
      }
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
    setLiveAccount(status);
    if (status.logged_in) {
      writeSnapshot("account", status, status.cookies_path);
    } else {
      clearSnapshot("account");
    }
  }, []);

  const refreshTasks = useCallback(async (): Promise<TaskInfo[]> => {
    try {
      const res = await fetch(apiUrl("/api/tasks"));
      if (!res.ok) throw new Error(String(res.status));
      const data = (await res.json()) as { tasks?: TaskInfo[] };
      const list = Array.isArray(data.tasks) ? data.tasks : [];
      setLiveTasks(list);
      writeSnapshot("tasks", list);
      setOffline(false);
      setLiveSyncedAt(Date.now());
      return list;
    } catch {
      setOffline(true);
      return [];
    }
  }, []);

  const refreshNativeStatus = useCallback(async () => {
    try {
      const res = await fetch(apiUrl("/api/native/status"));
      if (!res.ok) return;
      const data = (await res.json()) as NativeStatus;
      setLiveNative(data);
      writeSnapshot("native", data);
    } catch {
      /* keep cached native status */
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    void Promise.resolve().then(() => {
      if (cancelled) return;
      void refreshSettings();
      void refreshAccount();
      void refreshTasks();
      void refreshNativeStatus();
    });
    return () => {
      cancelled = true;
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    };
  }, [refreshAccount, refreshNativeStatus, refreshSettings, refreshTasks]);

  // A login/logout on another page may update cookies_path in settings.json;
  // invalidate any stale account retry loop before re-fetching.
  useEffect(() => {
    const onAccount = () => {
      accountGenerationRef.current += 1;
      void refreshSettings();
      void refreshAccount();
      void refreshTasks();
    };
    window.addEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
    return () => window.removeEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
  }, [refreshAccount, refreshSettings, refreshTasks]);

  const updateSetting = useCallback(
    (key: keyof FormState, value: FormState[keyof FormState]) => {
      dirtyRef.current = true;
      const base = liveSettings ?? { ...DEFAULT_FORM, ...(settingsSnap?.data ?? {}), urls: "" };
      const next = { ...base, [key]: value };
      setLiveSettings(next);
      writeSnapshot("settings", next);
    },
    [liveSettings, settingsSnap],
  );

  // Debounced settings persistence: only user edits are POSTed, never a
  // startup read. Legacy `urls` is never written to disk.
  useEffect(() => {
    if (!dirtyRef.current) return;
    if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    saveTimerRef.current = setTimeout(() => {
      const { urls: _unused, ...rest } = settings;
      void _unused;
      void fetch(apiUrl("/api/settings"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(rest),
      })
        .then(() => {
          dirtyRef.current = false;
        })
        .catch(() => {});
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
        tasks,
        refreshTasks,
        nativeStatus,
        refreshNativeStatus,
        syncedAt,
        offline,
      }}
    >
      {children}
    </AppStoreContext.Provider>
  );
}
