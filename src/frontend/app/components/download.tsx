"use client";

import { useState, useEffect, useRef, useCallback } from "react";
import TagInput from "./TagInput";
import {
  FormState,
  DEFAULT_FORM,
  useSubmitTask,
  apiUrl,
  isTauri,
  pickNativePath,
  loginWithAppleId,
  classifyLoginError,
  ACCOUNT_CHANGED_EVENT,
} from "../service";
import { useI18n } from "../i18n";
import { useToast } from "./Toast";

const AUDIO_FORMATS = [
  { value: "", label: "None" },
  { value: "mp3", label: "MP3" },
  { value: "wav", label: "WAV" },
  { value: "m4a", label: "M4A" },
  { value: "ogg", label: "OGG" },
];

const AUDIO_FORMATS_ZH = [
  { value: "", label: "不转换" },
  { value: "mp3", label: "MP3" },
  { value: "wav", label: "WAV" },
  { value: "m4a", label: "M4A" },
  { value: "ogg", label: "OGG" },
];

declare global {
  interface Window {
    pywebview?: { api: { open_file: () => Promise<string>; open_folder: () => Promise<string> } };
  }
}

export default function Download({ onNavigate }: { onNavigate?: (id: string) => void }) {
  const { t, locale } = useI18n();
  const toast = useToast();
  const submitTask = useSubmitTask();
  const [form, setForm] = useState<FormState>(DEFAULT_FORM);
  const [loggingIn, setLoggingIn] = useState(false);
  const loadedRef = useRef(false);

  useEffect(() => {
    if (typeof window === "undefined") return;

    // 恢复上次的 url 输入
    const savedUrls = sessionStorage.getItem("amdl_pending_urls") || "";

    fetch(apiUrl("/api/settings"))
      .then((r) => r.json())
      .then((data) => {
        setForm(() => ({
          ...DEFAULT_FORM,
          ...(data && Object.keys(data).length > 0 ? data : {}),
          urls: savedUrls,
        }));
      })
      .catch(() => {})
      .finally(() => { loadedRef.current = true; });
  }, []);

  // 账号在其他页面登录/退出后同步 cookies 路径
  useEffect(() => {
    const onAccount = (event: Event) => {
      const detail = (event as CustomEvent<{ cookies_path?: string }>).detail;
      if (detail && typeof detail.cookies_path === "string") {
        setForm((prev) => ({ ...prev, cookies_path: detail.cookies_path ?? "" }));
      }
    };
    window.addEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
    return () => window.removeEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
  }, []);

  // 去抖保存设置：不在 setForm updater 内发请求，避免重复写入与乱序覆盖
  useEffect(() => {
    if (!loadedRef.current) return;
    const { urls: _unused, ...rest } = form;
    void _unused;
    const timer = setTimeout(() => {
      fetch(apiUrl("/api/settings"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(rest),
      }).catch(() => {});
    }, 300);
    return () => clearTimeout(timer);
  }, [form]);

  const set = (key: keyof FormState, value: string) => {
    if (key === "urls" && typeof window !== "undefined") {
      sessionStorage.setItem("amdl_pending_urls", value);
    }
    setForm((prev) => ({ ...prev, [key]: value }));
  };

  const urlCount = form.urls.split("\n").map((s) => s.trim()).filter(Boolean).length;

  const handleAppleLogin = useCallback(async () => {
    if (!isTauri()) {
      toast.info(t("account.login.browser_only"));
      return;
    }
    setLoggingIn(true);
    try {
      const res = await loginWithAppleId();
      if (res?.cookies_path) {
        set("cookies_path", res.cookies_path);
        toast.success(t("account.logged_in"));
      }
    } catch (err) {
      const { key, detail } = classifyLoginError(err);
      toast.error(t(key, detail ? { detail } : undefined));
    } finally {
      setLoggingIn(false);
    }
  }, [t, toast]);

  const handleSubmit = async () => {
    if (urlCount === 0) {
      toast.error(t("download.urls_empty"));
      return;
    }
    if (!form.cookies_path || !form.cookies_path.trim()) {
      toast.error(t("download.cookies_empty"));
      return;
    }
    try {
      await submitTask(form);
      // 提交成功后清空暂存
      sessionStorage.removeItem("amdl_pending_urls");
      toast.success(t("download.submit"));
      onNavigate?.("queue");
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (msg === "NETWORK_ERROR") {
        toast.error(t("download.failed.backend"));
      } else {
        toast.error(`${t("download.failed")}: ${msg}`);
      }
    }
  };

  const browseCookies = async () => {
    const picked = await pickNativePath("pick_cookies_file");
    if (picked) {
      set("cookies_path", picked);
      return;
    }
    if (window.pywebview?.api) {
      window.pywebview.api.open_file().then((path: string) => { if (path) set("cookies_path", path); });
      return;
    }
    document.querySelector<HTMLInputElement>('input[placeholder="' + t("download.cookies_placeholder") + '"]')?.focus();
  };

  const browseOutput = async () => {
    const picked = await pickNativePath("pick_output_dir");
    if (picked) {
      set("output_path", picked);
      return;
    }
    if (window.pywebview?.api) {
      window.pywebview.api.open_folder().then((path: string) => { if (path) set("output_path", path); });
    }
  };

  return (
    <div className="content-surface">
      <div className="page-wrap is-narrow">
        <section className="hero">
          <div className="hero-art art-red">
            <svg width="46" height="46" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
              <path d="M12 3v12" />
              <polyline points="7 10 12 15 17 10" />
              <path d="M5 19h14" />
            </svg>
          </div>
          <div className="hero-meta">
            <div className="eyebrow mb-1.5">Apple Music</div>
            <h1 className="hero-title">{t("download.new_title")}</h1>
            <p className="hero-sub">{t("download.new_subtitle")}</p>
          </div>
        </section>

        <div className="download-grid">
          <div className="download-col">
            <section className="panel dl-card">
              <div className="dl-card-head">
                <div className="dl-card-title">
                  <span className="dl-card-icon">
                    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M10 13a5 5 0 007.54.54l3-3a5 5 0 00-7.07-7.07l-1.72 1.71" />
                      <path d="M14 11a5 5 0 00-7.54-.54l-3 3a5 5 0 007.07 7.07l1.71-1.71" />
                    </svg>
                  </span>
                  {t("download.url")}
                </div>
                <span className="badge badge-accent">{t("download.urls_count", { count: urlCount })}</span>
              </div>
              <TagInput
                value={form.urls}
                onChange={(v) => set("urls", v)}
                placeholder={t("download.url.placeholder")}
              />
              <div className="dl-hint">
                <span>{locale === "zh" ? "支持歌曲 / 专辑 / 歌单 / 音乐视频" : "Song / Album / Playlist / Music Video"}</span>
              </div>
            </section>

            <button
              className="btn-primary dl-submit"
              onClick={handleSubmit}
            >
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                <path d="M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4" />
                <polyline points="7 10 12 15 17 10" />
                <line x1="12" y1="15" x2="12" y2="3" />
              </svg>
              {t("download.submit")}
            </button>
            <p className="dl-footnote">{t("download.settings.hint")}</p>
          </div>

          <div className="download-col">
            <section className="panel dl-card">
              <div className="dl-card-head">
                <div className="dl-card-title">
                  <span className="dl-card-icon">
                    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M20 21v-2a4 4 0 00-4-4H8a4 4 0 00-4 4v2" />
                      <circle cx="12" cy="7" r="4" />
                    </svg>
                  </span>
                  {t("download.section_output")}
                </div>
                <button
                  type="button"
                  className="btn-sm"
                  onClick={handleAppleLogin}
                  disabled={loggingIn}
                >
                  {loggingIn ? (
                    <>
                      <svg className="spin" width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round">
                        <path d="M21 12a9 9 0 11-6.22-8.56" />
                      </svg>
                      {t("account.logging_in")}
                    </>
                  ) : (
                    <>
                      <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                        <path d="M15 3h4a2 2 0 012 2v14a2 2 0 01-2 2h-4" />
                        <polyline points="10 17 15 12 10 7" />
                        <line x1="15" y1="12" x2="3" y2="12" />
                      </svg>
                      {t("download.login_and_fill")}
                    </>
                  )}
                </button>
              </div>
              <div className="space-y-4">
                <div>
                  <div className="field-label">{t("download.cookies")}</div>
                  <div className="flex gap-2">
                    <input
                      className="input"
                      placeholder={t("download.cookies_placeholder")}
                      value={form.cookies_path}
                      onChange={(e) => set("cookies_path", e.target.value)}
                    />
                    <button className="btn-sm shrink-0" onClick={browseCookies}>
                      {t("download.cookies.browse")}
                    </button>
                  </div>
                </div>
                <div>
                  <div className="field-label">{t("download.output")}</div>
                  <div className="flex gap-2">
                    <input
                      className="input"
                      placeholder={t("download.output_placeholder")}
                      value={form.output_path}
                      onChange={(e) => set("output_path", e.target.value)}
                    />
                    <button className="btn-sm shrink-0" onClick={browseOutput}>
                      {t("download.output.browse")}
                    </button>
                  </div>
                </div>
              </div>
            </section>

            <section className="panel dl-card">
              <div className="dl-card-head" style={{ marginBottom: 14 }}>
                <div className="dl-card-title">
                  <span className="dl-card-icon">
                    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round">
                      <line x1="4" y1="7" x2="20" y2="7" />
                      <circle cx="9" cy="7" r="2" fill="var(--accent)" stroke="none" />
                      <line x1="4" y1="17" x2="20" y2="17" />
                      <circle cx="15" cy="17" r="2" fill="var(--accent)" stroke="none" />
                    </svg>
                  </span>
                  {t("download.section_format")}
                </div>
              </div>
              <div className="grid grid-cols-2 gap-3">
                <div>
                  <label className="field-label">{t("download.audio_format")}</label>
                  <select
                    className="input"
                    value={form.audio_format}
                    onChange={(e) => set("audio_format", e.target.value)}
                  >
                    {(locale === "zh" ? AUDIO_FORMATS_ZH : AUDIO_FORMATS).map((fmt) => (
                      <option key={fmt.value} value={fmt.value}>{fmt.label}</option>
                    ))}
                  </select>
                </div>
                <div>
                  <label className="field-label">{t("settings.lyrics_format")}</label>
                  <select
                    className="input"
                    value={form.synced_lyrics_format}
                    onChange={(e) => set("synced_lyrics_format", e.target.value)}
                  >
                    <option value="lrc">LRC ({locale === "zh" ? "标准" : "Standard"})</option>
                    <option value="ttml">TTML ({locale === "zh" ? "逐字" : "Word-by-word"})</option>
                    <option value="srt">SRT ({locale === "zh" ? "字幕" : "Subtitles"})</option>
                  </select>
                </div>
              </div>
            </section>
          </div>
        </div>
      </div>
    </div>
  );
}
