/**
 * Pure library view helpers: persisted view/cache parsing, formatting and
 * deterministic artwork gradients. Directly unit-testable without React.
 */

import type { LibrarySong } from "./service";

export type SortKey = "default" | "title" | "artist" | "album" | "duration";
export type SortDir = "asc" | "desc";
export type Mode = "library" | "catalog";

export const PAGE_SIZE = 100;
/** Songs requested per catalog search page (server fetches 25-item Apple chunks). */
export const CATALOG_PAGE_SIZE = 50;
export const VIEW_KEY = "amdl_library_view_v1";
export const LIB_CACHE_KEY = "amdl_library_cache_v1";
export const SORT_KEYS: SortKey[] = ["default", "title", "artist", "album", "duration"];

export interface SavedView {
  mode?: Mode;
  search?: string;
  catalogQuery?: string;
  sortBy?: SortKey;
  sortDir?: SortDir;
  selected?: string[];
  catalogSelected?: string[];
}

export interface LibraryCache {
  songs: LibrarySong[];
  storefront: string;
}

export function readView(): SavedView {
  if (typeof window === "undefined") return {};
  try {
    const raw = localStorage.getItem(VIEW_KEY);
    if (!raw) return {};
    const data = JSON.parse(raw) as SavedView;
    return data && typeof data === "object" ? data : {};
  } catch {
    return {};
  }
}

let libraryCacheMemo: { raw: string; value: LibraryCache } | null = null;

/** Last successfully loaded library, shown instantly on next visit. */
export function readLibraryCache(): LibraryCache | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = localStorage.getItem(LIB_CACHE_KEY);
    if (!raw) {
      libraryCacheMemo = null;
      return null;
    }
    if (libraryCacheMemo && libraryCacheMemo.raw === raw) return libraryCacheMemo.value;
    const data = JSON.parse(raw) as Partial<LibraryCache>;
    if (!Array.isArray(data.songs)) return null;
    const value: LibraryCache = {
      songs: data.songs,
      storefront: typeof data.storefront === "string" ? data.storefront : "",
    };
    libraryCacheMemo = { raw, value };
    return value;
  } catch {
    return null;
  }
}

export function writeLibraryCache(cache: LibraryCache): void {
  try {
    const raw = JSON.stringify(cache);
    localStorage.setItem(LIB_CACHE_KEY, raw);
    libraryCacheMemo = { raw, value: cache };
  } catch {
    /* quota exceeded — in-memory list still works */
  }
}

export function clearLibraryCache(): void {
  libraryCacheMemo = null;
  if (typeof window === "undefined") return;
  try {
    window.localStorage.removeItem(LIB_CACHE_KEY);
  } catch {
    /* ignore */
  }
}

export function isSortKey(value: unknown): value is SortKey {
  return typeof value === "string" && (SORT_KEYS as string[]).includes(value);
}

export function fmtTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "0:00";
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m}:${String(s).padStart(2, "0")}`;
}

export function canDownload(song: LibrarySong): boolean {
  return !!(song.catalog_id && song.url);
}

const ART_GRADIENTS = [
  "linear-gradient(145deg, #ff6482 0%, #fa233b 56%, #c20f2b 100%)",
  "linear-gradient(145deg, #ffb340 0%, #ff7a1a 56%, #d1430a 100%)",
  "linear-gradient(145deg, #bf9bff 0%, #7c5cff 56%, #4f2fd6 100%)",
  "linear-gradient(145deg, #64d2ff 0%, #0a84ff 56%, #0040dd 100%)",
  "linear-gradient(145deg, #5eead4 0%, #14b8a6 56%, #0f766e 100%)",
  "linear-gradient(145deg, #fbbf24 0%, #f59e0b 56%, #b45309 100%)",
  "linear-gradient(145deg, #f472b6 0%, #db2777 56%, #9d174d 100%)",
];

export function artGradient(song: LibrarySong): string {
  const key = `${song.id}|${song.title}`;
  let hash = 0;
  for (let i = 0; i < key.length; i++) hash = (hash * 31 + key.charCodeAt(i)) >>> 0;
  return ART_GRADIENTS[hash % ART_GRADIENTS.length];
}
