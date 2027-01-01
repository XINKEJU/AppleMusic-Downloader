"use client";

import { useState, useEffect, useCallback, useRef } from "react";
import { apiUrl, pickNativePath, useApiInfo } from "../service";
import { useI18n } from "../i18n";
import type { DependencyCheckItem, DependencyCheckResponse, NativeStatus, UnsupportedCapability } from "../service";
import { useAppStore } from "../appStore";
import { FOCUS_SETTINGS_EVENT, useFolderActions } from "../desktop";
import { FolderIcon } from "./icons";

interface DepDownloadStatus {
  status: string;   // "downloading" | "extracting" | "ok" | "error" | "skipped"
  progress: number;  // 0-100
  error?: string;
}

type SettingsTab = "general" | "quality" | "account" | "advanced";

/**
 * Mirrors `ApiInfo::current().unsupported_capabilities` so the panel still
 * renders when `/api/info` is unreachable. Keep in sync with
 * `rust/crates/amdl-core/src/lib.rs` and `docs/rust-porting-gap.md`.
 */
const FALLBACK_UNSUPPORTED: UnsupportedCapability[] = [
  {
    id: "playready",
    label: "PlayReady DRM (--drm-backend playready / --prd-path)",
    detail:
      "The native engine only ships the Widevine backend; PlayReady is deferred (docs/playready-evaluation.md).",
  },
  {
    id: "quality_post_ask",
    label: "Interactive quality selection for uploaded videos (--uploaded-video-quality ask)",
    detail:
      "No interactive prompt is available: uploaded videos always download the best available rendition.",
  },
  {
    id: "external_downloaders",
    label: "External downloaders (yt-dlp / N_m3u8DL-RE / MP4Box)",
    detail:
      "The built-in HLS downloader and tag writer are always used; download_mode, nm3u8dlre_path and mp4box_path are compatibility placeholders.",
  },
];

const UNSUPPORTED_ZH: Record<string, { label: string; detail: string }> = {
  playready: {
    label: "PlayReady DRM（--drm-backend playready / --prd-path）",
    detail: "内置引擎仅支持 Widevine；PlayReady 评估结论为暂缓，相关参数会明确报错（见 docs/playready-evaluation.md）。",
  },
  quality_post_ask: {
    label: "上传视频交互式清晰度选择（--uploaded-video-quality ask）",
    detail: "不支持交互式选择，上传视频固定按最佳清晰度下载。",
  },
  external_downloaders: {
    label: "外部下载器（yt-dlp / N_m3u8DL-RE / MP4Box）",
    detail: "始终使用内置原生 HLS 下载器与标签写入；download_mode、nm3u8dlre_path、mp4box_path 仅为兼容占位，不生效。",
  },
};

function localiseUnsupported(
  cap: UnsupportedCapability,
  locale: string
): { label: string; detail: string } {
  if (locale === "zh") {
    const zh = UNSUPPORTED_ZH[cap.id];
    if (zh) return zh;
  }
  return { label: cap.label, detail: cap.detail };
}

