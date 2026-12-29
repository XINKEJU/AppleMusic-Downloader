//! iTunes lookup API + storefront ID discovery (mirrors `gamdl.api.itunes`).

use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use crate::error::ApiError;

pub const MUSIC_KIT_URL: &str = "https://music.apple.com/includes/js-cdn/musickit/v3/amp/musickit.js";
pub const ITUNES_LOOKUP_URL: &str = "https://itunes.apple.com/lookup";

#[derive(Debug, Clone)]
pub struct ItunesApi {
    client: reqwest::Client,
    pub storefront: String,
    pub language: String,
    pub storefront_id: u32,
}

impl ItunesApi {
    pub async fn get_storefront_id(storefront: &str) -> Result<u32, ApiError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        let resp = client
            .get(MUSIC_KIT_URL)
            .send()
            .await
            .map_err(|_| ApiError::Response("Error fetching MusicKit content".into()))?;
        if !resp.status().is_success() {
            return Err(ApiError::Status {
                status: resp.status().as_u16(),
                message: "Error fetching MusicKit content".into(),
            });
        }
        let content = resp.text().await?;

        let upper = storefront.to_uppercase();
        let country_re = Regex::new(&format!(r#"{upper}:"([A-Z]{{3}})""#))
            .map_err(|e| ApiError::Invalid(e.to_string()))?;
        let three_letter = country_re
            .captures(&content)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .ok_or_else(|| {
                ApiError::Response(format!("Country code {storefront} not found in MusicKit content"))
            })?;

        let storefront_re = Regex::new(&format!(r#"{three_letter}:"(\d+)""#))
            .map_err(|e| ApiError::Invalid(e.to_string()))?;
        let id = storefront_re
            .captures(&content)
            .and_then(|c| c.get(1))
            .and_then(|m| m.as_str().parse::<u32>().ok())
            .ok_or_else(|| {
                ApiError::Response(format!("Storefront ID not found for country code {storefront}"))
            })?;
        Ok(id)
    }

    pub async fn create(
        storefront: &str,
        storefront_id: Option<u32>,
        language: &str,
    ) -> Result<Self, ApiError> {
        let id = match storefront_id {
            Some(id) => id,
            None => Self::get_storefront_id(storefront).await?,
        };
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            client,
            storefront: storefront.to_string(),
            language: language.to_string(),
            storefront_id: id,
        })
    }

    /// Generic iTunes lookup. `params` are passed as query pairs.
    pub async fn lookup(&self, params: &[(&str, String)]) -> Result<Value, ApiError> {
        let resp = self
            .client
            .get(ITUNES_LOOKUP_URL)
            .query(params)
            .send()
            .await
            .map_err(|_| ApiError::Response("Error fetching from iTunes API".into()))?;
        if !resp.status().is_success() {
            return Err(ApiError::Status {
                status: resp.status().as_u16(),
                message: "Error fetching from iTunes API".into(),
            });
        }
        Ok(resp.json().await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storefront_regex_matches_musickit_shape() {
        let content = r#"{US:"USA",USA:"143441"}"#;
        let re = Regex::new(r#"US:"([A-Z]{3})""#).unwrap();
        let cap = re.captures(content).unwrap();
        assert_eq!(&cap[1], "USA");
        let re2 = Regex::new(r#"USA:"(\d+)""#).unwrap();
        let cap2 = re2.captures(content).unwrap();
        assert_eq!(&cap2[1], "143441");
    }
}
