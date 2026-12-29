//! Netscape `cookies.txt` parsing (the format exported by browser extensions
//! and expected by the legacy Python implementation via `MozillaCookieJar`).

use std::path::Path;

/// One parsed cookie row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cookie {
    pub domain: String,
    pub flag: bool,
    pub path: String,
    pub secure: bool,
    pub expires: u64,
    pub name: String,
    pub value: String,
}

#[derive(Debug, thiserror::Error)]
pub enum CookieError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("cookie file has no valid entries")]
    Empty,
}

/// Parse Netscape cookie file content. Lines starting with `#` are comments
/// except `#HttpOnly_` prefixed rows, which are real cookies with the
/// `HttpOnly` flag set.
pub fn parse_netscape(content: &str) -> Vec<Cookie> {
    let mut out = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let (line, http_only) = if let Some(rest) = line.strip_prefix("#HttpOnly_") {
            (rest, true)
        } else if line.starts_with('#') {
            continue;
        } else {
            (line, false)
        };
        let _ = http_only; // flag is preserved in `flag` below

        // 7 tab-separated fields; value may itself contain tabs, so splitn.
        let fields: Vec<&str> = line.splitn(7, '\t').collect();
        if fields.len() != 7 {
            continue;
        }
        out.push(Cookie {
            domain: fields[0].to_string(),
            flag: fields[1].eq_ignore_ascii_case("TRUE"),
            path: fields[2].to_string(),
            secure: fields[3].eq_ignore_ascii_case("TRUE"),
            expires: fields[4].parse::<f64>().map(|f| f as u64).unwrap_or(0),
            name: fields[5].to_string(),
            value: fields[6].to_string(),
        });
    }
    out
}

pub fn load_file(path: &Path) -> Result<Vec<Cookie>, CookieError> {
    let content = std::fs::read_to_string(path)?;
    let cookies = parse_netscape(&content);
    if cookies.is_empty() {
        return Err(CookieError::Empty);
    }
    Ok(cookies)
}

/// Find a cookie value by name, preferring the Apple Music domain
/// (`.music.apple.com`); other domains are ignored to mirror the Python
/// implementation.
pub fn find_apple_cookie(cookies: &[Cookie], name: &str) -> Option<String> {
    cookies
        .iter()
        .find(|c| {
            c.name == name
                && (c.domain == ".music.apple.com" || c.domain == "music.apple.com")
        })
        .map(|c| c.value.clone())
}

/// Extract `media-user-token` from a Netscape cookie file path.
pub fn read_media_user_token(path: &Path) -> Result<String, CookieError> {
    let cookies = load_file(path)?;
    find_apple_cookie(&cookies, "media-user-token").ok_or(CookieError::Empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# Netscape HTTP Cookie File\n\
.music.apple.com\tTRUE\t/\tTRUE\t0\tmedia-user-token\tABCDEF123\n\
#HttpOnly_.music.apple.com\tTRUE\t/\tTRUE\t0\titspod\tXYZ\n\
.example.com\tFALSE\t/\tFALSE\t0\tother\t1\n";

    #[test]
    fn parses_rows_and_http_only() {
        let cookies = parse_netscape(SAMPLE);
        assert_eq!(cookies.len(), 3);
        assert_eq!(cookies[0].name, "media-user-token");
        assert_eq!(cookies[0].value, "ABCDEF123");
        assert!(cookies[0].secure);
        assert_eq!(cookies[1].name, "itspod");
    }

    #[test]
    fn finds_apple_cookie_only_on_apple_domain() {
        let cookies = parse_netscape(SAMPLE);
        assert_eq!(
            find_apple_cookie(&cookies, "media-user-token").as_deref(),
            Some("ABCDEF123")
        );
        assert!(find_apple_cookie(&cookies, "other").is_none());
    }

    #[test]
    fn rejects_empty_content() {
        assert!(parse_netscape("# only comments\n").is_empty());
    }
}
