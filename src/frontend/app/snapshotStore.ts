"use client";

/**
 * Versioned localStorage snapshots for offline-first startup.
 *
 * Each snapshot records when it was written and (optionally) the account key it
 * belongs to, so cached data is never shown after switching cookies or across
 * an app schema change. Reads are pure and hydration-safe: callers pair them
 * with `useClientSnapshot` so the server render stays deterministic.
 *
 * Parsed results are memoized by their raw storage string so repeated
 * `getSnapshot` calls return the exact same object reference (required by
 * `useSyncExternalStore`).
 */

const SNAPSHOT_VERSION = 1;
const PREFIX = "amdl_snap_v1_";

export interface Snapshot<T> {
  version: number;
  saved_at: number;
  key?: string;
  data: T;
}

const memo = new Map<string, { raw: string; value: Snapshot<unknown> }>();

export function snapshotKey(name: string): string {
  return `${PREFIX}${name}`;
}

export function readSnapshot<T>(
  name: string,
  opts?: { key?: string; maxAgeMs?: number },
): Snapshot<T> | null {
  if (typeof window === "undefined") return null;
  const storageKey = snapshotKey(name);
  try {
    const raw = window.localStorage.getItem(storageKey);
    if (!raw) {
      memo.delete(storageKey);
      return null;
    }
    const memoKey = `${storageKey}|${opts?.key ?? ""}|${opts?.maxAgeMs ?? 0}`;
    const hit = memo.get(memoKey);
    if (hit && hit.raw === raw) return hit.value as Snapshot<T>;
    const parsed = JSON.parse(raw) as Partial<Snapshot<T>>;
    let value: Snapshot<T> | null = null;
    if (parsed.version === SNAPSHOT_VERSION && typeof parsed.saved_at === "number") {
      if (!opts?.key || parsed.key === opts.key) {
        if (!opts?.maxAgeMs || Date.now() - parsed.saved_at <= opts.maxAgeMs) {
          if (parsed.data !== undefined && parsed.data !== null) {
            value = parsed as Snapshot<T>;
          }
        }
      }
    }
    memo.set(memoKey, { raw, value: value as Snapshot<unknown> });
    return value;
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
  const storageKey = snapshotKey(name);
  for (const k of memo.keys()) {
    if (k === storageKey || k.startsWith(`${storageKey}|`)) memo.delete(k);
  }
  try {
    window.localStorage.setItem(storageKey, JSON.stringify(payload));
  } catch {
    /* quota exceeded — in-memory state still works */
  }
}

export function clearSnapshot(name: string): void {
  if (typeof window === "undefined") return;
  const storageKey = snapshotKey(name);
  for (const k of memo.keys()) {
    if (k === storageKey || k.startsWith(`${storageKey}|`)) memo.delete(k);
  }
  try {
    window.localStorage.removeItem(storageKey);
  } catch {
    /* ignore */
  }
}

export function clearAllSnapshots(): void {
  if (typeof window === "undefined") return;
  memo.clear();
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
