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
    <div className="flex flex-1 flex-col overflow-y-auto content-surface">
      <div className="flex min-h-full items-center justify-center px-7 py-7">
        <div className="w-full max-w-[560px] animate-fade-in-up">

          {/* ── Header ── */}
          <div className="page-header mb-5">
            <div>
              <div className="eyebrow mb-1.5">AMDL</div>
              <h2 className="page-title">{t("download.new_title")}</h2>
              <p className="page-subtitle">{t("download.new_subtitle")}</p>
            </div>
          </div>

          {/* ── Source panel ── */}
          <section className="panel mb-3">
            <div className="p-4">
              <div className="field-label">{t("download.url")}</div>
              <TagInput
                value={form.urls}
                onChange={(v) => set("urls", v)}
                placeholder={t("download.url.placeholder")}
              />
              <div className="mt-2 flex items-center justify-between" style={{ color: "var(--text-muted)" }}>
                <span className="text-[10.5px]">{t("download.urls_count", { count: urlCount })}</span>
                <span className="text-[10.5px]">
                  {locale === "zh" ? "支持歌曲 / 专辑 / 歌单 / 音乐视频" : "Song / Album / Playlist / Music Video"}
                </span>
              </div>
            </div>
          </section>

          {/* ── Account & output panel ── */}
          <section className="panel mb-3">
            <div className="space-y-3.5 p-4">
              <div>
                <div className="field-label-row">
                  <span>{t("download.cookies")}</span>
                  <button
                    type="button"
                    className="link-btn inline-flex items-center gap-1"
                    onClick={handleAppleLogin}
                    disabled={loggingIn}
                  >
                    {loggingIn ? (
                      <>
                        <svg className="spin" width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round">
                          <path d="M21 12a9 9 0 11-6.22-8.56" />
                        </svg>
                        {t("account.logging_in")}
                      </>
                    ) : (
                      <>
                        <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                          <path d="M20 21v-2a4 4 0 00-4-4H8a4 4 0 00-4 4v2" />
                          <circle cx="12" cy="7" r="4" />
                        </svg>
                        {t("download.login_and_fill")}
                      </>
                    )}
                  </button>
                </div>
                <div className="flex gap-2">
                  <input
                    className="input"
                    placeholder={t("download.cookies_placeholder")}
                    value={form.cookies_path}
                    onChange={(e) => set("cookies_path", e.target.value)}
                  />
                  <button className="btn-sm shrink-0" onClick={browseCookies}>{t("download.cookies.browse")}</button>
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
                  <button className="btn-sm shrink-0" onClick={browseOutput}>{t("download.output.browse")}</button>
                </div>
              </div>
            </div>
          </section>

          {/* ── Format panel ── */}
          <section className="panel mb-4">
            <div className="grid grid-cols-2 gap-3 p-4">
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

          {/* ── Submit ── */}
          <button
            className="btn-primary flex w-full items-center justify-center gap-2 py-[11px] text-[13px] font-semibold tracking-[0.01em]"
            style={{ borderRadius: 10 }}
            onClick={handleSubmit}
          >
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
              <path d="M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4" />
              <polyline points="7 10 12 15 17 10" />
              <line x1="12" y1="15" x2="12" y2="3" />
            </svg>
            {t("download.submit")}
          </button>

          <p className="mt-3 text-center text-[10.5px]" style={{ color: "var(--text-muted)" }}>
            {t("download.settings.hint")}
          </p>
        </div>
      </div>
    </div>
  );
}
