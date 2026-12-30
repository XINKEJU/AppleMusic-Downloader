"use client";

import { useEffect, useState } from "react";
import Sidebar from "./components/sidebar";
import Download from "./components/download";
import Library from "./components/library";
import Queue from "./components/queue";
import Settings from "./components/settings";
import HowToInstallDependencies from "./components/howToInstallDependencies";
import { PlayerBar, PlayerProvider } from "./player";

type PageId = "download" | "library" | "queue" | "settings" | "how-to-install";
const PERSISTED_PAGES = ["download", "library", "queue", "settings"] as const;
const PAGE_KEY = "amdl_page_v1";

function isPersistedPage(value: string | null): value is (typeof PERSISTED_PAGES)[number] {
  return !!value && (PERSISTED_PAGES as readonly string[]).includes(value);
}

export default function Page() {
  const [active, setActive] = useState<PageId>("download");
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
      <div className="am-shell">
        {active === "how-to-install" ? (
          <HowToInstallDependencies onBack={() => setActive("settings")} />
        ) : (
          <>
            <div className="am-body">
              <Sidebar active={active} onNavigate={(id) => setActive(id as PageId)} />
              <main className="am-main">
                <div className="am-page-host">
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
