//! MP4 `udta/meta/ilst` metadata writer.
//!
//! The muxer emits an empty `udta/meta/ilst` atom; this module fills it with
//! iTunes-style tags (title, artist, album, track numbers, lyrics, cover art,
//! Apple ids, ...) and shifts `stco`/`co64` chunk offsets when the `moov` box
//! changes size. The atom layout matches what mutagen writes, so existing tag
//! readers see the same atoms gamdl produced.

use std::fs;
use std::io;
use std::path::Path;

const DATA_TYPE_IMPLICIT: u32 = 0;
const DATA_TYPE_UTF8: u32 = 1;
const DATA_TYPE_JPEG: u32 = 13;
const DATA_TYPE_PNG: u32 = 14;
const DATA_TYPE_INT: u32 = 21;

/// Image format for the `covr` atom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureFormat {
    Jpeg,
    Png,
}

impl PictureFormat {
    pub fn data_type(self) -> u32 {
        match self {
            PictureFormat::Jpeg => DATA_TYPE_JPEG,
            PictureFormat::Png => DATA_TYPE_PNG,
        }
    }
}

/// Payload written inside the `data` atom of one `ilst` item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagValue {
    /// UTF-8 text (data type 1).
    Text(String),
    /// 32-bit unsigned integer (data type 21).
    U32(u32),
    /// Boolean flag stored as a 1-byte integer (data type 21).
    Bool(bool),
    /// Track/disc pair: 2 reserved bytes, number, total (data type 0).
    Pair(u16, u16),
    /// Cover art (data type 13/14).
    Picture {
        format: PictureFormat,
        data: Vec<u8>,
    },
    /// Opaque payload with an explicit data type.
    Bytes { data_type: u32, data: Vec<u8> },
}

/// One `ilst` entry, e.g. `©nam` = "晴天".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagAtom {
    pub fourcc: [u8; 4],
    pub value: TagValue,
}

impl TagAtom {
    pub fn text(fourcc: &[u8; 4], value: impl Into<String>) -> Self {
        Self {
            fourcc: *fourcc,
            value: TagValue::Text(value.into()),
        }
    }

    pub fn u32(fourcc: &[u8; 4], value: u32) -> Self {
        Self {
            fourcc: *fourcc,
            value: TagValue::U32(value),
        }
    }

    pub fn flag(fourcc: &[u8; 4], value: bool) -> Self {
        Self {
            fourcc: *fourcc,
            value: TagValue::Bool(value),
        }
    }

    pub fn pair(fourcc: &[u8; 4], number: u16, total: u16) -> Self {
        Self {
            fourcc: *fourcc,
            value: TagValue::Pair(number, total),
        }
    }

    pub fn picture(format: PictureFormat, data: Vec<u8>) -> Self {
        Self {
            fourcc: *b"covr",
            value: TagValue::Picture { format, data },
        }
    }
}

/// A tag entry read back from a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTag {
    pub fourcc: String,
    pub data_type: u32,
    pub data: Vec<u8>,
}

impl RawTag {
    pub fn as_text(&self) -> Option<&str> {
        std::str::from_utf8(&self.data).ok()
    }

    pub fn as_u32(&self) -> Option<u32> {
        match self.data.len() {
            1 => Some(self.data[0] as u32),
            4 => Some(u32::from_be_bytes([
                self.data[0],
                self.data[1],
                self.data[2],
                self.data[3],
            ])),
            _ => None,
        }
    }
}

// ── box helpers ──────────────────────────────────────────────────────────

fn be_u32(data: &[u8], offset: usize) -> Option<u32> {
    data.get(offset..offset + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn be_u64(data: &[u8], offset: usize) -> Option<u64> {
    data.get(offset..offset + 8)
        .map(|b| u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

fn box_size(content_len: usize) -> io::Result<u32> {
    let size = content_len
        .checked_add(8)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "tags: box size overflow"))?;
    if size > u32::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "tags: box exceeds 32-bit size",
        ));
    }
    Ok(size as u32)
}

fn wrap_box(typ: &[u8; 4], content: &[u8]) -> io::Result<Vec<u8>> {
    let size = box_size(content.len())?;
    let mut out = Vec::with_capacity(content.len() + 8);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(typ);
    out.extend_from_slice(content);
    Ok(out)
}

