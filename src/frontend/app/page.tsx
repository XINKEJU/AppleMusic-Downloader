"use client";

import { useEffect, useState } from "react";
import Sidebar from "./components/sidebar";
import Download from "./components/download";
import Library from "./components/library";
import Queue from "./components/queue";
import Settings from "./components/settings";
import HowToInstallDependencies from "./components/howToInstallDependencies";

export default function Page() {
  const [active, setActive] = useState("download");

  // 支持 ?page=library 形式的深链/调试入口
  useEffect(() => {
    const page = new URLSearchParams(window.location.search).get("page");
    if (page && ["download", "library", "queue", "settings"].includes(page)) {
      setActive(page);
    }
  }, []);

  if (active === "how-to-install") {
    return (
      <div className="flex h-screen w-screen overflow-hidden" style={{ background: "var(--background)", color: "var(--foreground)" }}>
        <HowToInstallDependencies onBack={() => setActive("settings")} />
      </div>
    );
  }

  return (
    <div className="flex h-screen overflow-hidden" style={{ background: "var(--background)", color: "var(--foreground)" }}>
      <Sidebar active={active} onNavigate={setActive} />
      <main className="flex flex-1 flex-col overflow-hidden">
        {active === "download" && <Download onNavigate={setActive} />}
        {active === "library" && <Library onNavigate={setActive} />}
        {active === "queue" && <Queue />}
        {active === "settings" && <Settings onNavigate={setActive} />}
      </main>
    </div>
  );
}