//! Filesystem layout: writable data dir, binary dir, settings file.
//!
//! Resolution order matches the legacy Python `dependency_manager`:
//! 1. `AMDL_DATA_DIR` environment override
//! 2. source checkout (contains `pyproject.toml` and `src/amdl`) -> project root
//! 3. OS-specific user data directory

use std::path::{Path, PathBuf};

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_override_wins() {
        let guard = temp_env("AMDL_DATA_DIR", "/tmp/amdl-test-data");
        assert_eq!(data_dir(), PathBuf::from("/tmp/amdl-test-data"));
        drop(guard);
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