/// Iterate the children of `data[..end]` starting at `offset`.
/// Returns `(type, box_offset, box_size, header_size)`.
fn next_box(data: &[u8], offset: usize, end: usize) -> Option<([u8; 4], usize, usize, usize)> {
    if offset + 8 > end {
        return None;
    }
    let raw_size = be_u32(data, offset)?;
    let typ = [
        *data.get(offset + 4)?,
        *data.get(offset + 5)?,
        *data.get(offset + 6)?,
        *data.get(offset + 7)?,
    ];
    let mut header_size = 8usize;
    let size = if raw_size == 1 {
        if offset + 16 > end {
            return None;
        }
        header_size = 16;
        usize::try_from(be_u64(data, offset + 8)?).ok()?
    } else if raw_size == 0 {
        end - offset
    } else {
        raw_size as usize
    };
    if size < header_size || offset + size > end {
        return None;
    }
    Some((typ, offset, size, header_size))
}

fn children(data: &[u8], start: usize) -> Vec<([u8; 4], usize, usize, usize)> {
    let mut out = Vec::new();
    let mut offset = start;
    while let Some(entry) = next_box(data, offset, data.len()) {
        offset = entry.1 + entry.2;
        out.push(entry);
    }
    out
}

fn box_header_size(data: &[u8]) -> usize {
    if be_u32(data, 0) == Some(1) {
        16
    } else {
        8
    }
}

// ── writing ──────────────────────────────────────────────────────────────

/// Serialise `atoms` into a complete `ilst` box.
pub fn build_ilst(atoms: &[TagAtom]) -> io::Result<Vec<u8>> {
    let mut items = Vec::new();
    for atom in atoms {
        let (data_type, payload): (u32, Vec<u8>) = match &atom.value {
            TagValue::Text(text) => (DATA_TYPE_UTF8, text.as_bytes().to_vec()),
            TagValue::U32(value) => (DATA_TYPE_INT, value.to_be_bytes().to_vec()),
            TagValue::Bool(value) => (DATA_TYPE_INT, vec![u8::from(*value)]),
            TagValue::Pair(number, total) => {
                let mut bytes = Vec::with_capacity(6);
                bytes.extend_from_slice(&[0, 0]);
                bytes.extend_from_slice(&number.to_be_bytes());
                bytes.extend_from_slice(&total.to_be_bytes());
                (DATA_TYPE_IMPLICIT, bytes)
            }
            TagValue::Picture { format, data } => (format.data_type(), data.clone()),
            TagValue::Bytes { data_type, data } => (*data_type, data.clone()),
        };
        let mut data_atom_content = Vec::with_capacity(payload.len() + 8);
        data_atom_content.extend_from_slice(&data_type.to_be_bytes());
        data_atom_content.extend_from_slice(&0u32.to_be_bytes()); // locale
        data_atom_content.extend_from_slice(&payload);
        let data_atom = wrap_box(b"data", &data_atom_content)?;
        items.extend_from_slice(&wrap_box(&atom.fourcc, &data_atom)?);
    }
    wrap_box(b"ilst", &items)
}

fn default_hdlr() -> io::Result<Vec<u8>> {
    // Full box: version/flags, handler "mdir", reserved "appl", 2x0, name "\0".
    let mut content = Vec::new();
    content.extend_from_slice(&[0, 0, 0, 0]);
    content.extend_from_slice(b"mdir");
    content.extend_from_slice(&0x6170_706c_u32.to_be_bytes());
    content.extend_from_slice(&[0, 0, 0, 0]);
    content.extend_from_slice(&[0, 0, 0, 0]);
    content.push(0);
    wrap_box(b"hdlr", &content)
}

fn rebuild_meta_with_ilst(meta: Option<&[u8]>, ilst: &[u8]) -> io::Result<Vec<u8>> {
    match meta {
        Some(meta) => {
            let header = box_header_size(meta);
            let content = meta
                .get(header..)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "tags: bad meta box"))?;
            if content.len() < 4 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "tags: meta box too short",
                ));
            }
            let body = &content[4..];
            let has_ilst = children(body, 0).iter().any(|(t, _, _, _)| t == b"ilst");
            let mut new_body = Vec::with_capacity(body.len() + ilst.len());
            if has_ilst {
                let mut replaced = false;
                for (typ, off, size, _) in children(body, 0) {
                    if &typ == b"ilst" {
                        if !replaced {
                            new_body.extend_from_slice(ilst);
                            replaced = true;
                        }
                    } else {
                        new_body.extend_from_slice(&body[off..off + size]);
                    }
                }
            } else {
                new_body.extend_from_slice(body);
                new_body.extend_from_slice(ilst);
            }
            let mut full = vec![0u8; 4];
            full.extend_from_slice(&new_body);
            wrap_box(b"meta", &full)
        }
        None => {
            let mut content = vec![0u8; 4];
            content.extend_from_slice(&default_hdlr()?);
            content.extend_from_slice(ilst);
            wrap_box(b"meta", &content)
        }
    }
}

