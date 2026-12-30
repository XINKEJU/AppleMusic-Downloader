"use client";

import { useState, useEffect, useCallback, useRef } from "react";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";
import {
  useBackendStatus,
  useCheckUpdate,
  type UpdateInfo,
  fetchAccount,
  storefrontName,
  ACCOUNT_CHANGED_EVENT,
  type AccountStatus,
} from "../service";
import { useToast } from "./Toast";

const NAV_ITEMS = [
  {
    id: "download",
    key: "nav.download",
    icon: (
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
        <path d="M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4" />
        <polyline points="7 10 12 15 17 10" />
        <line x1="12" y1="15" x2="12" y2="3" />
      </svg>
    ),
  },
  {
    id: "library",
    key: "nav.library",
    icon: (
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
        <path d="M9 18V5l12-2v13" />
        <circle cx="6" cy="18" r="3" />
        <circle cx="18" cy="16" r="3" />
      </svg>
    ),
  },
  {
    id: "queue",
    key: "nav.queue",
    icon: (
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
        <line x1="8" y1="6" x2="21" y2="6" />
        <line x1="8" y1="12" x2="21" y2="12" />
        <line x1="8" y1="18" x2="21" y2="18" />
        <line x1="3" y1="6" x2="3.01" y2="6" />
        <line x1="3" y1="12" x2="3.01" y2="12" />
        <line x1="3" y1="18" x2="3.01" y2="18" />
      </svg>
    ),
  },
  {
    id: "settings",
    key: "nav.settings",
    icon: (
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
        <circle cx="12" cy="12" r="3" />
        <path d="M19.4 15a1.65 1.65 0 00.33 1.82l.06.06a2 2 0 010 2.83 2 2 0 01-2.83 0l-.06-.06a1.65 1.65 0 00-1.82-.33 1.65 1.65 0 00-1 1.51V21a2 2 0 01-4 0v-.09A1.65 1.65 0 009 19.4a1.65 1.65 0 00-1.82.33l-.06.06a2 2 0 01-2.83 0 2 2 0 010-2.83l.06-.06A1.65 1.65 0 004.68 15a1.65 1.65 0 00-1.51-1H3a2 2 0 010-4h.09A1.65 1.65 0 004.6 9a1.65 1.65 0 00-.33-1.82l-.06-.06a2 2 0 112.83-2.83l.06.06A1.65 1.65 0 009 4.68a1.65 1.65 0 001-1.51V3a2 2 0 114 0v.09a1.65 1.65 0 001 1.51 1.65 1.65 0 001.82-.33l.06-.06a2 2 0 112.83 2.83l-.06.06A1.65 1.65 0 0019.4 9a1.65 1.65 0 001.51 1H21a2 2 0 010 4h-.09a1.65 1.65 0 00-1.51 1z" />
      </svg>
    ),
  },
];

