//! Dependency detection, download and extraction for external binaries
//! (`ffmpeg`/`ffprobe`, `N_m3u8DL-RE`, `MP4Box`).
//!
//! Port of `amdl.dependency_manager`: same platform URLs, same progress
//! states, same macOS/Windows policies. Two deliberate fixes over the Python
//! version:
//! - FFmpeg archives extract both `ffmpeg` and `ffprobe` (the Python code
//!   returned after the first match and could miss `ffprobe`).
//! - Each download source carries its own archive type, so the Windows
//!   `N_m3u8DL-RE` fallback (R2 raw `.exe` then GitHub `.zip`) is handled
//!   correctly instead of copying zip bytes into the executable.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::paths;

// ── Platform ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    MacOs,
    Windows,
    Linux,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            Os::Linux
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Os::MacOs => "macos",
            Os::Windows => "windows",
            Os::Linux => "linux",
        }
    }
}

/// Target platform used to pick download URLs (injectable for tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    pub os: Os,
    pub arch: String,
}

impl Platform {
    pub fn new(os: Os, arch: &str) -> Self {
        Self {
            os,
            arch: arch.to_string(),
        }
    }

    pub fn current() -> Self {
        let arch = match std::env::consts::ARCH {
            "aarch64" | "arm64" => "arm64",
            "x86_64" | "amd64" => "x64",
            other => other,
        };
        Self::new(Os::current(), arch)
    }

    pub fn exe(&self, name: &str) -> String {
        if self.os == Os::Windows {
            format!("{name}.exe")
        } else {
            name.to_string()
        }
    }
}

// ── Dependency definitions ──────────────────────────────────────────────

/// User-hosted Cloudflare R2 mirror (faster than GitHub worldwide).
pub const R2_BASE: &str = "https://pub-e4955324bbd043d79465a5231bec51f6.r2.dev";
pub const FFMPEG_RELEASE: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest";
pub const NM3U8DLRE_RELEASE: &str =
    "https://github.com/nilaoda/N_m3u8DL-RE/releases/latest/download";
pub const MP4BOX_RELEASE: &str = "https://github.com/gpac/gpac/releases/latest/download";

/// Archive format of a download source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveType {
    Zip,
    TarGz,
    TarXz,
    /// Plain executable file (no extraction).
    Raw,
    /// Not extractable by this manager (e.g. macOS DMG).
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadSource {
    pub url: String,
    pub archive_type: ArchiveType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDef {
    pub name: &'static str,
    /// Primary executable written to `bin/`.
    pub exe_name: String,
    /// Additional executables extracted alongside the primary one.
    pub extra_members: Vec<String>,
    pub sources: Vec<DownloadSource>,
}

impl DependencyDef {
    /// File names that should be extracted from the archive.
    pub fn wanted_members(&self) -> Vec<String> {
        let mut wanted = vec![self.exe_name.clone()];
        wanted.extend(self.extra_members.iter().cloned());
        wanted
    }
}

pub fn ffmpeg_url(platform: &Platform) -> String {
    match platform.os {
        Os::MacOs => format!(
            "{FFMPEG_RELEASE}/ffmpeg-master-latest-macos-{}-gpl.zip",
            platform.arch
        ),
        Os::Windows => format!("{FFMPEG_RELEASE}/ffmpeg-master-latest-win64-gpl.zip"),
        Os::Linux => format!("{FFMPEG_RELEASE}/ffmpeg-master-latest-linux64-gpl.tar.xz"),
    }
}

pub fn nm3u8dlre_sources(platform: &Platform) -> Vec<DownloadSource> {
    let mut sources = Vec::new();
    if platform.os == Os::Windows {
        // R2 direct download is a raw .exe.
        sources.push(DownloadSource {
            url: format!("{R2_BASE}/N_m3u8DL-RE.exe"),
            archive_type: ArchiveType::Raw,
        });
    }
    let ext = if platform.os == Os::Windows {
        "zip"
    } else {
        "tar.gz"
    };
    sources.push(DownloadSource {
        url: format!(
            "{NM3U8DLRE_RELEASE}/N_m3u8DL-RE_{}-{}.{ext}",
            platform.os.as_str(),
            platform.arch
        ),
        archive_type: if platform.os == Os::Windows {
            ArchiveType::Zip
        } else {
            ArchiveType::TarGz
        },
    });
    sources
}

pub fn mp4box_url(platform: &Platform) -> String {
    match platform.os {
        Os::MacOs => format!("{MP4BOX_RELEASE}/gpac_{}-macos.dmg", platform.arch),
        Os::Windows => format!("{MP4BOX_RELEASE}/gpac_{}-win64.zip", platform.arch),
        Os::Linux => format!("{MP4BOX_RELEASE}/gpac_{}-linux.tar.gz", platform.arch),
    }
}

/// Auto-download definitions for `platform` (best effort per platform, like
/// the Python `_get_defs`: nothing is auto-downloaded on macOS, where
/// Homebrew hints are reported instead).
pub fn defs_for(platform: &Platform) -> Vec<DependencyDef> {
    if platform.os == Os::MacOs {
        return Vec::new();
    }
    vec![
        DependencyDef {
            name: "ffmpeg",
            exe_name: platform.exe("ffmpeg"),
            extra_members: vec![platform.exe("ffprobe")],
            sources: vec![DownloadSource {
                url: ffmpeg_url(platform),
                archive_type: if platform.os == Os::Linux {
                    ArchiveType::TarXz
                } else {
                    ArchiveType::Zip
                },
            }],
        },
        DependencyDef {
            name: "N_m3u8DL-RE",
            exe_name: platform.exe("N_m3u8DL-RE"),
            extra_members: Vec::new(),
            sources: nm3u8dlre_sources(platform),
        },
    ]
}

// ── Progress tracking ───────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DepProgress {
    pub status: String,
    pub progress: f64,
    pub error: String,
}

