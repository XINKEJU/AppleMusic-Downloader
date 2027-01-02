"use client";

import { useState, useCallback, useEffect } from "react";
import { useClientSnapshot } from "./clientEnv";
import { readSnapshot, writeSnapshot } from "./snapshotStore";

declare global {
  interface Window {
    __AMDL_TOKEN__?: string;
  }
}

export const API_BASE = (process.env.NEXT_PUBLIC_API_URL || "").replace(/\/$/, "");

export function apiUrl(path: string): string {
  if (!API_BASE) return path;
  return `${API_BASE}${path.startsWith("/") ? "" : "/"}${path}`;
}

/**
 * URL for `<audio>` / `<img>` / other browser-initiated media requests.
 * Those elements cannot set custom headers, so the per-launch desktop token
 * is passed via the `?token=` fallback accepted by the local API server.
 */
export function mediaUrl(path: string): string {
  const url = apiUrl(path);
  if (!path.startsWith("/api/") || typeof window === "undefined") return url;
  const token = window.__AMDL_TOKEN__;
  if (!token) return url;
  return `${url}${url.includes("?") ? "&" : "?"}token=${encodeURIComponent(token)}`;
}

// ── 类型定义 ───────────────────────────────────────────────────

export interface FormState {
  urls: string;
  cookies_path: string;
  /** "native" when cookies_path is auto-synced from the bundled Apple ID sign-in. */
  cookies_source?: string;
  output_path: string;
  temp_path: string;
  ffmpeg_path: string;
  mp4box_path: string;
  nm3u8dlre_path: string;
  audio_format: string;
  codec_song: string;
  codec_music_video: string;
  download_mode: string;
  cover_format: string;
  cover_size: number;
  synced_lyrics_format: string;
  synced_lyrics_only: boolean;
  language: string;
  /** UI appearance, also mirrored to `amdl_theme` for first paint. */
  theme?: string;
  /** UI language ("zh-CN" / "en-US"), distinct from download metadata `language`. */
  ui_language?: string;
  overwrite: boolean;
  save_cover: boolean;
  save_playlist: boolean;
  no_synced_lyrics: boolean;
  template_folder_album: string;
  template_file_single_disc: string;
  max_concurrent_downloads?: number;
  wrapper_enabled?: boolean;
  wrapper_url?: string;
  wrapper_decrypt_host?: string;
  wrapper_decrypt_port?: number | string;
  native_lite_enabled?: boolean;
  native_lite_url?: string;
  native_lite_embedded?: boolean;
  native_lite_remote_url?: string;
}

export interface NativeStatus {
  configured: boolean;
  enabled: boolean;
  bundled: boolean;
  signed_in: boolean;
  endpoint: string;
  reachable: boolean;
  authenticated: boolean;
  key_capable: boolean;
  key_formats: string[];
  regions: string[];
  apple_id: string | null;
  message: string;
}

export interface WrapperStatus {
  configured: boolean;
  enabled: boolean;
  url: string | null;
  decrypt_host: string;
  decrypt_port: number;
  reachable: boolean;
  version: string | null;
  api_compatible: boolean;
  auth_state: string | null;
  playback_ready: boolean | null;
  message: string;
}

export interface TaskInfo {
  id: string;
  status: string;
  progress: Record<string, unknown>;
  parsing?: { completed: number; total: number | null; current_title: string } | null;
  error_count: number;
  message: string;
  logs: string[];
  created_at: string;
  updated_at: string;
  urls: string[];
  /** Raw output_path the task was submitted with (relative or absolute). */
  output_path?: string;
  /** Absolute output directory resolved at submission time. */
  output_dir?: string;
}

export interface HealthResponse {
  status: string;
  version: string;
}

export interface DependencyCheckItem {
  name: string;
  found: boolean;
  path?: string;
  version?: string;
}

export interface DependencyCheckResponse {
  all_ok: boolean;
  dependencies: DependencyCheckItem[];
}

export interface TaskSubmitResponse {
  task_id: string;
  status: string;
  message: string;
}

export interface TaskListResponse {
  tasks: TaskInfo[];
  total: number;
}

export interface UnsupportedCapability {
  id: string;
  label: string;
  detail: string;
}

