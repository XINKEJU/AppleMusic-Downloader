//! Account status, Apple Music library browsing and export endpoints.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use amdl_core::apple_music::AppleMusicApi;
use amdl_core::db::{normalize_search_query, now_secs};
use amdl_core::error::ApiError;
use amdl_core::library::{
    export_songs, fetch_all_library_songs, search_catalog_songs_page,
    song_lyrics as extract_song_lyrics, songs_for_export, ExportFormat, LibrarySong,
};
use amdl_core::{paths, settings};

use crate::AppState;

/// File name (inside `data_dir`) holding cookies captured by the in-app
/// Apple ID sign-in window.
pub const SESSION_COOKIES_FILE: &str = "apple-cookies.txt";
/// Account info (storefront/subscription) rarely changes; login/logout and
/// settings updates clear it explicitly. Kept long so page remounts never
/// stall on re-scraping the developer token.
const ACCOUNT_TTL: Duration = Duration::from_secs(600);
/// Verified account payload persisted in SQLite so the signed-in state is
/// shown immediately after a restart while a background check revalidates it.
const ACCOUNT_SNAPSHOT_META: &str = "account_status";
const ACCOUNT_SNAPSHOT_TTL_SECS: i64 = 30 * 24 * 3600;
/// A fresh persisted snapshot answers `/api/account` without any Apple call.
/// Only revalidate in the background once it is older than this threshold.
const ACCOUNT_REVALIDATE_AFTER_SECS: i64 = 6 * 3600;
const LIBRARY_TTL: Duration = Duration::from_secs(1800);
/// How long an anonymous/cookie-backed catalog client (developer token) is
/// reused. Scraping a fresh developer token takes several seconds, so keep it
/// for hours: an expired-but-valid client is far cheaper than a rebuild.
const CATALOG_API_TTL: Duration = Duration::from_secs(6 * 3600);
const LYRICS_TTL: Duration = Duration::from_secs(3600);
/// Prepared lyrics on disk survive restarts and app upgrades.
const LYRICS_DISK_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
/// Storefront used for anonymous catalog calls when no account is signed in.
const FALLBACK_STOREFRONT: &str = "cn";
/// Cached catalog search chunks stay fresh for six hours (SQLite).
const SEARCH_CACHE_TTL_SECS: i64 = 6 * 3600;
/// Apple's search endpoint caps `limit` at 25 or 50 depending on the token,
/// so pages are always requested in conservative 25-item chunks.
const SEARCH_PAGE_SIZE: u32 = 25;
/// Empirically Apple's search endpoint stops returning songs at offset 200
/// (eight 25-item chunks); the UI pages up to this many results.
const MAX_CATALOG_RESULTS: u32 = 200;

pub fn session_cookies_path() -> PathBuf {
    paths::data_dir().join(SESSION_COOKIES_FILE)
}

#[derive(Debug, Clone)]
pub struct LibraryCache {
    pub fetched_at: Instant,
    pub cookies_path: String,
    pub storefront: String,
    pub songs: Vec<LibrarySong>,
}

/// Shared in-memory caches. Cheap to clone (Arc inside).
#[derive(Clone, Default)]
pub struct Caches {
    pub account: Arc<Mutex<Option<(Instant, String, Value)>>>,
    /// Serializes account checks so concurrent callers (sidebar + library)
    /// share one developer-token scrape / account-info request.
    pub account_lock: Arc<tokio::sync::Mutex<()>>,
    pub library: Arc<Mutex<Option<LibraryCache>>>,
    /// Serializes full library fetches so concurrent callers do not hammer AMP.
    pub fetch_lock: Arc<tokio::sync::Mutex<()>>,
    /// Reusable catalog client for search / lyrics (avoids re-scraping the
    /// developer token on every keystroke).
    pub catalog_api: Arc<tokio::sync::Mutex<Option<(Instant, AppleMusicApi)>>>,
    /// Lyrics responses keyed by catalog song id.
    pub lyrics: Arc<Mutex<HashMap<String, (Instant, Value)>>>,
}

impl Caches {
    pub fn clear(&self) {
        if let Ok(mut guard) = self.account.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.library.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.lyrics.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.catalog_api.try_lock() {
            *guard = None;
        }
    }
}

/// Clear the app-managed session: drop cached account/library data, remove the
/// managed cookies file and blank `cookies_path` in settings. A user-imported
/// cookies file at a custom path is left on disk untouched.
pub fn clear_session(caches: &Caches) {
    caches.clear();
    clear_session_files();
}

