"use client";

import { useEffect, useRef, useState, useCallback } from "react";
import { apiUrl, useTasks, useCancelTask, useTaskLogs, useItemProgress, type ItemProgress } from "../service";
import { useI18n } from "../i18n";
import type { TaskInfo, TaskListResponse } from "../service";
import { notifyLocalLibraryChanged, notifyTasksChanged, useFolderActions } from "../desktop";
import { FolderIcon } from "./icons";

function statusIcon(status: string) {
  if (status === "running") {
    return (
      <svg className="spin" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round">
        <path d="M21 12a9 9 0 11-6.22-8.56" />
      </svg>
    );
  }
  if (status === "pending") {
    return (
      <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
        <circle cx="12" cy="12" r="9" />
        <polyline points="12 7 12 12 15.5 14" />
      </svg>
    );
  }
  if (status === "completed") {
    return (
      <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
        <polyline points="4.5 12.5 9.5 17.5 19.5 7" />
      </svg>
    );
  }
  if (status === "failed") {
    return (
      <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
        <line x1="6" y1="6" x2="18" y2="18" />
        <line x1="18" y1="6" x2="6" y2="18" />
      </svg>
    );
  }
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round">
      <line x1="6" y1="12" x2="18" y2="12" />
    </svg>
  );
}

function statusBadgeStyle(status: string): React.CSSProperties | undefined {
  if (status === "failed") {
    return { background: "rgba(255, 69, 58, 0.14)", color: "var(--danger)" };
  }
  return undefined;
}

function statusBadgeClass(status: string): string {
  if (status === "running") return "badge-accent";
  if (status === "completed") return "badge-success";
  if (status === "pending") return "badge-muted";
  if (status === "cancelled") return "badge-muted";
  return "";
}

