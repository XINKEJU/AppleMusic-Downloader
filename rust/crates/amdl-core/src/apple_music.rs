//! Apple Music AMP API client.
//!
//! Mirrors `gamdl.api.apple_music.AppleMusicApi`: developer-token scraping,
//! account info, catalog / library metadata, webplayback and license exchange.

use std::path::Path;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use crate::cookies;
use crate::error::ApiError;
use crate::wrapper::WrapperApi;

pub const HOMEPAGE_URL: &str = "https://music.apple.com";
pub const AMP_API_URL: &str = "https://amp-api.music.apple.com";
pub const ACCOUNT_INFO_URI: &str = "/v1/me/account";
pub const SONG_URI: &str = "/v1/catalog/{storefront}/songs/{song_id}";
pub const SYLLABLE_LYRICS_URI: &str =
    "/v1/catalog/{storefront}/songs/{song_id}/syllable-lyrics";
pub const MUSIC_VIDEO_URI: &str = "/v1/catalog/{storefront}/music-videos/{music_video_id}";
pub const UPLOADED_VIDEO_URI: &str = "/v1/catalog/{storefront}/uploaded-videos/{uploaded_video_id}";
pub const ALBUM_URI: &str = "/v1/catalog/{storefront}/albums/{album_id}";
pub const PLAYLIST_URI: &str = "/v1/catalog/{storefront}/playlists/{playlist_id}";
pub const ARTIST_URI: &str = "/v1/catalog/{storefront}/artists/{artist_id}";
pub const LIBRARY_SONG_URI: &str = "/v1/me/library/songs/{song_id}";
pub const LIBRARY_MUSIC_VIDEO_URI: &str = "/v1/me/library/music-videos/{music_video_id}";
pub const LIBRARY_ALBUM_URI: &str = "/v1/me/library/albums/{album_id}";
pub const LIBRARY_PLAYLIST_URI: &str = "/v1/me/library/playlists/{playlist_id}";
pub const SEARCH_URI: &str = "/v1/catalog/{storefront}/search";
pub const ASSETS_URI: &str = "/v1/play/assets";
pub const LIBRARY_SONGS_URI: &str = "/v1/me/library/songs";
pub const LIBRARY_MUSIC_VIDEOS_URI: &str = "/v1/me/library/music-videos";
pub const LIBRARY_ALBUMS_URI: &str = "/v1/me/library/albums";
pub const LIBRARY_PLAYLISTS_URI: &str = "/v1/me/library/playlists";

pub const WEBPLAYBACK_URL: &str =
    "https://play.itunes.apple.com/WebObjects/MZPlay.woa/wa/webPlayback";
pub const LICENSE_URL: &str =
    "https://play.itunes.apple.com/WebObjects/MZPlay.woa/wa/acquireWebPlaybackLicense";

const RETRY_STATUSES: &[u16] = &[429, 500, 502, 503, 504];
const MAX_RETRIES: u32 = 6;

#[derive(Debug, Clone)]
pub struct AppleMusicApi {
    client: reqwest::Client,
    pub token: String,
    pub storefront: String,
    pub language: String,
    pub media_user_token: Option<String>,
    pub account_info: Option<Value>,
    /// Base URL for AMP API requests (defaults to [`AMP_API_URL`]; tests
    /// override it to point at a local stub server).
    pub amp_base_url: String,
    /// Webplayback endpoint (defaults to [`WEBPLAYBACK_URL`]; tests override
    /// it to point at a local stub server).
    pub webplayback_url: String,
}

impl AppleMusicApi {
    /// Shared HTTP client (used by the HLS downloader for CDN requests).
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    /// Scrape the developer token from the Apple Music web app bundle.
    pub async fn get_token() -> Result<String, ApiError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;

        let home_page = client
            .get(HOMEPAGE_URL)
            .send()
            .await
            .map_err(|_| ApiError::Response("Error fetching Apple Music homepage".into()))?;
        if !home_page.status().is_success() {
            return Err(ApiError::Status {
                status: home_page.status().as_u16(),
                message: "Error fetching Apple Music homepage".into(),
            });
        }
        let home_html = home_page.text().await?;