fn progress_map() -> &'static Mutex<BTreeMap<String, DepProgress>> {
    static PROGRESS: OnceLock<Mutex<BTreeMap<String, DepProgress>>> = OnceLock::new();
    PROGRESS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub fn update_progress(name: &str, status: &str, progress: f64, error: &str) {
    if let Ok(mut map) = progress_map().lock() {
        map.insert(
            name.to_string(),
            DepProgress {
                status: status.to_string(),
                progress,
                error: error.to_string(),
            },
        );
    }
}

/// Snapshot of the dependency download progress (same shape as Python's
/// `get_progress()`).
pub fn get_progress() -> BTreeMap<String, DepProgress> {
    progress_map()
        .lock()
        .map(|map| map.clone())
        .unwrap_or_default()
}

pub fn all_done() -> bool {
    match progress_map().lock() {
        Ok(map) => map
            .values()
            .all(|p| matches!(p.status.as_str(), "ok" | "skipped" | "error")),
        Err(_) => true,
    }
}

// ── SHA-256 manifest ────────────────────────────────────────────────────

/// Optional SHA-256 verification via `AMDL_DEP_SHA256_FILE`, a JSON object
/// mapping a dependency name or an exact download URL to a hex digest.
pub fn expected_sha256(dep_name: &str, url: &str) -> Option<String> {
    let manifest_path = std::env::var("AMDL_DEP_SHA256_FILE").ok()?;
    let manifest_path = manifest_path.trim();
    if manifest_path.is_empty() {
        return None;
    }
    let text = std::fs::read_to_string(manifest_path).ok()?;
    let data: serde_json::Value = serde_json::from_str(&text).ok()?;
    let value = data.get(url).or_else(|| data.get(dep_name))?;
    let digest = value.as_str()?.trim().to_lowercase();
    (digest.len() == 64).then_some(digest)
}

// ── Binary discovery ────────────────────────────────────────────────────

