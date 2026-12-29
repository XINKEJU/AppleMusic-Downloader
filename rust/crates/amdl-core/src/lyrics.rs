//! TTML lyric parsing (ported from gamdl's `AppleMusicSongInterface`).
//!
//! Apple Music returns lyrics as TTML (`<tt><body><div><p begin=.. end=..>`).
//! This module converts that into:
//! - `unsynced`: plain text grouped by stanza (used for the `©lyr` tag), and
//! - `synced`: LRC / SRT text (used for the sidecar `.lrc` / `.srt` file).

use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::Value;

use crate::enums::SyncedLyricsFormat;

/// Parsed lyrics for one song.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lyrics {
    pub synced: Option<String>,
    pub unsynced: Option<String>,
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
        let text = pending.text.trim().to_string();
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
                        synced.push(ttml.trim().to_string());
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