fn rebuild_udta_with_ilst(udta: Option<&[u8]>, ilst: &[u8]) -> io::Result<Vec<u8>> {
    match udta {
        Some(udta) => {
            let header = box_header_size(udta);
            let meta = children(udta, header)
                .into_iter()
                .find(|(t, _, _, _)| t == b"meta")
                .map(|(_, off, size, _)| &udta[off..off + size]);
            let new_meta = rebuild_meta_with_ilst(meta, ilst)?;
            let mut out = Vec::with_capacity(udta.len() + new_meta.len());
            out.extend_from_slice(&udta[..header]);
            let mut replaced = false;
            for (typ, off, size, _) in children(udta, header) {
                if &typ == b"meta" && !replaced {
                    out.extend_from_slice(&new_meta);
                    replaced = true;
                } else {
                    out.extend_from_slice(&udta[off..off + size]);
                }
            }
            if !replaced {
                out.extend_from_slice(&new_meta);
            }
            if header == 16 {
                let len = out.len() as u64;
                out[8..16].copy_from_slice(&len.to_be_bytes());
            } else {
                let size = box_size(out.len() - 8)?;
                out[..4].copy_from_slice(&size.to_be_bytes());
            }
            Ok(out)
        }
        None => wrap_box(b"udta", &rebuild_meta_with_ilst(None, ilst)?),
    }
}

fn patch_stbl_offsets(stbl: &mut [u8], delta: i64) -> io::Result<()> {
    let header = box_header_size(stbl);
    for (typ, box_offset, _size, _) in children(stbl, header) {
        if &typ == b"stco" {
            let count = be_u32(stbl, box_offset + 12)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "tags: bad stco"))?
                as usize;
            for i in 0..count {
                let entry_offset = box_offset + 16 + i * 4;
                let value = be_u32(stbl, entry_offset)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "tags: bad stco"))?;
                let patched = i64::from(value) + delta;
                if patched < 0 || patched > i64::from(u32::MAX) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "tags: stco offset overflow",
                    ));
                }
                stbl[entry_offset..entry_offset + 4]
                    .copy_from_slice(&(patched as u32).to_be_bytes());
            }
        } else if &typ == b"co64" {
            let count = be_u32(stbl, box_offset + 12)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "tags: bad co64"))?
                as usize;
            for i in 0..count {
                let entry_offset = box_offset + 16 + i * 8;
                let value = be_u64(stbl, entry_offset)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "tags: bad co64"))?;
                let patched = value as i64 + delta;
                if patched < 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "tags: co64 offset underflow",
                    ));
                }
                stbl[entry_offset..entry_offset + 8]
                    .copy_from_slice(&(patched as u64).to_be_bytes());
            }
        }
    }
    Ok(())
}

