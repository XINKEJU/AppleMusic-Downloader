"use client";

import { useEffect, useState } from "react";
import { mediaUrl, type LibrarySong } from "../service";
import { artGradient } from "../libraryUtils";

export function SongArtwork({ song, size = 44 }: { song: LibrarySong; size?: number }) {
  const [failed, setFailed] = useState(false);
  const [src, setSrc] = useState<string | null>(null);
  useEffect(() => {
    setFailed(false);
    setSrc(song.artwork_url ? mediaUrl(song.artwork_url) : null);
  }, [song.artwork_url]);
  const showImg = !!src && !failed;
  return (
    <div
      className="art-thumb"
      style={{ width: size, height: size, background: showImg ? undefined : artGradient(song) }}
    >
      {showImg ? (
        // eslint-disable-next-line @next/next/no-img-element
        <img
          src={src}
          alt=""
          loading="lazy"
          decoding="async"
          className="h-full w-full object-cover"
          onError={() => setFailed(true)}
        />
      ) : (
        <span className="art-fallback">
          <svg width={Math.round(size * 0.38)} height={Math.round(size * 0.38)} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
            <path d="M9 18V5l12-2v13" />
            <circle cx="6" cy="18" r="3" />
            <circle cx="18" cy="16" r="3" />
          </svg>
        </span>
      )}
    </div>
  );
}

export function RowSkeleton({ rows = 6 }: { rows?: number }) {
  return (
    <section className="table-panel" aria-hidden="true">
      {Array.from({ length: rows }).map((_, i) => (
        <div key={i} className="table-skeleton">
          <div className="skeleton h-4 w-4" />
          <div className="skeleton h-11 w-11" style={{ borderRadius: 9 }} />
          <div className="space-y-2">
            <div className="skeleton h-3 w-1/2" />
            <div className="skeleton h-2.5 w-1/3" />
          </div>
          <div className="skeleton sk-artist h-3 w-2/3" />
          <div className="skeleton sk-album h-3 w-2/3" />
          <div className="skeleton h-3 w-8 justify-self-end" />
        </div>
      ))}
    </section>
  );
}

export function HeroMusicGlyph() {
  return (
    <svg width="46" height="46" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
      <path d="M9 18V5l12-2v13" />
      <circle cx="6" cy="18" r="3" />
      <circle cx="18" cy="16" r="3" />
    </svg>
  );
}

export function HeroSearchGlyph() {
  return (
    <svg width="44" height="44" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
      <circle cx="11" cy="11" r="7" />
      <line x1="21" y1="21" x2="16.65" y2="16.65" />
    </svg>
  );
}
