//! Concrete Widevine CDM backed by the `widevine` crate and a `.wvd` device.
//!
//! The trait layer lives in [`crate::interface`]; this module is the only
//! place that depends on a real device certificate. Keep it isolated so the
//! rest of the pipeline stays testable without a `.wvd`.
//!
//! When no `wvd_path` is configured, [`WvdCdm::default_device`] uses the same
//! bundled Android Studio Virtual Device as gamdl 3.9.1 (`interface/wvd.py`),
//! so the Rust port matches the Python downloader out of the box.

use std::path::Path;

use widevine::{Cdm, CdmLicenseRequest, Device, KeyType, LicenseType, Pssh};

use crate::error::ApiError;
use crate::interface::{DecryptionKey, WidevineCdm, WidevineSession};

/// Widevine CDM that signs license challenges with a provisioned `.wvd` device.
pub struct WvdCdm {
    cdm: Cdm,
}

impl WvdCdm {
    /// Load a device from a `.wvd` file on disk.
    pub fn from_wvd_file(path: impl AsRef<Path>) -> Result<Self, ApiError> {
        let file = std::fs::File::open(path)?;
        let device = Device::read_wvd(std::io::BufReader::new(file))
            .map_err(|e| ApiError::Invalid(format!("invalid .wvd device: {e}")))?;
        Ok(Self {
            cdm: Cdm::new(device),
        })
    }

    /// Load a device from `.wvd` bytes already in memory.
    pub fn from_wvd_bytes(bytes: &[u8]) -> Result<Self, ApiError> {
        let device = Device::read_wvd(bytes)
            .map_err(|e| ApiError::Invalid(format!("invalid .wvd device: {e}")))?;
        Ok(Self {
            cdm: Cdm::new(device),
        })
    }

    /// Load the bundled Widevine L3 test device (gamdl's default `WVD`).
    pub fn default_device() -> Result<Self, ApiError> {
        Self::from_wvd_bytes(include_bytes!("default.wvd"))
    }
}

struct WvdSession {
    request: CdmLicenseRequest,
    challenge: Vec<u8>,
}

#[async_trait::async_trait]
impl WidevineCdm for WvdCdm {
    async fn open(&self, pssh: &[u8]) -> Result<Box<dyn WidevineSession>, ApiError> {
        let pssh = Pssh::from_bytes(pssh)
            .map_err(|e| ApiError::Invalid(format!("invalid PSSH for widevine: {e}")))?;
        let request = self
            .cdm
            .open()
            .get_license_request(pssh, LicenseType::STREAMING)
            .map_err(|e| ApiError::Invalid(format!("widevine license request failed: {e}")))?;
        let challenge = request
            .challenge()
            .map_err(|e| ApiError::Invalid(format!("widevine challenge failed: {e}")))?;
        Ok(Box::new(WvdSession {
            request,
            challenge,
        }))
    }
}

#[async_trait::async_trait]
impl WidevineSession for WvdSession {
    fn challenge(&self) -> Vec<u8> {
        self.challenge.clone()
    }

    async fn parse_license(&self, license_b64: &str) -> Result<Vec<DecryptionKey>, ApiError> {
        let decoded = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            license_b64.trim(),
        )
        .map_err(|e| ApiError::Invalid(format!("invalid license base64: {e}")))?;
        let keys = self
            .request
            .get_keys(&decoded)
            .map_err(|e| ApiError::Response(format!("widevine license parse failed: {e}")))?;
        let content: Vec<DecryptionKey> = keys
            .of_type(KeyType::CONTENT)
            .map(|key| DecryptionKey {
                key: hex_lower(&key.key),
                kid: hex_lower(&key.kid),
            })
            .collect();
        if content.is_empty() {
            return Err(ApiError::Response(
                "widevine license contained no content keys".into(),
            ));
        }
        Ok(content)
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interface::reconstruct_pssh;

