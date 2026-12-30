"use client";

import { useEffect, useState } from "react";
import Sidebar from "./components/sidebar";
import LocalMusic from "./components/localMusic";
import Download from "./components/download";
import Library from "./components/library";
import Queue from "./components/queue";
import Settings from "./components/settings";
import HowToInstallDependencies from "./components/howToInstallDependencies";
import DesktopBridge from "./components/DesktopBridge";
import { PlayerBar, PlayerProvider } from "./player";
import { NAVIGATE_EVENT, type DesktopPage } from "./desktop";

type PageId = "local" | "download" | "library" | "queue" | "settings" | "how-to-install";
const PERSISTED_PAGES = ["local", "download", "library", "queue", "settings"] as const;
const ALL_PAGES: readonly PageId[] = ["local", "download", "library", "queue", "settings", "how-to-install"];
const PAGE_KEY = "amdl_page_v1";

function isPersistedPage(value: string | null): value is (typeof PERSISTED_PAGES)[number] {
  return !!value && (PERSISTED_PAGES as readonly string[]).includes(value);
}

function isPageId(value: unknown): value is PageId {
  return typeof value === "string" && (ALL_PAGES as readonly string[]).includes(value);
}

export default function Page() {
  const [active, setActive] = useState<PageId>("local");
  const [ready, setReady] = useState(false);

  // Deep link (`?page=library`) wins; otherwise reopen the last visited page.
  useEffect(() => {
    const param = new URLSearchParams(window.location.search).get("page");
    let initial: PageId | null = null;
    if (isPersistedPage(param)) {
      initial = param;
    } else {
      try {
        const saved = localStorage.getItem(PAGE_KEY);
        if (isPersistedPage(saved)) initial = saved;
      } catch {
        /* ignore */
      }
    }
    if (initial) setActive(initial);
    setReady(true);
  }, []);

  // Native menu items (⌘1…⌘4, 新建下载, 依赖安装指南…) request navigation here.
  useEffect(() => {
    const onNavigate = (event: Event) => {
      const detail = (event as CustomEvent<DesktopPage>).detail;
      if (isPageId(detail)) setActive(detail);
    };
    window.addEventListener(NAVIGATE_EVENT, onNavigate);
    return () => window.removeEventListener(NAVIGATE_EVENT, onNavigate);
  }, []);

  useEffect(() => {
    if (!ready) return;
    if (!isPersistedPage(active)) return;
    try {
      localStorage.setItem(PAGE_KEY, active);
    } catch {
      /* ignore */
    }
  }, [active, ready]);

  return (
    <PlayerProvider>
      <DesktopBridge active={active} />
      <div className="am-shell">
        {/* Always-present drag strip: the install-guide page has no sidebar,
            so without this the Overlay-titlebar window cannot be dragged. */}
        <div className="am-window-drag" data-tauri-drag-region="deep" aria-hidden="true" />
        {active === "how-to-install" ? (
          <HowToInstallDependencies onBack={() => setActive("settings")} />
        ) : (
          <>
            <div className="am-body">
              <Sidebar active={active} onNavigate={(id) => setActive(id as PageId)} />
              <main className="am-main">
                <div className="am-page-host">
                  {active === "local" && (
                    <LocalMusic onNavigate={(id) => setActive(id as PageId)} />
                  )}
                  {active === "download" && (
                    <Download onNavigate={(id) => setActive(id as PageId)} />
                  )}
                  {active === "library" && (
                    <Library onNavigate={(id) => setActive(id as PageId)} />
                  )}
                  {active === "queue" && <Queue />}
                  {active === "settings" && (
                    <Settings onNavigate={(id) => setActive(id as PageId)} />
                  )}
                </div>
              </main>
            </div>
            <PlayerBar />
          </>
        )}
      </div>
    </PlayerProvider>
  );
}