/// Look for a binary in `bin/`, an optional bundle directory
/// (`AMDL_BUNDLE_DIR`), or next to the current executable.
pub fn find_bundled(name: &str) -> Option<PathBuf> {
    let exe_name = Platform::current().exe(name);
    let bin_dir = paths::bin_dir();
    let candidate = bin_dir.join(&exe_name);
    if candidate.is_file() {
        return Some(candidate);
    }

    if let Ok(bundle) = std::env::var("AMDL_BUNDLE_DIR") {
        let trimmed = bundle.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed).join("bin").join(&exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let Ok(current) = std::env::current_exe() {
        if let Some(dir) = current.parent() {
            for candidate in [dir.join("bin").join(&exe_name), dir.join(&exe_name)] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Check `settings.json` for a user-configured custom executable path.
pub fn custom_binary_path(name: &str) -> Option<String> {
    let key = match name {
        "ffmpeg" => "ffmpeg_path",
        "MP4Box" => "mp4box_path",
        "N_m3u8DL-RE" => "nm3u8dlre_path",
        _ => return None,
    };
    let mut candidates = vec![paths::data_dir().join("settings.json")];
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("settings.json"));
    }
    for file in candidates {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(data) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if let Some(value) = data.get(key).and_then(|v| v.as_str()) {
            let value = value.trim();
            if !value.is_empty() && value != name {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// Is `name` available via a custom path, `PATH`, `bin/` or a bundle?
pub fn is_binary_available(name: &str, custom_path: Option<&str>) -> bool {
    let target = custom_path
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| custom_binary_path(name));
    if let Some(target) = target {
        if Path::new(&target).is_file() || paths::which(&target).is_some() {
            return true;
        }
    }
    let exe_name = Platform::current().exe(name);
    if paths::which(&exe_name).is_some() {
        return true;
    }
    find_bundled(name).is_some()
}

/// Executables the dependency check is allowed to launch for `--version`.
const ALLOWED_EXECUTABLE_NAMES: &[&str] = &[
    "ffmpeg",
    "ffmpeg.exe",
    "ffprobe",
    "ffprobe.exe",
    "mp4box",
    "mp4box.exe",
    "n_m3u8dl-re",
    "n_m3u8dl-re.exe",
];

pub fn is_allowed_executable(name: &str) -> bool {
    ALLOWED_EXECUTABLE_NAMES
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(name))
}

/// Whether the resolved executable is a permissible ffprobe binary.
pub fn is_allowed_ffprobe(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case("ffprobe") || n.eq_ignore_ascii_case("ffprobe.exe"))
        .unwrap_or(false)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DependencyCheckItem {
    pub name: String,
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
}

/// Find an executable and probe its version (mirrors `server._find_executable`).
///
/// Only well-known binary names may be launched: accepting an arbitrary
/// user-supplied path here would allow executing any program on the host via
/// `GET /api/dependencies`.
pub async fn find_executable(name: &str, custom_path: Option<&str>) -> DependencyCheckItem {
    let mut found_path: Option<PathBuf> = None;

    if let Some(custom) = custom_path.map(str::trim).filter(|s| !s.is_empty()) {
        let path = Path::new(custom);
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if is_allowed_executable(&file_name) {
            if path.is_file() {
                found_path = std::fs::canonicalize(path).ok().or_else(|| Some(path.to_path_buf()));
            } else if let Some(resolved) = paths::which(custom) {
                let resolved_name = resolved
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if is_allowed_executable(&resolved_name) {
                    found_path = Some(resolved);
                }
            }
        }
    }

    if found_path.is_none() {
        found_path = paths::which(name);
    }

    if found_path.is_none() {
        let exe_name = Platform::current().exe(name);
        let candidate = paths::bin_dir().join(exe_name);
        if candidate.is_file() {
            found_path = Some(candidate);
        }
    }

    let Some(found_path) = found_path else {
        return DependencyCheckItem {
            name: name.to_string(),
            found: false,
            path: None,
            version: None,
        };
    };
    let resolved = std::fs::canonicalize(&found_path).unwrap_or(found_path);
    let resolved_name = resolved
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if !is_allowed_executable(&resolved_name) {
        return DependencyCheckItem {
            name: name.to_string(),
            found: false,
            path: None,
            version: None,
        };
    }

    let version = probe_version(&resolved, name).await;
    DependencyCheckItem {
        name: name.to_string(),
        found: true,
        path: Some(resolved.to_string_lossy().to_string()),
        version,
    }
}

async fn probe_version(path: &Path, name: &str) -> Option<String> {
    let flag = if name == "ffmpeg" || name == "MP4Box" {
        "-version"
    } else {
        "--version"
    };
    let mut command = tokio::process::Command::new(path);
    command
        .arg(flag)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        command.creation_flags(0x0800_0000);
    }
    let output = tokio::time::timeout(Duration::from_secs(5), command.output())
        .await
        .ok()?
        .ok()?;
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr).to_string()
    } else {
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.to_string())
}

// ── Extraction helpers ──────────────────────────────────────────────────

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(perms.mode() | 0o111);
        let _ = std::fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) {}

/// Validate an archive member path and return its file name.
///
/// Rejects absolute paths, drive-letter paths and any `..` component so a
/// hostile archive cannot escape the destination directory.
fn safe_member_name(member: &str) -> Option<String> {
    let normalized = member.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return None;
    }
    let mut name: Option<&str> = None;
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        name = Some(part);
    }
    name.map(|n| n.to_string())
}

fn matches_wanted(name: &str, wanted: &[String]) -> bool {
    wanted.iter().any(|w| w == name)
}

fn write_member(dest_dir: &Path, file_name: &str, data: &[u8]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let dest = dest_dir.join(file_name);
    std::fs::write(&dest, data).map_err(|e| format!("write {}: {e}", dest.display()))?;
    make_executable(&dest);
    Ok(dest)
}