fn patch_container_offsets(
    data: &mut [u8],
    start: usize,
    end: usize,
    delta: i64,
) -> io::Result<()> {
    let boxes = children(&data[..end], start);
    for (typ, box_offset, size, header_size) in boxes {
        let content_start = box_offset + header_size;
        let box_end = box_offset + size;
        match &typ {
            b"trak" | b"mdia" | b"minf" => {
                patch_container_offsets(data, content_start, box_end, delta)?;
            }
            b"stbl" => {
                let mut stbl = data[box_offset..box_end].to_vec();
                patch_stbl_offsets(&mut stbl, delta)?;
                data[box_offset..box_end].copy_from_slice(&stbl);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Replace the `ilst` box inside `moov`, growing/shrinking the box tree and
/// returning the new `moov` bytes. Chunk offsets are **not** patched here.
fn rebuild_moov_with_ilst(moov: &[u8], ilst: &[u8]) -> io::Result<Vec<u8>> {
    if moov.len() < 8 || &moov[4..8] != b"moov" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "tags: not a moov box",
        ));
    }
    let header_size = box_header_size(moov);
    let udta = children(moov, header_size)
        .into_iter()
        .find(|(t, _, _, _)| t == b"udta")
        .map(|(_, off, size, _)| &moov[off..off + size]);
    let new_udta = rebuild_udta_with_ilst(udta, ilst)?;

    let mut out = Vec::with_capacity(moov.len() + new_udta.len());
    out.extend_from_slice(&moov[..header_size]);
    let mut replaced = false;
    for (typ, box_offset, size, _) in children(moov, header_size) {
        if &typ == b"udta" && !replaced {
            out.extend_from_slice(&new_udta);
            replaced = true;
        } else {
            out.extend_from_slice(&moov[box_offset..box_offset + size]);
        }
    }
    if !replaced {
        out.extend_from_slice(&new_udta);
    }
    if header_size == 16 {
        let size = out.len() as u64;
        out[8..16].copy_from_slice(&size.to_be_bytes());
    } else {
        let size = box_size(out.len() - 8)?;
        out[..4].copy_from_slice(&size.to_be_bytes());
    }
    Ok(out)
}

/// Write `atoms` into the file's `udta/meta/ilst`, updating chunk offsets when
/// the `moov` box changes size.
pub fn apply_tags(path: impl AsRef<Path>, atoms: &[TagAtom]) -> io::Result<()> {
    let path = path.as_ref();
    let ilst = build_ilst(atoms)?;
    let data = fs::read(path)?;

    // Locate moov and mdat at the top level.
    let mut moov_offset = None;
    let mut moov_size = 0usize;
    let mut mdat_offset = None;
    let mut offset = 0usize;
    while let Some((typ, box_offset, size, _)) = next_box(&data, offset, data.len()) {
        if &typ == b"moov" {
            moov_offset = Some(box_offset);
            moov_size = size;
        } else if &typ == b"mdat" {
            mdat_offset = Some(box_offset);
        }
        offset = box_offset + size;
    }
    let moov_offset = moov_offset
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "tags: file has no moov box"))?;

    let old_moov = &data[moov_offset..moov_offset + moov_size];
    let mut new_moov = rebuild_moov_with_ilst(old_moov, &ilst)?;
    let delta = new_moov.len() as i64 - old_moov.len() as i64;
    if delta != 0 && mdat_offset.is_none_or(|mdat| moov_offset < mdat) {
        let len = new_moov.len();
        patch_container_offsets(&mut new_moov, 8, len, delta)?;
    }

    let mut out = Vec::with_capacity(data.len() - moov_size + new_moov.len());
    out.extend_from_slice(&data[..moov_offset]);
    out.extend_from_slice(&new_moov);
    out.extend_from_slice(&data[moov_offset + moov_size..]);

    // Write to a sibling temp file and rename for atomicity.
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tagtmp");
    let tmp = std::path::PathBuf::from(tmp);
    fs::write(&tmp, &out)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Read all `ilst` entries from a file (used by tests and verification).
pub fn read_tags(path: impl AsRef<Path>) -> io::Result<Vec<RawTag>> {
    let data = fs::read(path)?;
    let moov = find_top_level(&data, b"moov")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "tags: file has no moov box"))?;
    let udta = find_child(moov, b"udta")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "tags: no udta box"))?;
    let meta = find_child(&udta, b"meta")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "tags: no meta box"))?;
    // `meta` is a full box: children start after version/flags.
    let ilst = find_child_from(&meta, box_header_size(&meta) + 4, b"ilst")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "tags: no ilst box"))?;
    let header = box_header_size(&ilst);
    let mut tags = Vec::new();
    for (fourcc, box_offset, size, _) in children(&ilst, header) {
        let item = &ilst[box_offset..box_offset + size];
        let item_header = box_header_size(item);
        let Some((_, data_offset, data_size, data_header)) =
            next_box(item, item_header, item.len())
        else {
            continue;
        };
        let data_box = &item[data_offset..data_offset + data_size];
        if &data_box[4..8] != b"data" || data_box.len() < data_header + 8 {
            continue;
        }
        let data_type = be_u32(data_box, data_header).unwrap_or(0);
        let payload = data_box[data_header + 8..].to_vec();
        tags.push(RawTag {
            fourcc: fourcc.iter().map(|b| *b as char).collect(),
            data_type,
            data: payload,
        });
    }
    Ok(tags)
}