/// Filesystem/settings half of [`clear_session`], callable from the Tauri
/// shell after it has also wiped the webview cookie store.
pub fn clear_session_files() {
    let managed = session_cookies_path();
    if managed.is_file() {
        let _ = std::fs::remove_file(&managed);
    }
    let current = settings::load();
    let current_cookies = current
        .get("cookies_path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let points_at_managed = paths::resolve_existing_file(&current_cookies)
        .map(|p| p == managed)
        .unwrap_or(false);
    if current_cookies.is_empty() || points_at_managed {
        let _ = settings::merge_and_save(&json!({ "cookies_path": "", "cookies_source": "" }));
    }
}

fn cookies_from_settings() -> (String, Option<PathBuf>) {
    let settings = settings::load();
    let raw = settings
        .get("cookies_path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let resolved = paths::resolve_existing_file(&raw);
    (raw, resolved)
}

fn upstream_status(err: &ApiError) -> StatusCode {
    match err {
        ApiError::Status { status, .. } if *status == 429 => StatusCode::TOO_MANY_REQUESTS,
        ApiError::Status { status, .. } if *status == 401 || *status == 403 => {
            StatusCode::UNAUTHORIZED
        }
        ApiError::Invalid(_) => StatusCode::UNAUTHORIZED,
        _ => StatusCode::BAD_GATEWAY,
    }
}

fn declined(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

// ── GET /api/account ────────────────────────────────────────────────────

fn memory_account(state: &AppState, key: &str) -> Option<Value> {
    let guard = state.caches.account.lock().ok()?;
    let (ts, cached_key, data) = guard.as_ref()?;
    if cached_key == key && ts.elapsed() < ACCOUNT_TTL {
        Some(data.clone())
    } else {
        None
    }
}

/// Decode a persisted account snapshot, accepting it only for the same
/// cookies file, within the snapshot TTL, and only positive (signed-in)
/// payloads. Returns the payload with `cached: true` so the frontend knows a
/// background revalidation is still in flight.
fn decode_account_snapshot(raw: &str, key: &str, now: i64) -> Option<Value> {
    let snapshot: Value = serde_json::from_str(raw).ok()?;
    if snapshot.get("cookies_path").and_then(Value::as_str) != Some(key) {
        return None;
    }
    let checked_at = snapshot.get("checked_at").and_then(Value::as_i64)?;
    let age = now.checked_sub(checked_at)?;
    if !(0..=ACCOUNT_SNAPSHOT_TTL_SECS).contains(&age) {
        return None;
    }
    let mut payload = snapshot.get("payload")?.clone();
    if payload.get("logged_in").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("cached".into(), json!(true));
    }
    Some(payload)
}

fn encode_account_snapshot(key: &str, payload: &Value, now: i64) -> String {
    json!({
        "cookies_path": key,
        "checked_at": now,
        "payload": payload,
    })
    .to_string()
}

fn persisted_account(state: &AppState, key: &str) -> Option<Value> {
    let raw = state.db.get_meta(ACCOUNT_SNAPSHOT_META)?;
    decode_account_snapshot(&raw, key, now_secs())
}

/// Persisted snapshot together with its age in seconds.
fn persisted_account_with_age(state: &AppState, key: &str) -> Option<(Value, i64)> {
    let raw = state.db.get_meta(ACCOUNT_SNAPSHOT_META)?;
    let checked_at = serde_json::from_str::<Value>(&raw)
        .ok()?
        .get("checked_at")
        .and_then(Value::as_i64)?;
    let payload = decode_account_snapshot(&raw, key, now_secs())?;
    Some((payload, now_secs().saturating_sub(checked_at)))
}

fn store_account_snapshot(state: &AppState, key: &str, payload: &Value) {
    let encoded = encode_account_snapshot(key, payload, now_secs());
    if let Err(err) = state.db.set_meta(ACCOUNT_SNAPSHOT_META, &encoded) {
        tracing::warn!(error = %err, "failed to persist account snapshot");
    }
}

fn clear_account_snapshot(state: &AppState) {
    if let Err(err) = state.db.delete_meta(ACCOUNT_SNAPSHOT_META) {
        tracing::warn!(error = %err, "failed to clear account snapshot");
    }
}

fn store_account_memory(state: &AppState, key: &str, payload: Value) {
    if let Ok(mut guard) = state.caches.account.lock() {
        *guard = Some((Instant::now(), key.to_string(), payload));
    }
}

fn clear_account_memory(state: &AppState, key: &str) {
    if let Ok(mut guard) = state.caches.account.lock() {
        let matching = guard
            .as_ref()
            .map(|(_, cached_key, _)| cached_key == key)
            .unwrap_or(false);
        if matching {
            *guard = None;
        }
    }
}

/// Validate the cookies file against Apple (slow: developer-token scrape +
/// account info). Single-flight via `account_lock`; concurrent callers wait
/// and then reuse the cached result instead of starting a second scrape.
async fn fetch_account_status(
    state: &AppState,
    key: String,
    path: PathBuf,
) -> Result<Value, ApiError> {
    let _guard = state.caches.account_lock.lock().await;
    if let Some(payload) = memory_account(state, &key) {
        return Ok(payload);
    }
    match AppleMusicApi::create_from_netscape_cookies(&path, None, "zh-CN").await {
        Ok(api) => {
            let payload = json!({
                "logged_in": true,
                "storefront": api.storefront,
                "subscription_active": api.active_subscription(),
                "cookies_path": key,
            });
            store_account_memory(state, &key, payload.clone());
            store_account_snapshot(state, &key, &payload);
            Ok(payload)
        }
        Err(err) => {
            if is_auth_error(&err) {
                clear_account_memory(state, &key);
                clear_account_snapshot(state);
            }
            Err(err)
        }
    }
}

/// Best-effort startup warm-up: only perform an Apple validation when no
/// persisted account snapshot exists. A fresh snapshot answers `/api/account`
/// offline, so ordinary launches make zero external requests.
pub async fn warm_account(state: &AppState) {
    let (_raw, Some(path)) = cookies_from_settings() else {
        return;
    };
    let key = path.to_string_lossy().to_string();
    if memory_account(state, &key).is_some() || persisted_account(state, &key).is_some() {
        return;
    }
    if let Err(err) = fetch_account_status(state, key, path).await {
        tracing::debug!(error = %err, "background account check failed");
    }
}

pub async fn account_status(State(state): State<AppState>) -> Response {
    let (raw, path) = cookies_from_settings();
    let Some(path) = path else {
        let reason = if raw.is_empty() {
            "not_configured"
        } else {
            "cookies_missing"
        };
        return Json(json!({
            "logged_in": false,
            "reason": reason,
            "cookies_path": raw,
        }))
        .into_response();
    };
    let key = path.to_string_lossy().to_string();

    if let Some(payload) = memory_account(&state, &key) {
        return Json(payload).into_response();
    }

    // Persisted answer from a previous launch: fresh snapshots answer locally
    // with no Apple call. Only stale snapshots trigger background revalidation.
    if let Some((mut payload, age)) = persisted_account_with_age(&state, &key) {
        if age < ACCOUNT_REVALIDATE_AFTER_SECS {
            if let Some(obj) = payload.as_object_mut() {
                obj.remove("cached");
            }
            return Json(payload).into_response();
        }
        let warm = state.clone();
        let warm_key = key.clone();
        let warm_path = path.clone();
        tokio::spawn(async move {
            if let Err(err) = fetch_account_status(&warm, warm_key, warm_path).await {
                tracing::debug!(error = %err, "account revalidation failed");
            }
        });
        return Json(payload).into_response();
    }

    match fetch_account_status(&state, key.clone(), path).await {
        Ok(payload) => Json(payload).into_response(),
        Err(err) => Json(json!({
            "logged_in": false,
            "reason": "invalid_cookies",
            "cookies_path": key,
            "detail": err.to_string(),
        }))
        .into_response(),
    }
}

// ── POST /api/account/logout ────────────────────────────────────────────

pub async fn logout(State(state): State<AppState>) -> Json<Value> {
    clear_session(&state.caches);
    clear_account_snapshot(&state);
    if let Err(err) = state.db.clear_library() {
        tracing::warn!(error = %err, "failed to clear persisted library snapshot");
    }
    Json(json!({ "ok": true }))
}

// ── GET /api/library/songs ──────────────────────────────────────────────

#[derive(Deserialize, Default)]
pub struct LibraryQuery {
    refresh: Option<bool>,
}

struct LoadedLibrary {
    storefront: String,
    songs: Vec<LibrarySong>,
    cached: bool,
}

async fn load_library(state: &AppState, refresh: bool) -> Result<LoadedLibrary, Response> {
    if !refresh {
        if let Ok(guard) = state.caches.library.lock() {
            if let Some(cache) = guard.as_ref() {
                if cache.fetched_at.elapsed() < LIBRARY_TTL {
                    return Ok(LoadedLibrary {
                        storefront: cache.storefront.clone(),
                        songs: cache.songs.clone(),
                        cached: true,
                    });
                }
            }
        }
    }

    let (raw, path) = cookies_from_settings();
    let Some(path) = path else {
        let detail = if raw.is_empty() {
            "no_cookies"
        } else {
            "cookies_missing"
        };
        return Err(declined(StatusCode::BAD_REQUEST, detail));
    };
    let key = path.to_string_lossy().to_string();

    let _guard = state.caches.fetch_lock.lock().await;
    if !refresh {
        if let Ok(guard) = state.caches.library.lock() {
            if let Some(cache) = guard.as_ref() {
                if cache.fetched_at.elapsed() < LIBRARY_TTL && cache.cookies_path == key {
                    return Ok(LoadedLibrary {
                        storefront: cache.storefront.clone(),
                        songs: cache.songs.clone(),
                        cached: true,
                    });
                }
            }
        }
        // Fresh SQLite snapshot survives restarts and app upgrades.
        if let Some(snapshot) = state.db.load_library() {
            let age = now_secs() - snapshot.synced_at;
            if !snapshot.songs.is_empty()
                && age >= 0
                && age < LIBRARY_TTL.as_secs() as i64
            {
                if let Ok(mut guard) = state.caches.library.lock() {
                    *guard = Some(LibraryCache {
                        fetched_at: Instant::now(),
                        cookies_path: key,
                        storefront: snapshot.storefront.clone(),
                        songs: snapshot.songs.clone(),
                    });
                }
                return Ok(LoadedLibrary {
                    storefront: snapshot.storefront,
                    songs: snapshot.songs,
                    cached: true,
                });
            }
        }
    }

    let api = match AppleMusicApi::create_from_netscape_cookies(&path, None, "zh-CN").await {
        Ok(api) => api,
        Err(err) => return library_or_snapshot(state, err),
    };
    let songs = match fetch_all_library_songs(&api).await {
        Ok(songs) => songs,
        Err(err) => return library_or_snapshot(state, err),
    };
    let storefront = api.storefront.clone();

    if let Err(err) = state.db.save_library(&storefront, &songs) {
        tracing::warn!(error = %err, "failed to persist library snapshot");
    }
    let _ = state.db.set_meta("last_storefront", &storefront);
    if let Ok(mut guard) = state.caches.library.lock() {
        *guard = Some(LibraryCache {
            fetched_at: Instant::now(),
            cookies_path: key,
            storefront: storefront.clone(),
            songs: songs.clone(),
        });
    }
    Ok(LoadedLibrary {
        storefront,
        songs,
        cached: false,
    })
}

fn is_auth_error(err: &ApiError) -> bool {
    matches!(err, ApiError::Invalid(_))
        || matches!(err, ApiError::Status { status, .. } if *status == 401 || *status == 403)
}

/// Serve the persisted library snapshot when a refresh fails for a transient
/// reason; auth failures must surface so the user can re-authenticate.
fn library_or_snapshot(state: &AppState, err: ApiError) -> Result<LoadedLibrary, Response> {
    if !is_auth_error(&err) {
        if let Some(snapshot) = state.db.load_library() {
            if !snapshot.songs.is_empty() {
                tracing::warn!(error = %err, "library refresh failed; serving persisted snapshot");
                return Ok(LoadedLibrary {
                    storefront: snapshot.storefront,
                    songs: snapshot.songs,
                    cached: true,
                });
            }
        }
    }
    Err(declined(upstream_status(&err), &err.to_string()))
}

pub async fn library_songs(
    State(state): State<AppState>,
    Query(q): Query<LibraryQuery>,
) -> Response {
    match load_library(&state, q.refresh.unwrap_or(false)).await {
        Ok(loaded) => Json(json!({
            "songs": loaded.songs,
            "total": loaded.songs.len(),
            "storefront": loaded.storefront,
            "cached": loaded.cached,
        }))
        .into_response(),
        Err(resp) => resp,
    }
}

// ── Catalog search / lyrics ─────────────────────────────────────────────

/// Candidate storefront when building an anonymous catalog client.
fn fallback_storefront(state: &AppState) -> String {
    if let Ok(guard) = state.caches.library.lock() {
        if let Some(cache) = guard.as_ref() {
            if !cache.storefront.is_empty() {
                return cache.storefront.clone();
            }
        }
    }
    if let Ok(guard) = state.caches.account.lock() {
        if let Some((_, _, data)) = guard.as_ref() {
            if let Some(sf) = data.get("storefront").and_then(Value::as_str) {
                if !sf.is_empty() {
                    return sf.to_string();
                }
            }
        }
    }
    if let Some(sf) = state.db.get_meta("last_storefront") {
        if !sf.is_empty() {
            return sf;
        }
    }
    FALLBACK_STOREFRONT.to_string()
}

/// Catalog API for search/lyrics: prefers the signed-in session (so the
/// storefront matches the account) and falls back to an anonymous client so
/// browsing the catalog works even before signing in.
pub(crate) async fn catalog_api(state: &AppState) -> Result<AppleMusicApi, ApiError> {
    if let Ok(guard) = state.caches.catalog_api.try_lock() {
        if let Some((ts, api)) = guard.as_ref() {
            if ts.elapsed() < CATALOG_API_TTL {
                return Ok(api.clone());
            }
        }
    }

    let (_raw, path) = cookies_from_settings();
    let api = match path {
        Some(path) => match AppleMusicApi::create_from_netscape_cookies(&path, None, "zh-CN").await
        {
            Ok(api) => api,
            Err(_) => {
                let storefront = fallback_storefront(state);
                AppleMusicApi::create(Some(&storefront), "zh-CN", None, None).await?
            }
        },
        None => {
            let storefront = fallback_storefront(state);
            AppleMusicApi::create(Some(&storefront), "zh-CN", None, None).await?
        }
    };
    let _ = state.db.set_meta("last_storefront", &api.storefront);
    let mut guard = state.caches.catalog_api.lock().await;
    *guard = Some((Instant::now(), api.clone()));
    Ok(api)
}

/// Best-effort background warm-up: build the catalog client (developer token)
/// ahead of the first search/lyrics request so it does not pay the multi-second
/// scrape cost on the user's critical path.
pub async fn warm_catalog_api(state: &AppState) {
    let _ = catalog_api(state).await;
}

#[derive(Deserialize, Default)]
pub struct CatalogSearchQuery {
    term: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
}

struct SearchOutcome {
    songs: Vec<LibrarySong>,
    has_more: bool,
    cached: bool,
    /// Results known to exist up to the end of this page (used for history).
    known_total: i64,
}

/// Serve one page of catalog search from SQLite, fetching missing/stale
/// 25-item chunks from Apple in parallel. Chunks are persisted so a restart
/// or a repeated query answers from the database without hitting the network.
async fn search_with_store(
    state: &AppState,
    term: &str,
    query_key: &str,
    storefront: &mut String,
    offset: u32,
    limit: u32,
) -> Result<SearchOutcome, ApiError> {
    let first_chunk = offset / SEARCH_PAGE_SIZE * SEARCH_PAGE_SIZE;
    let end = offset
        .saturating_add(limit)
        .min(MAX_CATALOG_RESULTS + SEARCH_PAGE_SIZE);
    let chunk_offsets: Vec<u32> = (first_chunk..end)
        .step_by(SEARCH_PAGE_SIZE as usize)
        .collect();
    let now = now_secs();

    let mut pages: BTreeMap<u32, Vec<LibrarySong>> = BTreeMap::new();
    let mut missing: Vec<u32> = Vec::new();
    let check_cache = |sf: &str,
                           pages: &mut BTreeMap<u32, Vec<LibrarySong>>,
                           missing: &mut Vec<u32>| {
        pages.clear();
        missing.clear();
        for &off in &chunk_offsets {
            match state
                .db
                .cached_catalog_page(sf, query_key, off, SEARCH_PAGE_SIZE)
            {
                Some(page) if now - page.fetched_at <= SEARCH_CACHE_TTL_SECS => {
                    pages.insert(off, page.songs);
                }
                Some(page) => {
                    // Keep the stale page as a fallback if the refresh fails.
                    pages.insert(off, page.songs);
                    missing.push(off);
                }
                None => missing.push(off),
            }
        }
        // A fresh short chunk marks the end of the result set: later chunks
        // are known to be empty and must not trigger extra upstream fetches.
        if let Some(cut) = chunk_offsets.iter().rev().find_map(|off| {
            if missing.contains(off) {
                return None;
            }
            pages
                .get(off)
                .filter(|songs| songs.len() < SEARCH_PAGE_SIZE as usize)
                .map(|_| *off)
        }) {
            missing.retain(|off| *off <= cut);
        }
    };
    check_cache(storefront, &mut pages, &mut missing);
    let mut cached_only = missing.is_empty();

    if !cached_only {
        let api = catalog_api(state).await?;
        if api.storefront != *storefront {
            *storefront = api.storefront.clone();
            check_cache(storefront, &mut pages, &mut missing);
            cached_only = missing.is_empty();
        }
        let _ = state.db.set_meta("last_storefront", storefront);
        if !missing.is_empty() {
            let futures = missing.iter().map(|&off| {
                let api = api.clone();
                let term = term.to_string();
                async move {
                    let result =
                        search_catalog_songs_page(&api, &term, SEARCH_PAGE_SIZE, off).await;
                    (off, result)
                }
            });
            let results = futures_util::future::join_all(futures).await;
            let mut refreshed_any = false;
            for (off, result) in results {
                match result {
                    Ok(songs) => {
                        refreshed_any = true;
                        if let Err(err) = state.db.save_catalog_page(
                            storefront,
                            query_key,
                            off,
                            SEARCH_PAGE_SIZE,
                            &songs,
                            now_secs(),
                        ) {
                            tracing::warn!(error = %err, "failed to persist catalog search page");
                        }
                        pages.insert(off, songs);
                    }
                    Err(err) => {
                        let fallback_ok = pages
                            .get(&off)
                            .map(|songs| !songs.is_empty())
                            .unwrap_or(false);
                        if !fallback_ok {
                            return Err(err);
                        }
                        tracing::warn!(
                            offset = off,
                            error = %err,
                            "catalog search refresh failed; serving stale page"
                        );
                    }
                }
            }
            if refreshed_any {
                cached_only = false;
            }
        }
    }

    let mut all: Vec<LibrarySong> = Vec::new();
    let mut last_len = 0usize;
    for (i, &off) in chunk_offsets.iter().enumerate() {
        let mut chunk = pages.remove(&off).unwrap_or_default();
        if i + 1 == chunk_offsets.len() {
            last_len = chunk.len();
        }
        all.append(&mut chunk);
    }

    let rel_start = (offset - first_chunk) as usize;
    let start = rel_start.min(all.len());
    let stop = (rel_start + limit as usize).min(all.len());
    let songs = all[start..stop].to_vec();
    let global_loaded = first_chunk as usize + all.len();
    let displayed_end = offset as usize + songs.len();
    let exhausted =
        last_len < SEARCH_PAGE_SIZE as usize || global_loaded >= MAX_CATALOG_RESULTS as usize;
    let has_more = displayed_end < MAX_CATALOG_RESULTS as usize
        && (displayed_end < global_loaded || !exhausted);

    Ok(SearchOutcome {
        songs,
        has_more,
        cached: cached_only,
        known_total: displayed_end as i64,
    })
}

/// GET /api/catalog/search?term=&limit=&offset= — search the whole Apple
/// Music catalog (not just the user's library) for songs. Pages are cached in
/// SQLite; `has_more`/`next_offset` drive the UI's "load more" button.
pub async fn catalog_search(
    State(state): State<AppState>,
    Query(q): Query<CatalogSearchQuery>,
) -> Response {
    let term = q
        .term
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if term.is_empty() {
        return Json(json!({
            "term": "",
            "storefront": "",
            "songs": [],
            "total": 0,
            "offset": 0,
            "limit": 0,
            "has_more": false,
            "next_offset": 0,
            "cached": false,
        }))
        .into_response();
    }
    let limit = q.limit.unwrap_or(50).clamp(1, MAX_CATALOG_RESULTS);
    let offset = q.offset.unwrap_or(0);
    if offset >= MAX_CATALOG_RESULTS {
        // Past the known end of Apple's result set: never spend a round trip.
        let storefront = fallback_storefront(&state);
        return Json(json!({
            "term": term,
            "storefront": storefront,
            "songs": [],
            "total": 0,
            "offset": offset,
            "limit": limit,
            "has_more": false,
            "next_offset": offset,
            "cached": true,
        }))
        .into_response();
    }
    let query_key = normalize_search_query(&term);
    let mut storefront = fallback_storefront(&state);

    match search_with_store(&state, &term, &query_key, &mut storefront, offset, limit).await {
        Ok(out) => {
            if offset == 0 {
                if let Err(err) =
                    state
                        .db
                        .record_search(&storefront, &query_key, &term, out.known_total)
                {
                    tracing::warn!(error = %err, "failed to record search history");
                }
            }
            let next_offset = offset + out.songs.len() as u32;
            Json(json!({
                "term": term,
                "storefront": storefront,
                "total": out.songs.len(),
                "songs": out.songs,
                "offset": offset,
                "limit": limit,
                "has_more": out.has_more,
                "next_offset": next_offset,
                "cached": out.cached,
            }))
            .into_response()
        }
        Err(err) => declined(upstream_status(&err), &err.to_string()),
    }
}

#[derive(Deserialize, Default)]
pub struct HistoryQuery {
    limit: Option<u32>,
}

/// GET /api/catalog/search/history?limit= — recent catalog searches from SQLite.
pub async fn catalog_search_history(
    State(state): State<AppState>,
    Query(q): Query<HistoryQuery>,
) -> Response {
    let storefront = fallback_storefront(&state);
    let limit = q.limit.unwrap_or(10).clamp(1, 50) as usize;
    let items = state
        .db
        .search_history(&storefront, limit)
        .unwrap_or_else(|err| {
            tracing::warn!(error = %err, "failed to read search history");
            Vec::new()
        });
    Json(json!({ "storefront": storefront, "items": items })).into_response()
}

/// DELETE /api/catalog/search/history — clear recent catalog searches.
pub async fn clear_catalog_search_history(State(state): State<AppState>) -> Response {
    let storefront = fallback_storefront(&state);
    if let Err(err) = state.db.clear_search_history(Some(&storefront)) {
        tracing::warn!(error = %err, "failed to clear search history");
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize, Default)]
pub struct LyricsQuery {
    id: Option<String>,
}

fn valid_catalog_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit())
}