/// Extract wanted members from a zip archive.
pub fn extract_zip_members<R: Read + Seek>(
    reader: R,
    wanted: &[String],
    dest_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| format!("open zip: {e}"))?;
    let mut extracted = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| format!("read zip member {i}: {e}"))?;
        if file.is_dir() {
            continue;
        }
        let raw_name = file.name().to_string();
        let Some(file_name) = safe_member_name(&raw_name) else {
            continue;
        };
        if !matches_wanted(&file_name, wanted) {
            continue;
        }
        let mut data = Vec::new();
        file.read_to_end(&mut data)
            .map_err(|e| format!("read zip member {raw_name}: {e}"))?;
        extracted.push(write_member(dest_dir, &file_name, &data)?);
    }
    Ok(extracted)
}

/// Extract wanted members from an uncompressed tar stream.
pub fn extract_tar_members<R: Read>(
    reader: R,
    wanted: &[String],
    dest_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let mut archive = tar::Archive::new(reader);
    let entries = archive.entries().map_err(|e| format!("open tar: {e}"))?;
    let mut extracted = Vec::new();
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("read tar entry: {e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let raw_path = entry
            .path()
            .map_err(|e| format!("tar member path: {e}"))?
            .to_string_lossy()
            .to_string();
        let Some(file_name) = safe_member_name(&raw_path) else {
            continue;
        };
        if !matches_wanted(&file_name, wanted) {
            continue;
        }
        let mut data = Vec::new();
        entry
            .read_to_end(&mut data)
            .map_err(|e| format!("read tar member {raw_path}: {e}"))?;
        extracted.push(write_member(dest_dir, &file_name, &data)?);
    }
    Ok(extracted)
}

/// Extract wanted members from a gzip-compressed tar archive.
pub fn extract_tar_gz_members<R: Read>(
    reader: R,
    wanted: &[String],
    dest_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let decoder = flate2::read::GzDecoder::new(reader);
    extract_tar_members(decoder, wanted, dest_dir)
}

/// Extract wanted members from an xz-compressed tar archive.
pub fn extract_tar_xz_members<R: Read>(
    reader: R,
    wanted: &[String],
    dest_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    // `lzma-rs` decompresses into a writer; spool the tar stream into memory.
    let mut decoder = std::io::BufReader::new(reader);
    let mut tar_bytes = Vec::new();
    lzma_rs::xz_decompress(&mut decoder, &mut tar_bytes)
        .map_err(|e| format!("decompress xz: {e}"))?;
    extract_tar_members(Cursor::new(tar_bytes), wanted, dest_dir)
}

/// Extract the wanted members of `archive_path` into `dest_dir` according to
/// its archive type.
pub fn extract_archive(
    archive_path: &Path,
    archive_type: ArchiveType,
    wanted: &[String],
    dest_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    match archive_type {
        ArchiveType::Zip => {
            let file = std::fs::File::open(archive_path).map_err(|e| e.to_string())?;
            extract_zip_members(std::io::BufReader::new(file), wanted, dest_dir)
        }
        ArchiveType::TarGz => {
            let file = std::fs::File::open(archive_path).map_err(|e| e.to_string())?;
            extract_tar_gz_members(std::io::BufReader::new(file), wanted, dest_dir)
        }
        ArchiveType::TarXz => {
            let file = std::fs::File::open(archive_path).map_err(|e| e.to_string())?;
            extract_tar_xz_members(std::io::BufReader::new(file), wanted, dest_dir)
        }
        ArchiveType::Raw => {
            let file_name = wanted
                .first()
                .ok_or_else(|| "raw archive has no target name".to_string())?;
            let data = std::fs::read(archive_path).map_err(|e| e.to_string())?;
            Ok(vec![write_member(dest_dir, file_name, &data)?])
        }
        ArchiveType::Unsupported => {
            Err(format!("archive type not supported: {}", archive_path.display()))
        }
    }
}

// ── Download + extract ──────────────────────────────────────────────────

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("amdl/2.0")
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())
}