export interface ApiInfoResponse {
  api_version: string;
  supported_codecs_song: Array<{ value: string; label: string }>;
  supported_codecs_music_video: Array<{ value: string; label: string }>;
  supported_cover_formats: Array<{ value: string; label: string }>;
  supported_download_modes: Array<{ value: string; label: string }>;
  supported_drm_backends: Array<{ value: string; label: string }>;
  supported_audio_conversion_formats: string[];
  supported_video_conversion_formats: string[];
  unsupported_capabilities: UnsupportedCapability[];
}

/** Fetch `/api/info` once; returns null until loaded (or when unavailable). */
export function useApiInfo() {
  const [info, setInfo] = useState<ApiInfoResponse | null>(null);
  useEffect(() => {
    let cancelled = false;
    fetch(apiUrl("/api/info"))
      .then((res) => (res.ok ? res.json() : null))
      .then((data: ApiInfoResponse | null) => {
        if (!cancelled && data) setInfo(data);
      })
      .catch(() => {
        /* backend unavailable; keep null */
      });
    return () => {
      cancelled = true;
    };
  }, []);
  return info;
}

// ── 默认值 ────────────────────────────────────────────────────

export const DEFAULT_FORM: FormState = {
  urls: "",
  cookies_path: "",
  output_path: "./Apple Music",
  temp_path: "./temp",
  ffmpeg_path: "ffmpeg",
  mp4box_path: "MP4Box",
  nm3u8dlre_path: "N_m3u8DL-RE",
  audio_format: "",
  codec_song: "ask",
  codec_music_video: "h264",
  download_mode: "ytdlp",
  cover_format: "jpg",
  cover_size: 1200,
  synced_lyrics_format: "lrc",
  synced_lyrics_only: false,
  language: "en-US",
  overwrite: false,
  save_cover: false,
  save_playlist: false,
  no_synced_lyrics: false,
  template_folder_album: "{album_artist}/{album}",
  template_file_single_disc: "{track:02d} {title}",
  max_concurrent_downloads: 2,
  wrapper_enabled: false,
  wrapper_url: "",
  wrapper_decrypt_host: "127.0.0.1",
  wrapper_decrypt_port: 10020,
  native_lite_enabled: true,
  native_lite_url: "http://127.0.0.1:12340",
};

// ── 状态映射 ──────────────────────────────────────────────────

const STATUS_LABELS: Record<string, string> = {
  pending: "pending",
  running: "running",
  completed: "completed",
  failed: "failed",
  cancelled: "cancelled",
};

const STATUS_COLORS: Record<string, string> = {
  completed: "bg-green-500/20 text-green-400",
  running: "bg-blue-500/20 text-blue-400",
  failed: "bg-red-500/20 text-red-400",
  cancelled: "bg-gray-500/20 text-gray-400",
  pending: "bg-yellow-500/20 text-yellow-400",
};

export function statusLabel(s: string): string {
  return STATUS_LABELS[s] || s;
}

export function statusColor(s: string): string {
  return STATUS_COLORS[s] || "bg-gray-500/20 text-gray-400";
}

// ── 健康检查 ──────────────────────────────────────────────────

export function useBackendStatus() {
  const [healthy, setHealthy] = useState<boolean | null>(null);
  const [version, setVersion] = useState<string | null>(null);

  const check = useCallback(async () => {
    try {
      const res = await fetch(apiUrl("/api/health"));
      const data = (await res.json()) as HealthResponse;
      setHealthy(true);
      setVersion(data.version);
    } catch {
      setHealthy(false);
    }
  }, []);

  return { healthy, version, check };
}

// ── 提交下载任务 ──────────────────────────────────────────────

/**
 * Returns an async submit function.
 * On failure it throws an Error so the caller can catch and show a toast.
 */