export default function Settings({ onNavigate }: { onNavigate?: (id: string) => void }) {
  const { t, locale, setLocale } = useI18n();
  const { openFolder } = useFolderActions();
  const { settings: form, updateSetting: set, refreshSettings } = useAppStore();
  const [tab, setTab] = useState<SettingsTab>("general");
  const [deps, setDeps] = useState<DependencyCheckItem[]>([]);
  const [checking, setChecking] = useState<string | null>(null);
  const [downloadProgress, setDownloadProgress] = useState<Record<string, DepDownloadStatus>>({});
  const [nativeStatus, setNativeStatus] = useState<NativeStatus | null>(null);
  const [nativeTesting, setNativeTesting] = useState(false);
  const [nativeAppleId, setNativeAppleId] = useState("");
  const [nativePassword, setNativePassword] = useState("");
  const [native2fa, setNative2fa] = useState("");
  const [native2faPending, setNative2faPending] = useState(false);
  const [nativeAuthBusy, setNativeAuthBusy] = useState(false);
  const [nativeAuthMsg, setNativeAuthMsg] = useState("");
  const [syncingSession, setSyncingSession] = useState(false);
  const [syncMsg, setSyncMsg] = useState("");
  const apiInfo = useApiInfo();
  const pollingRef = useRef<ReturnType<typeof setInterval> | null>(null);

  const refreshNativeStatus = useCallback(async () => {
    try {
      const res = await fetch(apiUrl("/api/native/status"));
      if (res.ok) setNativeStatus((await res.json()) as NativeStatus);
    } catch {
      /* keep previous status */
    }
  }, []);

  const testNative = useCallback(async () => {
    setNativeTesting(true);
    try {
      const res = await fetch(apiUrl("/api/native/test"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          native_lite_enabled: form.native_lite_enabled ?? true,
          native_lite_embedded: true,
        }),
      });
      if (res.ok) setNativeStatus((await res.json()) as NativeStatus);
    } catch {
      /* keep previous status */
    } finally {
      setNativeTesting(false);
    }
  }, [form.native_lite_enabled]);

  const loginSyncMessage = useCallback((data: { cookie_sync?: { ok?: boolean; error?: string | null } }, okZh: string, okEn: string) => {
    const sync = data.cookie_sync;
    if (sync && sync.ok === false) {
      return locale === "zh"
        ? `✓ ${okZh}；同步失败：${sync.error || "未知错误"}`
        : `✓ ${okEn}; sync failed: ${sync.error || "unknown error"}`;
    }
    return locale === "zh" ? `✓ ${okZh}` : `✓ ${okEn}`;
  }, [locale]);

  const loginNative = useCallback(async () => {
    setNativeAuthBusy(true);
    setNativeAuthMsg("");
    setSyncMsg("");
    try {
      const res = await fetch(apiUrl("/api/native/login"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ username: nativeAppleId, password: nativePassword }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(data.detail || data.message || (locale === "zh" ? "登录失败" : "Sign-in failed"));
      setNativePassword("");
      if (data.requires_2fa) {
        setNative2faPending(true);
        setNativeAuthMsg(locale === "zh" ? "输入 6 位验证码" : "Enter the 6-digit verification code");
      } else {
        setNative2faPending(false);
        setNativeAuthMsg(loginSyncMessage(data, "已登录 Apple ID", "Signed in"));
        await refreshNativeStatus();
        await refreshSettings();
      }
    } catch (err) {
      setNativeAuthMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setNativeAuthBusy(false);
    }
  }, [nativeAppleId, nativePassword, locale, refreshNativeStatus, refreshSettings, loginSyncMessage]);

  const verifyNative2fa = useCallback(async () => {
    setNativeAuthBusy(true);
    setNativeAuthMsg("");
    setSyncMsg("");
    try {
      const res = await fetch(apiUrl("/api/native/login/2fa"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ code: native2fa }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(data.detail || data.message || (locale === "zh" ? "验证失败" : "Verification failed"));
      setNative2faPending(false);
      setNative2fa("");
      setNativeAuthMsg(loginSyncMessage(data, "已登录 Apple ID", "Signed in"));
      await refreshNativeStatus();
      await refreshSettings();
    } catch (err) {
      setNativeAuthMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setNativeAuthBusy(false);
    }
  }, [native2fa, locale, refreshNativeStatus, refreshSettings, loginSyncMessage]);

  const syncSession = useCallback(async () => {
    setSyncingSession(true);
    setSyncMsg("");
    try {
      const res = await fetch(apiUrl("/api/native/sync-session"), { method: "POST" });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.ok === false) {
        throw new Error(data.detail || data.error || (locale === "zh" ? "同步失败" : "Sync failed"));
      }
      setSyncMsg(locale === "zh"
        ? `✓ 已同步（${data.storefront || "自动"}）`
        : `✓ Synced (${data.storefront || "auto"})`);
      await refreshSettings();
    } catch (err) {
      setSyncMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSyncingSession(false);
    }
  }, [locale, refreshSettings]);

  const logoutNative = useCallback(async () => {
    setNativeAuthBusy(true);
    setNativeAuthMsg("");
    setSyncMsg("");
    try {
      const res = await fetch(apiUrl("/api/native/logout"), { method: "POST" });
      if (res.ok) setNativeStatus((await res.json()) as NativeStatus);
      setNative2faPending(false);
      setNativeAuthMsg(locale === "zh" ? "已退出登录" : "Signed out");
      await refreshSettings();
    } finally {
      setNativeAuthBusy(false);
    }
  }, [locale, refreshSettings]);

  useEffect(() => {
    let cancelled = false;
    void Promise.resolve().then(() => {
      if (!cancelled) void refreshNativeStatus();
    });
    return () => {
      cancelled = true;
    };
  }, [refreshNativeStatus]);

  // Sidebar account popover can jump straight to the Apple ID sign-in section.
  useEffect(() => {
    const onFocus = (event: Event) => {
      const anchor = (event as CustomEvent<string>).detail;
      if (!anchor) return;
      if (anchor === "account") setTab("account");
      setTimeout(() => {
        const target = document.querySelector(`[data-settings-anchor="${anchor}"]`);
        target?.scrollIntoView({ behavior: "smooth", block: "start" });
      }, 60);
    };
    window.addEventListener(FOCUS_SETTINGS_EVENT, onFocus);
    return () => window.removeEventListener(FOCUS_SETTINGS_EVENT, onFocus);
  }, []);

  const nativeReady =
    nativeStatus?.reachable && nativeStatus?.authenticated && nativeStatus?.key_capable;
  const atmosReady = nativeReady;

  // ── auto-check deps & poll only while downloads are active ──
  useEffect(() => {
    fetch(apiUrl("/api/dependencies"))
      .then((r) => r.json())
      .then((data: DependencyCheckResponse) => setDeps(data.dependencies))
      .catch(() => {});

    const stopPolling = () => {
      if (pollingRef.current) {
        clearInterval(pollingRef.current);
        pollingRef.current = null;
      }
    };

    const poll = () => {
      fetch(apiUrl("/api/dependencies/download-progress"))
        .then((r) => r.json())
        .then((data: { dependencies: Record<string, DepDownloadStatus> }) => {
          const entries = Object.values(data.dependencies);
          setDownloadProgress(data.dependencies);
          // No active download/extract/winget work => do not poll forever.
          const active = entries.some((d) =>
            ["downloading", "extracting", "winget"].includes(d.status),
          );
          if (!active) {
            stopPolling();
            if (entries.length > 0) {
              fetch(apiUrl("/api/dependencies"))
                .then((r) => r.json())
                .then((d: DependencyCheckResponse) => setDeps(d.dependencies))
                .catch(() => {});
            }
          }
        })
        .catch(stopPolling);
    };
    poll();
    pollingRef.current = setInterval(poll, 3000);
    return stopPolling;
  }, []);

  const checkDep = useCallback(async (name: string, path: string) => {
    setChecking(name);
    try {
      const params = new URLSearchParams();
      if (name === "ffmpeg" && path) params.set("ffmpeg_path", path);
      if (name === "MP4Box" && path) params.set("mp4box_path", path);
      if (name === "N_m3u8DL-RE" && path) params.set("nm3u8dlre_path", path);
      const res = await fetch(apiUrl(`/api/dependencies?${params.toString()}`));
      const data = (await res.json()) as DependencyCheckResponse;
      setDeps(data.dependencies);
    } catch {
      setDeps([]);
    }
    setChecking(null);
  }, []);

  const getDep = (name: string): DependencyCheckItem | undefined =>
    deps.find((d) => d.name === name);

  const browseCookies = async () => {
    const picked = await pickNativePath("pick_cookies_file");
    if (picked) set("cookies_path", picked);
  };
  const browseOutput = async () => {
    const picked = await pickNativePath("pick_output_dir");
    if (picked) set("output_path", picked);
  };

  // ── download progress states ──────────────────────────
  const activeDownloads = Object.entries(downloadProgress).filter(
    ([, v]) => v.status === "downloading" || v.status === "extracting" || v.status === "winget"
  );
  const allDepsOk = deps.length > 0 && deps.every((d) => d.found);
  const failedDownloads =
    deps.length > 0 && !allDepsOk
      ? Object.entries(downloadProgress).filter(
          ([name, v]) => v.status === "error" && !deps.find((d) => d.name === name)?.found
        )
      : [];

  const statusLabel = (st: DepDownloadStatus) => {
    if (st.status === "winget") return t("install.winget");
    if (st.status === "downloading") return t("install.downloading");
    if (st.status === "extracting") return t("install.extracting");
    return st.status;
  };

  const tabs: { id: SettingsTab; label: string }[] = [
    { id: "general", label: locale === "zh" ? "通用" : "General" },
    { id: "quality", label: locale === "zh" ? "音质与格式" : "Quality & Format" },
    { id: "account", label: locale === "zh" ? "Apple ID · Atmos" : "Apple ID · Atmos" },
    { id: "advanced", label: locale === "zh" ? "高级" : "Advanced" },
  ];

  return (
    <div className="content-surface">
      <div className="page-wrap is-narrow">
        <section className="hero">
          <div className="hero-art art-gray">
            <svg width="44" height="44" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 00.33 1.82l.06.06a2 2 0 010 2.83 2 2 0 01-2.83 0l-.06-.06a1.65 1.65 0 00-1.82-.33 1.65 1.65 0 00-1 1.51V21a2 2 0 01-4 0v-.09A1.65 1.65 0 009 19.4a1.65 1.65 0 00-1.82.33l-.06.06a2 2 0 01-2.83 0 2 2 0 010-2.83l.06-.06A1.65 1.65 0 004.68 15a1.65 1.65 0 00-1.51-1H3a2 2 0 010-4h.09A1.65 1.65 0 004.6 9a1.65 1.65 0 00-.33-1.82l-.06-.06a2 2 0 112.83-2.83l.06.06A1.65 1.65 0 009 4.68a1.65 1.65 0 001-1.51V3a2 2 0 114 0v.09a1.65 1.65 0 001 1.51 1.65 1.65 0 001.82-.33l.06-.06a2 2 0 112.83 2.83l-.06.06A1.65 1.65 0 0019.4 9a1.65 1.65 0 001.51 1H21a2 2 0 010 4h-.09a1.65 1.65 0 00-1.51 1z" />
            </svg>
          </div>
          <div className="hero-meta">
            <div className="eyebrow mb-1.5">Apple Music</div>
            <h1 className="hero-title">{t("settings.title")}</h1>
            <p className="hero-sub">{t("settings.subtitle")}</p>
          </div>
        </section>

        {/* ══════ Auto-download progress / failure banners (always visible) ══════ */}
        {activeDownloads.length > 0 && (
          <section className="settings-banner animate-fade-in-up">
            <div className="text-[13px] font-semibold" style={{ color: "var(--text-heading)" }}>
              {t("settings.dep_downloading")}
            </div>
            {activeDownloads.map(([name, st]) => (
              <div key={name}>
                <div className="mb-1.5 flex items-center justify-between text-[12px]" style={{ color: "var(--text-dim)" }}>
                  <span className="font-semibold">{name}</span>
                  <span className="tabular-nums">
                    {st.status === "winget" ? t("settings.dep_installing") : `${Math.round(st.progress)}%`}
                  </span>
                </div>
                <div className="dep-progress">
                  <span style={{ width: st.status === "winget" ? "50%" : `${st.progress}%` }} />
                </div>
                <div className="mt-1 text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {statusLabel(st)}
                </div>
              </div>
            ))}
          </section>
        )}

        {failedDownloads.length > 0 && activeDownloads.length === 0 && (
          <section
            className="settings-banner animate-fade-in-up"
            style={{ borderColor: "rgba(255, 69, 58, 0.3)" }}
          >
            <div className="text-[13px] font-semibold" style={{ color: "var(--danger)" }}>
              {t("settings.dep_failed_title")}
            </div>
            {failedDownloads.map(([name, st]) => (
              <div key={name} className="text-[12px]" style={{ color: "var(--text-dim)" }}>
                {name}: {st.error || t("settings.dep_failed_unknown")}
              </div>
            ))}
            <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
              {t("settings.dep_failed_hint")}
            </div>
          </section>
        )}

        {/* ══════ Segmented navigation ══════ */}
        <nav className="settings-tabs" aria-label={t("settings.title")}>
          {tabs.map((item) => (
            <button
              key={item.id}
              type="button"
              className={`settings-tab${tab === item.id ? " is-active" : ""}`}
              aria-current={tab === item.id ? "true" : undefined}
              onClick={() => setTab(item.id)}
            >
              {item.label}
            </button>
          ))}
        </nav>

        {/* ══════ General ══════ */}
        {tab === "general" && (
          <>
            <Section title={locale === "zh" ? "语言与外观" : "Language & Appearance"}>
              <Row label={t("settings.ui_language")}>
                <select className="input" value={locale} onChange={(e) => setLocale(e.target.value)}>
                  <option value="zh">中文</option>
                  <option value="en">English</option>
                </select>
              </Row>
              <Row label={t("settings.language")}>
                <select className="input" value={form.language} onChange={(e) => set("language", e.target.value)}>
                  <option value="en-US">English</option>
                  <option value="zh-CN">中文</option>
                  <option value="ja-JP">日本語</option>
                  <option value="ko-KR">한국어</option>
                </select>
              </Row>
            </Section>

            <Section title={locale === "zh" ? "下载位置" : "Download Location"}>
              <DepRow
                label={t("settings.output_path")}
                value={form.output_path}
                onChange={(v) => set("output_path", v)}
                dep={null}
                checking={false}
                onCheck={() => {}}
                onBrowse={browseOutput}
                onOpen={() => { void openFolder(form.output_path); }}
              />
            </Section>

            <Section title={t("settings.section.behavior")}>
              <ToggleRow label={t("settings.overwrite")} checked={form.overwrite} onChange={(v) => set("overwrite", v)} />
              <ToggleRow label={t("settings.save_cover")} checked={form.save_cover} onChange={(v) => set("save_cover", v)} />
              <ToggleRow label={t("settings.save_playlist")} checked={form.save_playlist} onChange={(v) => set("save_playlist", v)} />
              <ToggleRow label={t("settings.no_synced_lyrics")} checked={form.no_synced_lyrics} onChange={(v) => set("no_synced_lyrics", v)} />
              <ToggleRow label={t("settings.synced_lyrics_only")} checked={form.synced_lyrics_only} onChange={(v) => set("synced_lyrics_only", v)} />
            </Section>
          </>
        )}

        {/* ══════ Quality & Format ══════ */}
        {tab === "quality" && (
          <>
            <section className="settings-quality-card animate-fade-in-up">
              <div className="eyebrow mb-2">{locale === "zh" ? "下载音质" : "Download Quality"}</div>
              <div className="settings-quality-head">
                <div className="settings-quality-title">
                  {locale === "zh" ? "自动（最高音质）" : "Auto (Highest quality)"}
                </div>
                <span className={atmosReady ? "badge-success" : "badge-warn"} style={{ padding: "4px 10px", fontSize: 12 }}>
                  {atmosReady
                    ? (locale === "zh" ? "● Atmos 可用" : "● Atmos available")
                    : (locale === "zh" ? "● Atmos 不可用" : "● Atmos unavailable")}
                </span>
              </div>
              <p className="settings-quality-desc">
                {locale === "zh"
                  ? "优先 Dolby Atmos 原版，其次 ALAC 无损、AAC 256 kbps；不可用时自动选择下一档。"
                  : "Prefers Dolby Atmos, then ALAC lossless and 256 kbps AAC; steps down when unavailable."}
              </p>
              <div className="mt-3 flex items-center gap-3">
                <button type="button" className="btn-sm" disabled={nativeTesting} onClick={() => void testNative()}>
                  {nativeTesting ? "…" : (locale === "zh" ? "检测连接" : "Check connection")}
                </button>
                {!atmosReady && (
                  <button type="button" className="btn-sm is-primary" onClick={() => setTab("account")}>
                    {locale === "zh" ? "登录 Apple ID" : "Sign in"}
                  </button>
                )}
              </div>
            </section>

            <Section title={locale === "zh" ? "文件格式" : "File Formats"}>
              <Row label={t("settings.audio_format")}>
                <select className="input" value={form.audio_format} onChange={(e) => set("audio_format", e.target.value)}>
                  <option value="">{locale === "zh" ? "原格式" : "Original"}</option>
                  <option value="mp3">MP3</option>
                  <option value="wav">WAV</option>
                  <option value="m4a">M4A</option>
                  <option value="ogg">OGG</option>
                </select>
              </Row>
              <Row label={t("settings.lyrics_format")}>
                <select className="input" value={form.synced_lyrics_format} onChange={(e) => set("synced_lyrics_format", e.target.value)}>
                  <option value="lrc">LRC ({locale === "zh" ? "标准" : "Standard"})</option>
                  <option value="ttml">TTML ({locale === "zh" ? "逐字" : "Word-by-word"})</option>
                  <option value="srt">SRT ({locale === "zh" ? "字幕" : "Subtitles"})</option>
                </select>
              </Row>
            </Section>

            <Section title={locale === "zh" ? "封面与视频" : "Artwork & Video"}>
              <Row label={t("settings.cover")}>
                <select className="input" value={form.cover_format} onChange={(e) => set("cover_format", e.target.value)}>
                  <option value="jpg">JPG</option>
                  <option value="png">PNG</option>
                  <option value="raw">Raw</option>
                </select>
              </Row>
              <Row label={t("settings.cover_size")}>
                <input className="input" type="number" min={50} max={5000} value={form.cover_size} onChange={(e) => set("cover_size", Number(e.target.value))} />
              </Row>
              <Row label={t("settings.codec_mv")}>
                <select className="input" value={form.codec_music_video} onChange={(e) => set("codec_music_video", e.target.value)}>
                  <option value="h264">H.264 / AVC</option>
                  <option value="h265">H.265 / HEVC</option>
                </select>
              </Row>
            </Section>
          </>
        )}

        {/* ══════ Apple ID & Atmos ══════ */}
        {tab === "account" && (
          <>
            <Section anchor="account" title={locale === "zh" ? "Apple ID 与 Atmos" : "Apple ID & Atmos"}>
              <ToggleRow
                label={locale === "zh" ? "Dolby Atmos 解密" : "Dolby Atmos decryption"}
                checked={form.native_lite_enabled ?? true}
                onChange={(v) => set("native_lite_enabled", v)}
              />

              <div className="settings-row" style={{ alignItems: "flex-start" }}>
                <span className="settings-label">{locale === "zh" ? "连接状态" : "Status"}</span>
                <div className="settings-control flex flex-col gap-1.5" style={{ flex: "1 1 auto", width: "auto" }}>
                  <div className="flex items-center gap-2">
                    <button type="button" className="btn-sm shrink-0" disabled={nativeTesting} onClick={() => void testNative()}>
                      {nativeTesting ? "…" : (locale === "zh" ? "检测连接" : "Test connection")}
                    </button>
                    <span
                      className="text-[12px]"
                      style={{
                        color: nativeReady
                          ? "var(--success)"
                          : nativeStatus?.reachable
                            ? "var(--warn)"
                            : "var(--text-muted)",
                      }}
                    >
                      {nativeStatus
                        ? nativeReady
                          ? (locale === "zh" ? "✓ 已就绪" : "✓ Ready")
                          : nativeStatus.reachable
                            ? (locale === "zh" ? "◐ 待登录" : "◐ Sign in needed")
                            : (locale === "zh" ? "✗ 未连接" : "✗ Offline")
                        : (locale === "zh" ? "尚未检测" : "Not checked")}
                    </span>
                  </div>
                  {nativeStatus && (
                    <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                      {nativeStatus.message}
                      {nativeStatus.apple_id && ` · ${nativeStatus.apple_id}`}
                    </div>
                  )}
                </div>
              </div>

              <div className="settings-row" style={{ alignItems: "flex-start" }}>
                <span className="settings-label">Apple ID</span>
                <div className="settings-control flex flex-col gap-2" style={{ flex: "1 1 auto", width: "auto" }}>
                  {nativeStatus?.authenticated ? (
                    <div className="flex items-center gap-2">
                      <span className="text-[12px]" style={{ color: "var(--success)" }}>
                        ✓ {nativeStatus.apple_id || (locale === "zh" ? "已登录" : "Signed in")}
                      </span>
                      <button
                        type="button"
                        className="btn-sm"
                        disabled={nativeAuthBusy}
                        onClick={() => void logoutNative()}
                      >
                        {locale === "zh" ? "退出登录" : "Sign out"}
                      </button>
                    </div>
                  ) : native2faPending ? (
                    <div className="flex flex-wrap items-center gap-2">
                      <input
                        className="input w-40"
                        type="text"
                        inputMode="numeric"
                        maxLength={6}
                        value={native2fa}
                        placeholder={locale === "zh" ? "6 位验证码" : "6-digit code"}
                        onChange={(e) => setNative2fa(e.target.value)}
                      />
                      <button
                        type="button"
                        className="btn-sm"
                        disabled={nativeAuthBusy || native2fa.length !== 6}
                        onClick={() => void verifyNative2fa()}
                      >
                        {nativeAuthBusy ? "…" : (locale === "zh" ? "验证" : "Verify")}
                      </button>
                    </div>
                  ) : (
                    <div className="flex flex-wrap items-center gap-2">
                      <input
                        className="input w-52"
                        type="text"
                        autoComplete="username"
                        value={nativeAppleId}
                        placeholder="Apple ID"
                        onChange={(e) => setNativeAppleId(e.target.value)}
                      />
                      <input
                        className="input w-48"
                        type="password"
                        autoComplete="current-password"
                        value={nativePassword}
                        placeholder={locale === "zh" ? "密码" : "Password"}
                        onChange={(e) => setNativePassword(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" && nativeAppleId.trim() && nativePassword) void loginNative();
                        }}
                      />
                      <button
                        type="button"
                        className="btn-sm"
                        disabled={nativeAuthBusy || !nativeAppleId.trim() || !nativePassword}
                        onClick={() => void loginNative()}
                      >
                        {nativeAuthBusy ? "…" : (locale === "zh" ? "登录" : "Sign in")}
                      </button>
                    </div>
                  )}
                  {nativeAuthMsg && (
                    <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                      {nativeAuthMsg}
                    </div>
                  )}
                  {nativeStatus?.authenticated && (
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        className="btn-sm"
                        disabled={syncingSession}
                        onClick={() => void syncSession()}
                      >
                        {syncingSession ? "…" : (locale === "zh" ? "↻ 重新同步" : "↻ Re-sync")}
                      </button>
                      {form.cookies_source === "native" && (
                        <span className="text-[11.5px]" style={{ color: "var(--success)" }}>
                          {locale === "zh" ? "已同步" : "Synced"}
                        </span>
                      )}
                    </div>
                  )}
                  {syncMsg && (
                    <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                      {syncMsg}
                    </div>
                  )}
                  <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                    {locale === "zh" ? "登录状态自动同步。" : "Sign-in is synced automatically."}
                  </div>
                </div>
              </div>
            </Section>

          </>
        )}

        {/* ══════ Advanced ══════ */}
        {tab === "advanced" && (
          <>
            <Section title={locale === "zh" ? "下载组件" : "Download Components"}>
              <DepRow
                label={t("settings.ffmpeg_path")}
                value={form.ffmpeg_path}
                onChange={(v) => set("ffmpeg_path", v)}
                dep={getDep("ffmpeg")}
                checking={checking === "ffmpeg"}
                onCheck={() => checkDep("ffmpeg", form.ffmpeg_path)}
              />
              <DepRow
                label={t("settings.mp4box_path")}
                value={form.mp4box_path}
                onChange={(v) => set("mp4box_path", v)}
                dep={getDep("MP4Box")}
                checking={checking === "MP4Box"}
                onCheck={() => checkDep("MP4Box", form.mp4box_path)}
              />
              <DepRow
                label={t("settings.nm3u8dlre_path")}
                value={form.nm3u8dlre_path}
                onChange={(v) => set("nm3u8dlre_path", v)}
                dep={getDep("N_m3u8DL-RE")}
                checking={checking === "N_m3u8DL-RE"}
                onCheck={() => checkDep("N_m3u8DL-RE", form.nm3u8dlre_path)}
              />
            </Section>

            <Section title={locale === "zh" ? "能力说明" : "Capabilities"}>
              <div style={{ padding: "12px 16px", display: "flex", flexDirection: "column", gap: 10 }}>
                <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                  {locale === "zh" ? "支持的 DRM 后端：" : "Supported DRM backends: "}
                  {apiInfo
                    ? apiInfo.supported_drm_backends.map((b) => b.label).join(", ")
                    : "Widevine"}
                </div>
                <div className="flex flex-col gap-2">
                  {(apiInfo?.unsupported_capabilities ?? FALLBACK_UNSUPPORTED).map((cap) => {
                    const text = localiseUnsupported(cap, locale);
                    return (
                      <div key={cap.id}>
                        <div className="text-[12px]" style={{ color: "var(--text)" }}>
                          ✗ {text.label}
                        </div>
                        <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                          {text.detail}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            </Section>

            <Section title={locale === "zh" ? "登录态" : "Session"}>
              {form.cookies_source === "native" && (
                <div className="text-[11.5px]" style={{ color: "var(--success)", padding: "10px 16px 0" }}>
                  {locale === "zh" ? "✓ 由 Apple ID 登录自动同步" : "✓ Synced from Apple ID sign-in"}
                </div>
              )}
              <DepRow
                label={t("settings.cookies_path")}
                value={form.cookies_path}
                onChange={(v) => set("cookies_path", v)}
                dep={null}
                checking={false}
                onCheck={() => {}}
                onBrowse={browseCookies}
              />
              <Row label={t("settings.mode")}>
                <span className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                  {locale === "zh"
                    ? "内置原生引擎（始终启用）"
                    : "Built-in native engine (always on)"}
                </span>
              </Row>
            </Section>

            <NamingSection
              folder={form.template_folder_album ?? "{album_artist}/{album}"}
              file={form.template_file_single_disc ?? "{track:02d} {title}"}
              onFolder={(v) => set("template_folder_album", v)}
              onFile={(v) => set("template_file_single_disc", v)}
            />

            <button
              className="btn-secondary w-full"
              style={{ height: 40 }}
              onClick={() => onNavigate?.("how-to-install")}
            >
              {t("settings.how_to_install")}
            </button>
          </>
        )}
      </div>
    </div>
  );
}

/* ── 子组件 ────────────────────────────────────────────── */

function Section({ title, anchor, children }: { title: string; anchor?: string; children: React.ReactNode }) {
  return (
    <section className="settings-section" data-settings-anchor={anchor}>
      {title && <div className="settings-section-title">{title}</div>}
      <div className="settings-card">{children}</div>
    </section>
  );
}

function Row(props: { label: string; children: React.ReactNode }) {
  return (
    <div className="settings-row">
      <span className="settings-label">{props.label}</span>
      <div className="settings-control">{props.children}</div>
    </div>
  );
}

function ToggleRow(props: {
  label: string;
  checked: boolean;
  onChange: (v: boolean) => void;
}) {
  return (
    <div className="settings-row">
      <span className="settings-label">{props.label}</span>
      <button
        type="button"
        role="switch"
        aria-checked={props.checked}
        aria-label={props.label}
        onClick={() => props.onChange(!props.checked)}
        className="switch"
      />
    </div>
  );
}

/* ── 文件命名：预设 + 示例预览 + 可选自定义 ─────────────── */

type TemplatePreset = { key: string; zh: string; en: string; value: string };

const FOLDER_PRESETS: TemplatePreset[] = [
  { key: "artist_album", zh: "艺人 / 专辑", en: "Artist / Album", value: "{album_artist}/{album}" },
  { key: "album", zh: "专辑", en: "Album", value: "{album}" },
  { key: "none", zh: "不建子文件夹", en: "No subfolder", value: "" },
];

const FILE_PRESETS: TemplatePreset[] = [
  { key: "track_title", zh: "曲目号 曲名", en: "Track number + title", value: "{track:02d} {title}" },
  { key: "artist_title", zh: "艺人 - 曲名", en: "Artist - title", value: "{artist} - {title}" },
  { key: "disc_track_title", zh: "碟号-曲目号 曲名", en: "Disc-track + title", value: "{disc}-{track:02d} {title}" },
  { key: "title", zh: "曲名", en: "Title", value: "{title}" },
];

const FOLDER_FIELDS = [
  { zh: "专辑艺人", en: "Album artist", token: "{album_artist}" },
  { zh: "专辑名", en: "Album", token: "{album}" },
  { zh: "艺人", en: "Artist", token: "{artist}" },
  { zh: "发行年份", en: "Year", token: "{date}" },
];

const FILE_FIELDS = [
  { zh: "曲目号（01）", en: "Track (01)", token: "{track:02d}" },
  { zh: "曲名", en: "Title", token: "{title}" },
  { zh: "艺人", en: "Artist", token: "{artist}" },
  { zh: "碟号", en: "Disc", token: "{disc}" },
  { zh: "发行年份", en: "Year", token: "{date}" },
];

const NAMING_SAMPLES = {
  zh: { album_artist: "周杰伦", album: "叶惠美", artist: "周杰伦", title: "晴天", track: 3, disc: 1, date: "2003" },
  en: { album_artist: "Taylor Swift", album: "1989", artist: "Taylor Swift", title: "Blank Space", track: 3, disc: 1, date: "2014" },
};

function previewTemplate(template: string, sample: Record<string, string | number>): string {
  return template.replace(/\{([a-z_]+)(?::(\d+)d)?\}/g, (full, field: string, width?: string) => {
    const value = sample[field];
    if (value === undefined) return full;
    if (typeof value === "number" && width) return String(value).padStart(Number(width), "0");
    return String(value);
  });
}

function NamingSection(props: {
  folder: string;
  file: string;
  onFolder: (v: string) => void;
  onFile: (v: string) => void;
}) {
  const { t, locale } = useI18n();
  const [customFolder, setCustomFolder] = useState(false);
  const [customFile, setCustomFile] = useState(false);
  const folderInputRef = useRef<HTMLInputElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);

  const folderPreset = FOLDER_PRESETS.find((p) => p.value === props.folder);
  const filePreset = FILE_PRESETS.find((p) => p.value === props.file);
  const showFolderCustom = customFolder || !folderPreset;
  const showFileCustom = customFile || !filePreset;
  const sample = NAMING_SAMPLES[locale === "zh" ? "zh" : "en"];
  const preview = `${previewTemplate(props.folder, sample)}${props.folder ? "/" : ""}${previewTemplate(props.file, sample)}.m4a`;

  const insertField = (
    value: string,
    setter: (v: string) => void,
    inputRef: React.RefObject<HTMLInputElement | null>,
    token: string,
  ) => {
    const el = inputRef.current;
    const start = el?.selectionStart ?? value.length;
    const end = el?.selectionEnd ?? value.length;
    const next = `${value.slice(0, start)}${token}${value.slice(end)}`;
    setter(next);
    requestAnimationFrame(() => {
      el?.focus();
      el?.setSelectionRange(start + token.length, start + token.length);
    });
  };

  return (
    <Section title={locale === "zh" ? "文件命名" : "File Naming"}>
      <div className="text-[11.5px] px-4 pt-3" style={{ color: "var(--text-muted)" }}>
        {t("settings.naming.hint")}
      </div>

      <Row label={t("settings.naming.folder")}>
        <div className="flex flex-col gap-2 w-full">
          <select
            className="input w-full"
            value={showFolderCustom ? "custom" : folderPreset?.key}
            onChange={(e) => {
              if (e.target.value === "custom") {
                setCustomFolder(true);
                if (!props.folder) props.onFolder("{album_artist}/{album}");
              } else {
                setCustomFolder(false);
                props.onFolder(FOLDER_PRESETS.find((p) => p.key === e.target.value)?.value ?? "");
              }
            }}
          >
            {FOLDER_PRESETS.map((p) => (
              <option key={p.key} value={p.key}>{locale === "zh" ? p.zh : p.en}</option>
            ))}
            <option value="custom">{t("settings.naming.custom")}</option>
          </select>
          {showFolderCustom && (
            <div className="flex flex-col gap-2">
              <input
                ref={folderInputRef}
                className="input w-full"
                type="text"
                value={props.folder}
                onChange={(e) => props.onFolder(e.target.value)}
              />
              <div className="naming-chips">
                <span className="naming-chips-label">{t("settings.naming.fields")}</span>
                {FOLDER_FIELDS.map((f) => (
                  <button
                    key={f.token}
                    type="button"
                    className="naming-chip"
                    title={f.token}
                    onClick={() => insertField(props.folder, props.onFolder, folderInputRef, f.token)}
                  >
                    {locale === "zh" ? f.zh : f.en}
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      </Row>

      <Row label={t("settings.naming.file")}>
        <div className="flex flex-col gap-2 w-full">
          <select
            className="input w-full"
            value={showFileCustom ? "custom" : filePreset?.key}
            onChange={(e) => {
              if (e.target.value === "custom") {
                setCustomFile(true);
                if (!props.file) props.onFile("{track:02d} {title}");
              } else {
                setCustomFile(false);
                props.onFile(FILE_PRESETS.find((p) => p.key === e.target.value)?.value ?? "");
              }
            }}
          >
            {FILE_PRESETS.map((p) => (
              <option key={p.key} value={p.key}>{locale === "zh" ? p.zh : p.en}</option>
            ))}
            <option value="custom">{t("settings.naming.custom")}</option>
          </select>
          {showFileCustom && (
            <div className="flex flex-col gap-2">
              <input
                ref={fileInputRef}
                className="input w-full"
                type="text"
                value={props.file}
                onChange={(e) => props.onFile(e.target.value)}
              />
              <div className="naming-chips">
                <span className="naming-chips-label">{t("settings.naming.fields")}</span>
                {FILE_FIELDS.map((f) => (
                  <button
                    key={f.token}
                    type="button"
                    className="naming-chip"
                    title={f.token}
                    onClick={() => insertField(props.file, props.onFile, fileInputRef, f.token)}
                  >
                    {locale === "zh" ? f.zh : f.en}
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      </Row>

      <div className="naming-preview">
        <span className="naming-preview-label">{t("settings.naming.preview")}</span>
        <span className="naming-preview-path">{preview}</span>
      </div>
    </Section>
  );
}

function DepRow(props: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  dep: DependencyCheckItem | null | undefined;
  checking: boolean;
  onCheck: () => void;
  onBrowse?: () => void;
  onOpen?: () => void;
}) {
  const { t } = useI18n();
  const found = props.dep?.found;
  const statusColor = props.dep ? (found ? "var(--success)" : "var(--danger)") : undefined;
  const showCheck = props.dep !== null;

  return (
    <div className="settings-dep">
      <div className="settings-dep-row">
        <span className="settings-dep-label" title={props.label}>{props.label}</span>
        <input
          type="text"
          className="input flex-1 min-w-0"
          value={props.value}
          onChange={(e) => props.onChange(e.target.value)}
          placeholder={props.label}
        />
        {props.dep ? (
          <span
            className="w-5 shrink-0 text-center font-semibold"
            style={{
              color: statusColor,
              fontSize: 15,
              display: props.checking ? "none" : "inline",
            }}
          >
            {found ? "✓" : "✗"}
          </span>
        ) : null}
        {showCheck ? (
          <button
            className="btn-sm shrink-0"
            disabled={props.checking}
            onClick={props.onCheck}
          >
            {props.checking ? "…" : t("settings.check")}
          </button>
        ) : null}
        {props.onBrowse ? (
          <button className="btn-sm shrink-0" onClick={props.onBrowse}>
            {t("settings.browse")}
          </button>
        ) : null}
        {props.onOpen ? (
          <button
            type="button"
            className="icon-btn shrink-0"
            onClick={props.onOpen}
            title={t("common.open_folder")}
            aria-label={t("common.open_folder")}
          >
            <FolderIcon size={15} />
          </button>
        ) : null}
      </div>
      {props.dep && (
        <div className="mt-1.5 text-[11.5px]" style={{ color: statusColor, paddingLeft: 150 }}>
          {found
            ? (props.dep.version || props.dep.path || props.dep.name)
            : t("settings.not_found", { name: props.dep.name })}
        </div>
      )}
    </div>
  );
}