async fn download_source(
    dep: &DependencyDef,
    source: &DownloadSource,
    client: &reqwest::Client,
    bin_dir: &Path,
) -> Result<PathBuf, String> {
    let dest = bin_dir.join(&dep.exe_name);
    let tmp_path = bin_dir.join(format!(".{}.{}.tmp", dep.exe_name, uuid::Uuid::new_v4()));

    update_progress(dep.name, "downloading", 0.0, "");

    let result = async {
        let expected_hash = expected_sha256(dep.name, &source.url);
        let mut hasher = expected_hash.as_ref().map(|_| Sha256::new());

        let mut response = client
            .get(&source.url)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let total = response.content_length().unwrap_or(0);
        let mut downloaded: u64 = 0;

        {
            let mut file = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| format!("download stream failed: {e}"))?
            {
                file.write_all(&chunk).map_err(|e| e.to_string())?;
                if let Some(hasher) = hasher.as_mut() {
                    hasher.update(&chunk);
                }
                downloaded += chunk.len() as u64;
                if total > 0 {
                    let pct = (downloaded as f64 / total as f64 * 100.0).min(99.0);
                    update_progress(dep.name, "downloading", pct, "");
                }
            }
            file.flush().map_err(|e| e.to_string())?;
        }

        if let (Some(hasher), Some(expected)) = (hasher, expected_hash.as_ref()) {
            let actual = hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            if &actual != expected {
                return Err(format!("SHA-256 mismatch for {} from {}", dep.name, source.url));
            }
        }

        update_progress(dep.name, "extracting", 90.0, "");
        let wanted = dep.wanted_members();
        let extracted = extract_archive(&tmp_path, source.archive_type, &wanted, bin_dir)?;
        if dest.is_file() {
            Ok(dest.clone())
        } else if let Some(other) = extracted.into_iter().next() {
            Ok(other)
        } else {
            Err(format!(
                "archive from {} did not contain {}",
                source.url, dep.exe_name
            ))
        }
    }
    .await;

    let _ = std::fs::remove_file(&tmp_path);

    match result {
        Ok(dest) => {
            update_progress(dep.name, "ok", 100.0, "");
            Ok(dest)
        }
        Err(err) => {
            update_progress(dep.name, "downloading", 0.0, &format!("Retrying… ({err})"));
            Err(err)
        }
    }
}

/// Download and extract a dependency, trying each source in order.
pub async fn download_and_extract(
    dep: &DependencyDef,
    client: &reqwest::Client,
) -> Result<PathBuf, String> {
    let bin_dir = paths::bin_dir();
    std::fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
    let dest = bin_dir.join(&dep.exe_name);
    if dest.is_file() {
        update_progress(dep.name, "ok", 100.0, "");
        return Ok(dest);
    }

    let mut last_error = String::new();
    for source in &dep.sources {
        match download_source(dep, source, client, &bin_dir).await {
            Ok(dest) => return Ok(dest),
            Err(err) => {
                tracing::warn!(dependency = dep.name, url = %source.url, error = %err, "download failed");
                last_error = err;
            }
        }
    }
    update_progress(dep.name, "error", 0.0, "All download sources failed");
    Err(if last_error.is_empty() {
        "All download sources failed".to_string()
    } else {
        format!("All download sources failed: {last_error}")
    })
}

// ── winget (Windows only) ───────────────────────────────────────────────

fn winget_package(name: &str) -> Option<&'static str> {
    match name {
        "ffmpeg" => Some("Gyan.FFmpeg"),
        "MP4Box" => Some("GPAC.GPAC"),
        _ => None,
    }
}

async fn run_winget(args: &[&str], timeout: Duration) -> Result<std::process::Output, String> {
    let mut command = tokio::process::Command::new("winget");
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        command.creation_flags(0x0800_0000);
    }
    tokio::time::timeout(timeout, command.output())
        .await
        .map_err(|_| "winget timed out".to_string())?
        .map_err(|e| e.to_string())
}

pub async fn winget_available() -> bool {
    if Os::current() != Os::Windows {
        return false;
    }
    run_winget(&["--version"], Duration::from_secs(10))
        .await
        .map(|out| out.status.success())
        .unwrap_or(false)
}

pub async fn try_winget_install(name: &str) -> bool {
    let Some(pkg_id) = winget_package(name) else {
        return false;
    };
    update_progress(name, "winget", 0.0, "");

    let list = run_winget(
        &["list", "--exact", "--id", pkg_id, "--accept-source-agreements"],
        Duration::from_secs(30),
    )
    .await;
    if let Ok(out) = &list {
        let stdout = String::from_utf8_lossy(&out.stdout).to_lowercase();
        if stdout.contains(&pkg_id.to_lowercase()) {
            update_progress(name, "ok", 100.0, "");
            return true;
        }
    }

    let install = run_winget(
        &[
            "install",
            "--exact",
            "--id",
            pkg_id,
            "--scope",
            "user",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--disable-interactivity",
        ],
        Duration::from_secs(120),
    )
    .await;

    match install {
        Ok(out) if out.status.success() => {
            update_progress(name, "ok", 100.0, "");
            true
        }
        Ok(out) => {
            let code = out.status.code().unwrap_or(-1);
            update_progress(name, "error", 0.0, &format!("winget failed (exit {code})"));
            false
        }
        Err(err) => {
            update_progress(name, "error", 0.0, &err);
            false
        }
    }
}

