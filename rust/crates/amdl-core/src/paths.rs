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

/// Expand a leading `~` / `~/` / `~\\` to the current user's home directory.
/// Other inputs are returned as-is, trimmed.
pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            let rest = trimmed[1..].trim_start_matches(['/', '\\']);
            let mut path = PathBuf::from(home);
            if !rest.is_empty() {
                path.push(rest);
            }
            return path;
        }
    }
    PathBuf::from(trimmed)
}

/// Resolve a user-supplied directory path purely (no filesystem writes).
///
/// - `""` / `"./"` → `base`
/// - `~` / `~/...` → home directory (via [`expand_tilde`])
/// - absolute path → unchanged
/// - relative path (including `./Apple Music`) → `base.join(path)`
///
/// `base` is chosen by the caller: the desktop app and embedded server pass
/// [`data_dir`], CLI callers may pass their own working directory. Keeping this
/// pure means path display, "Open Downloads Folder" and the download engine
/// always agree, without probe files or hidden CWD dependence.
pub fn resolve_user_path(raw: &str, base: &Path) -> PathBuf {
    let trimmed = raw.trim().trim_start_matches("./").trim();
    if trimmed.is_empty() {
        return base.to_path_buf();
    }
    let candidate = expand_tilde(trimmed);
    if candidate.is_absolute() {
        candidate
    } else {
        base.join(candidate)
    }
}

/// Resolve `output_path` / `temp_path` from settings into a directory anchored
/// at [`data_dir`]. Callers that create the directory should also call
/// [`ensure_writable_dir`] so read-only locations fail with a clear error.
pub fn resolve_writable_dir(raw: &str) -> PathBuf {
    resolve_user_path(raw, &data_dir())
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

    #[test]
    fn resolve_user_path_is_pure_and_unifies_tilde_dot_and_absolute() {
        let base = Path::new("/tmp/amdl-base");
        assert_eq!(resolve_user_path("", base), base);
        assert_eq!(resolve_user_path("  ./  ", base), base);
        assert_eq!(resolve_user_path("./Apple Music", base), base.join("Apple Music"));
        assert_eq!(resolve_user_path("nested/out", base), base.join("nested/out"));
        assert_eq!(resolve_user_path("/abs/Music", base), PathBuf::from("/abs/Music"));
        assert!(!base.join("Apple Music").exists(), "pure resolution must not create directories");

        let guard = temp_env("HOME", "/tmp/amdl-fake-home");
        assert_eq!(
            resolve_user_path("~/Music", base),
            PathBuf::from("/tmp/amdl-fake-home/Music")
        );
        assert_eq!(expand_tilde("~"), PathBuf::from("/tmp/amdl-fake-home"));
        drop(guard);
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
