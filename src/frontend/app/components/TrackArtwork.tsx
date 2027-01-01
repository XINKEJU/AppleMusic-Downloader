"use client";

import { useState } from "react";
import { mediaUrl } from "../service";
import { trackTints, type PlayerTrack } from "../playerUtils";

/** Artwork with a deterministic Apple Music-style gradient fallback. */
export function TrackArtwork({
  track,
  className,
  iconSize = 18,
  priority = false,
}: {
  track: PlayerTrack;
  className?: string;
  iconSize?: number;
  /** Eager-load artwork in the player bar / Now Playing view; lazy in lists. */
  priority?: boolean;
}) {
  const src = track.artwork_url ? mediaUrl(track.artwork_url) : null;
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const [a, b] = trackTints(track);
  const showImg = !!src && failedUrl !== src;
  return (
    <div
      className={className}
      style={{ background: showImg ? undefined : `linear-gradient(145deg, ${b}, ${a})` }}
    >
      {showImg ? (
        // eslint-disable-next-line @next/next/no-img-element
        <img
          src={src}
          alt=""
          className="h-full w-full object-cover"
          loading={priority ? "eager" : "lazy"}
          decoding="async"
          onError={() => setFailedUrl(src)}
        />
      ) : (
        <span className="art-fallback">
          <svg width={iconSize} height={iconSize} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
            <path d="M9 18V5l12-2v13" />
            <circle cx="6" cy="18" r="3" />
            <circle cx="18" cy="16" r="3" />
          </svg>
        </span>
      )}
    </div>
  );
}
