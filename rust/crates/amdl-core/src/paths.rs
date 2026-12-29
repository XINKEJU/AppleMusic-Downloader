//! Filesystem layout: writable data dir, binary dir, settings file.
//!
//! Resolution order matches the legacy Python `dependency_manager`:
//! 1. `AMDL_DATA_DIR` environment override
//! 2. source checkout (contains `pyproject.toml` and `src/amdl`) -> project root
//! 3. OS-specific user data directory

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const APP_NAME: &str = "AppleMusicDownloader";

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn user_data_dir() -> PathBuf {
    if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Local"))
            .join(APP_NAME)
    } else if cfg!(target_os = "macos") {
        home_dir()
            .join("Library")
            .join("Application Support")
            .join(APP_NAME)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".local").join("share"))
            .join(APP_NAME)
    }
}

/// Detect whether `dir` looks like a source checkout of this repository.
fn is_source_checkout(dir: &Path) -> bool {
    dir.join("pyproject.toml").is_file() && dir.join("src").join("amdl").is_dir()
}

/// Resolve the writable data directory.
pub fn data_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("AMDL_DATA_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    // `AMDL_SOURCE_ROOT` lets tests / non-Python launchers point at the repo.
    if let Ok(root) = std::env::var("AMDL_SOURCE_ROOT") {
        let root = PathBuf::from(root);
        if is_source_checkout(&root) {
            return root;
        }
    }

    // When running from the workspace tree (cargo run), walk up from CWD.
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors().take(4) {
            if is_source_checkout(ancestor) {
                return ancestor.to_path_buf();
            }
        }
    }

    user_data_dir()
}

pub fn bin_dir() -> PathBuf {
    data_dir().join("bin")
}

pub fn temp_dir() -> PathBuf {
    data_dir().join("temp")
}

pub fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

/// Resolve a user-supplied file path: literal path first, then relative to
/// [`data_dir`]. Mirrors `DownloadOptions` cookies-path resolution so the
/// account/library endpoints and the download engine agree on the file.
pub fn resolve_existing_file(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = PathBuf::from(trimmed);
    if direct.is_file() {
        return Some(direct);
    }
    let in_data_dir = data_dir().join(trimmed);
    if in_data_dir.is_file() {
        return Some(in_data_dir);
    }
    None
}

static WRITE_PROBE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Ensure `dir` exists and can actually be written to (not merely stat-able).
///
/// A `.app` launched from Finder inherits `/` as its CWD; on macOS that is a
/// read-only sealed system volume, so `create_dir_all("/Apple Music")` fails
/// with `EROFS`. A throwaway probe file catches that before a download starts.
pub fn ensure_writable_dir(dir: &Path) -> std::io::Result<()> {
    if dir.as_os_str().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty directory path",
        ));
    }
    std::fs::create_dir_all(dir)?;
    let name = format!(
        ".amdl-write-probe-{}-{}",
        std::process::id(),
        WRITE_PROBE_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let probe = dir.join(name);
    std::fs::write(&probe, b"")?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// Resolve a possibly relative user path against `cwd`, falling back to
/// `fallback` (usually [`data_dir`]) when `cwd` is not writable.
///
/// Absolute paths are returned unchanged; the caller is expected to report a
/// clear error if they are not writable.
pub fn resolve_writable_dir_with(raw: &str, cwd: Option<&Path>, fallback: &Path) -> PathBuf {
    let trimmed = raw.trim().trim_start_matches("./");
    if trimmed.is_empty() {
        return fallback.to_path_buf();
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }
    if let Some(cwd) = cwd {
        let from_cwd = cwd.join(candidate);
        if ensure_writable_dir(&from_cwd).is_ok() {
            return from_cwd;
        }
    }
    fallback.join(candidate)
}

/// Resolve `output_path` / `temp_path` from settings into a writable directory.
pub fn resolve_writable_dir(raw: &str) -> PathBuf {
    let fallback = data_dir();
    let cwd = std::env::current_dir().ok();
    resolve_writable_dir_with(raw, cwd.as_deref(), &fallback)
}

/// Well-known package manager directories searched in addition to `PATH`
/// (mirrors `dependency_manager._SYSTEM_BIN_DIRS`).
pub const SYSTEM_BIN_DIRS: &[&str] = &[
    "/opt/homebrew/bin",
    "/opt/homebrew/sbin",
    "/usr/local/bin",
    "/usr/local/sbin",
    "/home/linuxbrew/.linuxbrew/bin",
];

/// Locate an executable by bare name: `PATH` first, then the well-known
/// system bin dirs on Unix. Names containing a path separator are checked
/// as literal paths.
pub fn which(name: &str) -> Option<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        let path = Path::new(trimmed);
        return path.is_file().then(|| path.to_path_buf());
    }

    let mut names = vec![trimmed.to_string()];
    if cfg!(windows) && !trimmed.to_ascii_lowercase().ends_with(".exe") {
        names.push(format!("{trimmed}.exe"));
    }

    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var));
    }
    if !cfg!(windows) {
        for dir in SYSTEM_BIN_DIRS {
            let path = PathBuf::from(dir);
            if path.is_dir() && !dirs.contains(&path) {
                dirs.push(path);
            }
        }
    }

    for dir in dirs {
        for candidate_name in &names {
            let candidate = dir.join(candidate_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_override_wins() {
        let guard = temp_env("AMDL_DATA_DIR", "/tmp/amdl-test-data");
        assert_eq!(data_dir(), PathBuf::from("/tmp/amdl-test-data"));
        drop(guard);
    }

    #[test]
    fn writable_dir_probe_creates_and_leaves_no_probe_file() {
        let dir = std::env::temp_dir().join(format!("amdl-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ensure_writable_dir(&dir).unwrap();
        assert!(dir.is_dir());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn relative_path_falls_back_when_cwd_is_read_only() {
        let fallback = std::env::temp_dir().join(format!("amdl-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&fallback);
        let resolved =
            resolve_writable_dir_with("./Apple Music", Some(Path::new("/")), &fallback);
        assert_eq!(resolved, fallback.join("Apple Music"));
        assert!(ensure_writable_dir(&resolved).is_ok());
        assert_eq!(
            resolve_writable_dir_with("/opt/absolute", Some(Path::new("/")), &fallback),
            PathBuf::from("/opt/absolute")
        );
        let _ = std::fs::remove_dir_all(&fallback);
    }

    #[cfg(unix)]
    #[test]
    fn read_only_target_is_rejected() {
        let err =
            ensure_writable_dir(Path::new("/amdl-readonly-probe-should-not-exist")).unwrap_err();
        assert!(
            matches!(err.raw_os_error(), Some(30 | 13)),
            "unexpected errno: {err}"
        );
    }

    // Minimal env guard so tests do not depend on the `temp-env` crate.
    pub struct EnvGuard {
        key: &'static str,
        old: Option<std::ffi::OsString>,
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.old.take() {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }

    fn temp_env(key: &'static str, value: &str) -> EnvGuard {
        let old = std::env::var_os(key);
        std::env::set_var(key, value);
        EnvGuard { key, old }
    }
}
