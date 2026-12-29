//! Cover art URL formatting and download (mirrors gamdl's cover helpers).

use std::sync::OnceLock;

use regex::Regex;

use crate::apple_music::AppleMusicApi;
use crate::enums::CoverFormat;
use crate::error::ApiError;

fn template_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/\{w\}x\{h\}([a-z]{2})\.jpg").expect("cover regex"))
}

fn raw_thumb_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/\{w\}x\{h\}bb\.jpg").expect("raw cover regex"))
}

/// Rewrite the `{w}x{h}bb.jpg` placeholder for a concrete size and format.
pub fn format_cover_url(template: &str, size: u32, format: CoverFormat) -> String {
    template_re()
        .replace_all(template, format!("/{size}x{size}bb.{}", format.as_str()))
        .into_owned()
}

/// Strip the resize suffix to fetch the original (unscaled) artwork.
pub fn raw_cover_url(template: &str) -> String {
    let stripped = template
        .replace("is1-ssl", "a1")
        .replace("image/thumb/", "");
    raw_thumb_re().replace_all(&stripped, "").into_owned()
}

/// Resolve the artwork URL for the configured format and size.
pub fn cover_url(template: &str, size: u32, format: CoverFormat) -> String {
    match format {
        CoverFormat::Raw => raw_cover_url(template),
        _ => format_cover_url(template, size, format),
    }
}

/// Fetch cover bytes; a 404 is treated as "no cover" instead of an error.
pub async fn fetch_cover(api: &AppleMusicApi, url: &str) -> Result<Option<Vec<u8>>, ApiError> {
    let resp = api.client().get(url).send().await?;
    let status = resp.status();
    if status.as_u16() == 404 {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(ApiError::Status {
            status: status.as_u16(),
            message: format!("cover download failed: {url}"),
        });
    }
    Ok(Some(resp.bytes().await?.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str =
        "https://is1-ssl.mzstatic.com/image/thumb/Music115/v4/ab/cd/JAY.jpg/{w}x{h}bb.jpg";

    #[test]
    fn formats_sized_cover_url() {
        assert_eq!(
            format_cover_url(TEMPLATE, 1200, CoverFormat::Jpg),
            "https://is1-ssl.mzstatic.com/image/thumb/Music115/v4/ab/cd/JAY.jpg/1200x1200bb.jpg"
        );
        assert_eq!(
            format_cover_url(TEMPLATE, 3000, CoverFormat::Png),
            "https://is1-ssl.mzstatic.com/image/thumb/Music115/v4/ab/cd/JAY.jpg/3000x3000bb.png"
        );
    }

    #[test]
    fn raw_url_drops_resize_suffix() {
        assert_eq!(
            raw_cover_url(TEMPLATE),
            "https://a1.mzstatic.com/Music115/v4/ab/cd/JAY.jpg"
        );
    }

    #[test]
    fn cover_url_dispatches_on_format() {
        assert_eq!(
            cover_url(TEMPLATE, 600, CoverFormat::Jpg),
            "https://is1-ssl.mzstatic.com/image/thumb/Music115/v4/ab/cd/JAY.jpg/600x600bb.jpg"
        );
        assert_eq!(
            cover_url(TEMPLATE, 600, CoverFormat::Raw),
            raw_cover_url(TEMPLATE)
        );
    }
}