fn lyrics_cache_dir() -> PathBuf {
    paths::data_dir().join("lyrics-cache")
}

/// Read a previously persisted positive lyrics payload (`None` when missing,
/// stale or empty).
fn read_disk_lyrics_in(dir: &std::path::Path, id: &str) -> Option<Value> {
    let path = dir.join(format!("{id}.json"));
    let meta = std::fs::metadata(&path).ok()?;
    let modified = meta.modified().ok()?;
    if modified.elapsed().ok()? > LYRICS_DISK_TTL {
        return None;
    }
    let raw = std::fs::read_to_string(&path).ok()?;
    let payload: Value = serde_json::from_str(&raw).ok()?;
    if payload.get("has_lyrics").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    Some(payload)
}

/// GET /api/lyrics?id=<catalogSongId> — lyrics for the player/lyrics panel.
/// `plain` is stanza text, `synced` is LRC; both `null` when the song has none.
///
/// Lookup order: in-memory cache -> SQLite cache -> legacy disk JSON ->
/// upstream (lyrics-only fetch). Positive answers are written back to both
/// caches. (The SQLite table lives in `amdl.db`.)
pub async fn lyrics_for_song(
    State(state): State<AppState>,
    Query(q): Query<LyricsQuery>,
) -> Response {
    let id = q.id.unwrap_or_default().trim().to_string();
    if !valid_catalog_id(&id) {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "invalid_song_id");
    }
    if let Ok(guard) = state.caches.lyrics.lock() {
        if let Some((ts, payload)) = guard.get(&id) {
            if ts.elapsed() < LYRICS_TTL {
                return Json(payload.clone()).into_response();
            }
        }
    }
    let persist_ttl = LYRICS_DISK_TTL.as_secs() as i64;
    if let Some(payload) = state.db.cached_lyrics(&id, persist_ttl) {
        if let Ok(mut guard) = state.caches.lyrics.lock() {
            guard.insert(id.clone(), (Instant::now(), payload.clone()));
        }
        return Json(payload).into_response();
    }
    // Legacy per-song JSON cache from older versions: import it once.
    let legacy_dir = lyrics_cache_dir();
    if let Some(payload) = read_disk_lyrics_in(&legacy_dir, &id) {
        let _ = state.db.save_lyrics(&id, &payload);
        if let Ok(mut guard) = state.caches.lyrics.lock() {
            guard.insert(id.clone(), (Instant::now(), payload.clone()));
        }
        return Json(payload).into_response();
    }
    let api = match catalog_api(&state).await {
        Ok(api) => api,
        Err(err) => return declined(upstream_status(&err), &err.to_string()),
    };
    match api.get_song_lyrics(&id).await {
        Ok(song) => {
            let lyrics = extract_song_lyrics(&song);
            let has_lyrics = !lyrics.is_empty();
            let payload = json!({
                "id": id,
                "plain": lyrics.plain,
                "synced": lyrics.synced,
                "has_lyrics": has_lyrics,
            });
            // Only cache positive answers: an empty payload is usually a
            // transient upstream miss and should not stick for the whole TTL.
            if has_lyrics {
                if let Err(err) = state.db.save_lyrics(&id, &payload) {
                    tracing::warn!(error = %err, "failed to persist lyrics");
                }
                if let Ok(mut guard) = state.caches.lyrics.lock() {
                    guard.insert(id, (Instant::now(), payload.clone()));
                }
            }
            Json(payload).into_response()
        }
        Err(err) => declined(upstream_status(&err), &err.to_string()),
    }
}