// ── Orchestration ───────────────────────────────────────────────────────

pub const ALL_DEPENDENCIES: &[&str] = &["ffmpeg", "MP4Box", "N_m3u8DL-RE"];

fn brew_hint(name: &str) -> &'static str {
    match name {
        "ffmpeg" => "Use 'brew install ffmpeg' or configure path in Settings",
        "MP4Box" => "Use 'brew install gpac' or configure path in Settings",
        "N_m3u8DL-RE" => {
            "Use 'brew install nilaoda/n-m3u8dl-re/n-m3u8dl-re' or configure path in Settings"
        }
        _ => "Install manually or configure path in Settings",
    }
}

/// Check every dependency and auto-download the missing ones where the
/// platform supports it. Returns the final progress map.
pub async fn ensure_dependencies(platform: &Platform) -> BTreeMap<String, DepProgress> {
    let _ = std::fs::create_dir_all(paths::bin_dir());
    let defs = defs_for(platform);
    let use_winget = if platform.os == Os::Windows {
        winget_available().await
    } else {
        false
    };
    let client = http_client().ok();

    for dep_name in ALL_DEPENDENCIES {
        let exe_name = platform.exe(dep_name);
        let dest = paths::bin_dir().join(&exe_name);

        if is_binary_available(dep_name, None) {
            update_progress(dep_name, "ok", 100.0, "");
            continue;
        }

        // A bundled copy (Tauri resources / sidecar dir) can be copied into bin/.
        if let Ok(bundle) = std::env::var("AMDL_BUNDLE_DIR") {
            let trimmed = bundle.trim();
            if !trimmed.is_empty() {
                let src = PathBuf::from(trimmed).join("bin").join(&exe_name);
                if src.is_file() && std::fs::copy(&src, &dest).is_ok() {
                    make_executable(&dest);
                    update_progress(dep_name, "ok", 100.0, "");
                    continue;
                }
            }
        }

        if platform.os == Os::MacOs {
            update_progress(dep_name, "skipped", 0.0, brew_hint(dep_name));
            continue;
        }

        if use_winget && winget_package(dep_name).is_some() && try_winget_install(dep_name).await
        {
            continue;
        }

        match defs.iter().find(|d| d.name == *dep_name) {
            Some(def) => {
                let Some(client) = client.as_ref() else {
                    update_progress(dep_name, "error", 0.0, "HTTP client unavailable");
                    continue;
                };
                if let Err(err) = download_and_extract(def, client).await {
                    tracing::warn!(dependency = dep_name, error = %err, "auto-download failed");
                }
            }
            None => update_progress(
                dep_name,
                "skipped",
                0.0,
                "No auto-download available for this platform",
            ),
        }
    }

    get_progress()
}

static ENSURE_STARTED: AtomicBool = AtomicBool::new(false);

