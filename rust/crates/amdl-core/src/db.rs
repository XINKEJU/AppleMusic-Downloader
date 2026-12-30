//! SQLite persistence layer.
//!
//! One local database (`data_dir()/amdl.db`) holds everything the app needs to
//! remember across restarts: catalog/library song snapshots, cached catalog
//! search pages, search history, and lyrics. It replaces the previous mix of
//! browser `localStorage` blobs and per-song JSON files.
//!
//! The store is intentionally synchronous and guarded by a single mutex: the
//! desktop app has one local user, queries are indexed and tiny, and WAL mode
//! keeps writes cheap. Handlers should keep transactions short.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

use crate::library::LibrarySong;

/// File name (inside `data_dir`) of the SQLite database.
pub const DB_FILE_NAME: &str = "amdl.db";

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Every song we have seen (library + catalog search), full payload for lossless rehydration.
CREATE TABLE IF NOT EXISTS songs (
    id TEXT PRIMARY KEY,
    payload TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

-- One cached chunk of an Apple Music catalog search (`offset` is chunk-aligned).
CREATE TABLE IF NOT EXISTS catalog_search_pages (
    storefront TEXT NOT NULL,
    query_key TEXT NOT NULL,
    offset INTEGER NOT NULL,
    fetched_at INTEGER NOT NULL,
    item_count INTEGER NOT NULL,
    PRIMARY KEY (storefront, query_key, offset)
);

CREATE TABLE IF NOT EXISTS catalog_search_items (
    storefront TEXT NOT NULL,
    query_key TEXT NOT NULL,
    position INTEGER NOT NULL,
    song_id TEXT NOT NULL,
    PRIMARY KEY (storefront, query_key, position)
);

CREATE TABLE IF NOT EXISTS search_history (
    storefront TEXT NOT NULL,
    query_key TEXT NOT NULL,
    term TEXT NOT NULL,
    result_count INTEGER NOT NULL DEFAULT 0,
    searched_at INTEGER NOT NULL,
    PRIMARY KEY (storefront, query_key)
);

-- Latest snapshot of the signed-in user's Apple Music library.
CREATE TABLE IF NOT EXISTS library_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    storefront TEXT NOT NULL,
    total INTEGER NOT NULL DEFAULT 0,
    synced_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS library_songs (
    position INTEGER PRIMARY KEY,
    song_id TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS lyrics (
    song_id TEXT PRIMARY KEY,
    payload TEXT NOT NULL,
    fetched_at INTEGER NOT NULL
);

-- Audio files present on local disk (downloaded or explicitly imported).
CREATE TABLE IF NOT EXISTS local_tracks (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    payload TEXT NOT NULL,
    added_at INTEGER NOT NULL
);
"#;

/// Current wall-clock time in seconds since the Unix epoch.
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Canonical cache key for a search term: collapsed whitespace + lowercase.
pub fn normalize_search_query(term: &str) -> String {
    term.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// A cached catalog search chunk read back from SQLite.
#[derive(Debug, Clone)]
pub struct CachedSearchPage {
    pub fetched_at: i64,
    pub songs: Vec<LibrarySong>,
}

/// A persisted library snapshot.
#[derive(Debug, Clone)]
pub struct LibrarySnapshot {
    pub storefront: String,
    pub songs: Vec<LibrarySong>,
    pub synced_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SearchHistoryEntry {
    pub term: String,
    pub result_count: i64,
    pub searched_at: i64,
}

/// Thread-safe handle to the local SQLite database.
pub struct Store {
    conn: Mutex<Connection>,
    path: Option<PathBuf>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> rusqlite::Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(&path)?;
        Self::init(conn, Some(path))
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?, None)
    }

    fn init(conn: Connection, path: Option<PathBuf>) -> rusqlite::Result<Self> {
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ── meta ─────────────────────────────────────────────────────────────

    pub fn set_meta(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_meta(&self, key: &str) -> Option<String> {
        let conn = self.lock();
        conn.query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn delete_meta(&self, key: &str) -> rusqlite::Result<()> {
        let conn = self.lock();
        conn.execute("DELETE FROM meta WHERE key = ?1", params![key])?;
        Ok(())
    }

    // ── songs ────────────────────────────────────────────────────────────

    fn upsert_song_tx(
        tx: &rusqlite::Transaction<'_>,
        song: &LibrarySong,
        now: i64,
    ) -> rusqlite::Result<()> {
        let payload = serde_json::to_string(song).unwrap_or_default();
        tx.execute(
            "INSERT INTO songs (id, payload, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET payload = excluded.payload, updated_at = excluded.updated_at",
            params![song.id, payload, now],
        )?;
        Ok(())
    }

    pub fn upsert_songs(&self, songs: &[LibrarySong]) -> rusqlite::Result<()> {
        if songs.is_empty() {
            return Ok(());
        }
        let mut guard = self.lock();
        let tx = guard.transaction()?;
        let now = now_secs();
        for song in songs {
            Self::upsert_song_tx(&tx, song, now)?;
        }
        tx.commit()?;
        Ok(())
    }

    // ── catalog search cache ─────────────────────────────────────────────

    /// Replace one cached search chunk. `songs` may be empty (an exhausted
    /// chunk) — the row is still stored so repeat searches do not re-query.
    pub fn save_catalog_page(
        &self,
        storefront: &str,
        query_key: &str,
        offset: u32,
        page_size: u32,
        songs: &[LibrarySong],
        fetched_at: i64,
    ) -> rusqlite::Result<()> {
        let mut guard = self.lock();
        let tx = guard.transaction()?;
        let start = offset as i64;
        let end = (offset + page_size) as i64;
        tx.execute(
            "DELETE FROM catalog_search_items
             WHERE storefront = ?1 AND query_key = ?2 AND position >= ?3 AND position < ?4",
            params![storefront, query_key, start, end],
        )?;
        for (i, song) in songs.iter().enumerate() {
            Self::upsert_song_tx(&tx, song, fetched_at)?;
            tx.execute(
                "INSERT OR REPLACE INTO catalog_search_items
                 (storefront, query_key, position, song_id) VALUES (?1, ?2, ?3, ?4)",
                params![storefront, query_key, start + i as i64, song.id],
            )?;
        }
        tx.execute(
            "INSERT INTO catalog_search_pages
             (storefront, query_key, offset, fetched_at, item_count) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(storefront, query_key, offset) DO UPDATE SET
               fetched_at = excluded.fetched_at, item_count = excluded.item_count",
            params![
                storefront,
                query_key,
                offset as i64,
                fetched_at,
                songs.len() as i64
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Read one cached chunk. Returns `None` when the chunk was never fetched.
    pub fn cached_catalog_page(
        &self,
        storefront: &str,
        query_key: &str,
        offset: u32,
        page_size: u32,
    ) -> Option<CachedSearchPage> {
        let conn = self.lock();
        let fetched_at: Option<i64> = conn
            .query_row(
                "SELECT fetched_at FROM catalog_search_pages
                 WHERE storefront = ?1 AND query_key = ?2 AND offset = ?3",
                params![storefront, query_key, offset as i64],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let fetched_at = fetched_at?;
        let mut stmt = conn
            .prepare(
                "SELECT s.payload
                 FROM catalog_search_items i
                 JOIN songs s ON s.id = i.song_id
                 WHERE i.storefront = ?1 AND i.query_key = ?2
                   AND i.position >= ?3 AND i.position < ?4
                 ORDER BY i.position ASC",
            )
            .ok()?;
        let start = offset as i64;
        let end = (offset + page_size) as i64;
        let rows = stmt
            .query_map(params![storefront, query_key, start, end], |row| {
                row.get::<_, String>(0)
            })
            .ok()?;
        let songs = rows
            .flatten()
            .filter_map(|payload| serde_json::from_str::<LibrarySong>(&payload).ok())
            .collect();
        Some(CachedSearchPage { fetched_at, songs })
    }

    // ── search history ───────────────────────────────────────────────────

    pub fn record_search(
        &self,
        storefront: &str,
        query_key: &str,
        term: &str,
        result_count: i64,
    ) -> rusqlite::Result<()> {
        let conn = self.lock();
        // Millisecond resolution can tie inside a tight loop; keep the column
        // strictly monotonic so `ORDER BY searched_at DESC` is deterministic.
        let max_ts: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(searched_at), 0) FROM search_history",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let now = now_millis().max(max_ts + 1);
        conn.execute(
            "INSERT INTO search_history (storefront, query_key, term, result_count, searched_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(storefront, query_key) DO UPDATE SET
               term = excluded.term,
               searched_at = excluded.searched_at,
               result_count = CASE
                 WHEN excluded.result_count > 0 THEN excluded.result_count
                 ELSE search_history.result_count
               END",
            params![storefront, query_key, term, result_count, now],
        )?;
        // Keep the newest 50 entries per storefront.
        conn.execute(
            "DELETE FROM search_history
             WHERE storefront = ?1 AND query_key NOT IN (
               SELECT query_key FROM search_history
               WHERE storefront = ?1
               ORDER BY searched_at DESC
               LIMIT 50
             )",
            params![storefront],
        )?;
        Ok(())
    }

    pub fn search_history(
        &self,
        storefront: &str,
        limit: usize,
    ) -> rusqlite::Result<Vec<SearchHistoryEntry>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT term, result_count, searched_at FROM search_history
             WHERE storefront = ?1
             ORDER BY searched_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![storefront, limit as i64], |row| {
            Ok(SearchHistoryEntry {
                term: row.get(0)?,
                result_count: row.get(1)?,
                searched_at: row.get(2)?,
            })
        })?;
        Ok(rows.flatten().collect())
    }

    pub fn clear_search_history(&self, storefront: Option<&str>) -> rusqlite::Result<()> {
        let conn = self.lock();
        match storefront {
            Some(sf) => conn.execute(
                "DELETE FROM search_history WHERE storefront = ?1",
                params![sf],
            )?,
            None => conn.execute("DELETE FROM search_history", [])?,
        };
        Ok(())
    }

    // ── library snapshot ─────────────────────────────────────────────────

    pub fn save_library(&self, storefront: &str, songs: &[LibrarySong]) -> rusqlite::Result<()> {
        let mut guard = self.lock();
        let tx = guard.transaction()?;
        let now = now_secs();
        for song in songs {
            Self::upsert_song_tx(&tx, song, now)?;
        }
        tx.execute("DELETE FROM library_songs", [])?;
        for (i, song) in songs.iter().enumerate() {
            tx.execute(
                "INSERT INTO library_songs (position, song_id) VALUES (?1, ?2)",
                params![i as i64, song.id],
            )?;
        }
        tx.execute(
            "INSERT INTO library_state (id, storefront, total, synced_at) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET
               storefront = excluded.storefront,
               total = excluded.total,
               synced_at = excluded.synced_at",
            params![storefront, songs.len() as i64, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_library(&self) -> Option<LibrarySnapshot> {
        let conn = self.lock();
        let state: Option<(String, i64)> = conn
            .query_row(
                "SELECT storefront, synced_at FROM library_state WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let (storefront, synced_at) = state?;
        let mut stmt = conn
            .prepare(
                "SELECT s.payload
                 FROM library_songs l
                 JOIN songs s ON s.id = l.song_id
                 ORDER BY l.position ASC",
            )
            .ok()?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0)).ok()?;
        let songs = rows
            .flatten()
            .filter_map(|payload| serde_json::from_str::<LibrarySong>(&payload).ok())
            .collect();
        Some(LibrarySnapshot {
            storefront,
            songs,
            synced_at,
        })
    }

    pub fn clear_library(&self) -> rusqlite::Result<()> {
        let conn = self.lock();
        conn.execute("DELETE FROM library_songs", [])?;
        conn.execute("DELETE FROM library_state", [])?;
        Ok(())
    }

    // ── lyrics ───────────────────────────────────────────────────────────

    pub fn cached_lyrics(&self, song_id: &str, max_age_secs: i64) -> Option<Value> {
        let conn = self.lock();
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT payload, fetched_at FROM lyrics WHERE song_id = ?1",
                params![song_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let (payload, fetched_at) = row?;
        if now_secs() - fetched_at > max_age_secs {
            return None;
        }
        let value: Value = serde_json::from_str(&payload).ok()?;
        if value.get("has_lyrics").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        Some(value)
    }

    pub fn save_lyrics(&self, song_id: &str, payload: &Value) -> rusqlite::Result<()> {
        let raw = serde_json::to_string(payload).unwrap_or_default();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO lyrics (song_id, payload, fetched_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(song_id) DO UPDATE SET payload = excluded.payload, fetched_at = excluded.fetched_at",
            params![song_id, raw, now_secs()],
        )?;
        Ok(())
    }

    pub fn clear_lyrics(&self) -> rusqlite::Result<()> {
        let conn = self.lock();
        conn.execute("DELETE FROM lyrics", [])?;
        Ok(())
    }

    // ── local audio library ──────────────────────────────────────────────

    pub fn upsert_local_tracks(&self, tracks: &[crate::local_library::LocalTrack]) -> rusqlite::Result<()> {
        if tracks.is_empty() {
            return Ok(());
        }
        let mut guard = self.lock();
        let tx = guard.transaction()?;
        for track in tracks {
            let payload = serde_json::to_string(track).unwrap_or_default();
            tx.execute(
                "INSERT INTO local_tracks (id, path, payload, added_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(path) DO UPDATE SET
                   id = excluded.id,
                   payload = excluded.payload,
                   added_at = excluded.added_at",
                params![track.id, track.path, payload, track.added_at],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_local_tracks(&self) -> Vec<crate::local_library::LocalTrack> {
        let conn = self.lock();
        let Ok(mut stmt) = conn.prepare("SELECT payload FROM local_tracks ORDER BY added_at DESC, id ASC") else {
            return Vec::new();
        };
        stmt.query_map([], |row| row.get::<_, String>(0))
            .ok()
            .map(|rows| {
                rows.flatten()
                    .filter_map(|raw| serde_json::from_str::<crate::local_library::LocalTrack>(&raw).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn get_local_track(&self, id: &str) -> Option<crate::local_library::LocalTrack> {
        let conn = self.lock();
        let raw: Option<String> = conn
            .query_row(
                "SELECT payload FROM local_tracks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        raw.and_then(|raw| serde_json::from_str::<crate::local_library::LocalTrack>(&raw).ok())
    }

    pub fn delete_local_tracks(&self, ids: &[String]) -> rusqlite::Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let conn = self.lock();
        let mut removed = 0;
        let mut stmt = conn.prepare("DELETE FROM local_tracks WHERE id = ?1")?;
        for id in ids {
            removed += stmt.execute(params![id])?;
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, title: &str) -> LibrarySong {
        LibrarySong {
            id: id.into(),
            catalog_id: Some(id.into()),
            title: title.into(),
            artist: "周杰伦".into(),
            album: "叶惠美".into(),
            duration_ms: 269_000,
            artwork_url: None,
            preview_url: None,
            url: Some(format!("https://music.apple.com/cn/song/{id}")),
            has_lyrics: true,
        }
    }

    #[test]
    fn normalizes_search_queries() {
        assert_eq!(normalize_search_query("  晴天  周杰伦 "), "晴天 周杰伦");
        assert_eq!(normalize_search_query("LOVE"), "love");
        assert_eq!(normalize_search_query("  "), "");
    }

    #[test]
    fn catalog_pages_roundtrip_and_overwrite() {
        let store = Store::open_in_memory().unwrap();
        let page0: Vec<_> = (0..25)
            .map(|i| song(&format!("s{i}"), &format!("T{i}")))
            .collect();
        store
            .save_catalog_page("cn", "晴天", 0, 25, &page0, 1000)
            .unwrap();
        let cached = store.cached_catalog_page("cn", "晴天", 0, 25).unwrap();
        assert_eq!(cached.fetched_at, 1000);
        assert_eq!(cached.songs.len(), 25);
        assert_eq!(cached.songs[0].title, "T0");
        assert_eq!(cached.songs[24].id, "s24");

        // Missing page and wrong storefront/query are distinct.
        assert!(store.cached_catalog_page("cn", "晴天", 25, 25).is_none());
        assert!(store.cached_catalog_page("us", "晴天", 0, 25).is_none());

        // Short page (exhausted chunk) replaces the old items.
        store
            .save_catalog_page("cn", "晴天", 0, 25, &page0[..3], 2000)
            .unwrap();
        let cached = store.cached_catalog_page("cn", "晴天", 0, 25).unwrap();
        assert_eq!(cached.fetched_at, 2000);
        assert_eq!(cached.songs.len(), 3);

        // Empty page is remembered as a real cached chunk.
        store
            .save_catalog_page("cn", "晴天", 75, 25, &[], 3000)
            .unwrap();
        let empty = store.cached_catalog_page("cn", "晴天", 75, 25).unwrap();
        assert!(empty.songs.is_empty());
        assert_eq!(empty.fetched_at, 3000);
    }

    #[test]
    fn search_history_is_ordered_and_capped() {
        let store = Store::open_in_memory().unwrap();
        for (i, term) in ["晴天", "周杰伦", "love"].iter().enumerate() {
            store
                .record_search("cn", &normalize_search_query(term), term, (i + 1) as i64)
                .unwrap();
        }
        store.record_search("cn", "晴天", "晴天", 0).unwrap();
        let history = store.search_history("cn", 10).unwrap();
        assert_eq!(history.len(), 3);
        assert_eq!(history[0].term, "晴天");
        // A zero count does not wipe the previously recorded count.
        assert_eq!(history[0].result_count, 1);
        assert!(store.search_history("us", 10).unwrap().is_empty());

        for i in 0..60 {
            store
                .record_search("cn", &format!("q{i}"), &format!("q{i}"), 1)
                .unwrap();
        }
        let history = store.search_history("cn", 100).unwrap();
        assert_eq!(history.len(), 50);
        assert_eq!(history[0].term, "q59");

        store.clear_search_history(Some("cn")).unwrap();
        assert!(store.search_history("cn", 10).unwrap().is_empty());
    }

    #[test]
    fn library_snapshot_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.load_library().is_none());
        let songs = vec![song("1", "晴天"), song("2", "简单爱")];
        store.save_library("cn", &songs).unwrap();
        let snapshot = store.load_library().unwrap();
        assert_eq!(snapshot.storefront, "cn");
        assert_eq!(snapshot.songs.len(), 2);
        assert_eq!(snapshot.songs[0].title, "晴天");
        assert_eq!(snapshot.songs[1].title, "简单爱");

        store.save_library("us", &songs[..1]).unwrap();
        let snapshot = store.load_library().unwrap();
        assert_eq!(snapshot.storefront, "us");
        assert_eq!(snapshot.songs.len(), 1);

        store.clear_library().unwrap();
        assert!(store.load_library().is_none());
    }

    #[test]
    fn lyrics_cache_respects_ttl_and_positive_only() {
        let store = Store::open_in_memory().unwrap();
        let payload =
            serde_json::json!({"id": "1", "plain": "Hello", "synced": null, "has_lyrics": true});
        store.save_lyrics("1", &payload).unwrap();
        assert_eq!(store.cached_lyrics("1", 3600).unwrap(), payload);
        assert!(store.cached_lyrics("1", -1).is_none());
        assert!(store.cached_lyrics("2", 3600).is_none());

        let empty =
            serde_json::json!({"id": "2", "plain": null, "synced": null, "has_lyrics": false});
        store.save_lyrics("2", &empty).unwrap();
        assert!(store.cached_lyrics("2", 3600).is_none());
    }

    #[test]
    fn meta_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.get_meta("last_storefront").is_none());
        store.set_meta("last_storefront", "cn").unwrap();
        store.set_meta("last_storefront", "us").unwrap();
        assert_eq!(store.get_meta("last_storefront").as_deref(), Some("us"));
        store.delete_meta("last_storefront").unwrap();
        assert!(store.get_meta("last_storefront").is_none());
        // Deleting a missing key is a no-op.
        store.delete_meta("last_storefront").unwrap();
    }
}
