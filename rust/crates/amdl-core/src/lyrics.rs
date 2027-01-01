//! TTML lyric parsing (ported from gamdl's `AppleMusicSongInterface`).
//!
//! Apple Music returns lyrics as TTML (`<tt><body><div><p begin=.. end=..>`).
//! This module converts that into:
//! - `unsynced`: plain text grouped by stanza (used for the `©lyr` tag), and
//! - `synced`: LRC / SRT text (used for the sidecar `.lrc` / `.srt` file).

use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde_json::Value;

use crate::apple_music::AppleMusicApi;
use crate::enums::SyncedLyricsFormat;

/// Parsed lyrics for one song.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lyrics {
    pub synced: Option<String>,
    pub unsynced: Option<String>,
}

/// Resolve the TTML document to use for a song.
///
/// In TTML output mode the syllable-level (Apple Music Sing) endpoint is
/// tried first — it carries word timings and localized translations through
/// `ttmlLocalizations`. Any failure (network, non-200, missing payload) falls
/// back to the standard catalog lyrics embedded in the song response.
pub async fn fetch_song_lyrics(
    api: &AppleMusicApi,
    song_json: &Value,
    format: SyncedLyricsFormat,
) -> Option<Lyrics> {
    let syllable = if format == SyncedLyricsFormat::Ttml {
        match syllable_eligible_song_id(song_json) {
            Some(song_id) => api.get_syllable_lyrics(song_id).await.ok(),
            None => None,
        }
    } else {
        None
    };
    resolve_lyrics(song_json, format, &api.language, syllable.as_ref())
}

/// Pure resolution step used by [`fetch_song_lyrics`]: prefer the syllable
/// TTML when present and parseable, otherwise fall back to the song payload.
pub fn resolve_lyrics(
    song_json: &Value,
    format: SyncedLyricsFormat,
    language: &str,
    syllable_response: Option<&Value>,
) -> Option<Lyrics> {
    if format == SyncedLyricsFormat::Ttml {
        if let Some(ttml) = syllable_response.and_then(|r| ttml_from_syllable_response(r, language))
        {
            return Some(parse_ttml(&ttml, format));
        }
    }
    lyrics_ttml_from_song(song_json).map(|ttml| parse_ttml(ttml, format))
}

/// Catalog song id eligible for the syllable-lyrics endpoint, when the song
/// payload carries one (library-only items and `hasLyrics=false` are skipped).
fn syllable_eligible_song_id(song_json: &Value) -> Option<&str> {
    let song = song_json.pointer("/data/0")?;
    let song_id = song
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())?;
    if song
        .pointer("/attributes/playParams/isLibrary")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return None;
    }
    if song.pointer("/attributes/hasLyrics").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    Some(song_id)
}

/// Extract the TTML string from a `/syllable-lyrics` response.
///
/// `extend=ttmlLocalizations` returns a `{locale: ttml}` map under
/// `attributes.ttmlLocalizations`; older/plain responses carry a single
/// document under `attributes.ttml`. Locale selection mirrors the Python
/// port: first key that contains (or is contained by) the account language,
/// then `zh-Hans`, then the first available entry.
pub fn ttml_from_syllable_response(response: &Value, language: &str) -> Option<String> {
    let attributes = response.pointer("/data/0/attributes")?;
    let raw = attributes
        .get("ttmlLocalizations")
        .filter(|value| json_truthy(value))
        .or_else(|| attributes.get("ttml").filter(|value| json_truthy(value)))?;
    match raw {
        Value::String(text) => non_empty_ttml(text),
        Value::Object(map) => {
            let lang = language.to_ascii_lowercase();
            let matched = map.keys().find(|key| {
                let key_lower = key.to_ascii_lowercase();
                key_lower.contains(&lang) || lang.contains(&key_lower)
            });
            let key = matched
                .cloned()
                .or_else(|| map.contains_key("zh-Hans").then(|| "zh-Hans".to_string()))
                .or_else(|| map.keys().next().cloned())?;
            map.get(&key)
                .and_then(Value::as_str)
                .and_then(non_empty_ttml)
                .or_else(|| {
                    map.values()
                        .filter_map(Value::as_str)
                        .find_map(non_empty_ttml)
                })
        }
        _ => None,
    }
}

