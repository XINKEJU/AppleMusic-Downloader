"use client";

import { useState, useEffect, useCallback, useRef, type ReactNode } from "react";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";
import { usePlayer } from "../player";
import {
  apiUrl,
  useBackendStatus,
  useCheckUpdate,
  type UpdateInfo,
  fetchAccount,
  storefrontName,
  ACCOUNT_CHANGED_EVENT,
  type AccountStatus,
  type NativeStatus,
} from "../service";
import {
  MENU_ACTION,
  MENU_EVENT,
  TASKS_CHANGED_EVENT,
  focusSettingsSection,
} from "../desktop";
import { useToast } from "./Toast";
import { useFolderActions } from "../desktop";
import { FolderIcon } from "./icons";
import { TrackArtwork } from "./TrackArtwork";

function LocalMusicIcon() {
  return (
    <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
      <rect x="3" y="4" width="18" height="13" rx="2" />
      <path d="M8 21h8" />
      <path d="M12 17v4" />
      <path d="M10 12V8l5-1v4" />
      <circle cx="8.7" cy="12" r="1.4" />
      <circle cx="13.7" cy="11" r="1.4" />
    </svg>
  );
}

function LibraryIcon() {
  return (
    <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
      <path d="M9 18V5l12-2v13" />
      <circle cx="6" cy="18" r="3" />
      <circle cx="18" cy="16" r="3" />
    </svg>
  );
}

function QueueIcon() {
  return (
    <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
      <line x1="8" y1="6" x2="20" y2="6" />
      <line x1="8" y1="12" x2="20" y2="12" />
      <line x1="8" y1="18" x2="20" y2="18" />
      <circle cx="4" cy="6" r="1" fill="currentColor" stroke="none" />
      <circle cx="4" cy="12" r="1" fill="currentColor" stroke="none" />
      <circle cx="4" cy="18" r="1" fill="currentColor" stroke="none" />
    </svg>
  );
}

function SettingsIcon() {
  return (
    <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.65 1.65 0 00.33 1.82l.06.06a2 2 0 010 2.83 2 2 0 01-2.83 0l-.06-.06a1.65 1.65 0 00-1.82-.33 1.65 1.65 0 00-1 1.51V21a2 2 0 01-4 0v-.09A1.65 1.65 0 009 19.4a1.65 1.65 0 00-1.82.33l-.06.06a2 2 0 01-2.83 0 2 2 0 010-2.83l.06-.06A1.65 1.65 0 004.68 15a1.65 1.65 0 00-1.51-1H3a2 2 0 010-4h.09A1.65 1.65 0 004.6 9a1.65 1.65 0 00-.33-1.82l-.06-.06a2 2 0 112.83-2.83l.06.06A1.65 1.65 0 009 4.68a1.65 1.65 0 001-1.51V3a2 2 0 114 0v.09a1.65 1.65 0 001 1.51 1.65 1.65 0 001.82-.33l.06-.06a2 2 0 112.83 2.83l-.06.06A1.65 1.65 0 0019.4 9a1.65 1.65 0 001.51 1H21a2 2 0 010 4h-.09a1.65 1.65 0 00-1.51 1z" />
    </svg>
  );
}

function PersonIcon({ size = 15 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
      <path d="M20 21v-2a4 4 0 00-4-4H8a4 4 0 00-4 4v2" />
      <circle cx="12" cy="7" r="4" />
    </svg>
  );
}

function ImportIcon() {
  return (
    <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
      <path d="M12 3v12" />
      <polyline points="7.5 10.5 12 15 16.5 10.5" />
      <path d="M4 17v2a2 2 0 002 2h12a2 2 0 002-2v-2" />
    </svg>
  );
}

function NowPlayingIcon() {
  return (
    <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
      <circle cx="12" cy="12" r="9" />
      <circle cx="12" cy="12" r="2.4" fill="currentColor" stroke="none" />
    </svg>
  );
}

/** Apple Music-style animated level meter shown next to the active section. */
function Equalizer({ playing }: { playing: boolean }) {
  return (
    <span className={`eq-bars${playing ? " is-playing" : ""}`} aria-hidden="true">
      <i /><i /><i />
    </span>
  );
}

