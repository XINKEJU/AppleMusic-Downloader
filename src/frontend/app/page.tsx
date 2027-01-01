"use client";

import { useCallback, useEffect, useState } from "react";
import { useClientSnapshot } from "./clientEnv";
import Sidebar from "./components/sidebar";
import LocalMusic from "./components/localMusic";
import Library from "./components/library";
import Queue from "./components/queue";
import Settings from "./components/settings";
import HowToInstallDependencies from "./components/howToInstallDependencies";
import DesktopBridge from "./components/DesktopBridge";
import { PlayerBar, PlayerProvider } from "./player";
import { NAVIGATE_EVENT, type DesktopPage } from "./desktop";

type PageId = "local" | "library" | "queue" | "settings" | "how-to-install";
const PERSISTED_PAGES = ["local", "library", "queue", "settings"] as const;
const ALL_PAGES: readonly PageId[] = ["local", "library", "queue", "settings", "how-to-install"];
const PAGE_KEY = "amdl_page_v1";

function isPersistedPage(value: string | null): value is (typeof PERSISTED_PAGES)[number] {
  return !!value && (PERSISTED_PAGES as readonly string[]).includes(value);
}

function isPageId(value: unknown): value is PageId {
  return typeof value === "string" && (ALL_PAGES as readonly string[]).includes(value);
}

// Deep link (`?page=library`) wins; otherwise reopen the last visited page.
function readInitialPage(): PageId {
  const param = new URLSearchParams(window.location.search).get("page");
  if (isPersistedPage(param)) return param;
  try {
    const saved = localStorage.getItem(PAGE_KEY);
    if (isPersistedPage(saved)) return saved;
  } catch {
    /* ignore */
  }
  return "local";
}

export default function Page() {
  const [override, setOverride] = useState<PageId | null>(null);
  const initialPage = useClientSnapshot(readInitialPage, () => "local" as PageId);
  const active = override ?? initialPage;

  const navigate = useCallback((next: PageId) => {
    setOverride(next);
    if (isPersistedPage(next)) {
      try {
        localStorage.setItem(PAGE_KEY, next);
      } catch {
        /* ignore */
      }
    }
  }, []);

  // Native menu items (⌘1…⌘4, 依赖安装指南…) request navigation here.
  useEffect(() => {
    const onNavigate = (event: Event) => {
      const detail = (event as CustomEvent<DesktopPage>).detail;
      if (isPageId(detail)) navigate(detail);
    };
    window.addEventListener(NAVIGATE_EVENT, onNavigate);
    return () => window.removeEventListener(NAVIGATE_EVENT, onNavigate);
  }, [navigate]);

  return (
    <PlayerProvider>
      <DesktopBridge active={active} />
      <div className="am-shell">
        {/* Always-present drag strip: the install-guide page has no sidebar,
            so without this the Overlay-titlebar window cannot be dragged. */}
        <div className="am-window-drag" data-tauri-drag-region="deep" aria-hidden="true" />
        {active === "how-to-install" ? (
          <HowToInstallDependencies onBack={() => navigate("settings")} />
        ) : (
          <>
            <div className="am-body">
              <Sidebar active={active} onNavigate={(id) => navigate(id as PageId)} />
              <main className="am-main">
                <div className="am-page-host">
                  {active === "local" && (
                    <LocalMusic onNavigate={(id) => navigate(id as PageId)} />
                  )}
                  {active === "library" && (
                    <Library onNavigate={(id) => navigate(id as PageId)} />
                  )}
                  {active === "queue" && <Queue />}
                  {active === "settings" && (
                    <Settings onNavigate={(id) => navigate(id as PageId)} />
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