        let index_re = Regex::new(r#"/assets/index[~-][^/"]+\.js"#).expect("valid regex");
        let index_js_uri = index_re
            .find(&home_html)
            .map(|m| m.as_str().trim_start_matches('/'))
            .ok_or_else(|| {
                ApiError::Response("Error finding index.js URI in Apple Music homepage".into())
            })?;

        let js_resp = client
            .get(format!("{HOMEPAGE_URL}/{index_js_uri}"))
            .send()
            .await
            .map_err(|_| ApiError::Response("Error fetching index.js page".into()))?;
        if !js_resp.status().is_success() {
            return Err(ApiError::Status {
                status: js_resp.status().as_u16(),
                message: "Error fetching index.js page".into(),
            });
        }
        let index_js = js_resp.text().await?;

        let token_re = Regex::new(r#""(eyJ[A-Za-z0-9\-_]+\.eyJ[A-Za-z0-9\-_]+\.[A-Za-z0-9\-_]+)""#)
            .expect("valid regex");
        token_re
            .captures(&index_js)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .ok_or_else(|| ApiError::Response("Error finding token in index.js page".into()))
    }

    pub async fn get_account_info(
        token: &str,
        media_user_token: &str,
        meta: &str,
    ) -> Result<Value, ApiError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        let resp = client
            .get(format!("{AMP_API_URL}{ACCOUNT_INFO_URI}"))
            .query(&[("meta", meta)])
            .header("authorization", format!("Bearer {token}"))
            .header("origin", HOMEPAGE_URL)
            .header("cookie", format!("media-user-token={media_user_token}"))
            .send()
            .await
            .map_err(|_| ApiError::Response("Error fetching account info".into()))?;
        if !resp.status().is_success() {
            return Err(ApiError::Status {
                status: resp.status().as_u16(),
                message: "Error fetching account info".into(),
            });
        }
        Ok(resp.json().await?)
    }

    /// Create a client. `storefront` defaults to the account's storefront when
    /// account info is available.
    pub async fn create(
        storefront: Option<&str>,
        language: &str,
        token: Option<String>,
        media_user_token: Option<String>,
    ) -> Result<Self, ApiError> {
        let token = match token {
            Some(t) => t,
            None => Self::get_token().await?,
        };
        let account_info = match &media_user_token {
            Some(mut_token) => {
                Some(Self::get_account_info(&token, mut_token, "subscription").await?)
            }
            None => None,
        };
        let storefront = account_info
            .as_ref()
            .and_then(|info| {
                info.get("meta")
                    .and_then(|m| m.get("subscription"))
                    .and_then(|s| s.get("storefront"))
                    .and_then(|s| s.as_str())
            })
            .map(|s| s.to_string())
            .or_else(|| storefront.map(|s| s.to_string()))
            .ok_or_else(|| {
                ApiError::Invalid(
                    "Storefront must be provided if it cannot be determined from account info"
                        .into(),
                )
            })?;

        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        headers.insert(reqwest::header::ORIGIN, HOMEPAGE_URL.parse().unwrap());
        if let Some(mut_token) = &media_user_token {
            headers.insert(
                reqwest::header::COOKIE,
                format!("media-user-token={mut_token}").parse().unwrap(),
            );
        }
        let client = reqwest::Client::builder()
            .default_headers(headers)
            .user_agent("python-httpx/0.29.0")
            .timeout(Duration::from_secs(120))
            .build()?;

        Ok(Self {
            client,
            token,
            storefront,
            language: language.to_string(),
            media_user_token,
            account_info,
            amp_base_url: AMP_API_URL.to_string(),
            webplayback_url: WEBPLAYBACK_URL.to_string(),
        })
    }

    pub async fn create_from_netscape_cookies(
        cookies_path: &Path,
        storefront: Option<&str>,
        language: &str,
    ) -> Result<Self, ApiError> {
        let media_user_token = cookies::read_media_user_token(cookies_path).map_err(|e| {
            ApiError::Invalid(format!("\"media-user-token\" cookie not found: {e}"))
        })?;
        Self::create(storefront, language, None, Some(media_user_token)).await
    }

    pub async fn create_from_wrapper(
        wrapper: &WrapperApi,
        storefront: Option<&str>,
        language: &str,
    ) -> Result<Self, ApiError> {
        let media_user_token = wrapper.music_user_token().ok_or_else(|| {
            ApiError::Response("Wrapper account info is missing auth tokens".into())
        })?;
        let token = wrapper.dev_token().ok_or_else(|| {
            ApiError::Response("Wrapper account info is missing auth tokens".into())
        })?;
        Self::create(
            storefront,
            language,
            Some(token.to_string()),
            Some(media_user_token.to_string()),
        )
        .await
    }

