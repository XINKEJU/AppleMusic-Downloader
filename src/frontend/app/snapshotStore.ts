"use client";

/**
 * Versioned localStorage snapshots for offline-first startup.
 *
 * Each snapshot records when it was written and (optionally) the account key it
 * belongs to, so cached data is never shown after switching cookies or across
 * an app schema change. Reads are pure and hydration-safe: callers pair them
 * with `useClientSnapshot` so the server render stays deterministic.
 */

const SNAPSHOT_VERSION = 1;
const PREFIX = "amdl_snap_v1_";

export interface Snapshot<T> {
  version: number;
  saved_at: number;
  key?: string;
  data: T;
}

export function snapshotKey(name: string): string {
  return `${PREFIX}${name}`;
}

export function readSnapshot<T>(
  name: string,
  opts?: { key?: string; maxAgeMs?: number },
): Snapshot<T> | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(snapshotKey(name));
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<Snapshot<T>>;
    if (parsed.version !== SNAPSHOT_VERSION) return null;
    if (typeof parsed.saved_at !== "number") return null;
    if (opts?.key && parsed.key !== opts.key) return null;
    if (opts?.maxAgeMs && Date.now() - parsed.saved_at > opts.maxAgeMs) return null;
    if (parsed.data === undefined || parsed.data === null) return null;
    return parsed as Snapshot<T>;
  } catch {
    return null;
  }
}

export function writeSnapshot<T>(name: string, data: T, key?: string): void {
  if (typeof window === "undefined") return;
  const payload: Snapshot<T> = {
    version: SNAPSHOT_VERSION,
    saved_at: Date.now(),
    ...(key ? { key } : {}),
    data,
  };
  try {
    window.localStorage.setItem(snapshotKey(name), JSON.stringify(payload));
  } catch {
    /* quota exceeded — in-memory state still works */
  }
}

export function clearSnapshot(name: string): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.removeItem(snapshotKey(name));
  } catch {
    /* ignore */
  }
}

export function clearAllSnapshots(): void {
  if (typeof window === "undefined") return;
  try {
    const keys: string[] = [];
    for (let i = 0; i < window.localStorage.length; i++) {
      const k = window.localStorage.key(i);
      if (k && k.startsWith(PREFIX)) keys.push(k);
    }
    keys.forEach((k) => window.localStorage.removeItem(k));
  } catch {
    /* ignore */
  }
}