export default function Queue() {
  const { t } = useI18n();
  const { openFolder } = useFolderActions();
  const { tasks, refresh: baseRefresh } = useTasks();
  const cancelTask = useCancelTask(baseRefresh);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [expanded, setExpanded] = useState<string | null>(null);
  const timerRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const prevStatusRef = useRef<Map<string, string>>(new Map());

  const refresh = useCallback(async () => {
    try {
      const res = await fetch(apiUrl("/api/tasks"));
      if (!res.ok) return;
      const data = (await res.json()) as TaskListResponse;
      const prev = prevStatusRef.current;
      const next = new Map<string, string>();
      let newlyCompleted = false;
      for (const task of data.tasks) {
        next.set(task.id, task.status);
        const before = prev.get(task.id);
        if (before && before !== "completed" && task.status === "completed") {
          newlyCompleted = true;
        }
      }
      prevStatusRef.current = next;
      baseRefresh();
      notifyTasksChanged(data.tasks.filter((task) => task.status === "running" || task.status === "pending").length);
      if (newlyCompleted) notifyLocalLibraryChanged();
    } catch {
      /* backend not ready */
    }
  }, [baseRefresh]);

  const hasActive = tasks.some((task) => task.status === "running" || task.status === "pending");

  // Adaptive polling: fast while a download is active, slow when idle, and
  // suspended entirely while the window is in the background.
  useEffect(() => {
    void refresh();
    if (!autoRefresh) return;
    let disposed = false;
    const schedule = () => {
      if (disposed) return;
      const delay = hasActive ? 1200 : 6000;
      timerRef.current = setTimeout(async () => {
        if (!document.hidden) await refresh();
        schedule();
      }, delay);
    };
    const onVisible = () => {
      if (!document.hidden) void refresh();
    };
    schedule();
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      disposed = true;
      if (timerRef.current) clearTimeout(timerRef.current);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [autoRefresh, hasActive, refresh]);

  const toggle = useCallback((id: string) => {
    setExpanded((prev) => (prev === id ? null : id));
  }, []);

  return (
    <div className="content-surface">
      <div className="page-wrap is-narrow">
        <section className="hero">
          <div className="hero-art art-orange">
            <svg width="46" height="46" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
              <circle cx="12" cy="12" r="9" />
              <path d="M12 7v9" />
              <polyline points="8 12.5 12 16.5 16 12.5" />
            </svg>
          </div>
          <div className="hero-meta">
            <div className="eyebrow mb-1.5">Apple Music</div>
            <h1 className="hero-title">{t("queue.title")}</h1>
            <p className="hero-sub">
              {tasks.length > 0 ? `${t("queue.count", { count: tasks.length })} · ${t("queue.subtitle")}` : t("queue.subtitle")}
            </p>
          </div>
          <div className="hero-side">
            <button
              type="button"
              className="btn-secondary"
              onClick={() => { void openFolder(); }}
              title={t("common.open_folder")}
            >
              <FolderIcon size={14} />
              {t("common.open_folder")}
            </button>
            <div className="flex items-center gap-2.5">
              <span className="text-[12.5px]" style={{ color: "var(--text-dim)" }}>
                {t("queue.auto")}
              </span>
              <button
                type="button"
                role="switch"
                aria-checked={autoRefresh}
                aria-label={t("queue.auto")}
                className="switch"
                onClick={() => setAutoRefresh(!autoRefresh)}
              />
            </div>
          </div>
        </section>

        {tasks.length === 0 ? (
          <div className="empty-state">
            <div className="empty-icon">
              <svg width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                <line x1="8" y1="6" x2="21" y2="6" />
                <line x1="8" y1="12" x2="21" y2="12" />
                <line x1="8" y1="18" x2="21" y2="18" />
                <line x1="3" y1="6" x2="3.01" y2="6" strokeWidth="2.4" />
                <line x1="3" y1="12" x2="3.01" y2="12" strokeWidth="2.4" />
                <line x1="3" y1="18" x2="3.01" y2="18" strokeWidth="2.4" />
              </svg>
            </div>
            <p className="empty-title" style={{ fontSize: 16 }}>{t("queue.empty")}</p>
          </div>
        ) : (
          <div className="queue-list">
            {tasks.map((task) => (
              <TaskRowContainer
                key={task.id}
                task={task}
                expanded={expanded === task.id}
                onToggle={() => toggle(task.id)}
                onCancel={() => cancelTask(task.id)}
              />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

// ── TaskRowContainer: fetch logs only for the expanded task ──

function TaskRowContainer({
  task,
  expanded,
  onToggle,
  onCancel,
}: {
  task: TaskInfo;
  expanded: boolean;
  onToggle: () => void;
  onCancel: () => void;
}) {
  const { logs, refresh } = useTaskLogs(expanded ? task.id : null);
  const itemProgress = useItemProgress(task.status === "running" ? task.id : null);

  useEffect(() => {
    if (!expanded) return;
    void refresh();
    const delay = task.status === "running" ? 1500 : 6000;
    const timer = setInterval(() => {
      if (!document.hidden) void refresh();
    }, delay);
    return () => clearInterval(timer);
  }, [expanded, refresh, task.status]);

  return (
    <TaskRow
      task={task}
      logs={logs}
      itemProgress={itemProgress}
      expanded={expanded}
      onToggle={onToggle}
      onCancel={onCancel}
    />
  );
}

// ── TaskRow ──

function TaskRow({
  task,
  logs,
  itemProgress,
  expanded,
  onToggle,
  onCancel,
}: {
  task: TaskInfo;
  logs: string[];
  itemProgress: ItemProgress | null;
  expanded: boolean;
  onToggle: () => void;
  onCancel: () => void;
}) {
  const { t } = useI18n();
  const { openFolder } = useFolderActions();
  const [copied, setCopied] = useState(false);
  const progress = task.progress as Record<string, number>;
  const { completed = 0, total = 0, percent } = progress;
  const parsing = task.status === "running" ? task.parsing : null;
  const parseTotal = parsing?.total ?? 0;
  const downloadPct = task.status === "completed"
    ? 1
    : total > 0
      ? (percent ?? (completed / total * 100)) / 100
      : 0;
  const pct = parsing
    ? (parseTotal > 0 ? Math.min(parsing.completed / parseTotal, 1) : 0)
    : downloadPct;
  const isRunning = task.status === "running" || task.status === "pending";

  const handleCopyLogs = useCallback(async () => {
    if (!logs || logs.length === 0) return;
    try {
      await navigator.clipboard.writeText(logs.join("\n"));
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch { /* clipboard not available */ }
  }, [logs]);

  return (
    <div className="task-card">
      {/* ── Header row ── */}
      <div
        role="button"
        tabIndex={0}
        aria-expanded={expanded}
        onClick={onToggle}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onToggle();
          }
        }}
        className="task-head"
      >
        <span className="task-status-icon" data-status={task.status}>
          {statusIcon(task.status)}
        </span>
        <div className="task-body">
          <div className="flex items-center justify-between gap-3">
            <p className="task-title" title={task.urls.join(", ")}>
              {task.urls[0] || task.id}
              {task.urls.length > 1 && ` (+${task.urls.length - 1})`}
            </p>
            <span
              className={`badge shrink-0 ${statusBadgeClass(task.status)}`}
              style={statusBadgeStyle(task.status)}
            >
              {t(`status.${task.status}`)}
            </span>
          </div>
          {parsing && (
            <p className="task-meta" title={parsing.current_title}>
              {parsing.total === null
                ? t("queue.parsing_playlist")
                : t("queue.parsing_progress", { completed: parsing.completed, total: parsing.total })}
              {parsing.current_title && ` · ${parsing.current_title}`}
            </p>
          )}
          {itemProgress?.title && (
            <p className="task-meta" title={itemProgress.title}>
              {itemProgress.title}
              {itemProgress.percent != null && ` · ${Math.round(itemProgress.percent)}%`}
            </p>
          )}
          {pct > 0 && (
            <div
              className={`task-progress${task.status === "completed" ? " is-done" : task.status === "failed" ? " is-failed" : ""}`}
            >
              <span style={{ width: `${Math.round(pct * 100)}%` }} />
            </div>
          )}
        </div>

        {isRunning ? (
          <button
            type="button"
            onClick={(e) => { e.stopPropagation(); onCancel(); }}
            className="task-cancel"
          >
            {t("queue.cancel")}
          </button>
        ) : (
          <button
            type="button"
            onClick={(e) => { e.stopPropagation(); void openFolder(task.output_dir || task.output_path || undefined); }}
            className="task-open"
            title={task.output_dir || task.output_path || t("common.open_folder")}
          >
            <FolderIcon size={12} />
            {t("queue.open_folder")}
          </button>
        )}

        <svg
          width="13" height="13" viewBox="0 0 24 24"
          fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round"
          className="task-chevron shrink-0"
          style={{ transform: expanded ? "rotate(180deg)" : "rotate(0deg)" }}
        >
          <polyline points="6 9 12 15 18 9" />
        </svg>
      </div>

      {/* ── Expanded: logs ── */}
      <div
        className="task-logs-wrap"
        style={{
          maxHeight: expanded ? 420 : 0,
          opacity: expanded ? 1 : 0,
        }}
      >
        <div className="task-logs">
          {logs && logs.length > 0 ? (
            <>
              <div className="mb-2 flex justify-end">
                <button
                  onClick={handleCopyLogs}
                  className="link-btn"
                  style={{ color: copied ? "var(--success)" : undefined }}
                >
                  {copied ? t("queue.copied") : t("queue.copy")}
                </button>
              </div>
              <div className="log-panel thin-scroll">
                {logs.map((line, i) => (
                  <div key={i} className="break-all">
                    {line}
                  </div>
                ))}
              </div>
            </>
          ) : (
            <p className="py-2 text-center text-[12.5px]" style={{ color: "var(--text-muted)" }}>
              {t("queue.no_logs")}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}