export default function Sidebar({ active, onNavigate }: { active: string; onNavigate: (id: string) => void }) {
  const { t, locale, setLocale } = useI18n();
  const { theme, toggle } = useTheme();
  const player = usePlayer();
  const { version, check: checkBackend } = useBackendStatus();
  const { updateInfo, checking, check } = useCheckUpdate();
  const toast = useToast();
  const { openFolder } = useFolderActions();
  const [showModal, setShowModal] = useState(false);
  const [account, setAccount] = useState<AccountStatus | null>(null);
  const [nativeStatus, setNativeStatus] = useState<NativeStatus | null>(null);
  const [accountOpen, setAccountOpen] = useState(false);
  const [activeTasks, setActiveTasks] = useState(0);
  const accountRetryRef = useRef(0);
  const footerRef = useRef<HTMLDivElement | null>(null);

  const refreshAccount = useCallback(() => {
    fetchAccount().then(setAccount).catch(() => {});
  }, []);

  const refreshNative = useCallback(() => {
    fetch(apiUrl("/api/native/status"))
      .then((r) => (r.ok ? r.json() : null))
      .then((data: NativeStatus | null) => {
        if (data) setNativeStatus(data);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    checkBackend();
    check();
    refreshAccount();
    fetch(apiUrl("/api/tasks"))
      .then((r) => (r.ok ? r.json() : null))
      .then((data) => {
        if (Array.isArray(data?.tasks)) {
          setActiveTasks(data.tasks.filter((task: { status?: string }) => task.status === "running" || task.status === "pending").length);
        }
      })
      .catch(() => {});
    const onAccount = () => refreshAccount();
    const onTasks = (event: Event) => {
      const count = (event as CustomEvent<number>).detail;
      if (typeof count === "number") setActiveTasks(count);
    };
    window.addEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
    window.addEventListener(TASKS_CHANGED_EVENT, onTasks);
    return () => {
      window.removeEventListener(ACCOUNT_CHANGED_EVENT, onAccount);
      window.removeEventListener(TASKS_CHANGED_EVENT, onTasks);
    };
  }, [check, checkBackend, refreshAccount]);

  useEffect(() => {
    if (!accountOpen) return;
    refreshNative();
    const onPointer = (event: MouseEvent) => {
      if (!footerRef.current?.contains(event.target as Node)) setAccountOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setAccountOpen(false);
    };
    window.addEventListener("mousedown", onPointer);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onPointer);
      window.removeEventListener("keydown", onKey);
    };
  }, [accountOpen, refreshNative]);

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
  const currentTrack = player.track;
  const localPlaying = player.isPlaying && player.source === "local" && !!currentTrack;
  const onlinePlaying = player.isPlaying && (player.source === "full" || player.source === "preview") && !!currentTrack;
  const nativeReady = !!nativeStatus?.authenticated && !!nativeStatus?.key_capable;

  const navItem = (id: string, label: string, icon: ReactNode, opts?: { badge?: number; eq?: boolean }) => {
    const isSelected = active === id;
    return (
      <button
        key={id}
        type="button"
        onClick={() => onNavigate(id)}
        className={`nav-item${isSelected ? " is-active" : ""}`}
        aria-current={isSelected ? "page" : undefined}
      >
        <span className="nav-icon">{icon}</span>
        <span className="nav-label">{label}</span>
        {opts?.eq && <Equalizer playing={player.isPlaying} />}
        {!!opts?.badge && <span className="nav-badge" title={`${opts.badge} ${t("sidebar.active_tasks")}`}>{opts.badge}</span>}
      </button>
    );
  };

  const accountTitle = accountChecking
    ? t("account.checking")
    : loggedIn
      ? "Apple ID"
      : t("account.not_logged_in");
  const accountSub = accountChecking
    ? ""
    : loggedIn
      ? `${storefrontName(account?.storefront, locale)}${account?.subscription_active ? ` · ${t("account.sub_active")}` : ""}`
      : t("account.login");

  const manageAccount = () => {
    setAccountOpen(false);
    onNavigate("settings");
    focusSettingsSection("account");
  };

  const importSongs = () => {
    window.dispatchEvent(new CustomEvent<string>(MENU_EVENT, { detail: MENU_ACTION.IMPORT_SONGS }));
  };

  return (
    <>
      <nav className="am-sidebar">
        {/* Brand — draggable title area (Tauri overlay title bar) */}
        <div className="sidebar-brand" data-tauri-drag-region="deep">
          <div className="sidebar-logo">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#fff" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round">
              <path d="M9 18V5l12-2v13" />
              <circle cx="6" cy="18" r="3" />
              <circle cx="18" cy="16" r="3" />
            </svg>
          </div>
          <div className="min-w-0 leading-tight">
            <div className="sidebar-brand-name">Apple Music</div>
            <div className="sidebar-brand-sub">Downloader</div>
          </div>
        </div>

        {/* Navigation */}
        <div className="sidebar-scroll thin-scroll">
          <div className="sidebar-section">
            <div className="sidebar-section-title">{t("sidebar.group.library")}</div>
            {navItem("local", t("nav.local"), <LocalMusicIcon />, { eq: localPlaying })}
            {navItem("library", t("nav.library"), <LibraryIcon />, { eq: onlinePlaying })}
            {navItem("queue", t("nav.queue"), <QueueIcon />, { badge: activeTasks })}
          </div>

          <div className="sidebar-section">
            <div className="sidebar-section-title">{t("sidebar.group.playlists")}</div>
            {currentTrack && (
              <button
                type="button"
                className="nav-item"
                onClick={() => player.setNowPlaying(true)}
                title={currentTrack.title}
              >
                <span className="nav-icon"><NowPlayingIcon /></span>
                <span className="nav-label">{t("sidebar.now_playing")}</span>
                <Equalizer playing={player.isPlaying} />
              </button>
            )}
            <div className="sidebar-playlist-label">{t("sidebar.recent")}</div>
            {player.recentTracks.length === 0 ? (
              <div className="sidebar-recent-empty">{t("sidebar.recent_empty")}</div>
            ) : (
              <div className="sidebar-recent-list">
                {player.recentTracks.slice(0, 4).map((item) => {
                  const isCurrent = currentTrack?.id === item.id;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      className={`recent-item${isCurrent ? " is-current" : ""}`}
                      onClick={() => player.playTrack(item)}
                      title={`${item.title} — ${item.artist}`}
                    >
                      <TrackArtwork track={item} className="recent-art" iconSize={10} />
                      <span className="recent-text">
                        <span className="recent-title">{item.title}</span>
                        <span className="recent-artist">{item.artist}</span>
                      </span>
                      {isCurrent && <Equalizer playing={player.isPlaying} />}
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <div className="sidebar-section">
            <div className="sidebar-section-title">{t("sidebar.group.tools")}</div>
            <button type="button" className="nav-item" onClick={importSongs}>
              <span className="nav-icon"><ImportIcon /></span>
              <span className="nav-label">{t("sidebar.import_songs")}</span>
            </button>
            {navItem("settings", t("nav.settings"), <SettingsIcon />)}
          </div>
        </div>

        {/* Bottom controls */}
        <div className="sidebar-footer" ref={footerRef}>
          {accountOpen && (
            <div className="account-popover animate-fade-in-up" data-account-popover role="dialog" aria-label={t("account.popover.title")}>
              <div className="account-popover-title">{t("account.popover.title")}</div>
              <div className="account-popover-row">
                <span className="account-popover-key">{t("account.popover.web")}</span>
                <span className={`account-popover-val${loggedIn ? " is-on" : ""}`}>
                  <span className="account-dot" />
                  {accountChecking
                    ? t("account.popover.checking")
                    : loggedIn
                      ? (storefrontName(account?.storefront, locale) || t("account.logged_in"))
                      : t("account.not_logged_in")}
                </span>
              </div>
              <div className="account-popover-row">
                <span className="account-popover-key">{t("account.popover.native")}</span>
                <span className={`account-popover-val${nativeReady ? " is-on" : ""}`}>
                  <span className="account-dot" />
                  {nativeStatus === null ? t("account.popover.checking") : nativeReady ? t("account.popover.native_on") : t("account.popover.native_off")}
                </span>
              </div>
              <button type="button" className="account-popover-action" onClick={manageAccount}>
                <PersonIcon size={13} />
                <span>{t("account.popover.manage")}</span>
                <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" style={{ marginLeft: "auto" }}>
                  <polyline points="9 18 15 12 9 6" />
                </svg>
              </button>
            </div>
          )}

          <button
            type="button"
            className={`account-chip${loggedIn ? " is-on" : ""}${accountOpen ? " is-open" : ""}`}
            aria-expanded={accountOpen}
            onClick={() => setAccountOpen((v) => !v)}
            title={accountChecking ? t("account.checking") : loggedIn ? t("account.logged_in") : t("account.not_logged_in")}
          >
            <span className="account-avatar">
              <PersonIcon />
            </span>
            <span className="min-w-0 flex-1">
              <span className="account-name block truncate">{accountTitle}</span>
              <span className="account-status">
                <span className="account-dot" />
                {accountSub && <span className="truncate">{accountSub}</span>}
              </span>
            </span>
            <svg
              width="10"
              height="10"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2.2"
              strokeLinecap="round"
              strokeLinejoin="round"
              className="account-chevron"
            >
              <polyline points="6 9 12 15 18 9" />
            </svg>
          </button>

          <button
            type="button"
            className="sidebar-folder-btn"
            onClick={() => { void openFolder(); }}
            title={t("common.open_folder")}
          >
            <FolderIcon size={15} />
            <span className="truncate">{t("common.open_folder")}</span>
          </button>

          <div className="sidebar-foot-row">
            <div className="segmented is-compact">
              <button data-active={locale === "zh"} onClick={() => setLocale("zh")}>中</button>
              <button data-active={locale === "en"} onClick={() => setLocale("en")}>EN</button>
            </div>
            <button
              className="icon-btn"
              onClick={toggle}
              title={theme === "dark" ? t("nav.theme.light") : t("nav.theme.dark")}
              aria-label={theme === "dark" ? t("nav.theme.light") : t("nav.theme.dark")}
            >
              {theme === "dark" ? (
                <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                  <circle cx="12" cy="12" r="4" />
                  <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" />
                </svg>
              ) : (
                <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M21 12.79A9 9 0 1111.21 3 7 7 0 0021 12.79z" />
                </svg>
              )}
            </button>
          </div>

          <button
            onClick={handleVersionClick}
            disabled={checking}
            className="sidebar-version"
            title={updateInfo?.has_update ? t("update.available") : t("update.up_to_date")}
          >
            <span
              className="h-1.5 w-1.5 shrink-0 rounded-full"
              style={{
                background: updateInfo?.has_update ? "var(--warn)" : "var(--success)",
                opacity: updateInfo?.has_update ? 1 : 0.75,
              }}
            />
            <span className="truncate">
              {updateInfo?.has_update
                ? `v${updateInfo.current_version} → v${updateInfo.latest_version}`
                : version
                  ? `Version ${version}`
                  : "Apple Music"}
            </span>
            {updateInfo?.has_update && (
              <span className="ml-auto rounded-full px-1.5 py-0.5 text-[9px] font-bold uppercase tracking-wider" style={{ background: "var(--warn-soft)", color: "var(--warn)" }}>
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
        background: "rgba(0, 0, 0, 0.5)",
        backdropFilter: "blur(10px)",
        WebkitBackdropFilter: "blur(10px)",
      }}
      onClick={onClose}
    >
      <div
        className="w-full max-w-[400px] rounded-[22px] p-6 animate-spring-in"
        style={{
          background: "var(--content-bg)",
          border: "1px solid var(--panel-border)",
          boxShadow: "0 28px 60px rgba(0, 0, 0, 0.45)",
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-4 flex items-center justify-between">
          <div className="flex items-center gap-2.5">
            <span
              className="flex h-9 w-9 items-center justify-center rounded-full text-sm font-bold"
              style={{ background: "var(--warn-soft)", color: "var(--warn)" }}
            >
              ↑
            </span>
            <h3 className="text-[17px] font-bold" style={{ color: "var(--text-heading)" }}>
              {t("update.title")}
            </h3>
          </div>
          <span className="badge badge-success">
            {t("update.available")}
          </span>
        </div>

        <div
          className="mb-4 flex items-center justify-between rounded-xl px-3.5 py-3"
          style={{ background: "var(--control-bg)" }}
        >
          <div className="text-[12px]" style={{ color: "var(--text-dim)" }}>
            <span>{t("update.current")} </span>
            <span className="font-mono font-semibold" style={{ color: "var(--text-heading)" }}>v{updateInfo.current_version}</span>
          </div>
          <div className="text-[12px]" style={{ color: "var(--text-dim)" }}>
            <span>{t("update.latest")} </span>
            <span className="font-mono font-semibold" style={{ color: "var(--success)" }}>v{updateInfo.latest_version}</span>
          </div>
        </div>

        {updateInfo.release_notes && (
          <div className="mb-5">
            <div className="mb-1.5 text-[12px] font-semibold" style={{ color: "var(--text-dim)" }}>
              {t("update.changelog")}
            </div>
            <div className="log-panel max-h-[170px] whitespace-pre-wrap">
              {updateInfo.release_notes}
            </div>
          </div>
        )}

        <div className="flex gap-2.5">
          <button onClick={onClose} className="btn-secondary flex-1">
            {t("update.close")}
          </button>
          <button
            onClick={() => {
              window.open(updateInfo.release_url, "_blank");
              onClose();
            }}
            className="btn-primary flex-1"
          >
            {t("update.download_btn")}
          </button>
        </div>
      </div>
    </div>
  );
}