// ── POST /api/library/export ────────────────────────────────────────────

#[derive(Deserialize)]
pub struct ExportRequest {
    format: String,
    path: String,
    /// When present, only these library ids are exported (in library order).
    ids: Option<Vec<String>>,
}

pub async fn export_library(
    State(state): State<AppState>,
    Json(req): Json<ExportRequest>,
) -> Response {
    let Some(format) = ExportFormat::parse(&req.format) else {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "unsupported_export_format");
    };
    let raw_path = req.path.trim();
    if raw_path.is_empty() {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "empty_export_path");
    }
    let loaded = match load_library(&state, false).await {
        Ok(loaded) => loaded,
        Err(resp) => return resp,
    };
    let selected = songs_for_export(&loaded.songs, req.ids.as_deref());
    let content = export_songs(&selected, format);

    let target = paths::resolve_user_path(raw_path, &paths::data_dir());
    if let Some(parent) = target.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            return declined(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed to create export directory: {err}"),
            );
        }
    }
    if let Err(err) = std::fs::write(&target, content.as_bytes()) {
        return declined(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("failed to write export file: {err}"),
        );
    }

    let exported_rows = match format {
        ExportFormat::Csv => selected.len(),
        ExportFormat::M3u8 => selected.iter().filter(|s| s.downloadable()).count(),
    };
    Json(json!({
        "path": target.to_string_lossy(),
        "count": exported_rows,
        "bytes": content.len(),
        "format": format.extension(),
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use amdl_core::task::StubExecutor;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use tower::ServiceExt;

    fn test_state() -> AppState {
        let mut st = AppState::new(Arc::new(StubExecutor));
        st.api_token = String::new();
        st.frontend_dir = None;
        st
    }

    fn sample_song() -> LibrarySong {
        LibrarySong {
            id: "i.DEMO".into(),
            catalog_id: Some("123".into()),
            title: "晴天".into(),
            artist: "周杰伦".into(),
            album: "叶惠美".into(),
            duration_ms: 269_000,
            artwork_url: None,
            preview_url: None,
            url: Some("https://music.apple.com/cn/song/123".into()),
            has_lyrics: true,
        }
    }

    fn seed_library(state: &AppState) {
        *state.caches.library.lock().unwrap() = Some(LibraryCache {
            fetched_at: Instant::now(),
            cookies_path: "/tmp/unused".into(),
            storefront: "cn".into(),
            songs: vec![sample_song()],
        });
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn account_reports_not_configured_without_touching_network() {
        let app = crate::build_router(test_state());
        let resp = app
            .oneshot(HttpRequest::get("/api/account").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["logged_in"], json!(false));
    }

    #[test]
    fn account_snapshot_only_serves_fresh_matching_signed_in_payload() {
        let payload = json!({
            "logged_in": true,
            "storefront": "cn",
            "subscription_active": true,
            "cookies_path": "/tmp/cookies.txt",
        });
        let raw = encode_account_snapshot("/tmp/cookies.txt", &payload, 1_000);
        let decoded = decode_account_snapshot(&raw, "/tmp/cookies.txt", 1_100).unwrap();
        assert_eq!(decoded["logged_in"], json!(true));
        assert_eq!(decoded["storefront"], json!("cn"));
        assert_eq!(decoded["subscription_active"], json!(true));
        assert_eq!(decoded["cached"], json!(true));

        // Different cookies file, expired snapshot, malformed JSON and
        // future-dated snapshots are all rejected.
        assert!(decode_account_snapshot(&raw, "/tmp/other.txt", 1_100).is_none());
        assert!(decode_account_snapshot(
            &raw,
            "/tmp/cookies.txt",
            1_000 + ACCOUNT_SNAPSHOT_TTL_SECS + 1
        )
        .is_none());
        assert!(decode_account_snapshot("not json", "/tmp/cookies.txt", 1_100).is_none());
        assert!(decode_account_snapshot(
            &encode_account_snapshot("/tmp/cookies.txt", &payload, 2_000),
            "/tmp/cookies.txt",
            1_500
        )
        .is_none());

        // Negative results are never replayed from disk.
        let logged_out = json!({"logged_in": false, "reason": "invalid_cookies"});
        let raw = encode_account_snapshot("/tmp/cookies.txt", &logged_out, 1_000);
        assert!(decode_account_snapshot(&raw, "/tmp/cookies.txt", 1_100).is_none());
    }

    #[tokio::test]
    async fn library_returns_cached_songs() {
        let state = test_state();
        seed_library(&state);
        let app = crate::build_router(state);
        let resp = app
            .oneshot(
                HttpRequest::get("/api/library/songs")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["total"], json!(1));
        assert_eq!(body["songs"][0]["title"], json!("晴天"));
        assert_eq!(body["cached"], json!(true));
    }

    #[tokio::test]
    async fn export_writes_selected_csv_and_m3u8() {
        let state = test_state();
        seed_library(&state);
        let dir = std::env::temp_dir().join(format!("amdl-export-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let app = crate::build_router(state.clone());
        let csv_path = dir.join("lib.csv");
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::post("/api/library/export")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"format": "csv", "path": csv_path, "ids": ["i.DEMO"]}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["count"], json!(1));
        let csv = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv.contains("晴天"));
        assert!(csv.contains("https://music.apple.com/cn/song/123"));

        let m3u_path = dir.join("lib.m3u8");
        let resp = app
            .oneshot(
                HttpRequest::post("/api/library/export")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"format": "m3u8", "path": m3u_path}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let m3u = std::fs::read_to_string(&m3u_path).unwrap();
        assert!(m3u.starts_with("#EXTM3U"));
        assert!(m3u.contains("#EXTINF:269,周杰伦 - 晴天"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn catalog_search_blank_term_returns_empty_without_network() {
        let app = crate::build_router(test_state());
        let resp = app
            .oneshot(
                HttpRequest::get("/api/catalog/search?term=%20%20")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["songs"], json!([]));
        assert_eq!(body["total"], json!(0));
        assert_eq!(body["term"], json!(""));
    }

    #[tokio::test]
    async fn lyrics_rejects_non_numeric_song_id() {
        let app = crate::build_router(test_state());
        for target in ["/api/lyrics", "/api/lyrics?id=", "/api/lyrics?id=abc", "/api/lyrics?id=1;drop"] {
            let resp = app
                .clone()
                .oneshot(HttpRequest::get(target).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY, "{target}");
            let body = body_json(resp).await;
            assert_eq!(body["detail"], json!("invalid_song_id"));
        }
    }

    #[tokio::test]
    async fn lyrics_returns_cached_payload_without_network() {
        let state = test_state();
        state.caches.lyrics.lock().unwrap().insert(
            "1440871420".into(),
            (
                Instant::now(),
                json!({"id": "1440871420", "plain": "Hello\nWorld", "synced": "[00:00.00] Hello", "has_lyrics": true}),
            ),
        );
        let app = crate::build_router(state);
        let resp = app
            .oneshot(
                HttpRequest::get("/api/lyrics?id=1440871420")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["has_lyrics"], json!(true));
        assert_eq!(body["plain"], json!("Hello\nWorld"));
        assert_eq!(body["synced"], json!("[00:00.00] Hello"));
    }

    #[tokio::test]
    async fn export_rejects_unknown_format() {
        let state = test_state();
        seed_library(&state);
        let app = crate::build_router(state);
        let resp = app
            .oneshot(
                HttpRequest::post("/api/library/export")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"format": "pdf", "path": "/tmp/x.pdf"}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[test]
    fn legacy_disk_lyrics_are_validated() {
        let dir = std::env::temp_dir().join(format!("amdl-lyrics-{}", uuid::Uuid::new_v4()));
        assert!(read_disk_lyrics_in(&dir, "123").is_none());

        std::fs::create_dir_all(&dir).unwrap();
        let positive = json!({"id": "123", "plain": "a", "synced": null, "has_lyrics": true});
        std::fs::write(dir.join("123.json"), serde_json::to_vec(&positive).unwrap()).unwrap();
        assert_eq!(read_disk_lyrics_in(&dir, "123"), Some(positive));

        // Empty answers are never served from disk.
        let empty = json!({"id": "456", "plain": null, "synced": null, "has_lyrics": false});
        std::fs::write(dir.join("456.json"), serde_json::to_vec(&empty).unwrap()).unwrap();
        assert!(read_disk_lyrics_in(&dir, "456").is_none());

        std::fs::write(dir.join("789.json"), b"not-json").unwrap();
        assert!(read_disk_lyrics_in(&dir, "789").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn lyrics_returns_sqlite_cached_payload_without_network() {
        let state = test_state();
        let payload = json!({"id": "1440871420", "plain": "Hello\nWorld", "synced": "[00:00.00] Hello", "has_lyrics": true});
        state.db.save_lyrics("1440871420", &payload).unwrap();
        let app = crate::build_router(state);
        let resp = app
            .oneshot(
                HttpRequest::get("/api/lyrics?id=1440871420")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["has_lyrics"], json!(true));
        assert_eq!(body["plain"], json!("Hello\nWorld"));
    }

    #[tokio::test]
    async fn catalog_search_reads_pages_from_sqlite_without_network() {
        let state = test_state();
        state.db.set_meta("last_storefront", "cn").unwrap();
        let page0: Vec<_> = (0..25)
            .map(|i| LibrarySong {
                id: format!("100{i}"),
                catalog_id: Some(format!("100{i}")),
                title: format!("晴天 {i}"),
                artist: "周杰伦".into(),
                album: "叶惠美".into(),
                duration_ms: 269_000,
                artwork_url: None,
                preview_url: None,
                url: Some(format!("https://music.apple.com/cn/song/100{i}")),
                has_lyrics: true,
            })
            .collect();
        state
            .db
            .save_catalog_page("cn", "晴天", 0, 25, &page0, now_secs())
            .unwrap();
        let app = crate::build_router(state);

        // First page: 10 of 25 cached items, more remain inside the chunk.
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/api/catalog/search?term=%E6%99%B4%E5%A4%A9&limit=10&offset=0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["cached"], json!(true));
        assert_eq!(body["total"], json!(10));
        assert_eq!(body["songs"].as_array().unwrap().len(), 10);
        assert_eq!(body["songs"][0]["title"], json!("晴天 0"));
        assert_eq!(body["has_more"], json!(true));
        assert_eq!(body["next_offset"], json!(10));

        // Cached search is recorded in SQLite history.
        let resp = app
            .clone()
            .oneshot(HttpRequest::get("/api/catalog/search/history?limit=5").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let history = body_json(resp).await;
        assert_eq!(history["items"][0]["term"], json!("晴天"));
    }

    #[tokio::test]
    async fn catalog_search_aggregates_short_chunk_and_reports_no_more() {
        let state = test_state();
        state.db.set_meta("last_storefront", "cn").unwrap();
        let page0: Vec<_> = (0..25).map(|i| sample_song_with_id(&format!("200{i}"), i)).collect();
        let page1: Vec<_> = (0..10).map(|i| sample_song_with_id(&format!("300{i}"), 25 + i)).collect();
        state.db.save_catalog_page("cn", "love", 0, 25, &page0, now_secs()).unwrap();
        state.db.save_catalog_page("cn", "love", 25, 25, &page1, now_secs()).unwrap();
        let app = crate::build_router(state);

        let resp = app
            .oneshot(
                HttpRequest::get("/api/catalog/search?term=love&limit=50&offset=0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["cached"], json!(true));
        assert_eq!(body["total"], json!(35));
        assert_eq!(body["has_more"], json!(false));
        assert_eq!(body["next_offset"], json!(35));
        assert_eq!(body["songs"][0]["title"], json!("Song 0"));
        assert_eq!(body["songs"][34]["title"], json!("Song 34"));
    }

    #[tokio::test]
    async fn catalog_search_at_offset_reads_only_cached_short_tail() {
        let state = test_state();
        state.db.set_meta("last_storefront", "cn").unwrap();
        let page0: Vec<_> = (0..25).map(|i| sample_song_with_id(&format!("400{i}"), i)).collect();
        let page1: Vec<_> = (0..10).map(|i| sample_song_with_id(&format!("500{i}"), 25 + i)).collect();
        state.db.save_catalog_page("cn", "tail", 0, 25, &page0, now_secs()).unwrap();
        state.db.save_catalog_page("cn", "tail", 25, 25, &page1, now_secs()).unwrap();
        let app = crate::build_router(state);

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/api/catalog/search?term=tail&limit=25&offset=30")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = body_json(resp).await;
        assert_eq!(body["cached"], json!(true));
        assert_eq!(body["total"], json!(5));
        assert_eq!(body["songs"][0]["title"], json!("Song 30"));
        assert_eq!(body["has_more"], json!(false));

        // Clearing history removes the recorded query.
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::delete("/api/catalog/search/history")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = app
            .oneshot(HttpRequest::get("/api/catalog/search/history").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let history = body_json(resp).await;
        assert_eq!(history["items"], json!([]));
    }

    fn sample_song_with_id(id: &str, index: usize) -> LibrarySong {
        LibrarySong {
            id: id.into(),
            catalog_id: Some(id.into()),
            title: format!("Song {index}"),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 200_000,
            artwork_url: None,
            preview_url: None,
            url: Some(format!("https://music.apple.com/cn/song/{id}")),
            has_lyrics: false,
        }
    }
}