export function useSubmitTask(onSuccess?: () => void) {
  return async (form: FormState) => {
    // 自动去重并剔除空行
    const urlList = Array.from(
      new Set(form.urls.split("\n").map((s) => s.trim()).filter(Boolean))
    );
    if (urlList.length === 0) return;

    const body = {
      urls: urlList,
      cookies_path: form.cookies_path.trim(),
      output_path: form.output_path.trim(),
      temp_path: form.temp_path.trim(),
      ffmpeg_path: form.ffmpeg_path.trim(),
      nm3u8dlre_path: form.nm3u8dlre_path.trim(),
      codec_song: form.codec_song,
      codec_music_video: form.codec_music_video,
      download_mode: form.download_mode,
      cover_format: form.cover_format,
      cover_size: form.cover_size,
      synced_lyrics_format: form.synced_lyrics_format,
      synced_lyrics_only: form.synced_lyrics_only,
      language: form.language,
      overwrite: form.overwrite,
      save_cover: form.save_cover,
      save_playlist: form.save_playlist,
      no_synced_lyrics: form.no_synced_lyrics,
      audio_format: form.audio_format || null,
      template_folder_album: form.template_folder_album || "{album_artist}/{album}",
      template_file_single_disc: form.template_file_single_disc || "{track:02d} {title}",
      max_concurrent_downloads: form.max_concurrent_downloads ?? 2,
    };

    let res: Response;
    try {
      res = await fetch(apiUrl("/api/tasks"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
    } catch {
      throw new Error("NETWORK_ERROR");
    }

    if (!res.ok) {
      const err = await res.json().catch(() => ({}));
      let msg = res.statusText;
      if (typeof err.detail === "string") {
        msg = err.detail;
      } else if (Array.isArray(err.detail)) {
        msg = err.detail.map((e: { msg?: string }) => e.msg || String(e)).join("; ");
      }
      throw new Error(msg);
    }

    onSuccess?.();
  };
}

// ── 任务列表 ──────────────────────────────────────────────────

// ── 单个任务详情（按需拉取日志） ─────────────────────────────

export function useTaskLogs(taskId: string | null) {
  const [logs, setLogs] = useState<string[]>([]);

  const refresh = useCallback(async () => {
    if (!taskId) {
      setLogs([]);
      return;
    }
    try {
      const res = await fetch(apiUrl(`/api/tasks/${taskId}`));
      if (!res.ok) return;
      const data = (await res.json()) as TaskInfo;
      setLogs(Array.isArray(data.logs) ? data.logs : []);
    } catch {
      /* backend not ready */
    }
  }, [taskId]);

  return { logs, refresh };
}

// ── 取消任务 ──────────────────────────────────────────────────

export function useCancelTask(onDone?: () => void) {
  return async (taskId: string) => {
    try {
      await fetch(apiUrl(`/api/tasks/${taskId}`), { method: "DELETE" });
      onDone?.();
    } catch {
      /* ignore */
    }
  };
}

// ── 依赖检测 ──────────────────────────────────────────────────

export function useDependencyCheck() {
  const [deps, setDeps] = useState<DependencyCheckItem[]>([]);

  const check = useCallback(async (ffmpegPath: string, mp4boxPath: string, nm3u8dlrePath: string) => {
    try {
      const params = new URLSearchParams();
      if (ffmpegPath) params.set("ffmpeg_path", ffmpegPath);
      if (mp4boxPath) params.set("mp4box_path", mp4boxPath);
      if (nm3u8dlrePath) params.set("nm3u8dlre_path", nm3u8dlrePath);
      const res = await fetch(apiUrl(`/api/dependencies?${params.toString()}`));
      const data = (await res.json()) as DependencyCheckResponse;
      setDeps(data.dependencies);
    } catch {
      setDeps([]);
    }
  }, []);

  return { deps, check };
}

// ── 单曲细粒度进度（WebSocket） ─────────────────────────────

export interface ItemProgress {
  title?: string;
  percent?: number | null;
  downloaded_bytes?: number;
  total_bytes?: number;
}

export function useItemProgress(taskId: string | null) {
  const [progress, setProgress] = useState<ItemProgress | null>(null);

  useEffect(() => {
    if (!taskId || typeof window === "undefined") return;
    const httpUrl = apiUrl(`/api/ws/${taskId}`);
    const token = window.__AMDL_TOKEN__;
    const wsUrl = httpUrl.replace(/^http/, "ws")
      + (token ? `${httpUrl.includes("?") ? "&" : "?"}token=${encodeURIComponent(token)}` : "");
    let ws: WebSocket | null = null;
    let retry: ReturnType<typeof setTimeout> | null = null;
    let disposed = false;

    const connect = () => {
      if (disposed) return;
      try {
        ws = new WebSocket(wsUrl);
        ws.onmessage = (event) => {
          try {
            const data = JSON.parse(event.data);
            if (data?.type === "item_progress") {
              setProgress({
                title: data.title,
                percent: data.percent,
                downloaded_bytes: data.downloaded_bytes,
                total_bytes: data.total_bytes,
              });
            } else if (data?.type === "status" && data.status !== "running") {
              setProgress(null);
            }
          } catch { /* ignore malformed frames */ }
        };
        ws.onclose = () => {
          if (!disposed) retry = setTimeout(connect, 3000);
        };
      } catch {
        retry = setTimeout(connect, 3000);
      }
    };
    connect();

    return () => {
      disposed = true;
      if (retry) clearTimeout(retry);
      ws?.close();
    };
  }, [taskId]);

  return taskId ? progress : null;
}

// ── 检查更新 ──────────────────────────────────────────────────

export interface UpdateInfo {
  has_update: boolean;
  current_version: string;
  latest_version: string;
  release_notes: string;
  release_url: string;
}

export function useCheckUpdate() {
  const cached = useClientSnapshot(
    () => readSnapshot<UpdateInfo>("update", { maxAgeMs: 6 * 3600 * 1000 }),
    () => null,
  );
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [checking, setChecking] = useState(false);
  const resolved = updateInfo ?? cached?.data ?? null;

  const check = useCallback(async (force = false) => {
    if (!force && resolved) return resolved;
    setChecking(true);
    try {
      const res = await fetch(apiUrl(`/api/system/check-update${force ? "?force=true" : ""}`));
      if (res.ok) {
        const data = (await res.json()) as UpdateInfo;
        setUpdateInfo(data);
        writeSnapshot("update", data);
        return data;
      }
    } catch {
      /* ignore */
    } finally {
      setChecking(false);
    }
    return null;
  }, [resolved]);

  return { updateInfo: resolved, checking, check };
}
// ── Tauri 桌面桥接 ────────────────────────────────────────────

interface TauriInternals {
  invoke: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
  }
}

export function isTauri(): boolean {
  return typeof window !== "undefined" && !!window.__TAURI_INTERNALS__?.invoke;
}

export async function tauriInvoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  const internals = typeof window !== "undefined" ? window.__TAURI_INTERNALS__ : undefined;
  if (!internals?.invoke) throw new Error("NOT_TAURI");
  return internals.invoke<T>(cmd, args);
}

