//! Pure-Rust mux entry points (ported from gamdl's `mux.rs`, without pyo3).
//!
//! The Python bindings used to hand `TrackInfo`/`DecryptedTrack` objects
//! across the FFI boundary. In Rust those structures live in [`crate::mp4`]
//! and [`crate::media`], so the wrappers here take plain paths or structs.

use crate::error::{MuxError, MuxResult};
use crate::mp4::{
    build_decrypted_track_moov, build_muxed_moov, extract_mdat_payload, extract_mvhd_timescale,
    extract_top_level_box, find_child_box, find_track_by_handler, ftyp_m4v, ftyp_mp4,
    patch_first_chunk_offset, patch_trak_duration_to_movie_timescale, patch_trak_track_id,
    write_m4a_file, write_mdat_from_sources, write_track_file, PayloadSource, TrackInfo,
};
use std::fs::File;
use std::io::{self, Write};

/// Write a decrypted M4A from an already-parsed track description.
pub fn write_decrypted_m4a(
    output_path: &str,
    track: &TrackInfo,
    payload: &PayloadSource,
    original_path: Option<&str>,
) -> MuxResult<()> {
    write_m4a_file(output_path, track, original_path, payload)?;
    Ok(())
}

/// Write a decrypted single track (audio or video) as its own MP4.
pub fn write_decrypted_mp4_track(
    output_path: &str,
    track: &TrackInfo,
    payload: &PayloadSource,
    original_path: Option<&str>,
) -> MuxResult<()> {
    write_track_file(output_path, track, original_path, payload)?;
    Ok(())
}

/// Build a one-track moov for a decrypted track (used by the direct mux path).
pub fn build_track_moov_for_decrypted_track(
    track: &TrackInfo,
    input_path: Option<&str>,
) -> MuxResult<Vec<u8>> {
    build_decrypted_track_moov(track, input_path).map_err(MuxError::Io)
}

/// Mux already-decrypted video/audio (and optional extra tracks) into one file.
pub fn mux_decrypted_mp4_tracks(
    input_path_video: &str,
    input_path_audio: &str,
    output_path: &str,
    input_path_extra_tracks: Option<&[String]>,
    m4v_brand: bool,
) -> MuxResult<()> {
    let video_data = std::fs::read(input_path_video)?;
    let audio_data = std::fs::read(input_path_audio)?;
    let video_moov = extract_top_level_box(&video_data, b"moov").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "mux: missing moov box in decrypted track file",
        )
    })?;
    let audio_moov = extract_top_level_box(&audio_data, b"moov").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "mux: missing moov box in decrypted track file",
        )
    })?;
    let video_payload = extract_mdat_payload(&video_data)?;
    let audio_payload = extract_mdat_payload(&audio_data)?;

    let mut extra_tracks = Vec::new();
    for path in input_path_extra_tracks.unwrap_or_default() {
        let data = std::fs::read(path)?;
        if let Some(moov) = extract_top_level_box(&data, b"moov") {
            let payload = extract_mdat_payload(&data)?;
            extra_tracks.push((moov, payload));
        }
    }

    let mvhd = find_child_box(&video_moov, b"mvhd", 8).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "mux: missing required audio/video track metadata",
        )
    })?;
    let video_trak = find_track_by_handler(&video_moov, b"vide").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "mux: missing required audio/video track metadata",
        )
    })?;
    let mut audio_trak = find_track_by_handler(&audio_moov, b"soun").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "mux: missing required audio/video track metadata",
        )
    })?;
    let movie_timescale = extract_mvhd_timescale(&mvhd);
    audio_trak = patch_trak_track_id(&audio_trak, 2);
    audio_trak = patch_trak_duration_to_movie_timescale(&audio_trak, movie_timescale);

    let mut traks = vec![video_trak, audio_trak];
    let mut payloads = vec![video_payload, audio_payload];
    for (idx, (extra_moov, payload)) in extra_tracks.into_iter().enumerate() {
        if let Some(mut trak) = find_child_box(&extra_moov, b"trak", 8) {
            trak = patch_trak_track_id(&trak, idx as u32 + 3);
            trak = patch_trak_duration_to_movie_timescale(&trak, movie_timescale);
            traks.push(trak);
            payloads.push(payload);
        }
    }

    let ftyp = if m4v_brand { ftyp_m4v()? } else { ftyp_mp4()? };
    let moov_probe = build_muxed_moov(&mvhd, &traks)?;
    let mut mdat_offset = ftyp.len() as u64 + moov_probe.len() as u64 + 8;
    let mut patched_traks = Vec::new();
    for (trak, payload) in traks.iter().zip(payloads.iter()) {
        patched_traks.push(patch_first_chunk_offset(trak, mdat_offset)?);
        mdat_offset += payload.len() as u64;
    }
    let moov = build_muxed_moov(&mvhd, &patched_traks)?;
    let sources: Vec<PayloadSource> = payloads.into_iter().map(PayloadSource::Memory).collect();

    let mut file = File::create(output_path)?;
    file.write_all(&ftyp)?;
    file.write_all(&moov)?;
    write_mdat_from_sources(&mut file, &sources)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_moov_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.mp4");
        let b = dir.path().join("b.mp4");
        std::fs::write(&a, b"not an mp4").unwrap();
        std::fs::write(&b, b"not an mp4").unwrap();
        let err = mux_decrypted_mp4_tracks(
            a.to_str().unwrap(),
            b.to_str().unwrap(),
            dir.path().join("out.mp4").to_str().unwrap(),
            None,
            false,
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing moov"), "{err}");
    }

    #[test]
    fn invalid_error_keeps_message() {
        let err = MuxError::Invalid("direct AV mux requires a video track".into());
        assert!(err.to_string().contains("requires a video track"));
    }
}