    /// Build a minimal version-0 Widevine PSSH box.
    fn build_pssh_box(key_id: [u8; 16]) -> Vec<u8> {
        let mut init = vec![0x08, 0x01, 0x12, 0x10];
        init.extend_from_slice(&key_id);
        let mut body = Vec::new();
        body.extend_from_slice(&[0, 0, 0, 0]);
        body.extend_from_slice(&[
            0xed, 0xef, 0x8b, 0xa9, 0x79, 0xd6, 0x4a, 0xce, 0xa3, 0xc8, 0x27, 0xdc, 0xd5, 0x1d, 0x21,
            0xed,
        ]);
        body.extend_from_slice(&(init.len() as u32).to_be_bytes());
        body.extend_from_slice(&init);
        let mut out = Vec::new();
        out.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
        out.extend_from_slice(b"pssh");
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn short_pssh_reconstruction_is_accepted_by_cdm_parser() {
        let short = "data:;base64,AAAAAB/wCWIAHUXEMbExUg==";
        let raw = reconstruct_pssh(short).unwrap();
        let parsed = Pssh::from_bytes(&raw).expect("widevine crate should accept rebuilt PSSH");
        // The rebuilt message is a WidevineCencHeader, not a PSSH box.
        assert_eq!(parsed.version, 0);
        assert_eq!(parsed.init_data, raw);
    }

    #[test]
    fn full_box_pssh_round_trips_through_cdm_parser() {
        let key_id = [0x11u8; 16];
        let boxed = build_pssh_box(key_id);
        let b64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            &boxed,
        );
        let raw = reconstruct_pssh(&b64).unwrap();
        assert_eq!(raw, boxed, "PSSH box must be passed through unchanged");
        let parsed = Pssh::from_bytes(&raw).expect("box PSSH should parse");
        assert_eq!(parsed.version, 0);
        assert!(parsed.init_data.ends_with(&key_id));
    }

    #[test]
    fn hex_lower_formats_widevine_key() {
        assert_eq!(hex_lower(&[0x00, 0xab, 0xff]), "00abff");
    }

    #[test]
    fn rejects_non_wvd_device_bytes() {
        let err = WvdCdm::from_wvd_bytes(b"not-a-device").err().unwrap();
        assert!(err.to_string().contains("invalid .wvd device"));
    }

    #[test]
    fn bundled_default_device_loads() {
        assert!(WvdCdm::default_device().is_ok());
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_WVD and live Apple Music access"]
    async fn live_widevine_license_exchange() {
        use crate::apple_music::AppleMusicApi;
        use crate::enums::SongCodec;
        use crate::interface::get_stream_info;
        use std::path::PathBuf;

        let wvd = PathBuf::from(std::env::var("AMDL_TEST_WVD").expect("set AMDL_TEST_WVD"));
        let cookies =
            PathBuf::from(std::env::var("AMDL_TEST_COOKIES").expect("set AMDL_TEST_COOKIES"));
        let api = AppleMusicApi::create_from_netscape_cookies(&cookies, None, "en-US")
            .await
            .expect("create from cookies");
        let cdm = WvdCdm::from_wvd_file(&wvd).expect("load wvd");

        let search = api.get_search_results("Jay Chou", 1).await.expect("search");
        let song_id = search["results"]["songs"]["data"][0]["id"]
            .as_str()
            .expect("song id")
            .to_string();
        let webplayback = api
            .get_webplayback(&song_id, false)
            .await
            .expect("webplayback");
        let stream = get_stream_info(
            &api,
            &song_id,
            false,
            SongCodec::AacWeb,
            Some(&webplayback),
            None,
        )
        .await
        .expect("aac-web stream");
        let pssh = stream
            .widevine_pssh
            .clone()
            .expect("aac-web stream should carry a Widevine PSSH");

        let key = crate::interface::get_widevine_decryption_key(
            &api, &cdm, &pssh, &song_id, false,
        )
        .await
        .expect("widevine key exchange");
        assert_eq!(key.key.len(), 32, "content key should be 16 bytes hex");
        assert_eq!(key.kid.len(), 32, "key id should be 16 bytes hex");
        println!("widevine key: kid={} key={}", key.kid, key.key);
    }
}