/** 调用原生文件选择器；浏览器模式返回 null。 */
export async function pickNativePath(
  cmd: "pick_cookies_file" | "pick_wvd_file" | "pick_output_dir",
): Promise<string | null> {
  if (!isTauri()) return null;
  try {
    return (await tauriInvoke<string | null>(cmd)) ?? null;
  } catch {
    return null;
  }
}

export const ACCOUNT_CHANGED_EVENT = "amdl-account-changed";

export function announceAccountChange(cookiesPath?: string): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent(ACCOUNT_CHANGED_EVENT, { detail: { cookies_path: cookiesPath } }));
}

// ── Apple ID 账号状态 ─────────────────────────────────────────

export interface AccountStatus {
  logged_in: boolean;
  storefront?: string;
  subscription_active?: boolean;
  cookies_path?: string;
  reason?: string;
  detail?: string;
  /// True when the payload came from the persisted snapshot and a background
  /// revalidation is still running.
  cached?: boolean;
}

export async function fetchAccount(): Promise<AccountStatus> {
  try {
    const res = await fetch(apiUrl("/api/account"));
    if (!res.ok) throw new Error(String(res.status));
    return (await res.json()) as AccountStatus;
  } catch {
    return { logged_in: false, reason: "backend_unreachable" };
  }
}

export async function loginWithAppleId(): Promise<{ cookies_path: string; cookie_count: number } | null> {
  if (!isTauri()) return null;
  const result = await tauriInvoke<{ cookies_path: string; cookie_count: number }>("apple_login");
  announceAccountChange(result.cookies_path);
  return result;
}

