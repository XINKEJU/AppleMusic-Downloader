"use client";

import type { RefObject } from "react";
import { useI18n } from "../i18n";
import { trackTints, type PlayerTrack, type SyncedLine } from "../playerUtils";
import { TrackArtwork } from "./TrackArtwork";

interface LyricsDrawerProps {
  track: PlayerTrack;
  lyricsLoading: boolean;
  lyricsError: string | null;
  hasLyricsContent: boolean;
  syncedLines: SyncedLine[];
  lyricsText: string;
  activeLine: number;
  lyricsBodyRef: RefObject<HTMLDivElement | null>;
  lyricLineRefs: RefObject<Map<number, HTMLElement>>;
  userScrollAtRef: RefObject<number>;
  onClose: () => void;
}

/** Slide-in synced-lyrics panel rendered by PlayerProvider. */
export function LyricsDrawer({
  track,
  lyricsLoading,
  lyricsError,
  hasLyricsContent,
  syncedLines,
  lyricsText,
  activeLine,
  lyricsBodyRef,
  lyricLineRefs,
  userScrollAtRef,
  onClose,
}: LyricsDrawerProps) {
  const { t } = useI18n();

  return (
    <aside className="lyrics-drawer" aria-label={t("lyrics.title")}>
      <div
        className="lyrics-glow"
        aria-hidden="true"
        style={{
          background: `radial-gradient(130% 55% at 50% 0%, ${trackTints(track)[0]} 0%, transparent 65%)`,
        }}
      />
      <div className="lyrics-header">
        <div className="flex min-w-0 items-center gap-2">
          <span className="eyebrow">{t("lyrics.title")}</span>
        </div>
        <button
          className="icon-btn shrink-0"
          onClick={onClose}
          title={t("lyrics.close")}
          aria-label={t("lyrics.close")}
        >
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
            <line x1="18" y1="6" x2="6" y2="18" />
            <line x1="6" y1="6" x2="18" y2="18" />
          </svg>
        </button>
      </div>
      <div
        className="lyrics-body thin-scroll"
        ref={lyricsBodyRef}
        onWheel={() => { userScrollAtRef.current = Date.now(); }}
        onTouchMove={() => { userScrollAtRef.current = Date.now(); }}
      >
        <div className="lyrics-hero">
          <TrackArtwork key={track.id} track={track} className="lyrics-hero-art" iconSize={26} priority />
          <div className="min-w-0">
            <div className="lyrics-hero-title" title={track.title}>{track.title}</div>
            <div className="lyrics-hero-artist" title={`${track.artist}${track.album ? ` — ${track.album}` : ""}`}>
              {track.artist}
              {track.album ? ` · ${track.album}` : ""}
            </div>
          </div>
        </div>
        {lyricsLoading && <div className="lyrics-state">{t("lyrics.loading")}</div>}
        {!lyricsLoading && lyricsError && (
          <div className="lyrics-state is-error">
            {t("lyrics.failed", { detail: lyricsError })}
          </div>
        )}
        {!lyricsLoading && !lyricsError && !hasLyricsContent && (
          <div className="lyrics-state">{t("lyrics.empty")}</div>
        )}
        {!lyricsLoading && !lyricsError && syncedLines.length > 0 && (
          <div>
            {syncedLines.map((line, index) => (
              <p
                key={`${index}-${line.time}`}
                ref={(el) => {
                  if (el) lyricLineRefs.current.set(index, el);
                  else lyricLineRefs.current.delete(index);
                }}
                className={`lyrics-line is-sync${index === activeLine ? " is-active" : ""}`}
                data-time={line.time}
              >
                {line.text}
              </p>
            ))}
          </div>
        )}
        {!lyricsLoading && !lyricsError && syncedLines.length === 0 && lyricsText && (
          <div>
            {lyricsText.split("\n").map((line, index) =>
              line.trim() ? (
                <p key={index} className="lyrics-line">{line}</p>
              ) : (
                <div key={index} className="lyrics-gap" />
              ),
            )}
          </div>
        )}
      </div>
    </aside>
  );
}