    pub fn active_subscription(&self) -> bool {
        self.account_info
            .as_ref()
            .and_then(|info| info.get("meta"))
            .and_then(|m| m.get("subscription"))
            .and_then(|s| s.get("active"))
            .and_then(|a| a.as_bool())
            .unwrap_or(false)
    }

    pub fn account_restrictions(&self) -> Option<&Value> {
        self.account_info
            .as_ref()?
            .get("data")?
            .get(0)?
            .get("attributes")?
            .get("restrictions")
    }

    async fn amp_request(&self, uri: &str, params: &[(&str, String)]) -> Result<Value, ApiError> {
        let url = format!("{}{uri}", self.amp_base_url.trim_end_matches('/'));
        let mut attempt = 0u32;
        let resp = loop {
            let mut req = self.client.get(&url);
            if !params.is_empty() {
                req = req.query(params);
            }
            let resp = req
                .send()
                .await
                .map_err(|_| ApiError::Response("Error fetching from AMP API".into()))?;
            let status = resp.status().as_u16();
            if RETRY_STATUSES.contains(&status) && attempt + 1 < MAX_RETRIES {
                attempt += 1;
                let backoff = Duration::from_secs(1u64 << (attempt - 1).min(5));
                tokio::time::sleep(backoff).await;
                continue;
            }
            break resp;
        };

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(ApiError::Status {
                status,
                message: format!("Error fetching from AMP API: {text}"),
            });
        }
        let body: Value = resp.json().await?;
        if let Some(errors) = body.get("errors") {
            return Err(ApiError::response(
                "Error fetching from AMP API",
                Some(errors),
            ));
        }
        Ok(body)
    }

    fn fill_uri(template: &str, pairs: &[(&str, &str)]) -> String {
        let mut uri = template.to_string();
        for (key, value) in pairs {
            uri = uri.replace(&format!("{{{key}}}"), value);
        }
        uri
    }

    // ── Catalog ─────────────────────────────────────────────────────────

    pub async fn get_song(&self, song_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(
            SONG_URI,
            &[("storefront", &self.storefront), ("song_id", song_id)],
        );
        self.amp_request(
            &uri,
            &[
                ("extend", "extendedAssetUrls".into()),
                ("include", "lyrics,albums".into()),
            ],
        )
        .await
    }

    /// Lyrics-only view of one catalog song (`include=lyrics`, no albums /
    /// asset URLs). Same response shape as [`Self::get_song`] where lyrics are
    /// concerned, with a smaller payload and fewer server-side lookups.
    pub async fn get_song_lyrics(&self, song_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(
            SONG_URI,
            &[("storefront", &self.storefront), ("song_id", song_id)],
        );
        self.amp_request(&uri, &[("include", "lyrics".into())]).await
    }

    /// Apple Music Sing syllable-timed lyrics, extended with localized TTML.
    ///
    /// Mirrors the Python port's
    /// `/v1/catalog/{sf}/songs/{id}/syllable-lyrics?l=<lang>&extend=ttmlLocalizations`.
    pub async fn get_syllable_lyrics(&self, song_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(
            SYLLABLE_LYRICS_URI,
            &[("storefront", &self.storefront), ("song_id", song_id)],
        );
        self.amp_request(
            &uri,
            &[
                ("l", self.language.clone()),
                ("extend", "ttmlLocalizations".into()),
            ],
        )
        .await
    }

    pub async fn get_music_video(&self, music_video_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(
            MUSIC_VIDEO_URI,
            &[
                ("storefront", &self.storefront),
                ("music_video_id", music_video_id),
            ],
        );
        self.amp_request(&uri, &[("include", "albums".into())])
            .await
    }

    pub async fn get_uploaded_video(&self, uploaded_video_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(
            UPLOADED_VIDEO_URI,
            &[
                ("storefront", &self.storefront),
                ("uploaded_video_id", uploaded_video_id),
            ],
        );
        self.amp_request(&uri, &[]).await
    }

    pub async fn get_album(&self, album_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(
            ALBUM_URI,
            &[("storefront", &self.storefront), ("album_id", album_id)],
        );
        self.amp_request(&uri, &[("extend", "extendedAssetUrls".into())])
            .await
    }

    pub async fn get_playlist(
        &self,
        playlist_id: &str,
        limit_tracks: u32,
    ) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(
            PLAYLIST_URI,
            &[
                ("storefront", &self.storefront),
                ("playlist_id", playlist_id),
            ],
        );
        self.amp_request(
            &uri,
            &[
                ("limit[tracks]", limit_tracks.to_string()),
                ("extend", "extendedAssetUrls".into()),
            ],
        )
        .await
    }

    /// Query parameters for `/v1/catalog/{sf}/artists/{id}`, mirroring
    /// gamdl's `get_artist` (`limit[<include/view>]=100` per relation).
    fn artist_query_params(limit: u32) -> Vec<(&'static str, String)> {
        let mut params: Vec<(&'static str, String)> = vec![
            ("include", "albums,music-videos".into()),
            (
                "views",
                "full-albums,compilation-albums,live-albums,singles,top-songs".into(),
            ),
        ];
        for key in [
            "limit[albums]",
            "limit[music-videos]",
            "limit[full-albums]",
            "limit[compilation-albums]",
            "limit[live-albums]",
            "limit[singles]",
            "limit[top-songs]",
        ] {
            params.push((key, limit.to_string()));
        }
        params
    }

    pub async fn get_artist(&self, artist_id: &str) -> Result<Value, ApiError> {
        self.get_artist_with_limit(artist_id, 100).await
    }

    pub async fn get_artist_with_limit(
        &self,
        artist_id: &str,
        limit: u32,
    ) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(
            ARTIST_URI,
            &[("storefront", &self.storefront), ("artist_id", artist_id)],
        );
        self.amp_request(&uri, &Self::artist_query_params(limit))
            .await
    }

    // ── Library ─────────────────────────────────────────────────────────

    pub async fn get_library_song(&self, song_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(LIBRARY_SONG_URI, &[("song_id", song_id)]);
        self.amp_request(&uri, &[("include", "catalog".into())])
            .await
    }

    pub async fn get_library_music_video(&self, music_video_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(
            LIBRARY_MUSIC_VIDEO_URI,
            &[("music_video_id", music_video_id)],
        );
        self.amp_request(&uri, &[("include", "catalog".into())])
            .await
    }

    pub async fn get_library_album(&self, album_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(LIBRARY_ALBUM_URI, &[("album_id", album_id)]);
        self.amp_request(&uri, &[("include", "catalog".into())])
            .await
    }

    pub async fn get_library_playlist(&self, playlist_id: &str) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(LIBRARY_PLAYLIST_URI, &[("playlist_id", playlist_id)]);
        self.amp_request(&uri, &[("include", "catalog".into())])
            .await
    }

    pub async fn get_library_songs(&self, limit: u32) -> Result<Value, ApiError> {
        self.amp_request(
            LIBRARY_SONGS_URI,
            &[("limit", limit.to_string()), ("include", "catalog".into())],
        )
        .await
    }

    /// One page of the user's library songs. `offset` is supported by the
    /// `/v1/me/library/songs` endpoint (Apple's own `next` links use it).
    pub async fn get_library_songs_page(
        &self,
        offset: u32,
        limit: u32,
    ) -> Result<Value, ApiError> {
        self.amp_request(
            LIBRARY_SONGS_URI,
            &[
                ("limit", limit.to_string()),
                ("offset", offset.to_string()),
                ("include", "catalog".into()),
            ],
        )
        .await
    }

    pub async fn get_library_music_videos(&self, limit: u32) -> Result<Value, ApiError> {
        self.amp_request(
            LIBRARY_MUSIC_VIDEOS_URI,
            &[("limit", limit.to_string()), ("include", "catalog".into())],
        )
        .await
    }

    pub async fn get_library_albums(&self, limit: u32) -> Result<Value, ApiError> {
        self.amp_request(
            LIBRARY_ALBUMS_URI,
            &[("limit", limit.to_string()), ("include", "catalog".into())],
        )
        .await
    }

    pub async fn get_library_playlists(&self, limit: u32) -> Result<Value, ApiError> {
        self.amp_request(
            LIBRARY_PLAYLISTS_URI,
            &[("limit", limit.to_string()), ("include", "catalog".into())],
        )
        .await
    }

    pub async fn get_search_results(&self, query: &str, limit: u32) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(SEARCH_URI, &[("storefront", &self.storefront)]);
        self.amp_request(
            &uri,
            &[
                ("term", query.to_string()),
                ("limit", limit.to_string()),
                (
                    "types",
                    "songs,music-videos,albums,playlists,artists".into(),
                ),
            ],
        )
        .await
    }

    /// Catalog song search (`types=songs` only) — used by the in-app search
    /// box so songs outside the user's library are reachable too.
    pub async fn search_songs(&self, term: &str, limit: u32) -> Result<Value, ApiError> {
        self.search_songs_page(term, limit, 0).await
    }

    /// Catalog song search with pagination. Apple caps `limit` at 25 or 50
    /// depending on the developer token, so callers should page in chunks of
    /// 25 with increasing `offset`.
    pub async fn search_songs_page(
        &self,
        term: &str,
        limit: u32,
        offset: u32,
    ) -> Result<Value, ApiError> {
        let uri = Self::fill_uri(SEARCH_URI, &[("storefront", &self.storefront)]);
        let mut params = vec![
            ("term", term.to_string()),
            ("limit", limit.to_string()),
            ("types", "songs".to_string()),
        ];
        if offset > 0 {
            params.push(("offset", offset.to_string()));
        }
        self.amp_request(&uri, &params).await
    }

    // ── Assets / webplayback / license ─────────────────────────────────

    pub async fn get_assets(&self, media_id: &str, kind: &str) -> Result<Value, ApiError> {
        self.amp_request(
            ASSETS_URI,
            &[
                ("id", media_id.to_string()),
                ("kind", kind.to_string()),
                ("includeLicenseUrls", "true".into()),
                ("hlsEncryption", "CBC".into()),
                ("hlsProfile", "enhancedHls".into()),
            ],
        )
        .await
    }

    /// Follow a `next` link from a paginated AMP response.
    pub async fn get_extended_api_data(
        &self,
        next_uri: Option<&str>,
        href_uri: &str,
    ) -> Result<Option<Value>, ApiError> {
        let Some(next_uri) = next_uri else {
            return Ok(None);
        };
        let next = url::Url::parse(next_uri)
            .map_err(|e| ApiError::Invalid(format!("bad next uri: {e}")))?;

        let mut params: Vec<(String, String)> = Vec::new();
        let mut limit: Option<String> = None;
        if !href_uri.trim().is_empty() {
            let href = url::Url::parse(href_uri)
                .map_err(|e| ApiError::Invalid(format!("bad href: {e}")))?;
            for (k, v) in href.query_pairs() {
                if k == "limit" {
                    limit = Some(v.to_string());
                }
            }
        }
        if let Some(limit) = limit {
            params.push(("limit".into(), limit));
        }
        for (k, v) in next.query_pairs() {
            if k != "limit" {
                params.push((k.to_string(), v.to_string()));
            }
        }
        let borrowed: Vec<(&str, String)> = params
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        let data = self.amp_request(next.path(), &borrowed).await?;
        Ok(Some(data))
    }

    /// Follow a playlist `next` URI exactly as Apple supplied it.
    pub async fn get_playlist_page(&self, next_uri: &str) -> Result<Value, ApiError> {
        let parsed = url::Url::parse(next_uri)
            .map_err(|e| ApiError::Invalid(format!("invalid playlist next URI: {e}")))?;
        if parsed.path().is_empty() {
            return Err(ApiError::Invalid(format!(
                "invalid playlist next URI: {next_uri}"
            )));
        }
        let params: Vec<(String, String)> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let borrowed: Vec<(&str, String)> = params
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        self.amp_request(parsed.path(), &borrowed).await
    }

    /// Fetch webplayback assets (HLS URLs + flavors) for a track.
    pub async fn get_webplayback(
        &self,
        track_id: &str,
        is_library: bool,
    ) -> Result<Value, ApiError> {
        let mut body = if is_library {
            json!({"universalLibraryId": track_id})
        } else {
            json!({"salableAdamId": track_id})
        };
        body["language"] = json!(self.language);

        let resp = self
            .client
            .post(&self.webplayback_url)
            .json(&body)
            .send()
            .await
            .map_err(|_| ApiError::Response("Error fetching webplayback data".into()))?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(ApiError::Status {
                status,
                message: format!("Error fetching webplayback data: {text}"),
            });
        }
        let playback: Value = resp.json().await?;
        if let Some(dialog) = playback.get("dialog") {
            return Err(ApiError::response(
                "Error fetching webplayback data",
                Some(dialog),
            ));
        }
        Ok(playback)
    }

    /// Fetch arbitrary text content (e.g. an m3u8 playlist) using the client.
    pub async fn fetch_text(&self, url: &str) -> Result<String, ApiError> {
        let resp = self.client.get(url).send().await?;
        if !resp.status().is_success() {
            return Err(ApiError::Status {
                status: resp.status().as_u16(),
                message: format!("Error fetching {url}"),
            });
        }
        Ok(resp.text().await?)
    }

    /// Exchange a Widevine/PlayReady license challenge for a license.
    pub async fn get_license_exchange(
        &self,
        track_id: &str,
        track_uri: &str,
        challenge: &str,
        key_system: &str,
        is_library: bool,
    ) -> Result<Value, ApiError> {
        let resp = self
            .client
            .post(LICENSE_URL)
            .json(&json!({
                "challenge": challenge,
                "key-system": key_system,
                "uri": track_uri,
                "adamId": track_id,
                "isLibrary": is_library,
                "user-initiated": true,
            }))
            .send()
            .await
            .map_err(|_| ApiError::Response("Error fetching license exchange data".into()))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(ApiError::Status {
                status: status.as_u16(),
                message: format!("Error fetching license exchange data: {text}"),
            });
        }
        let body: Value = serde_json::from_str(&text)?;
        if body.get("status").and_then(|s| s.as_i64()) != Some(0) {
            return Err(ApiError::Status {
                status: status.as_u16(),
                message: format!("Error fetching license exchange data: {text}"),
            });
        }
        Ok(body)
    }

    /// API client wired to a stub server for crate-internal tests.
    #[cfg(test)]
    pub(crate) fn for_test(base_url: &str) -> Self {
        Self {
            client: reqwest::Client::new(),
            token: "test-token".into(),
            storefront: "us".into(),
            language: "en-US".into(),
            media_user_token: None,
            account_info: None,
            amp_base_url: base_url.to_string(),
            webplayback_url: base_url.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_uri_templates() {
        let uri =
            AppleMusicApi::fill_uri(SONG_URI, &[("storefront", "us"), ("song_id", "1440833098")]);
        assert_eq!(uri, "/v1/catalog/us/songs/1440833098");
    }

    #[test]
    fn artist_params_match_gamdl_limits() {
        let params = AppleMusicApi::artist_query_params(100);
        assert!(params.contains(&("include", "albums,music-videos".to_string())));
        assert!(params.contains(&(
            "views",
            "full-albums,compilation-albums,live-albums,singles,top-songs".to_string()
        )));
        for key in [
            "limit[albums]",
            "limit[music-videos]",
            "limit[full-albums]",
            "limit[compilation-albums]",
            "limit[live-albums]",
            "limit[singles]",
            "limit[top-songs]",
        ] {
            assert!(params.contains(&(key, "100".to_string())), "missing {key}");
        }
        assert!(!params.iter().any(|(k, _)| *k == "limit"));
    }

    #[tokio::test]
    #[ignore = "hits the live music.apple.com homepage"]
    async fn scrapes_live_developer_token() {
        let token = AppleMusicApi::get_token().await.expect("token scrape");
        assert!(
            token.starts_with("eyJ"),
            "token should be a JWT, got {token}"
        );
        assert_eq!(token.split('.').count(), 3);
    }

    #[test]
    fn subscription_flag_handles_missing_info() {
        let api = AppleMusicApi {
            client: reqwest::Client::new(),
            token: "t".into(),
            storefront: "us".into(),
            language: "en-US".into(),
            media_user_token: None,
            account_info: None,
            amp_base_url: AMP_API_URL.to_string(),
            webplayback_url: WEBPLAYBACK_URL.to_string(),
        };
        assert!(!api.active_subscription());
        assert!(api.account_restrictions().is_none());
    }
}
