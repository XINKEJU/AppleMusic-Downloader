"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { useI18n } from "../i18n";
import { usePlayer, usePlayerTime } from "../player";
import { fmtTime, lrcToPlain, parseLrc, trackTints } from "../playerUtils";
import { TrackArtwork } from "./TrackArtwork";

/**
 * Apple Music-style full-window "Now Playing" view. Clicking anywhere on the
 * bottom dock (outside its buttons/sliders) opens it; Escape or the chevron
 * button closes it. Playback continues uninterrupted because the shared
 * `<audio>` element stays in PlayerProvider.
 */
export function NowPlaying() {
  const player = usePlayer();
  if (!player.nowPlaying || !player.track) return null;
  return <NowPlayingView />;
}

/** Mounted only while open so the 4 Hz time subscription is idle otherwise. */
function NowPlayingView() {
  const player = usePlayer();
  const currentTime = usePlayerTime();
  const { t } = useI18n();
  const [tab, setTab] = useState<"lyrics" | "queue">("lyrics");
  const [userScrollAt, setUserScrollAt] = useState(0);
  const bodyRef = useRef<HTMLDivElement>(null);
  const lineRefs = useRef<Map<number, HTMLButtonElement>>(new Map());

  const track = player.track;
  const open = player.nowPlaying && !!track;

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        player.setNowPlaying(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, player]);

  const syncedLines = useMemo(
    () => (player.lyrics?.synced ? parseLrc(player.lyrics.synced) : []),
    [player.lyrics],
  );
  const lyricsText = useMemo(() => {
    if (!player.lyrics) return "";
    if (player.lyrics.plain?.trim()) return player.lyrics.plain.trim();
    if (player.lyrics.synced?.trim()) return lrcToPlain(player.lyrics.synced);
    return "";
  }, [player.lyrics]);
  const activeLine = useMemo(() => {
    if (syncedLines.length === 0) return -1;
    let idx = -1;
    for (let i = 0; i < syncedLines.length; i++) {
      if (syncedLines[i].time <= currentTime + 0.15) idx = i;
      else break;
    }
    return idx;
  }, [syncedLines, currentTime]);

  useEffect(() => {
    if (!open || tab !== "lyrics" || syncedLines.length === 0 || activeLine < 0) return;
    const container = bodyRef.current;
    const line = lineRefs.current.get(activeLine);
    if (!container || !line) return;
    if (Date.now() - userScrollAt < 2500) return;
    const target = line.offsetTop - container.clientHeight / 2 + line.clientHeight / 2;
    container.scrollTo({ top: Math.max(0, target), behavior: "smooth" });
  }, [activeLine, open, tab, syncedLines, userScrollAt]);

  if (!open || !track) return null;

  const [tintA, tintB] = trackTints(track);
  const total =
    player.duration > 0
      ? player.duration
      : player.source === "preview"
        ? 30
        : 0;
  const progressPct =
    total > 0 ? Math.max(0, Math.min(100, (Math.min(currentTime, total) / total) * 100)) : 0;
  const progressStyle = { "--range-pct": `${progressPct}%` } as React.CSSProperties;
  const volumeStyle = { "--range-pct": `${Math.round(player.volume * 100)}%` } as React.CSSProperties;
  const playableCount = player.queue.filter((item) => !!item).length;
  const canStep = playableCount > 1;
  const badge =
    player.source === "local"
      ? t("player.local_badge")
      : player.source === "preview"
        ? t("player.preview_badge")
        : player.source === "full"
          ? t("player.full_badge")
          : null;

  return (
    <div
      className="now-playing"
      role="dialog"
      aria-modal="true"
      aria-label={t("nowplaying.title")}
      data-tauri-drag-region="deep"
      onClick={(e) => {
        if ((e.target as HTMLElement).closest("button, input, [data-no-now-playing]")) return;
        player.setNowPlaying(false);
      }}
    >
      <div
        className="np-wash"
        aria-hidden="true"
        style={{
          background: `radial-gradient(ellipse 70% 65% at 22% 16%, ${tintA}66 0%, transparent 68%), radial-gradient(ellipse 60% 60% at 88% 84%, ${tintB}55 0%, transparent 70%)`,
        }}
      />
      <div className="np-grain" aria-hidden="true" />

      <header className="np-header" data-no-now-playing>
        <div className="np-header-title">
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
            <polyline points="18 15 12 9 6 15" />
          </svg>
          <span>{t("nowplaying.title")}</span>
        </div>
        <div className="np-tabs">
          <button
            type="button"
            className={`np-tab ${tab === "lyrics" ? "is-active" : ""}`}
            onClick={() => setTab("lyrics")}
          >
            {t("nowplaying.lyrics")}
          </button>
          <button
            type="button"
            className={`np-tab ${tab === "queue" ? "is-active" : ""}`}
            onClick={() => setTab("queue")}
          >
            {t("nowplaying.queue")}
            {playableCount > 0 && <span className="np-tab-count">{playableCount}</span>}
          </button>
        </div>
        <button
          type="button"
          className="np-close"
          onClick={() => player.setNowPlaying(false)}
          title={t("nowplaying.close")}
          aria-label={t("nowplaying.close")}
        >
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
            <polyline points="6 9 12 15 18 9" />
          </svg>
        </button>
      </header>

      <div className="np-body">
        <section className="np-stage">
          <div className="np-art-frame">
            <div
              className="np-art-glow"
              aria-hidden="true"
              style={{ background: `linear-gradient(145deg, ${tintA}, ${tintB})` }}
            />
            <TrackArtwork key={track.id} track={track} className="np-art" iconSize={54} priority />
          </div>

          <div className="np-meta">
            <div className="np-badges">
              {badge && <span className="np-badge">{badge}</span>}
              {player.preparing && <span className="np-badge is-preparing">{t("player.preparing")}</span>}
            </div>
            <h1 className="np-title" title={track.title}>{track.title}</h1>
            <div className="np-artist" title={track.artist}>{track.artist}</div>
            <div className="np-album" title={track.album || ""}>{track.album || "—"}</div>
          </div>

          <div className="np-player">
            <div className="np-progress">
              <span className="np-time">{fmtTime(currentTime)}</span>
              <input
                type="range"
                className="progress-range np-range"
                style={progressStyle}
                min={0}
                max={total > 0 ? total : 1}
                step={0.1}
                value={Math.min(currentTime, total)}
                onChange={(e) => player.seek(Number(e.target.value))}
                disabled={player.preparing || total <= 0}
                aria-label="seek"
              />
              <span className="np-time is-total">{player.preparing ? "--:--" : fmtTime(total)}</span>
            </div>

            <div className="np-controls">
              <button
                type="button"
                className="np-skip-btn"
                onClick={player.prev}
                disabled={!canStep}
                title={t("player.prev")}
                aria-label={t("player.prev")}
              >
                <svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor">
                  <polygon points="19 5 9 12 19 19 19 5" />
                  <rect x="5" y="5" width="2.4" height="14" rx="1" />
                </svg>
              </button>
              <button
                type="button"
                className="np-play-btn"
                onClick={player.toggle}
                disabled={player.preparing}
                title={player.isPlaying ? t("library.pause") : t("library.play")}
                aria-label={player.isPlaying ? t("library.pause") : t("library.play")}
              >
                {player.preparing ? (
                  <span className="spinner" aria-hidden="true" />
                ) : player.isPlaying ? (
                  <svg width="26" height="26" viewBox="0 0 24 24" fill="currentColor">
                    <rect x="6" y="4" width="4" height="16" rx="1" />
                    <rect x="14" y="4" width="4" height="16" rx="1" />
                  </svg>
                ) : (
                  <svg width="26" height="26" viewBox="0 0 24 24" fill="currentColor" style={{ marginLeft: 3 }}>
                    <polygon points="6 4 20 12 6 20 6 4" />
                  </svg>
                )}
              </button>
              <button
                type="button"
                className="np-skip-btn"
                onClick={player.next}
                disabled={!canStep}
                title={t("player.next")}
                aria-label={t("player.next")}
              >
                <svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor">
                  <polygon points="5 5 15 12 5 19 5 5" />
                  <rect x="16.6" y="5" width="2.4" height="14" rx="1" />
                </svg>
              </button>
            </div>

            <div className="np-volume">
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" fill="currentColor" stroke="none" />
                <path d="M15.5 8.5a5 5 0 010 7" />
                <path d="M18.5 5.5a9 9 0 010 13" />
              </svg>
              <input
                type="range"
                className="progress-range np-volume-range"
                style={volumeStyle}
                min={0}
                max={1}
                step={0.01}
                value={player.volume}
                onChange={(e) => player.setVolume(Number(e.target.value))}
                aria-label={t("player.volume")}
              />
            </div>
          </div>
        </section>

        <section className="np-side">
          <div className="np-side-head">
            <span className="np-side-title">
              {tab === "lyrics" ? t("nowplaying.lyrics") : t("nowplaying.queue")}
            </span>
            {tab === "lyrics" && syncedLines.length > 0 && (
              <span className="np-side-hint">{t("nowplaying.hint")}</span>
            )}
          </div>

          {tab === "lyrics" ? (
            <div className="np-side-body thin-scroll" ref={bodyRef}>
              {player.lyricsLoading && !player.lyrics ? (
                <div className="np-state">{t("lyrics.loading")}</div>
              ) : player.lyricsError ? (
                <div className="np-state is-error">{t("lyrics.failed", { detail: player.lyricsError })}</div>
              ) : syncedLines.length > 0 ? (
                <div className="np-lyrics-lines">
                  {syncedLines.map((line, i) => (
                    <button
                      type="button"
                      key={`${line.time}-${i}`}
                      ref={(el) => {
                        if (el) lineRefs.current.set(i, el);
                        else lineRefs.current.delete(i);
                      }}
                      className={`np-lyric-line ${i === activeLine ? "is-active" : ""}`}
                      onClick={() => player.seek(line.time)}
                    >
                      {line.text}
                    </button>
                  ))}
                </div>
              ) : lyricsText ? (
                <p className="np-plain-lyrics">{lyricsText}</p>
              ) : (
                <div className="np-state">{t("lyrics.empty")}</div>
              )}
            </div>
          ) : (
            <div className="np-side-body np-queue-list thin-scroll">
              {player.queue.length === 0 ? (
                <div className="np-state">{t("nowplaying.empty_queue")}</div>
              ) : (
                player.queue.map((item, i) => {
                  const isCurrent = item.id === track.id;
                  return (
                    <button
                      type="button"
                      key={`${item.id}-${i}`}
                      className={`np-queue-row ${isCurrent ? "is-current" : ""}`}
                      onClick={() => player.playTrack(item, player.queue)}
                    >
                      <span className="np-queue-index">
                        {isCurrent && player.isPlaying ? (
                          <span className="equalizer"><span /><span /><span /></span>
                        ) : (
                          String(i + 1).padStart(2, "0")
                        )}
                      </span>
                      <TrackArtwork track={item} className="np-queue-art" iconSize={13} />
                      <span className="np-queue-meta">
                        <span className="np-queue-title">{item.title}</span>
                        <span className="np-queue-artist">{item.artist}</span>
                      </span>
                      {item.duration_ms > 0 && (
                        <span className="np-queue-time">{fmtTime(item.duration_ms / 1000)}</span>
                      )}
                    </button>
                  );
                })
              )}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