fn non_empty_ttml(text: &str) -> Option<String> {
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn json_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Format a TTML document the same way as the Python port's `_format_ttml`.
///
/// The default `minidom`-style pretty printer rewrites whitespace between
/// `<span>` elements into newlines and tabs, which makes standard TTML
/// players strip the spaces between words. This keeps every `<p>` on one
/// line (word spans and translations intact), indents only the structural
/// tags, and protects `<text>` blocks verbatim.
pub fn format_ttml(raw_ttml: &str) -> String {
    if raw_ttml.is_empty() {
        return String::new();
    }

    let mut xml = raw_ttml.trim().to_string();
    let declaration = Regex::new(r"(?s)^<\?xml.*?\?>\s*").expect("valid regex");
    xml = declaration.replace(&xml, "").into_owned();

    for (pattern, replacement) in [
        (r"(<p\b)", "\n${1}"),
        (r"(</p>)", "${1}\n"),
        (r"(<div\b)", "\n${1}\n"),
        (r"(</div>)", "\n${1}\n"),
    ] {
        let re = Regex::new(pattern).expect("valid regex");
        xml = re.replace_all(&xml, replacement).into_owned();
    }

    let p_re = Regex::new(r"(?s)<p\b[^>]*>.*?</p>").expect("valid regex");
    let span_ws = Regex::new(r"(?s)</span>\s+<span").expect("valid regex");
    let after_open = Regex::new(r"(?s)(<p\b[^>]*>)\s+").expect("valid regex");
    let before_close = Regex::new(r"(?s)\s+(</p>)").expect("valid regex");
    let mut p_placeholders: Vec<String> = Vec::new();
    let protected = p_re
        .replace_all(&xml, |caps: &regex::Captures<'_>| {
            let mut content = caps[0].to_string();
            content = span_ws.replace_all(&content, "</span> <span").into_owned();
            content = after_open.replace_all(&content, "${1}").into_owned();
            content = before_close.replace_all(&content, "${1}").into_owned();
            let index = p_placeholders.len();
            p_placeholders.push(content);
            format!("___TTML_P_PLACEHOLDER_{index}___")
        })
        .into_owned();

    let text_re = Regex::new(r"(?s)<text\b[^>]*>.*?</text>").expect("valid regex");
    let mut text_placeholders: Vec<String> = Vec::new();
    let protected = text_re
        .replace_all(&protected, |caps: &regex::Captures<'_>| {
            let content = caps[0].trim().to_string();
            let index = text_placeholders.len();
            text_placeholders.push(content);
            format!("___TTML_TEXT_PLACEHOLDER_{index}___")
        })
        .into_owned();

    let tags_re = Regex::new(r">\s*<").expect("valid regex");
    let protected = tags_re.replace_all(&protected, ">\n<").into_owned();

    let mut indent = 0usize;
    let mut formatted_lines: Vec<String> = Vec::new();
    for line in protected.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("</") {
            indent = indent.saturating_sub(1);
        }
        formatted_lines.push(format!("{}{}", "  ".repeat(indent), line));
        if line.starts_with('<') && !line.starts_with("</") && !line.ends_with("/>") {
            if !line.contains("</") {
                indent += 1;
            }
        }
    }

    let mut result = formatted_lines.join("\n");
    for (index, content) in p_placeholders.iter().enumerate() {
        result = result.replace(&format!("___TTML_P_PLACEHOLDER_{index}___"), content);
    }
    for (index, content) in text_placeholders.iter().enumerate() {
        result = result.replace(&format!("___TTML_TEXT_PLACEHOLDER_{index}___"), content);
    }
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n{result}")
}

/// Pull the TTML payload out of a song response (`relationships.lyrics`).
pub fn lyrics_ttml_from_song(song_json: &Value) -> Option<&str> {
    let data = song_json.get("data")?.as_array()?.first()?;
    // Library-only songs never carry lyrics.
    if data
        .pointer("/attributes/playParams/isLibrary")
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        return None;
    }
    let ttml = data
        .pointer("/relationships/lyrics/data/0/attributes/ttml")?
        .as_str()?;
    if ttml.trim().is_empty() {
        None
    } else {
        Some(ttml)
    }
}

