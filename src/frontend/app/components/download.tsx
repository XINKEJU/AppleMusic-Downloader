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
import {
  extractAppleMusicLinks,
  mergeLinkText,
  pickImportFile,
  saveLinkFile,
  splitLinkLines,
  useFolderActions,
  IMPORT_NOTICE_KEY,
  IMPORT_URLS_EVENT,
  PENDING_URLS_KEY,
} from "../desktop";
import { ChevronDownIcon, ExportIcon, FolderIcon, ImportIcon } from "./icons";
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
  const { openFolder, revealFile } = useFolderActions();
  const submitTask = useSubmitTask();
  const [form, setForm] = useState<FormState>(DEFAULT_FORM);
  const [loggingIn, setLoggingIn] = useState(false);
  const [importing, setImporting] = useState(false);
  const [exportingLinks, setExportingLinks] = useState<"m3u8" | "txt" | null>(null);
  const [exportMenuOpen, setExportMenuOpen] = useState(false);
  const loadedRef = useRef(false);
  const importInputRef = useRef<HTMLInputElement>(null);
  const exportWrapRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (typeof window === "undefined") return;

    // 恢复上次的 url 输入（可能已被菜单导入更新）
    const savedUrls = sessionStorage.getItem(PENDING_URLS_KEY) || "";

    fetch(apiUrl("/api/settings"))
      .then((r) => r.json())
      .then((data) => {
        let currentUrls = savedUrls;
        try {
          currentUrls = sessionStorage.getItem(PENDING_URLS_KEY) ?? savedUrls;
        } catch {
          /* ignore */
        }
        setForm(() => ({
          ...DEFAULT_FORM,
          ...(data && Object.keys(data).length > 0 ? data : {}),
          urls: currentUrls,
        }));
      })
      .catch(() => {})
      .finally(() => { loadedRef.current = true; });
  }, []);

  // 菜单栏「导入链接…」在本页已挂载时直接通过事件更新；跨页导入则留下一条提示
  useEffect(() => {
    const onImport = (event: Event) => {
      const detail = (event as CustomEvent<{ text?: string }>).detail;
      if (detail && typeof detail.text === "string") {
        try {
          sessionStorage.setItem(PENDING_URLS_KEY, detail.text);
        } catch {
          /* ignore */
        }
        setForm((prev) => ({ ...prev, urls: detail.text ?? "" }));
      }
    };
    window.addEventListener(IMPORT_URLS_EVENT, onImport);
    return () => window.removeEventListener(IMPORT_URLS_EVENT, onImport);
  }, []);

  useEffect(() => {
    if (typeof window === "undefined") return;
    try {
      const raw = sessionStorage.getItem(IMPORT_NOTICE_KEY);
      if (!raw) return;
      sessionStorage.removeItem(IMPORT_NOTICE_KEY);
      const notice = JSON.parse(raw) as { added?: number; found?: number };
      const added = Number(notice.added) || 0;
      const found = Number(notice.found) || 0;
      if (added > 0) {
        toast.success(t("download.import_done", { count: added }));
      } else {
        toast.info(t("download.import_none_new", { count: Math.max(found, 0) }));
      }
    } catch {
      /* ignore malformed notice */
    }
  }, [t, toast]);

  // 关闭导出菜单：点击外部或按 Esc
  useEffect(() => {
    if (!exportMenuOpen) return;
    const onPointerDown = (event: MouseEvent) => {
      if (exportWrapRef.current && !exportWrapRef.current.contains(event.target as Node)) {
        setExportMenuOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setExportMenuOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [exportMenuOpen]);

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

  const applyImportedText = (content: string) => {
    const links = extractAppleMusicLinks(content);
    if (links.length === 0) {
      toast.error(t("download.import_empty"));
      return;
    }
    const merged = mergeLinkText(form.urls, links);
    if (merged.added === 0) {
      toast.info(t("download.import_none_new", { count: links.length }));
      return;
    }
    set("urls", merged.text);
    toast.success(t("download.import_done", { count: merged.added }));
  };

  const handleImportLinks = async () => {
    if (importing) return;
    // 浏览器模式退化为隐藏的 file input，保证按钮仍然可用
    if (!isTauri()) {
      importInputRef.current?.click();
      return;
    }
    setImporting(true);
    try {
      const file = await pickImportFile();
      if (file) applyImportedText(file.content);
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      toast.error(t("download.import_failed", { detail }));
    } finally {
      setImporting(false);
    }
  };

  const handleBrowserFile = async (file: File | undefined) => {
    if (!file) return;
    try {
      applyImportedText(await file.text());
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      toast.error(t("download.import_failed", { detail }));
    }
  };

  const handleExportLinks = async (kind: "m3u8" | "txt") => {
    setExportMenuOpen(false);
    const links = splitLinkLines(form.urls);
    if (links.length === 0) {
      toast.error(t("download.export_empty"));
      return;
    }
    setExportingLinks(kind);
    try {
      const saved = await saveLinkFile(kind, links);
      if (!saved) return; // 用户取消保存
      const message = t("download.export_done", { count: links.length, path: saved.path });
      if (saved.browser) {
        toast.success(message);
      } else {
        toast.success(message, {
          label: t("common.reveal_file"),
          onClick: () => { void revealFile(saved.path); },
        });
      }
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      toast.error(t("download.export_failed", { detail }));
    } finally {
      setExportingLinks(null);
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
          <div className="hero-side">
            <button
              type="button"
              className="btn-secondary"
              onClick={() => { void openFolder(form.output_path); }}
              title={form.output_path || t("common.open_folder")}
            >
              <FolderIcon size={14} />
              {t("common.open_folder")}
            </button>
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
                <span>{t("download.hint_types")}</span>
              </div>
              <div className="dl-actions">
                <button
                  type="button"
                  className="btn-sm"
                  onClick={handleImportLinks}
                  disabled={importing}
                  title={t("download.import_links_hint")}
                >
                  <ImportIcon />
                  {importing ? "…" : t("download.import_links")}
                </button>
                <div className="menu-wrap dl-action-wrap" ref={exportWrapRef}>
                  <button
                    type="button"
                    className={`btn-sm${exportMenuOpen ? " is-open" : ""}`}
                    onClick={() => setExportMenuOpen((open) => !open)}
                    disabled={exportingLinks !== null}
                    aria-haspopup="menu"
                    aria-expanded={exportMenuOpen}
                    title={t("download.export_links_hint")}
                  >
                    <ExportIcon />
                    {exportingLinks ? "…" : t("download.export_links")}
                    <ChevronDownIcon />
                  </button>
                  {exportMenuOpen && (
                    <div className="menu-pop" role="menu">
                      <button
                        type="button"
                        role="menuitem"
                        className="menu-item"
                        onClick={() => { void handleExportLinks("m3u8"); }}
                      >
                        {t("download.export_as_m3u8")}
                      </button>
                      <button
                        type="button"
                        role="menuitem"
                        className="menu-item"
                        onClick={() => { void handleExportLinks("txt"); }}
                      >
                        {t("download.export_as_txt")}
                      </button>
                    </div>
                  )}
                </div>
                <input
                  ref={importInputRef}
                  type="file"
                  accept=".txt,.csv,.m3u8,.m3u,text/plain,text/csv"
                  hidden
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    e.target.value = "";
                    void handleBrowserFile(file);
                  }}
                />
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
                    <button
                      type="button"
                      className="icon-btn shrink-0"
                      onClick={() => { void openFolder(form.output_path); }}
                      title={t("common.open_folder")}
                      aria-label={t("common.open_folder")}
                    >
                      <FolderIcon size={15} />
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