/// Kick off dependency detection/download in the background (no-op when
/// already started or when called outside a Tokio runtime).
pub fn ensure_dependencies_async() {
    if ENSURE_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    if tokio::runtime::Handle::try_current().is_err() {
        ENSURE_STARTED.store(false, Ordering::SeqCst);
        return;
    }
    tokio::spawn(async {
        let platform = Platform::current();
        ensure_dependencies(&platform).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EnvGuard {
        key: &'static str,
        old: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let old = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, old }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.old.take() {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amdl-deps-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn builds_platform_urls() {
        let mac = Platform::new(Os::MacOs, "arm64");
        assert_eq!(
            ffmpeg_url(&mac),
            "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-macos-arm64-gpl.zip"
        );
        let win = Platform::new(Os::Windows, "x64");
        assert!(ffmpeg_url(&win).ends_with("ffmpeg-master-latest-win64-gpl.zip"));
        let linux = Platform::new(Os::Linux, "x64");
        assert!(ffmpeg_url(&linux).ends_with("ffmpeg-master-latest-linux64-gpl.tar.xz"));

        let win_sources = nm3u8dlre_sources(&win);
        assert_eq!(win_sources.len(), 2);
        assert_eq!(win_sources[0].url, format!("{R2_BASE}/N_m3u8DL-RE.exe"));
        assert_eq!(win_sources[0].archive_type, ArchiveType::Raw);
        assert!(win_sources[1].url.ends_with("N_m3u8DL-RE_windows-x64.zip"));
        assert_eq!(win_sources[1].archive_type, ArchiveType::Zip);

        let linux_sources = nm3u8dlre_sources(&linux);
        assert_eq!(linux_sources.len(), 1);
        assert!(linux_sources[0].url.ends_with("N_m3u8DL-RE_linux-x64.tar.gz"));
        assert_eq!(linux_sources[0].archive_type, ArchiveType::TarGz);

        assert!(mp4box_url(&mac).ends_with("gpac_arm64-macos.dmg"));
        assert!(mp4box_url(&win).ends_with("gpac_x64-win64.zip"));
        assert!(mp4box_url(&linux).ends_with("gpac_x64-linux.tar.gz"));
    }

    #[test]
    fn defs_follow_platform_policy() {
        assert!(defs_for(&Platform::new(Os::MacOs, "arm64")).is_empty());

        let win_defs = defs_for(&Platform::new(Os::Windows, "x64"));
        assert_eq!(win_defs.len(), 2);
        let ffmpeg = win_defs.iter().find(|d| d.name == "ffmpeg").unwrap();
        assert_eq!(ffmpeg.exe_name, "ffmpeg.exe");
        assert_eq!(ffmpeg.extra_members, vec!["ffprobe.exe".to_string()]);
        assert_eq!(ffmpeg.sources[0].archive_type, ArchiveType::Zip);

        let linux_defs = defs_for(&Platform::new(Os::Linux, "x64"));
        let ffmpeg = linux_defs.iter().find(|d| d.name == "ffmpeg").unwrap();
        assert_eq!(ffmpeg.sources[0].archive_type, ArchiveType::TarXz);
        let nm = linux_defs.iter().find(|d| d.name == "N_m3u8DL-RE").unwrap();
        assert_eq!(nm.sources[0].archive_type, ArchiveType::TarGz);
    }

    #[test]
    fn rejects_unsafe_member_paths() {
        assert_eq!(safe_member_name("bin/ffmpeg").as_deref(), Some("ffmpeg"));
        assert_eq!(safe_member_name("pkg\\ffprobe.exe").as_deref(), Some("ffprobe.exe"));
        assert_eq!(safe_member_name("../evil"), None);
        assert_eq!(safe_member_name("pkg/../../evil"), None);
        assert_eq!(safe_member_name("/etc/passwd"), None);
        assert_eq!(safe_member_name("C:\\Windows\\evil.exe"), None);
        assert_eq!(safe_member_name("./"), None);
    }

    #[test]
    fn extracts_only_wanted_zip_members() {
        let mut buffer = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("bin/ffmpeg", options).unwrap();
            writer.write_all(b"ffmpeg-bytes").unwrap();
            writer.start_file("bin/ffprobe", options).unwrap();
            writer.write_all(b"ffprobe-bytes").unwrap();
            writer.start_file("bin/ffplay", options).unwrap();
            writer.write_all(b"ffplay-bytes").unwrap();
            writer.start_file("../escape", options).unwrap();
            writer.write_all(b"evil").unwrap();
            writer.finish().unwrap();
        }
        buffer.set_position(0);

        let dest = temp_dir("zip");
        let wanted = vec!["ffmpeg".to_string(), "ffprobe".to_string()];
        let extracted = extract_zip_members(buffer, &wanted, &dest).unwrap();
        assert_eq!(extracted.len(), 2);
        assert_eq!(std::fs::read(dest.join("ffmpeg")).unwrap(), b"ffmpeg-bytes");
        assert_eq!(std::fs::read(dest.join("ffprobe")).unwrap(), b"ffprobe-bytes");
        assert!(!dest.join("ffplay").exists());
        assert!(!dest.parent().unwrap().join("escape").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dest.join("ffmpeg")).unwrap().permissions().mode();
            assert_ne!(mode & 0o111, 0, "extracted binary must be executable");
        }
        std::fs::remove_dir_all(&dest).ok();
    }

    fn build_tar(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, data) in members {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, path, *data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    #[test]
    fn extracts_wanted_members_from_tar_gz() {
        let tar_bytes = build_tar(&[
            ("N_m3u8DL-RE_linux-x64/N_m3u8DL-RE", b"nm-binary"),
            ("N_m3u8DL-RE_linux-x64/README.md", b"readme"),
        ]);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&tar_bytes).unwrap();
        let gz = encoder.finish().unwrap();

        let dest = temp_dir("targz");
        let wanted = vec!["N_m3u8DL-RE".to_string()];
        let extracted = extract_tar_gz_members(Cursor::new(gz), &wanted, &dest).unwrap();
        assert_eq!(extracted.len(), 1);
        assert_eq!(std::fs::read(dest.join("N_m3u8DL-RE")).unwrap(), b"nm-binary");
        assert!(!dest.join("README.md").exists());
        std::fs::remove_dir_all(&dest).ok();
    }

    #[test]
    fn extracts_wanted_members_from_tar_xz() {
        let tar_bytes = build_tar(&[
            ("ffmpeg-linux/bin/ffmpeg", b"ffmpeg-bin"),
            ("ffmpeg-linux/bin/ffprobe", b"ffprobe-bin"),
        ]);
        let mut compressed = Vec::new();
        lzma_rs::xz_compress(&mut Cursor::new(&tar_bytes), &mut compressed).unwrap();

        let dest = temp_dir("tarxz");
        let wanted = vec!["ffmpeg".to_string(), "ffprobe".to_string()];
        let extracted =
            extract_tar_xz_members(Cursor::new(compressed), &wanted, &dest).unwrap();
        assert_eq!(extracted.len(), 2);
        assert_eq!(std::fs::read(dest.join("ffmpeg")).unwrap(), b"ffmpeg-bin");
        assert_eq!(std::fs::read(dest.join("ffprobe")).unwrap(), b"ffprobe-bin");
        std::fs::remove_dir_all(&dest).ok();
    }

    #[test]
    fn raw_archive_writes_single_binary() {
        let src_dir = temp_dir("raw-src");
        let archive = src_dir.join("N_m3u8DL-RE.exe");
        std::fs::write(&archive, b"MZ-fake").unwrap();
        let dest = temp_dir("raw-dest");
        let extracted = extract_archive(
            &archive,
            ArchiveType::Raw,
            &["N_m3u8DL-RE.exe".to_string()],
            &dest,
        )
        .unwrap();
        assert_eq!(extracted, vec![dest.join("N_m3u8DL-RE.exe")]);
        assert_eq!(
            std::fs::read(dest.join("N_m3u8DL-RE.exe")).unwrap(),
            b"MZ-fake"
        );
        std::fs::remove_dir_all(&src_dir).ok();
        std::fs::remove_dir_all(&dest).ok();
    }

    #[test]
    fn reads_sha256_manifest_by_url_or_name() {
        let dir = temp_dir("manifest");
        let manifest = dir.join("sha.json");
        let digest = "A".repeat(64);
        let bad = "not-a-digest";
        std::fs::write(
            &manifest,
            format!(
                r#"{{"ffmpeg": "{digest}", "https://example.com/N.zip": "{bad}"}}"#
            ),
        )
        .unwrap();
        let _guard = EnvGuard::set("AMDL_DEP_SHA256_FILE", manifest.to_str().unwrap());

        assert_eq!(
            expected_sha256("ffmpeg", "https://example.com/ffmpeg.zip"),
            Some("a".repeat(64))
        );
        assert_eq!(expected_sha256("N_m3u8DL-RE", "https://example.com/N.zip"), None);
        assert_eq!(expected_sha256("MP4Box", "https://example.com/gpac.zip"), None);

        drop(_guard);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn progress_store_tracks_states() {
        let key = format!("test-dep-{}", uuid::Uuid::new_v4());
        update_progress(&key, "downloading", 42.0, "");
        let snapshot = get_progress();
        let entry = snapshot.get(&key).unwrap();
        assert_eq!(entry.status, "downloading");
        assert_eq!(entry.progress, 42.0);
        assert!(!all_done());
        update_progress(&key, "ok", 100.0, "");
        assert!(all_done());
    }

    #[test]
    fn availability_checks_custom_path_and_unknown_names() {
        let dir = temp_dir("avail");
        let fake = dir.join("my-ffmpeg");
        std::fs::write(&fake, b"x").unwrap();
        assert!(is_binary_available("ffmpeg", Some(fake.to_str().unwrap())));
        assert!(!is_binary_available(
            "amdl-definitely-missing-binary",
            None
        ));
        assert!(find_bundled("amdl-definitely-missing-binary").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn allow_list_matches_python_set() {
        assert!(is_allowed_executable("ffmpeg"));
        assert!(is_allowed_executable("FFMPEG.EXE"));
        assert!(is_allowed_executable("MP4Box"));
        assert!(is_allowed_executable("n_m3u8dl-re"));
        assert!(!is_allowed_executable("bash"));
        assert!(!is_allowed_executable("rm"));
    }
}
