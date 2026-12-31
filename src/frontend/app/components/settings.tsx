"use client";

import { useState, useEffect, useCallback, useRef } from "react";
import { apiUrl, pickNativePath } from "../service";
import { useI18n } from "../i18n";
import type { DependencyCheckItem, DependencyCheckResponse, NativeStatus, WrapperStatus } from "../service";
import { useAppStore } from "../appStore";
import { FOCUS_SETTINGS_EVENT, useFolderActions } from "../desktop";
import { FolderIcon } from "./icons";

interface DepDownloadStatus {
  status: string;   // "downloading" | "extracting" | "ok" | "error" | "skipped"
  progress: number;  // 0-100
  error?: string;
}

type SettingsTab = "general" | "quality" | "account" | "advanced";

export default function Settings({ onNavigate }: { onNavigate?: (id: string) => void }) {
  const { t, locale, setLocale } = useI18n();
  const { openFolder } = useFolderActions();
  const { settings: form, updateSetting: set, refreshSettings } = useAppStore();
  const [tab, setTab] = useState<SettingsTab>("general");
  const [deps, setDeps] = useState<DependencyCheckItem[]>([]);
  const [checking, setChecking] = useState<string | null>(null);
  const [downloadProgress, setDownloadProgress] = useState<Record<string, DepDownloadStatus>>({});
  const [wrapperStatus, setWrapperStatus] = useState<WrapperStatus | null>(null);
  const [wrapperTesting, setWrapperTesting] = useState(false);
  const [nativeStatus, setNativeStatus] = useState<NativeStatus | null>(null);
  const [nativeTesting, setNativeTesting] = useState(false);
  const [modeBusy, setModeBusy] = useState(false);
  const [modeMsg, setModeMsg] = useState("");
  const [nativeAppleId, setNativeAppleId] = useState("");
  const [nativePassword, setNativePassword] = useState("");
  const [native2fa, setNative2fa] = useState("");
  const [native2faPending, setNative2faPending] = useState(false);
  const [nativeAuthBusy, setNativeAuthBusy] = useState(false);
  const [nativeAuthMsg, setNativeAuthMsg] = useState("");
  const [syncingSession, setSyncingSession] = useState(false);
  const [syncMsg, setSyncMsg] = useState("");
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
        body: JSON.stringify(nativeStatus?.bundled
          ? { native_lite_enabled: form.native_lite_enabled ?? true, native_lite_embedded: true }
          : {
              native_lite_enabled: form.native_lite_enabled ?? true,
              native_lite_url: form.native_lite_url || "http://127.0.0.1:12340",
            }),
      });
      if (res.ok) setNativeStatus((await res.json()) as NativeStatus);
    } catch {
      /* keep previous status */
    } finally {
      setNativeTesting(false);
    }
  }, [form.native_lite_enabled, form.native_lite_url, nativeStatus?.bundled]);

  const loginSyncMessage = useCallback((data: { cookie_sync?: { ok?: boolean; error?: string | null } }, okZh: string, okEn: string) => {
    const sync = data.cookie_sync;
    if (sync && sync.ok === false) {
      return locale === "zh"
        ? `✓ ${okZh}；网页登录态同步失败：${sync.error || "未知错误"}（可点「重新同步登录态」重试）`
        : `✓ ${okEn}; web session sync failed: ${sync.error || "unknown error"}`;
    }
    return locale === "zh"
      ? `✓ ${okZh}，已自动同步到播放器与下载，无需浏览器导入 cookies`
      : `✓ ${okEn}; shared with the player automatically — no browser cookie import needed`;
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
        setNativeAuthMsg(locale === "zh" ? "请输入 6 位双重认证验证码" : "Enter the 6-digit 2FA code");
      } else {
        setNative2faPending(false);
        setNativeAuthMsg(loginSyncMessage(data, "Apple ID 登录成功，内置原生引擎已就绪", "Signed in; bundled native engine is ready"));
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
      setNativeAuthMsg(loginSyncMessage(data, "双重认证通过，内置原生引擎已就绪", "2FA verified; bundled native engine is ready"));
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
        ? `✓ 已同步登录态（区域 ${data.storefront || "自动"}），播放器与下载共用同一 Apple ID`
        : `✓ Session synced (region ${data.storefront || "auto"})`);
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
      setNativeAuthMsg(locale === "zh" ? "已退出内置原生引擎的 Apple ID 登录" : "Signed out of the bundled native engine");
      await refreshSettings();
    } finally {
      setNativeAuthBusy(false);
    }
  }, [locale, refreshSettings]);

  const refreshWrapperStatus = useCallback(async () => {
    try {
      const res = await fetch(apiUrl("/api/wrapper/status"));
      if (res.ok) setWrapperStatus((await res.json()) as WrapperStatus);
    } catch {
      /* keep previous status */
    }
  }, []);

  useEffect(() => {
    void refreshWrapperStatus();
    void refreshNativeStatus();
  }, [refreshWrapperStatus, refreshNativeStatus]);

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

  const testWrapper = useCallback(async () => {
    setWrapperTesting(true);
    try {
      const res = await fetch(apiUrl("/api/wrapper/test"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          wrapper_enabled: form.wrapper_enabled ?? true,
          wrapper_url: form.wrapper_url ?? "",
          wrapper_decrypt_host: form.wrapper_decrypt_host || "127.0.0.1",
          wrapper_decrypt_port: Number(form.wrapper_decrypt_port) || 10020,
        }),
      });
      if (res.ok) setWrapperStatus((await res.json()) as WrapperStatus);
    } catch {
      /* keep previous status */
    } finally {
      setWrapperTesting(false);
    }
  }, [form.wrapper_enabled, form.wrapper_url, form.wrapper_decrypt_host, form.wrapper_decrypt_port]);

  const bundledMode = nativeStatus?.bundled ?? (form.native_lite_embedded !== false);
  const remoteNativeUrl = (form.native_lite_url || "").trim();
  const isLoopbackNative = /^https?:\/\/(127\.0\.0\.1|localhost|\[::1\])(:|\/|$)/i.test(remoteNativeUrl);
  const remoteUrlConfigured =
    Boolean((form.wrapper_url || "").trim()) || Boolean(remoteNativeUrl && !isLoopbackNative);

  const switchAtmosMode = useCallback(async (target: "bundled" | "remote") => {
    setModeBusy(true);
    setModeMsg("");
    try {
      const res = await fetch(apiUrl("/api/native/mode"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          mode: target,
          remote_url: remoteNativeUrl && !isLoopbackNative ? remoteNativeUrl : undefined,
        }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(data.detail || (locale === "zh" ? "切换失败" : "Switch failed"));
      await refreshSettings();
      if (data.status) setNativeStatus(data.status as NativeStatus);
      await refreshWrapperStatus();
      setModeMsg(target === "bundled"
        ? (locale === "zh" ? "✓ 已切换到内置原生引擎" : "✓ Switched to the bundled native engine")
        : (locale === "zh" ? "✓ 已切换到远程服务" : "✓ Switched to the remote service"));
    } catch (err) {
      setModeMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setModeBusy(false);
    }
  }, [remoteNativeUrl, isLoopbackNative, locale, refreshSettings, refreshWrapperStatus]);

  const wrapperReady =
    wrapperStatus?.reachable &&
    wrapperStatus?.api_compatible &&
    (wrapperStatus?.auth_state === "authenticated" || wrapperStatus?.auth_state === "logged_in");
  const nativeReady =
    nativeStatus?.reachable && nativeStatus?.authenticated && nativeStatus?.key_capable;
  const atmosReady = nativeReady || wrapperReady;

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
              <div className="eyebrow mb-2">Apple Music · {locale === "zh" ? "最高音质" : "Highest Quality"}</div>
              <div className="settings-quality-head">
                <div className="settings-quality-title">
                  {locale === "zh" ? "自动 · 按 Apple 提供的最高规格下载" : "Auto · Best quality Apple offers"}
                </div>
                <span className={atmosReady ? "badge-success" : "badge-warn"} style={{ padding: "4px 10px", fontSize: 12 }}>
                  {atmosReady
                    ? (locale === "zh" ? "● Atmos 已就绪" : "● Atmos ready")
                    : (locale === "zh" ? "● Atmos 未就绪" : "● Atmos not ready")}
                </span>
              </div>
              <p className="settings-quality-desc">
                {locale === "zh"
                  ? "逐首按 Apple 实际提供的最高规格选择：Dolby Atmos 原版 → ALAC 无损 → AAC 256 kbps → HE-AAC。当前档位不可下载或无法解密时自动降级，默认不转码以保留原始音质。"
                  : "Picks the highest tier Apple actually offers per track: Dolby Atmos → ALAC lossless → 256 kbps AAC → HE-AAC. Steps down automatically when a tier is unavailable or cannot be decrypted, with no lossy transcoding by default."}
              </p>
              <div className="mt-3 flex items-center gap-3">
                <button type="button" className="btn-sm" disabled={nativeTesting} onClick={() => void testNative()}>
                  {nativeTesting ? "…" : (locale === "zh" ? "检测 Atmos 状态" : "Check Atmos")}
                </button>
                {!atmosReady && (
                  <button type="button" className="btn-sm is-primary" onClick={() => setTab("account")}>
                    {locale === "zh" ? "去登录 Apple ID" : "Sign in with Apple ID"}
                  </button>
                )}
              </div>
            </section>

            <Section title={locale === "zh" ? "文件格式" : "File Formats"}>
              <Row label={t("settings.audio_format")}>
                <select className="input" value={form.audio_format} onChange={(e) => set("audio_format", e.target.value)}>
                  <option value="">{locale === "zh" ? "不转换（保持 Apple 原格式）" : "Keep original"}</option>
                  <option value="mp3">MP3</option>
                  <option value="wav">WAV</option>
                  <option value="m4a">M4A</option>
                  <option value="ogg">OGG</option>
                </select>
              </Row>
              <Row label={t("settings.lyrics_format")}>
                <select className="input" value={form.synced_lyrics_format} onChange={(e) => set("synced_lyrics_format", e.target.value)}>
                  <option value="lrc">LRC ({locale === "zh" ? "标准歌词" : "Standard"})</option>
                  <option value="ttml">TTML ({locale === "zh" ? "逐字及富文本" : "Word-by-word"})</option>
                  <option value="srt">SRT ({locale === "zh" ? "字幕格式" : "Subtitles"})</option>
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
            <Section anchor="account" title={locale === "zh" ? "Dolby Atmos 原版 · macOS 原生" : "Dolby Atmos Lossless · macOS Native"}>
              <div className="settings-row" style={{ alignItems: "flex-start" }}>
                <span className="settings-label">{locale === "zh" ? "一键切换" : "One-click switch"}</span>
                <div className="settings-control flex flex-col gap-2" style={{ flex: "1 1 auto", width: "auto" }}>
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      className={bundledMode ? "badge-success" : "badge-accent"}
                      style={{ padding: "4px 10px", fontSize: 12 }}
                    >
                      {bundledMode
                        ? (locale === "zh" ? "● 当前：内置原生" : "● Current: Bundled native")
                        : (locale === "zh" ? "● 当前：远程服务" : "● Current: Remote service")}
                    </span>
                    <button
                      type="button"
                      className="btn-sm is-primary shrink-0"
                      disabled={modeBusy}
                      onClick={() => void switchAtmosMode(bundledMode ? "remote" : "bundled")}
                    >
                      {modeBusy
                        ? "…"
                        : bundledMode
                          ? (locale === "zh" ? "⇄ 切换到远程服务" : "⇄ Switch to remote")
                          : (locale === "zh" ? "⇄ 切换到内置原生" : "⇄ Switch to bundled")}
                    </button>
                  </div>
                  <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                    {bundledMode
                      ? (locale === "zh"
                          ? "内置：使用应用自带的 macOS 原生引擎，登录 Apple ID 后即可下载 Atmos 原版；切换会停用远程 Wrapper。"
                          : "Bundled: uses the macOS native engine shipped with the app; sign in with Apple ID for Atmos. Remote Wrapper is disabled.")
                      : (locale === "zh"
                          ? `远程：使用外部 native-lite 或 Docker / Linux 上的 Wrapper v2；${remoteUrlConfigured ? "已保留远程地址" : "请在下方填写「原生服务地址」或「Wrapper 地址」"}。`
                          : `Remote: external native-lite or Wrapper v2 on Docker / Linux; ${remoteUrlConfigured ? "remote URL retained" : "enter a remote native or wrapper URL below"}.`)}
                  </div>
                  {modeMsg && (
                    <div className="text-[11.5px]" style={{ color: "var(--text-dim)" }}>
                      {modeMsg}
                    </div>
                  )}
                </div>
              </div>

              <ToggleRow
                label={locale === "zh" ? "启用 macOS 原生解密" : "Enable macOS native decryption"}
                checked={form.native_lite_enabled ?? true}
                onChange={(v) => set("native_lite_enabled", v)}
              />

              {!bundledMode && (
                <Row label={locale === "zh" ? "原生服务地址" : "Native service URL"}>
                  <input
                    className="input w-full"
                    type="text"
                    value={form.native_lite_url ?? "http://127.0.0.1:12340"}
                    placeholder="http://127.0.0.1:12340"
                    onChange={(e) => set("native_lite_url", e.target.value)}
                  />
                </Row>
              )}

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

              {bundledMode && (
                <div className="settings-row" style={{ alignItems: "flex-start" }}>
                  <span className="settings-label">{locale === "zh" ? "Apple ID 登录" : "Apple ID sign-in"}</span>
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
                          {nativeAuthBusy ? "…" : (locale === "zh" ? "验证并启动" : "Verify & start")}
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
                          {nativeAuthBusy ? "…" : (locale === "zh" ? "登录并启动" : "Sign in & start")}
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
                          {syncingSession ? "…" : (locale === "zh" ? "↻ 重新同步登录态" : "↻ Re-sync session")}
                        </button>
                        {form.cookies_source === "native" && (
                          <span className="text-[11.5px]" style={{ color: "var(--success)" }}>
                            {locale === "zh" ? "已同步到主程序" : "Shared with app"}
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
                      {locale === "zh"
                        ? "凭据仅发送给本机内置引擎，不写入配置文件；登录成功后自动分享 media-user-token 给播放器与下载，无需再从浏览器导出导入 cookies。"
                        : "Credentials go only to the local bundled engine and are never written to settings. On sign-in the media-user-token is shared with the player automatically — no browser cookie export/import needed."}
                    </div>
                  </div>
                </div>
              )}
            </Section>

            <details className="settings-section">
              <summary className="settings-advanced-summary">
                <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round">
                  <polyline points="9 6 15 12 9 18" />
                </svg>
                {locale === "zh" ? "备选 · Wrapper v2（Docker / 远程 Linux）" : "Fallback · Wrapper v2 (Docker / remote Linux)"}
              </summary>
              <div className="settings-card animate-fade-in-up" style={{ animationDuration: "0.25s" }}>
                <ToggleRow
                  label={locale === "zh" ? "启用 Wrapper v2" : "Enable Wrapper v2"}
                  checked={form.wrapper_enabled ?? true}
                  onChange={(v) => set("wrapper_enabled", v)}
                />
                <Row label={locale === "zh" ? "Wrapper 地址" : "Wrapper URL"}>
                  <input
                    className="input w-full"
                    type="text"
                    value={form.wrapper_url ?? ""}
                    placeholder="http://127.0.0.1:8080"
                    onChange={(e) => set("wrapper_url", e.target.value)}
                  />
                </Row>
                <Row label={locale === "zh" ? "解密 TCP" : "Decrypt TCP"}>
                  <div className="flex w-full items-center gap-2">
                    <input
                      className="input min-w-0 flex-1"
                      type="text"
                      value={form.wrapper_decrypt_host ?? "127.0.0.1"}
                      placeholder="127.0.0.1"
                      onChange={(e) => set("wrapper_decrypt_host", e.target.value)}
                    />
                    <span style={{ color: "var(--text-muted)" }}>:</span>
                    <input
                      className="input w-24 shrink-0"
                      type="number"
                      min={1}
                      max={65535}
                      value={form.wrapper_decrypt_port ?? 10020}
                      onChange={(e) => set("wrapper_decrypt_port", Number(e.target.value))}
                    />
                  </div>
                </Row>
                <div className="settings-row" style={{ alignItems: "flex-start" }}>
                  <span className="settings-label">{locale === "zh" ? "连接状态" : "Status"}</span>
                  <div className="settings-control flex flex-col gap-1.5" style={{ flex: "1 1 auto", width: "auto" }}>
                    <div className="flex items-center gap-2">
                      <button type="button" className="btn-sm shrink-0" disabled={wrapperTesting} onClick={() => void testWrapper()}>
                        {wrapperTesting ? "…" : (locale === "zh" ? "检测连接" : "Test connection")}
                      </button>
                      <span
                        className="text-[12px]"
                        style={{
                          color: wrapperReady
                            ? "var(--success)"
                            : wrapperStatus?.reachable
                              ? "var(--warn)"
                              : "var(--text-muted)",
                        }}
                      >
                        {wrapperStatus
                          ? wrapperReady
                            ? (locale === "zh" ? "✓ 已就绪" : "✓ Ready")
                            : wrapperStatus.reachable
                              ? (locale === "zh" ? "◐ 已连接" : "◐ Connected")
                              : (locale === "zh" ? "✗ 未连接" : "✗ Offline")
                          : (locale === "zh" ? "尚未检测" : "Not checked")}
                      </span>
                    </div>
                    {wrapperStatus && (
                      <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                        {wrapperStatus.message}
                        {wrapperStatus.version && ` · v${wrapperStatus.version}`}
                      </div>
                    )}
                    <div className="text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                      {locale === "zh"
                        ? "配置会保存在本机，从访达或 Dock 启动软件同样生效；搭建步骤见「安装指南」。"
                        : "Saved locally and applied even when launched from Finder/Dock; see the install guide for setup steps."}
                    </div>
                  </div>
                </div>
              </div>
            </details>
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

            <Section title={locale === "zh" ? "登录态与引擎" : "Session & Engine"}>
              {form.cookies_source === "native" && (
                <div className="text-[11.5px]" style={{ color: "var(--success)", padding: "10px 16px 0" }}>
                  {locale === "zh"
                    ? "✓ 当前由内置 Apple ID 登录自动同步，无需手动导入 cookies（修改此项将恢复为手动模式）"
                    : "✓ Automatically synced from the bundled Apple ID sign-in; no manual cookie import needed"}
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
                <select className="input" value={form.download_mode} onChange={(e) => set("download_mode", e.target.value)}>
                  <option value="ytdlp">ytdlp</option>
                  <option value="nm3u8dlre">N_m3u8DL-RE</option>
                </select>
              </Row>
            </Section>

            <Section title={locale === "zh" ? "文件命名" : "File Naming"}>
              <DepRow
                label={t("settings.template_folder_album")}
                value={form.template_folder_album}
                onChange={(v) => set("template_folder_album", v)}
                dep={null}
                checking={false}
                onCheck={() => {}}
              />
              <DepRow
                label={t("settings.template_file_single_disc")}
                value={form.template_file_single_disc}
                onChange={(v) => set("template_file_single_disc", v)}
                dep={null}
                checking={false}
                onCheck={() => {}}
              />
            </Section>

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
