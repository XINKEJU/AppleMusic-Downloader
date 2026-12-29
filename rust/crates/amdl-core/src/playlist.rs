//! `.m3u8` playlist writing, mirroring gamdl's `_update_playlist_file`:
//! `#EXTM3U` header, one line per `playlist_track` position (blank lines for
//! missing tracks), paths relative to the playlist file with `/` separators.

use std::path::{Component, Path, PathBuf};

use crate::error::ApiError;

pub const PLAYLIST_HEADER: &str = "#EXTM3U\n";

/// Relative path from `from_dir` to `to` (both resolved to absolute paths
/// without requiring the files to exist).
pub fn relative_path(from_dir: &Path, to: &Path) -> PathBuf {
    let from = std::path::absolute(from_dir).unwrap_or_else(|_| from_dir.to_path_buf());
    let to_abs = std::path::absolute(to).unwrap_or_else(|_| to.to_path_buf());
    let from_parts: Vec<Component<'_>> = from.components().collect();
    let to_parts: Vec<Component<'_>> = to_abs.components().collect();
    let mut common = 0;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..from_parts.len() {
        out.push("..");
    }
    for part in &to_parts[common..] {
        out.push(part.as_os_str());
    }
    out
}

/// Merge `entries` (`(one-based track, relative path)`) into an existing
/// playlist body, keeping any entries already present.
pub fn update_playlist_content(existing: Option<&str>, entries: &[(u32, String)]) -> String {
    let mut lines: Vec<String> = match existing {
        Some(text) if !text.is_empty() => {
            let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
            if lines.first().map(String::as_str) != Some(PLAYLIST_HEADER) {
                lines.insert(0, PLAYLIST_HEADER.to_string());
            }
            lines
        }
        _ => vec![PLAYLIST_HEADER.to_string()],
    };
    for (track, rel) in entries {
        if *track < 1 {
            continue;
        }
        let index = *track as usize;
        if lines.len() <= index {
            lines.resize(index + 1, "\n".to_string());
        }
        lines[index] = format!("{rel}\n");
    }
    lines.concat()
}

/// Write (or update) the playlist file at `playlist_path` with the given
/// `(one-based track, final media path)` entries.
pub async fn write_playlist_file(
    playlist_path: &Path,
    entries: &[(u32, PathBuf)],
) -> Result<(), ApiError> {
    let parent = playlist_path
        .parent()
        .ok_or_else(|| ApiError::Invalid("playlist path has no parent directory".into()))?;
    tokio::fs::create_dir_all(parent).await?;
    let existing = tokio::fs::read_to_string(playlist_path).await.ok();
    let rendered: Vec<(u32, String)> = entries
        .iter()
        .map(|(track, path)| {
            let rel = relative_path(parent, path);
            (*track, rel.to_string_lossy().replace('\\', "/"))
        })
        .collect();
    let content = update_playlist_content(existing.as_deref(), &rendered);
    tokio::fs::write(playlist_path, content).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_header_and_blank_slots() {
        let content = update_playlist_content(
            None,
            &[(1, "a/01 first.m4a".into()), (3, "a/03 third.m4a".into())],
        );
        assert_eq!(content, "#EXTM3U\na/01 first.m4a\n\na/03 third.m4a\n");
        let lines: Vec<&str> = content.split('\n').collect();
        assert_eq!(lines[0], "#EXTM3U");
        assert_eq!(lines[1], "a/01 first.m4a");
        assert_eq!(lines[2], "");
        assert_eq!(lines[3], "a/03 third.m4a");
    }

    #[test]
    fn merges_out_of_order_entries_and_keeps_existing() {
        let first = update_playlist_content(None, &[(2, "two.m4a".into())]);
        let merged = update_playlist_content(Some(&first), &[(1, "one.m4a".into())]);
        let lines: Vec<&str> = merged.split('\n').collect();
        assert_eq!(lines[0], "#EXTM3U");
        assert_eq!(lines[1], "one.m4a");
        assert_eq!(lines[2], "two.m4a");
    }

    #[test]
    fn adds_header_to_headerless_existing_file() {
        let merged = update_playlist_content(Some("old.m4a\n"), &[(2, "new.m4a".into())]);
        assert!(
            merged.starts_with("#EXTM3U\nold.m4a\nnew.m4a\n"),
            "{merged:?}"
        );
    }

    #[test]
    fn computes_relative_paths_with_parent_segments() {
        let rel = relative_path(
            Path::new("/out/Playlists/Apple Music"),
            Path::new("/out/周杰伦/叶惠美/03 晴天.m4a"),
        );
        assert_eq!(
            rel.to_string_lossy().replace('\\', "/"),
            "../../周杰伦/叶惠美/03 晴天.m4a"
        );
    }
}