export async function logoutAppleId(): Promise<void> {
  if (isTauri()) {
    try {
      await tauriInvoke("apple_logout");
    } catch {
      /* 仍继续清理后端会话 */
    }
  }
  try {
    await fetch(apiUrl("/api/account/logout"), { method: "POST" });
  } catch {
    /* ignore */
  }
  announceAccountChange("");
}

const STOREFRONT_NAMES: Record<string, { zh: string; en: string }> = {
  cn: { zh: "中国大陆", en: "China mainland" },
  hk: { zh: "中国香港", en: "Hong Kong, China" },
  mo: { zh: "中国澳门", en: "Macao, China" },
  tw: { zh: "中国台湾", en: "Taiwan, China" },
  us: { zh: "美国", en: "United States" },
  jp: { zh: "日本", en: "Japan" },
  sg: { zh: "新加坡", en: "Singapore" },
  gb: { zh: "英国", en: "United Kingdom" },
  de: { zh: "德国", en: "Germany" },
  fr: { zh: "法国", en: "France" },
  kr: { zh: "韩国", en: "South Korea" },
};

export function storefrontName(code: string | undefined, locale: string): string {
  if (!code) return "";
  const entry = STOREFRONT_NAMES[code.toLowerCase()];
  if (!entry) return code.toUpperCase();
  return locale === "zh" ? entry.zh : entry.en;
}

// ── 资料库 ────────────────────────────────────────────────────

export interface LibrarySong {
  id: string;
  catalog_id: string | null;
  title: string;
  artist: string;
  album: string;
  duration_ms: number;
  artwork_url: string | null;
  preview_url: string | null;
  url: string | null;
  has_lyrics: boolean;
}

export interface LibraryResponse {
  songs: LibrarySong[];
  total: number;
  storefront: string;
  cached: boolean;
}

async function readErrorDetail(res: Response, fallback: string): Promise<string> {
  try {
    const body = await res.json();
    if (typeof body?.detail === "string" && body.detail) return body.detail;
  } catch {
    /* ignore */
  }
  return fallback;
}

export async function fetchLibrary(refresh = false): Promise<LibraryResponse> {
  const res = await fetch(apiUrl(`/api/library/songs${refresh ? "?refresh=true" : ""}`));
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `library_${res.status}`));
  }
  return (await res.json()) as LibraryResponse;
}

export interface ExportResponse {
  path: string;
  count: number;
  bytes: number;
  format: string;
}

export async function exportLibrary(
  format: "csv" | "m3u8",
  path: string,
  ids?: string[],
): Promise<ExportResponse> {
  const res = await fetch(apiUrl("/api/library/export"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ format, path, ids }),
  });
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `export_${res.status}`));
  }
  return (await res.json()) as ExportResponse;
}

export function classifyLoginError(err: unknown): { key: string; detail?: string } {
  const msg = err instanceof Error ? err.message : String(err);
  if (msg.includes("cancelled")) return { key: "account.login.cancelled" };
  if (msg.includes("timeout")) return { key: "account.login.timeout" };
  if (msg.includes("login_in_progress")) return { key: "account.login.in_progress" };
  return { key: "account.login.failed", detail: msg.replace(/^Error:\s*/, "") };
}

// ── 曲库搜索与歌词 ────────────────────────────────────────────

export interface CatalogSearchResponse {
  term: string;
  storefront: string;
  /** Number of songs in this page. */
  total: number;
  songs: LibrarySong[];
  offset: number;
  limit: number;
  has_more: boolean;
  next_offset: number;
  cached: boolean;
}

export interface CatalogHistoryItem {
  term: string;
  result_count: number;
  searched_at: number;
}

export interface CatalogHistoryResponse {
  storefront: string;
  items: CatalogHistoryItem[];
}

/** Search the whole Apple Music catalog (songs outside the library included). */
export async function searchCatalog(
  term: string,
  limit = 50,
  offset = 0,
): Promise<CatalogSearchResponse> {
  const res = await fetch(
    apiUrl(
      `/api/catalog/search?term=${encodeURIComponent(term)}&limit=${limit}&offset=${offset}`,
    ),
  );
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `search_${res.status}`));
  }
  return (await res.json()) as CatalogSearchResponse;
}