/// Line text with XML whitespace runs collapsed to single spaces.
///
/// Word-timed TTML places formatting whitespace between `<span>` elements
/// (`</span>\n        <span>`); players and the Python formatter both treat
/// that as a single word separator. Non-ASCII spaces (e.g. NBSP) are kept.
fn normalize_line_text(raw: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

struct PendingLine {
    begin: Option<String>,
    end: Option<String>,
    text: String,
}

/// Convert TTML into synced/unsynced lyrics.
pub fn parse_ttml(ttml: &str, format: SyncedLyricsFormat) -> Lyrics {
    let mut reader = Reader::from_str(ttml);
    let mut stanzas: Vec<Vec<String>> = Vec::new();
    let mut current: Option<Vec<String>> = None;
    let mut synced: Vec<String> = Vec::new();
    let mut index = 1u32;
    let mut in_p = false;
    let mut pending: Option<PendingLine> = None;

    let finish = |pending: PendingLine,
                  current: &mut Option<Vec<String>>,
                  synced: &mut Vec<String>,
                  index: &mut u32| {
        let text = normalize_line_text(&pending.text);
        if current.is_none() {
            *current = Some(Vec::new());
        }
        if let Some(stanza) = current.as_mut() {
            if !text.is_empty() {
                stanza.push(text.clone());
            }
        }
        if let Some(begin) = pending.begin.as_deref() {
            match format {
                SyncedLyricsFormat::Lrc => {
                    if !text.is_empty() {
                        synced.push(format!(
                            "[{}]{}",
                            format_lrc_timestamp(parse_ttml_timestamp(begin).unwrap_or(0)),
                            text
                        ));
                    }
                }
                SyncedLyricsFormat::Srt => {
                    if !text.is_empty() {
                        let begin_ms = parse_ttml_timestamp(begin).unwrap_or(0);
                        let end_ms = pending
                            .end
                            .as_deref()
                            .and_then(parse_ttml_timestamp)
                            .unwrap_or(begin_ms);
                        synced.push(format!(
                            "{}\n{} --> {}\n{}\n",
                            *index,
                            format_srt_timestamp(begin_ms),
                            format_srt_timestamp(end_ms),
                            text
                        ));
                        *index += 1;
                    }
                }
                SyncedLyricsFormat::Ttml => {
                    if synced.is_empty() {
                        synced.push(format_ttml(ttml));
                    }
                }
            }
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "div" => {
                    if let Some(stanza) = current.take() {
                        stanzas.push(stanza);
                    }
                    current = Some(Vec::new());
                }
                "p" => {
                    in_p = true;
                    pending = Some(PendingLine {
                        begin: None,
                        end: None,
                        text: String::new(),
                    });
                    if let Some(line) = pending.as_mut() {
                        read_p_attributes(&e, line);
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == "p" {
                    let mut line = PendingLine {
                        begin: None,
                        end: None,
                        text: String::new(),
                    };
                    read_p_attributes(&e, &mut line);
                    finish(line, &mut current, &mut synced, &mut index);
                }
            }
            Ok(Event::Text(e)) => {
                if in_p {
                    if let Some(line) = pending.as_mut() {
                        let raw: &str = &e;
                        let decoded = quick_xml::escape::unescape(raw)
                            .map(|c| c.into_owned())
                            .unwrap_or_else(|_| raw.to_string());
                        line.text.push_str(&decoded);
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if in_p {
                    if let Some(line) = pending.as_mut() {
                        line.text.push_str(&e);
                    }
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if in_p {
                    if let Some(line) = pending.as_mut() {
                        match e.as_ref() {
                            "amp" => line.text.push('&'),
                            "lt" => line.text.push('<'),
                            "gt" => line.text.push('>'),
                            "quot" => line.text.push('"'),
                            "apos" => line.text.push('\''),
                            _ => match e.resolve_char_ref() {
                                Ok(Some(ch)) => line.text.push(ch),
                                _ => {
                                    line.text.push('&');
                                    line.text.push_str(e.as_ref());
                                    line.text.push(';');
                                }
                            },
                        }
                    }
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "p" => {
                    in_p = false;
                    if let Some(line) = pending.take() {
                        finish(line, &mut current, &mut synced, &mut index);
                    }
                }
                "div" => {
                    if let Some(stanza) = current.take() {
                        stanzas.push(stanza);
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    if let Some(stanza) = current.take() {
        stanzas.push(stanza);
    }

    let unsynced = {
        let stanzas: Vec<String> = stanzas
            .into_iter()
            .filter(|lines| !lines.is_empty())
            .map(|lines| lines.join("\n"))
            .collect();
        if stanzas.is_empty() {
            None
        } else {
            Some(stanzas.join("\n\n"))
        }
    };

    let synced = if synced.is_empty() {
        None
    } else {
        let joined = synced.join("\n");
        Some(if joined.ends_with('\n') {
            joined
        } else {
            format!("{joined}\n")
        })
    };

    Lyrics { synced, unsynced }
}

#[allow(deprecated)]
fn read_p_attributes(e: &quick_xml::events::BytesStart<'_>, line: &mut PendingLine) {
    for attr in e.attributes().flatten() {
        let key = attr.key.local_name();
        let value = attr
            .unescape_value()
            .map(|v| v.into_owned())
            .unwrap_or_default();
        match key.as_ref() {
            "begin" => line.begin = Some(value),
            "end" => line.end = Some(value),
            _ => {}
        }
    }
}

/// Parse a TTML timestamp (`00:01.230`, `1:02.5`, `1230`) into milliseconds.
pub fn parse_ttml_timestamp(raw: &str) -> Option<i64> {
    let parts: Vec<&str> = raw
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .collect();
    match parts.len() {
        0 => None,
        1 => parts[0].parse::<i64>().ok(),
        2 if raw.contains(':') => {
            let mins: i64 = parts[0].parse().ok()?;
            let secs: i64 = parts[1].parse().ok()?;
            Some((mins * 60 + secs) * 1000)
        }
        _ => {
            let secs: f64 = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
                .parse()
                .ok()?;
            let mins: i64 = if parts.len() > 2 {
                parts[parts.len() - 3].parse().ok()?
            } else {
                0
            };
            Some((((mins * 60) as f64 + secs) * 1000.0).round() as i64)
        }
    }
}

/// LRC timestamp with centisecond precision, rounding half-up like gamdl.
pub fn format_lrc_timestamp(ms: i64) -> String {
    let mut ms = ms.max(0);
    if ms % 10 >= 5 {
        ms += 10 - (ms % 10);
    }
    let cs_total = ms / 10;
    let centis = cs_total % 100;
    let total_secs = cs_total / 100;
    let secs = total_secs % 60;
    let mins = total_secs / 60;
    format!("{mins:02}:{secs:02}.{centis:02}")
}

/// SRT timestamp (`HH:MM:SS,mmm`).
pub fn format_srt_timestamp(ms: i64) -> String {
    let ms = ms.max(0);
    let millis = ms % 1000;
    let total_secs = ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    format!("{hours:02}:{mins:02}:{secs:02},{millis:03}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SAMPLE_TTML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal">
  <body>
    <div>
      <p begin="00:00.000" end="00:02.000">First line</p>
      <p begin="00:02.500" end="00:05.000">Second &amp; line</p>
    </div>
    <div>
      <p begin="00:10.127" end="00:12.000">Third line</p>
    </div>
  </body>
</tt>"#;

    #[test]
    fn parses_unsynced_stanzas() {
        let lyrics = parse_ttml(SAMPLE_TTML, SyncedLyricsFormat::Lrc);
        assert_eq!(
            lyrics.unsynced.as_deref(),
            Some("First line\nSecond & line\n\nThird line")
        );
    }

    #[test]
    fn formats_lrc_with_rounding() {
        let lyrics = parse_ttml(SAMPLE_TTML, SyncedLyricsFormat::Lrc);
        let synced = lyrics.synced.unwrap();
        assert_eq!(
            synced,
            "[00:00.00]First line\n[00:02.50]Second & line\n[00:10.13]Third line\n"
        );
    }

    #[test]
    fn formats_srt_blocks() {
        let lyrics = parse_ttml(SAMPLE_TTML, SyncedLyricsFormat::Srt);
        let synced = lyrics.synced.unwrap();
        assert!(synced.starts_with("1\n00:00:00,000 --> 00:00:02,000\nFirst line\n"));
        assert!(synced.contains("2\n00:00:02,500 --> 00:00:05,000\nSecond & line\n"));
        assert!(synced.contains("3\n00:00:10,127 --> 00:00:12,000\nThird line\n"));
    }

    #[test]
    fn ttml_format_keeps_source_document() {
        let lyrics = parse_ttml(SAMPLE_TTML, SyncedLyricsFormat::Ttml);
        assert!(lyrics.synced.unwrap().starts_with("<?xml"));
    }

    #[test]
    fn handles_nested_spans_and_entities() {
        let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div>
            <p begin="00:01.00" end="00:03.00">Hello <span ttm:role="x-bg">world</span></p>
            <p begin="00:03.00" end="00:05.00">a &lt; b</p>
        </div></body></tt>"#;
        let lyrics = parse_ttml(ttml, SyncedLyricsFormat::Lrc);
        assert_eq!(lyrics.unsynced.as_deref(), Some("Hello world\na < b"));
        assert_eq!(
            lyrics.synced.as_deref(),
            Some("[00:01.00]Hello world\n[00:03.00]a < b\n")
        );
    }

    #[test]
    fn parses_timestamps() {
        assert_eq!(parse_ttml_timestamp("00:00.000"), Some(0));
        assert_eq!(parse_ttml_timestamp("00:02.500"), Some(2500));
        assert_eq!(parse_ttml_timestamp("1:02.500"), Some(62500));
        assert_eq!(parse_ttml_timestamp("1234"), Some(1234));
        assert_eq!(parse_ttml_timestamp("00:00:02.500"), Some(2500));
    }

    const SYLLABLE_TTML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" xml:lang="en-US">
  <head>
    <metadata>
      <ttm:agent type="person" xml:id="v1"/>
    </metadata>
  </head>
  <body>
    <div>
      <p begin="00:12.345" end="00:15.678" ttm:agent="v1" itunes:timing="Word"><span begin="00:12.345" end="00:13.000">Hello</span>
        <span begin="00:13.000" end="00:14.000">world</span></p>
      <p begin="00:12.345" end="00:15.678" ttm:role="x-translation" xml:lang="zh-Hans">你好世界</p>
      <p begin="00:16.000" end="00:18.000">Second</p>
    </div>
    <div>
      <p begin="00:20.000" end="00:22.000">Third</p>
    </div>
  </body>
</tt>"#;

    const SYLLABLE_TTML_FORMATTED: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" xml:lang="en-US">
  <head>
    <metadata>
      <ttm:agent type="person" xml:id="v1"/>
    </metadata>
  </head>
  <body>
    <div
      >
      <p begin="00:12.345" end="00:15.678" ttm:agent="v1" itunes:timing="Word"><span begin="00:12.345" end="00:13.000">Hello</span> <span begin="00:13.000" end="00:14.000">world</span></p>
      <p begin="00:12.345" end="00:15.678" ttm:role="x-translation" xml:lang="zh-Hans">你好世界</p>
      <p begin="00:16.000" end="00:18.000">Second</p>
    </div>
    <div
      >
      <p begin="00:20.000" end="00:22.000">Third</p>
    </div>
  </body>
</tt>"#;

    const STANDARD_TTML: &str =
        r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="00:01.000" end="00:02.000">Standard line</p></div></body></tt>"#;

    fn song_with_standard_lyrics() -> Value {
        json!({
            "data": [{
                "id": "123",
                "attributes": {
                    "hasLyrics": true,
                    "playParams": {"isLibrary": false},
                },
                "relationships": {
                    "lyrics": {"data": [{"attributes": {"ttml": STANDARD_TTML}}]}
                }
            }]
        })
    }

    fn stub_server(
        status: &str,
        body: String,
    ) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind stub");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("addr");
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let handle = tokio::spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let n = socket.read(&mut chunk).await.expect("read");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write");
            socket.flush().await.expect("flush");
            String::from_utf8_lossy(&buf).to_string()
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn syllable_response_prefers_localizations_map() {
        let resp = json!({
            "data": [{
                "attributes": {
                    "ttmlLocalizations": {
                        "en-US": "<tt>en</tt>",
                        "zh-Hans": "<tt>zh</tt>",
                        "ja-JP": "<tt>ja</tt>"
                    }
                }
            }]
        });
        assert_eq!(
            ttml_from_syllable_response(&resp, "en-US").as_deref(),
            Some("<tt>en</tt>")
        );
        assert_eq!(
            ttml_from_syllable_response(&resp, "zh-CN").as_deref(),
            Some("<tt>zh</tt>")
        );
        assert_eq!(
            ttml_from_syllable_response(&resp, "ja-JP").as_deref(),
            Some("<tt>ja</tt>")
        );
    }

    #[test]
    fn syllable_response_falls_back_to_ttml_and_rejects_missing() {
        let plain = json!({"data": [{"attributes": {"ttml": "<tt>plain</tt>"}}]});
        assert_eq!(
            ttml_from_syllable_response(&plain, "en-US").as_deref(),
            Some("<tt>plain</tt>")
        );

        // Empty localization map is falsy and falls through to `ttml`.
        let empty_map = json!({
            "data": [{"attributes": {"ttmlLocalizations": {}, "ttml": "<tt>plain</tt>"}}]
        });
        assert_eq!(
            ttml_from_syllable_response(&empty_map, "en-US").as_deref(),
            Some("<tt>plain</tt>")
        );

        assert_eq!(
            ttml_from_syllable_response(&json!({"data": [{"attributes": {}}]}), "en-US"),
            None
        );
        assert_eq!(ttml_from_syllable_response(&json!({"data": []}), "en-US"), None);
        assert_eq!(
            ttml_from_syllable_response(&json!({"errors": [{"status": "404"}]}), "en-US"),
            None
        );
    }

    #[test]
    fn formats_syllable_ttml_like_the_python_port() {
        assert_eq!(format_ttml(SYLLABLE_TTML), SYLLABLE_TTML_FORMATTED);
        // Word timings and the translation line survive intact on one <p> line.
        assert!(SYLLABLE_TTML_FORMATTED.contains(
            r#"<span begin="00:12.345" end="00:13.000">Hello</span> <span begin="00:13.000" end="00:14.000">world</span>"#
        ));
        assert!(SYLLABLE_TTML_FORMATTED
            .contains(r#"ttm:role="x-translation" xml:lang="zh-Hans">你好世界</p>"#));

        // LRC rendering keeps word boundaries between spans and aligns the
        // translation line by its own timestamp.
        let lrc = parse_ttml(SYLLABLE_TTML, SyncedLyricsFormat::Lrc)
            .synced
            .expect("lrc lines");
        assert!(lrc.contains("[00:12.35]Hello world"), "{lrc}");
        assert!(lrc.contains("[00:12.35]你好世界"), "{lrc}");
        assert!(lrc.contains("[00:16.00]Second"), "{lrc}");
    }

    #[test]
    fn format_ttml_protects_text_blocks() {
        let source = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="00:01.000" end="00:02.000">A  <span>B</span></p><text>  keep   me  </text></div></body></tt>"#;
        let expected = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml">
  <body>
    <div
      >
      <p begin="00:01.000" end="00:02.000">A  <span>B</span></p>
      <text>  keep   me  </text>
    </div>
  </body>
</tt>"#;
        assert_eq!(format_ttml(source), expected);
    }

    #[test]
    fn parse_ttml_in_ttml_mode_returns_formatted_document() {
        let lyrics = parse_ttml(SYLLABLE_TTML, SyncedLyricsFormat::Ttml);
        assert_eq!(
            lyrics.synced.as_deref(),
            Some(format!("{SYLLABLE_TTML_FORMATTED}\n").as_str())
        );
        // Unsynced still uses plain line text (word spans concatenated,
        // translation lines preserved in order).
        let unsynced = lyrics.unsynced.unwrap();
        assert!(unsynced.contains("Hello world"));
        assert!(unsynced.contains("你好世界"));
        assert!(unsynced.contains("Second"));
    }

    #[test]
    fn resolve_prefers_syllable_ttml_and_falls_back() {
        let song = song_with_standard_lyrics();
        let syllable = json!({
            "data": [{"attributes": {"ttmlLocalizations": {"en-US": SYLLABLE_TTML}}}]
        });

        let preferred = resolve_lyrics(
            &song,
            SyncedLyricsFormat::Ttml,
            "en-US",
            Some(&syllable),
        )
        .expect("lyrics");
        let synced = preferred.synced.unwrap();
        assert!(synced.contains("</span> <span"));
        assert!(synced.contains("x-translation"));
        assert!(!synced.contains("Standard line"));

        // Response without usable TTML → fall back to song payload.
        let missing = json!({"data": [{"attributes": {"ttmlLocalizations": {}}}]});
        let fallback =
            resolve_lyrics(&song, SyncedLyricsFormat::Ttml, "en-US", Some(&missing))
                .expect("fallback lyrics");
        assert!(fallback.synced.unwrap().contains("Standard line"));
    }

    #[test]
    fn resolve_ignores_syllable_in_lrc_and_srt_modes() {
        let song = song_with_standard_lyrics();
        let syllable = json!({
            "data": [{"attributes": {"ttmlLocalizations": {"en-US": SYLLABLE_TTML}}}]
        });
        let lrc = resolve_lyrics(&song, SyncedLyricsFormat::Lrc, "en-US", Some(&syllable))
            .expect("lrc");
        assert!(lrc.synced.unwrap().contains("[00:01.00]Standard line"));
        let srt = resolve_lyrics(&song, SyncedLyricsFormat::Srt, "en-US", Some(&syllable))
            .expect("srt");
        assert!(srt.synced.unwrap().contains("Standard line"));
    }

    #[test]
    fn syllable_eligibility_skips_library_and_lyricsless_songs() {
        let song = song_with_standard_lyrics();
        assert_eq!(syllable_eligible_song_id(&song), Some("123"));

        let library = json!({"data": [{"id": "1", "attributes": {"playParams": {"isLibrary": true}}}]});
        assert_eq!(syllable_eligible_song_id(&library), None);

        let no_lyrics = json!({"data": [{"id": "2", "attributes": {"hasLyrics": false}}]});
        assert_eq!(syllable_eligible_song_id(&no_lyrics), None);

        assert_eq!(syllable_eligible_song_id(&json!({"data": []})), None);
    }

    #[tokio::test]
    async fn syllable_endpoint_request_params_and_success() {
        let body = json!({
            "data": [{"attributes": {"ttmlLocalizations": {"en-US": SYLLABLE_TTML}}}]
        })
        .to_string();
        let (base, handle) = stub_server("200 OK", body);
        let api = AppleMusicApi::for_test(&base);

        let lyrics = fetch_song_lyrics(
            &api,
            &song_with_standard_lyrics(),
            SyncedLyricsFormat::Ttml,
        )
        .await
        .expect("lyrics");
        let request = handle.await.expect("stub request");
        assert!(
            request.starts_with("GET /v1/catalog/us/songs/123/syllable-lyrics?"),
            "{request}"
        );
        assert!(request.contains("l=en-US"), "{request}");
        assert!(request.contains("extend=ttmlLocalizations"), "{request}");
        let synced = lyrics.synced.unwrap();
        assert!(synced.contains("</span> <span"));
        assert!(synced.contains("x-translation"));
        assert!(!synced.contains("Standard line"));
    }

    #[tokio::test]
    async fn syllable_endpoint_404_falls_back_to_song_lyrics() {
        let body = json!({"errors": [{"status": "404", "title": "Not Found"}]}).to_string();
        let (base, handle) = stub_server("404 Not Found", body);
        let api = AppleMusicApi::for_test(&base);

        let lyrics = fetch_song_lyrics(
            &api,
            &song_with_standard_lyrics(),
            SyncedLyricsFormat::Ttml,
        )
        .await
        .expect("fallback lyrics");
        let _ = handle.await.expect("stub request");
        let synced = lyrics.synced.unwrap();
        assert!(synced.contains("Standard line"));
        assert!(!synced.contains("x-translation"));
    }

    #[test]
    fn extracts_ttml_from_song_payload() {
        let song = json!({
            "data": [{
                "attributes": {"playParams": {"isLibrary": false}},
                "relationships": {"lyrics": {"data": [{"attributes": {"ttml": "<tt/>"}}]}}
            }]
        });
        assert_eq!(lyrics_ttml_from_song(&song), Some("<tt/>"));

        let library = json!({
            "data": [{
                "attributes": {"playParams": {"isLibrary": true}},
                "relationships": {"lyrics": {"data": [{"attributes": {"ttml": "<tt/>"}}]}}
            }]
        });
        assert_eq!(lyrics_ttml_from_song(&library), None);

        assert_eq!(lyrics_ttml_from_song(&json!({"data": []})), None);
    }
}
