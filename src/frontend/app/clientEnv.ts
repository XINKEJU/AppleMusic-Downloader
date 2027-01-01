"use client";

import { useCallback, useSyncExternalStore } from "react";

const noopSubscribe = () => () => {};

/**
 * Hydration-safe "has the client mounted?" gate. Replaces the classic
 * `useState(false)` + `useLayoutEffect(() => setMounted(true))` pattern that
 * React 19's `react-hooks/set-state-in-effect` rule rejects.
 */
export function useMounted(): boolean {
  return useSyncExternalStore(noopSubscribe, () => true, () => false);
}

/** Read a client-only snapshot while keeping SSR/hydration deterministic. */
export function useClientSnapshot<T>(getSnapshot: () => T, getServerSnapshot: () => T): T {
  return useSyncExternalStore(noopSubscribe, getSnapshot, getServerSnapshot);
}

/**
 * External store backed by localStorage. `useSyncExternalStore` gives a
 * deterministic server snapshot during hydration and switches to the persisted
 * value immediately afterwards, without calling setState inside an effect.
 */
export function createPersistedStore<T extends string>(
  key: string,
  fallback: T,
  isValid: (value: string) => value is T,
) {
  const listeners = new Set<() => void>();

  const read = (): T => {
    if (typeof window === "undefined") return fallback;
    try {
      const raw = window.localStorage.getItem(key);
      if (raw !== null && isValid(raw)) return raw;
    } catch {
      /* ignore */
    }
    return fallback;
  };

  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };

  const set = (value: T) => {
    try {
      window.localStorage.setItem(key, value);
    } catch {
      /* ignore */
    }
    listeners.forEach((listener) => listener());
  };

  const useValue = () => useSyncExternalStore(subscribe, read, () => fallback);
  const useSetter = () => useCallback((value: T) => set(value), []);

  return { useValue, useSetter, set };
}