fn find_top_level<'a>(data: &'a [u8], target: &[u8; 4]) -> Option<&'a [u8]> {
    let mut offset = 0usize;
    while let Some((typ, box_offset, size, _)) = next_box(data, offset, data.len()) {
        if &typ == target {
            return Some(&data[box_offset..box_offset + size]);
        }
        offset = box_offset + size;
    }
    None
}

fn find_child(container: &[u8], target: &[u8; 4]) -> Option<Vec<u8>> {
    find_child_from(container, box_header_size(container), target)
}

fn find_child_from(container: &[u8], start: usize, target: &[u8; 4]) -> Option<Vec<u8>> {
    for (typ, box_offset, size, _) in children(container, start) {
        if &typ == target {
            return Some(container[box_offset..box_offset + size].to_vec());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_atoms() -> Vec<TagAtom> {
        vec![
            TagAtom::text(b"\xa9nam", "晴天"),
            TagAtom::text(b"\xa9ART", "周杰伦"),
            TagAtom::pair(b"trkn", 3, 11),
            TagAtom::u32(b"stik", 1),
            TagAtom::flag(b"cpil", false),
            TagAtom::picture(PictureFormat::Jpeg, vec![0xFF, 0xD8, 0xFF, 0xD9]),
        ]
    }

    fn build_test_ftyp() -> Vec<u8> {
        let mut content = Vec::new();
        content.extend_from_slice(b"M4A ");
        content.extend_from_slice(&0u32.to_be_bytes());
        content.extend_from_slice(b"M4A mp42isom");
        wrap_box(b"ftyp", &content).unwrap()
    }

    fn build_test_moov(chunk_offset: u32) -> Vec<u8> {
        let mut stco_content = vec![0u8; 4];
        stco_content.extend_from_slice(&1u32.to_be_bytes());
        stco_content.extend_from_slice(&chunk_offset.to_be_bytes());
        let stco = wrap_box(b"stco", &stco_content).unwrap();
        let stbl = wrap_box(b"stbl", &stco).unwrap();
        let minf = wrap_box(b"minf", &stbl).unwrap();
        let mdia = wrap_box(b"mdia", &minf).unwrap();
        let trak = wrap_box(b"trak", &mdia).unwrap();

        let ilst = build_ilst(&[]).unwrap();
        let mut meta_content = vec![0u8; 4];
        meta_content.extend_from_slice(&default_hdlr().unwrap());
        meta_content.extend_from_slice(&ilst);
        let meta = wrap_box(b"meta", &meta_content).unwrap();
        let udta = wrap_box(b"udta", &meta).unwrap();

        let mut content = Vec::new();
        content.extend_from_slice(&trak);
        content.extend_from_slice(&udta);
        wrap_box(b"moov", &content).unwrap()
    }

    fn write_sample(path: &Path) {
        let ftyp = build_test_ftyp();
        // First pass to learn the moov size, then rebuild with the real offset.
        let moov = build_test_moov(0);
        let mdat_offset = ftyp.len() + moov.len() + 8;
        let moov = build_test_moov(mdat_offset as u32);
        let mut file = ftyp;
        file.extend_from_slice(&moov);
        file.extend_from_slice(&24u32.to_be_bytes());
        file.extend_from_slice(b"mdat");
        file.extend_from_slice(&[0xAB; 16]);
        fs::write(path, &file).unwrap();
    }

    fn find_nested(data: &[u8], target: &[u8; 4]) -> Option<Vec<u8>> {
        fn walk(data: &[u8], target: &[u8; 4], start: usize, end: usize) -> Option<Vec<u8>> {
            let containers: &[[u8; 4]] = &[
                *b"moov", *b"trak", *b"mdia", *b"minf", *b"stbl", *b"udta", *b"meta",
            ];
            let mut offset = start;
            while let Some((typ, box_offset, size, header_size)) = next_box(data, offset, end) {
                if &typ == target {
                    return Some(data[box_offset..box_offset + size].to_vec());
                }
                if containers.contains(&typ) {
                    let mut child_start = box_offset + header_size;
                    if &typ == b"meta" {
                        child_start += 4;
                    }
                    if child_start <= box_offset + size {
                        if let Some(found) = walk(data, target, child_start, box_offset + size) {
                            return Some(found);
                        }
                    }
                }
                offset = box_offset + size;
            }
            None
        }
        walk(data, target, 0, data.len())
    }

    #[test]
    fn builds_ilst_with_expected_atoms() {
        let ilst = build_ilst(&sample_atoms()).unwrap();
        assert_eq!(&ilst[4..8], b"ilst");
        assert_eq!(
            u32::from_be_bytes(ilst[..4].try_into().unwrap()) as usize,
            ilst.len()
        );
        let needle = b"\xa9nam";
        let pos = ilst.windows(4).position(|w| w == needle).unwrap();
        assert_eq!(&ilst[pos + 8..pos + 12], b"data");
        assert_eq!(
            u32::from_be_bytes(ilst[pos + 12..pos + 16].try_into().unwrap()),
            1
        );
    }

    #[test]
    fn apply_tags_replaces_empty_ilst_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.m4a");
        write_sample(&path);

        let before = fs::read(&path).unwrap();
        apply_tags(&path, &sample_atoms()).unwrap();
        let after = fs::read(&path).unwrap();
        assert!(after.len() > before.len());

        let tags = read_tags(&path).unwrap();
        let get = |fourcc: &str| tags.iter().find(|t| t.fourcc == fourcc).cloned();
        assert_eq!(get("\u{a9}nam").unwrap().as_text(), Some("晴天"));
        assert_eq!(get("\u{a9}ART").unwrap().as_text(), Some("周杰伦"));
        let trkn = get("trkn").unwrap();
        assert_eq!(&trkn.data[2..6], &[0, 3, 0, 11]);
        assert_eq!(get("stik").unwrap().as_u32(), Some(1));
        assert_eq!(get("cpil").unwrap().as_u32(), Some(0));
        let covr = get("covr").unwrap();
        assert_eq!(covr.data_type, 13);
        assert_eq!(covr.data, vec![0xFF, 0xD8, 0xFF, 0xD9]);

        // mdat payload must still be intact and reachable via the patched offset.
        let mdat = find_top_level(&after, b"mdat").unwrap();
        assert_eq!(&mdat[8..], &[0xAB; 16]);
        let moov = find_top_level(&after, b"moov").unwrap();
        let stco = find_nested(moov, b"stco").unwrap();
        let offset = u32::from_be_bytes(stco[16..20].try_into().unwrap()) as usize;
        assert_eq!(&after[offset..offset + 16], &[0xAB; 16]);
    }

    #[test]
    fn apply_tags_twice_is_stable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.m4a");
        write_sample(&path);
        apply_tags(&path, &sample_atoms()).unwrap();
        let once = fs::read(&path).unwrap();
        apply_tags(&path, &sample_atoms()).unwrap();
        let twice = fs::read(&path).unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn adds_udta_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("no_udta.m4a");
        // moov with only a trak (no udta)
        let mut stco_content = vec![0u8; 4];
        stco_content.extend_from_slice(&1u32.to_be_bytes());
        stco_content.extend_from_slice(&0u32.to_be_bytes());
        let stco = wrap_box(b"stco", &stco_content).unwrap();
        let stbl = wrap_box(b"stbl", &stco).unwrap();
        let minf = wrap_box(b"minf", &stbl).unwrap();
        let mdia = wrap_box(b"mdia", &minf).unwrap();
        let trak = wrap_box(b"trak", &mdia).unwrap();
        let moov = wrap_box(b"moov", &trak).unwrap();
        let mut file = build_test_ftyp();
        file.extend_from_slice(&moov);
        file.extend_from_slice(&24u32.to_be_bytes());
        file.extend_from_slice(b"mdat");
        file.extend_from_slice(&[0xCD; 16]);
        fs::write(&path, &file).unwrap();

        apply_tags(&path, &[TagAtom::text(b"\xa9nam", "hello")]).unwrap();
        let tags = read_tags(&path).unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].as_text(), Some("hello"));
        let after = fs::read(&path).unwrap();
        let mdat = find_top_level(&after, b"mdat").unwrap();
        assert_eq!(&mdat[8..], &[0xCD; 16]);
    }

    #[test]
    fn rejects_file_without_moov() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.m4a");
        fs::write(&path, b"not an mp4").unwrap();
        let err = apply_tags(&path, &sample_atoms()).unwrap_err();
        assert!(err.to_string().contains("no moov"), "{err}");
    }
}