export default function Sidebar({ active, onNavigate }: { active: string; onNavigate: (id: string) => void }) {
  const { t, locale, setLocale } = useI18n();
  const { theme, toggle } = useTheme();
  const { version, check: checkBackend } = useBackendStatus();
  const { updateInfo, checking, check } = useCheckUpdate();
  const toast = useToast();
  const [showModal, setShowModal] = useState(false);
  const [account, setAccount] = useState<AccountStatus | null>(null);
  const accountRetryRef = useRef(0);

  const refreshAccount = useCallback(() => {
    fetchAccount().then(setAccount).catch(() => {});
  }, []);

  useEffect(() => {
    checkBackend();
    check();
    refreshAccount();
    const onChange = () => refreshAccount();
    window.addEventListener(ACCOUNT_CHANGED_EVENT, onChange);
    return () => window.removeEventListener(ACCOUNT_CHANGED_EVENT, onChange);
  }, [check, checkBackend, refreshAccount]);

  // A persisted snapshot is shown immediately; poll briefly until the
  // background validation returns a definitive (non-cached) result.
  useEffect(() => {
    if (account && !account.cached) {
      accountRetryRef.current = 0;
      return;
    }
    if (!account?.logged_in || !account.cached || accountRetryRef.current >= 4) return;
    const timer = window.setTimeout(() => {
      accountRetryRef.current += 1;
      refreshAccount();
    }, 2500);
    return () => window.clearTimeout(timer);
  }, [account, refreshAccount]);

  const handleVersionClick = async () => {
    if (updateInfo?.has_update) {
      setShowModal(true);
      return;
    }
    toast.info(t("update.checking"));
    const res = await check(true);
    if (res?.has_update) {
      setShowModal(true);
    } else {
      toast.success(t("update.up_to_date"));
    }
  };

  const loggedIn = !!account?.logged_in;
  const accountChecking = account === null;

  return (
    <>
      <nav
        className="flex h-screen w-[188px] shrink-0 flex-col relative z-10"
        style={{
          background: "var(--sidebar-bg)",
          backdropFilter: "blur(var(--sidebar-blur)) saturate(var(--sidebar-saturate))",
          WebkitBackdropFilter: "blur(var(--sidebar-blur)) saturate(var(--sidebar-saturate))",
          borderRight: "1px solid var(--sidebar-border)",
          transition: "background 0.4s var(--ease-spring), border-color 0.4s var(--ease-spring)",
        }}
      >
        {/* Brand — draggable title area */}
        <div
          className="flex shrink-0 items-center gap-2.5 px-4 pb-3.5 pt-5"
          style={{ WebkitAppRegion: "drag" } as React.CSSProperties}
        >
          <div
            className="flex h-7 w-7 items-center justify-center rounded-[8px]"
            style={{
              background: "linear-gradient(145deg, #fb7185, #ef4444)",
              boxShadow: "0 3px 10px rgba(239, 68, 68, 0.28)",
            }}
          >
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="#fff" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
              <path d="M9 18V5l12-2v13" />
              <circle cx="6" cy="18" r="3" />
              <circle cx="18" cy="16" r="3" />
            </svg>
          </div>
          <div className="min-w-0 leading-tight">
            <div className="text-[12px] font-semibold tracking-[0.02em]" style={{ color: "var(--text-heading)" }}>
              AMDL
            </div>
            <div className="truncate text-[9.5px]" style={{ color: "var(--text-muted)" }}>
              Apple Music
            </div>
          </div>
        </div>

        {/* Nav items */}
        <div className="flex-1 overflow-y-auto px-2 pt-1">
          <ul className="flex flex-col gap-0.5">
            {NAV_ITEMS.map((item) => {
              const isSelected = active === item.id;
              return (
                <li key={item.id}>
                  <button
                    onClick={() => onNavigate(item.id)}
                    className={[
                      "group relative flex w-full items-center gap-2.5 rounded-[9px] px-2.5 py-[7px] text-[12.5px] font-medium",
                      "transition-all",
                      isSelected
                        ? "text-[var(--foreground)]"
                        : "text-[var(--text-muted)] hover:text-[var(--text-dim)]",
                    ].join(" ")}
                    style={{
                      transitionDuration: "0.22s",
                      transitionTimingFunction: "var(--ease-spring)",
                      background: isSelected ? "var(--sidebar-active)" : "transparent",
                    }}
                  >
                    <span
                      className="absolute inset-y-1.5 left-0 w-[2.5px] rounded-full transition-all"
                      style={{
                        transitionDuration: "0.3s",
                        transitionTimingFunction: "var(--ease-spring-bounce)",
                        background: isSelected ? "var(--accent)" : "transparent",
                        opacity: isSelected ? 1 : 0,
                        transform: isSelected ? "scaleY(1)" : "scaleY(0.5)",
                      }}
                    />
                    <span
                      className="transition-all"
                      style={{
                        transitionDuration: "0.22s",
                        transitionTimingFunction: "var(--ease-spring)",
                        color: isSelected ? "var(--accent)" : undefined,
                        transform: isSelected ? "scale(1.04)" : "scale(1)",
                      }}
                    >
                      {item.icon}
                    </span>
                    <span>{t(item.key)}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        </div>

        {/* Bottom controls */}
        <div className="shrink-0 space-y-2.5 px-3 pb-3.5" style={{ borderTop: "1px solid var(--divider)", paddingTop: 12 }}>
          {/* Account chip */}
          <button
            className="account-chip"
            onClick={() => onNavigate("library")}
            title={
              accountChecking
                ? t("account.checking")
                : loggedIn
                  ? t("account.logged_in")
                  : t("account.not_logged_in")
            }
          >
            <span
              className="h-1.5 w-1.5 shrink-0 rounded-full"
              style={{
                background: loggedIn ? "var(--success)" : "var(--text-muted)",
                boxShadow: loggedIn ? "0 0 0 3px var(--success-soft)" : undefined,
              }}
            />
            <span className="min-w-0 flex-1">
              <span className="block truncate text-[11px] font-medium" style={{ color: loggedIn ? "var(--text-body)" : "var(--text-dim)" }}>
                {accountChecking
                  ? t("account.checking")
                  : loggedIn
                    ? `Apple ID · ${storefrontName(account?.storefront, locale)}`
                    : t("account.not_logged_in")}
              </span>
            </span>
            <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" style={{ color: "var(--text-muted)", flexShrink: 0 }}>
              <polyline points="9 18 15 12 9 6" />
            </svg>
          </button>

          {/* Language + theme row */}
          <div className="flex items-center justify-between gap-2">
            <div className="segmented">
              <button data-active={locale === "zh"} onClick={() => setLocale("zh")}>中</button>
              <button data-active={locale === "en"} onClick={() => setLocale("en")}>EN</button>
            </div>
            <button
              className="icon-btn"
              onClick={toggle}
              title={theme === "dark" ? t("nav.theme.light") : t("nav.theme.dark")}
            >
              {theme === "dark" ? (
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                  <circle cx="12" cy="12" r="4" />
                  <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" />
                </svg>
              ) : (
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M21 12.79A9 9 0 1111.21 3 7 7 0 0021 12.79z" />
                </svg>
              )}
            </button>
          </div>

          {/* Version & update checker */}
          <button
            onClick={handleVersionClick}
            disabled={checking}
            className="flex w-full items-center gap-2 text-left cursor-pointer transition-opacity hover:opacity-80"
            title={updateInfo?.has_update ? t("update.available") : t("update.up_to_date")}
          >
            <span
              className={[
                "h-1.5 w-1.5 shrink-0 rounded-full transition-colors",
                updateInfo?.has_update
                  ? "bg-amber-500 animate-pulse ring-2 ring-amber-500/20"
                  : "bg-emerald-500/70",
              ].join(" ")}
            />
            <span className="truncate text-[10px]" style={{ color: "var(--text-muted)" }}>
              {updateInfo?.has_update
                ? `v${updateInfo.current_version} → v${updateInfo.latest_version}`
                : version
                  ? `v${version}`
                  : "AMDL"}
            </span>
            {updateInfo?.has_update && (
              <span className="ml-auto rounded bg-amber-500/15 px-1 py-0.5 text-[8px] font-semibold uppercase tracking-wider text-amber-500">
                New
              </span>
            )}
          </button>
        </div>
      </nav>

      {showModal && updateInfo && (
        <UpdateModal updateInfo={updateInfo} onClose={() => setShowModal(false)} />
      )}
    </>
  );
}

function UpdateModal({ updateInfo, onClose }: { updateInfo: UpdateInfo; onClose: () => void }) {
  const { t } = useI18n();

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4 animate-fade-in-up"
      style={{
        background: "rgba(0, 0, 0, 0.55)",
        backdropFilter: "blur(8px)",
        WebkitBackdropFilter: "blur(8px)",
      }}
      onClick={onClose}
    >
      <div
        className="w-full max-w-[400px] rounded-2xl p-6 shadow-2xl animate-spring-in"
        style={{
          background: "var(--panel-bg)",
          border: "1px solid var(--panel-border)",
          boxShadow: "0 20px 40px rgba(0, 0, 0, 0.45)",
          backdropFilter: "blur(20px)",
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-4 flex items-center justify-between">
          <div className="flex items-center gap-2">
            <span className="flex h-6 w-6 items-center justify-center rounded-full bg-amber-500/20 text-xs font-bold text-amber-500">
              ↑
            </span>
            <h3 className="text-[14px] font-semibold" style={{ color: "var(--text-heading)" }}>
              {t("update.title")}
            </h3>
          </div>
          <span className="rounded-full bg-emerald-500/15 px-2 py-0.5 text-[10px] font-medium text-emerald-400">
            {t("update.available")}
          </span>
        </div>

        <div
          className="mb-4 flex items-center justify-between rounded-lg p-2.5"
          style={{ background: "var(--input-bg)", border: "1px solid var(--input-border)" }}
        >
          <div className="text-[11px]" style={{ color: "var(--text-dim)" }}>
            <span>{t("update.current")}: </span>
            <span className="font-mono font-medium text-foreground">v{updateInfo.current_version}</span>
          </div>
          <div className="text-[11px]" style={{ color: "var(--text-dim)" }}>
            <span>{t("update.latest")}: </span>
            <span className="font-mono font-semibold text-emerald-400">v{updateInfo.latest_version}</span>
          </div>
        </div>

        {updateInfo.release_notes && (
          <div className="mb-5">
            <div className="mb-1.5 text-[10.5px] font-medium" style={{ color: "var(--text-dim)" }}>
              {t("update.changelog")}
            </div>
            <div
              className="max-h-[160px] overflow-y-auto rounded-lg p-3 font-mono text-[11px] leading-relaxed whitespace-pre-wrap"
              style={{
                background: "var(--log-bg)",
                color: "var(--log-text)",
                border: "1px solid var(--card-border)",
              }}
            >
              {updateInfo.release_notes}
            </div>
          </div>
        )}

        <div className="flex gap-2">
          <button onClick={onClose} className="btn-secondary flex-1 py-2 text-[12px] font-medium" style={{ borderRadius: 8 }}>
            {t("update.close")}
          </button>
          <button
            onClick={() => {
              window.open(updateInfo.release_url, "_blank");
              onClose();
            }}
            className="btn-primary flex-1 py-2 text-[12px] font-medium"
            style={{ borderRadius: 8 }}
          >
            {t("update.download_btn")}
          </button>
        </div>
      </div>
    </div>
  );
}