/** Recent catalog searches persisted in the local SQLite database. */
export async function fetchCatalogHistory(limit = 8): Promise<CatalogHistoryResponse> {
  const res = await fetch(apiUrl(`/api/catalog/search/history?limit=${limit}`));
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `search_history_${res.status}`));
  }
  return (await res.json()) as CatalogHistoryResponse;
}

export async function clearCatalogHistory(): Promise<void> {
  const res = await fetch(apiUrl("/api/catalog/search/history"), { method: "DELETE" });
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `search_history_${res.status}`));
  }
}

export interface LyricsResponse {
  id: string;
  plain: string | null;
  synced: string | null;
  has_lyrics: boolean;
}

/** Lyrics for a catalog song id (`plain` stanza text + LRC `synced`). */
export async function fetchLyrics(catalogId: string): Promise<LyricsResponse> {
  const res = await fetch(apiUrl(`/api/lyrics?id=${encodeURIComponent(catalogId)}`));
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `lyrics_${res.status}`));
  }
  return (await res.json()) as LyricsResponse;
}

/** Lyrics for a local song: sidecar `.lrc`/`.srt`/`.ttml` or embedded tag. */
export async function fetchLocalLyrics(localId: string): Promise<LyricsResponse> {
  const res = await fetch(apiUrl(`/api/local/lyrics/${encodeURIComponent(localId)}`));
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `local_lyrics_${res.status}`));
  }
  return (await res.json()) as LyricsResponse;
}

// ── 完整播放（服务端播放缓存） ─────────────────────────────────

export interface PreparePlaybackResponse {
  id: string;
  /** Relative URL the <audio> element can stream (Range supported). */
  url: string;
  /** True when the audio was already prepared (no download this call). */
  cached: boolean;
  bytes: number;
}

/**
 * Ensure the full, decrypted audio for a catalog song is cached on the
 * server. The first call may take several seconds; later calls return
 * immediately with `cached: true`.
 */
export async function preparePlayback(
  id: string,
  signal?: AbortSignal,
): Promise<PreparePlaybackResponse> {
  const res = await fetch(apiUrl("/api/playback/prepare"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ id }),
    signal,
  });
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `prepare_${res.status}`));
  }
  return (await res.json()) as PreparePlaybackResponse;
}

// ── 本地歌曲曲库（已下载 + 手动导入的音频文件） ─────────────────

export interface LocalTrack extends LibrarySong {
  /** Absolute path to the audio file on disk. */
  path: string;
  audio_url: string;
  size_bytes: number;
  format: string;
  added_at: number;
}

export interface LocalLibraryResponse {
  tracks: LocalTrack[];
  total: number;
  roots: string[];
}

export interface LocalImportResponse {
  added: number;
  updated: number;
  skipped: number;
  total: number;
  errors: string[];
  tracks: LocalTrack[];
}

export interface LocalExportResponse {
  directory: string;
  count: number;
  files: string[];
  errors: string[];
}

/** List downloaded/imported audio files, syncing new files from disk. */
export async function fetchLocalTracks(refresh = false): Promise<LocalLibraryResponse> {
  const res = await fetch(apiUrl(`/api/local/tracks${refresh ? "?refresh=true" : ""}`));
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `local_${res.status}`));
  }
  return (await res.json()) as LocalLibraryResponse;
}

/** Register selected audio files or folders into the local library. */
export async function importLocalPaths(paths: string[]): Promise<LocalImportResponse> {
  const res = await fetch(apiUrl("/api/local/import"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ paths }),
  });
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `local_import_${res.status}`));
  }
  return (await res.json()) as LocalImportResponse;
}

/** Copy selected audio files (or all) into a user-chosen folder. */
export async function exportLocalSongs(
  ids: string[] | undefined,
  directory: string,
): Promise<LocalExportResponse> {
  const res = await fetch(apiUrl("/api/local/export"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ ids, directory }),
  });
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `local_export_${res.status}`));
  }
  return (await res.json()) as LocalExportResponse;
}

/** Unregister a track from the library without deleting the file on disk. */
export async function removeLocalTrack(id: string): Promise<void> {
  const res = await fetch(apiUrl(`/api/local/tracks/${encodeURIComponent(id)}`), {
    method: "DELETE",
  });
  if (!res.ok) {
    throw new Error(await readErrorDetail(res, `local_remove_${res.status}`));
  }
}
