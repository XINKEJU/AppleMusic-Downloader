/**
 * Pure Apple Music link parsing / serialization helpers. No React or Tauri
 * dependencies, so they can be unit-tested directly with `node --test`.
 */

/** Only `music.apple.com` and its subdomains are valid Apple Music hosts. */
export function isValidAppleMusicHost(host: string): boolean {
  const normalized = host.trim().toLowerCase().replace(/\.$/, "");
  return normalized === "music.apple.com" || normalized.endsWith(".music.apple.com");
}

// Stops at whitespace, quotes, angle brackets, CSV separators and common
// ASCII / CJK sentence punctuation. Apple Music URLs never contain raw commas.
const CANDIDATE_RE =
  /(?:https?:\/\/)?(?:[a-z0-9-]+\.)*music\.apple\.com\/[^\s"'<>,，。、；：！？）】」』]+/gi;
const TRAILING_PUNCTUATION_RE = /[),.;\]}"'，。、；：！？）】」』]+$/;

/**
 * Extract Apple Music links from arbitrary text: plain TXT lines, CSV rows
 * (quoted cells included), M3U/M3U8 playlists and prose. Comments (`#EXTM3U`,
 * `#EXTINF`, …) are ignored; duplicates are removed while order is preserved.
 * Matches against lookalike hosts such as `notmusic.apple.com` are rejected.
 */
export function extractAppleMusicLinks(text: string): string[] {
  if (!text) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    for (const match of line.matchAll(CANDIDATE_RE)) {
      const start = match.index ?? 0;
      // Reject a `music.apple.com` tail embedded in another host label.
      const prev = start > 0 ? line[start - 1] : "";
      if (/[a-z0-9.-]/i.test(prev)) continue;
      const candidate = match[0].replace(TRAILING_PUNCTUATION_RE, "");
      const withoutScheme = candidate.replace(/^https?:\/\//i, "");
      const slash = withoutScheme.indexOf("/");
      if (slash < 0) continue;
      const host = withoutScheme.slice(0, slash).toLowerCase();
      if (!isValidAppleMusicHost(host)) continue;
      const url = `https://${host}${withoutScheme.slice(slash)}`;
      if (seen.has(url)) continue;
      seen.add(url);
      out.push(url);
    }
  }
  return out;
}

export function splitLinkLines(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

/** Merge incoming links into an existing newline list, keeping order and de-duplicating. */
export function mergeLinkText(
  existing: string,
  incoming: string[],
): { text: string; added: number; total: number } {
  const lines = splitLinkLines(existing);
  const seen = new Set(lines);
  let added = 0;
  for (const item of incoming) {
    const url = item.trim();
    if (!url || seen.has(url)) continue;
    seen.add(url);
    lines.push(url);
    added += 1;
  }
  return { text: lines.join("\n"), added, total: lines.length };
}

export function linksToM3u8(urls: string[]): string {
  return ["#EXTM3U", "#PLAYLIST:Apple Music Downloader", ...urls, ""].join("\n");
}

export function linksToText(urls: string[]): string {
  return [...urls, ""].join("\n");
}
