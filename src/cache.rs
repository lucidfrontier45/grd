//! Raw release-asset cache.
//!
//! The cache holds the unextracted bytes of each downloaded asset so the same
//! asset is not fetched twice. Cached files are keyed by the GitHub asset ID
//! and validated by size before reuse.
//!
//! The directory must be private to the current user before it is trusted:
//!
//! - A per-user private temp location (an `XDG_RUNTIME_DIR` on Linux, the
//!   per-user temp directory elsewhere) gets a stable `grd-cache` child.
//! - Under a shared temp root, a private directory with a random name is
//!   created atomically and its path is recorded in the user state file so
//!   later runs reuse it.
//!
//! A directory is trusted only when it is a real directory (not a symlink),
//! is owner-only on Unix, and is owned by and writable to the current user.
//! When it cannot be trusted, downloads go to a private temporary file that is
//! never cached, and an existing entry is never reused.

use std::{env, fs, io, path::PathBuf};

use anyhow::{Context, Result};
use tempfile::NamedTempFile;

use crate::{github::Asset, state::State};

/// Environment variable overriding the cache directory. Resolved once at
/// startup (see [`Cache::resolve`]); tests pass a directory directly instead.
const CACHE_DIR_ENV: &str = "GRD_CACHE_DIR";

/// Child directory created under a per-user private temp root.
const CACHE_DIR_NAME: &str = "grd-cache";

/// Prefix for a randomly named private directory created under a shared root.
const SHARED_DIR_PREFIX: &str = "grd-cache-";

/// The resolved raw-asset cache.
pub struct Cache {
    dir: PathBuf,
    trusted: bool,
}

impl Cache {
    /// A cache backed by an explicit directory.
    ///
    /// Used for the `GRD_CACHE_DIR` override and by tests. The directory is
    /// created if missing and trusted only if it passes the private checks.
    pub fn at(dir: PathBuf) -> Self {
        let trusted = prepare_private_dir(&dir).is_ok();
        if !trusted {
            eprintln!(
                "Warning: cache directory {:?} is not private; caching disabled",
                dir
            );
        }
        Self { dir, trusted }
    }

    /// A cache that never stores anything: downloads go to a private temporary
    /// file and are not reused. Used by `--dry-run`, which must not create the
    /// cache directory.
    pub fn disabled() -> Self {
        Self {
            dir: env::temp_dir().join(CACHE_DIR_NAME),
            trusted: false,
        }
    }

    /// Resolve the cache once at startup.
    ///
    /// Order: the `GRD_CACHE_DIR` override, then a per-user private temp root,
    /// then a private directory created under the shared temp root and recorded
    /// in the user state file for later runs.
    pub fn resolve(state: &mut State) -> Self {
        if let Some(dir) = env::var_os(CACHE_DIR_ENV) {
            return Self::at(PathBuf::from(dir));
        }

        if let Some(root) = private_temp_root() {
            return Self::at(root.join(CACHE_DIR_NAME));
        }

        // A shared temp root: reuse a recorded private directory if it still
        // checks out, otherwise create one and record it in the user state.
        let base = env::temp_dir();
        if let Some(dir) = state.get_cache_dir().map(PathBuf::from)
            && verify_private_dir(&dir).is_ok()
        {
            return Self { dir, trusted: true };
        }

        match create_private_dir_in(&base) {
            Ok(dir) => {
                if let Some(path) = dir.to_str() {
                    state.set_cache_dir(path);
                    if let Err(e) = state.save() {
                        eprintln!("Warning: failed to record the cache directory: {e}");
                    }
                }
                Self { dir, trusted: true }
            }
            Err(e) => {
                eprintln!(
                    "Warning: cannot create a private cache directory ({e}); caching disabled"
                );
                Self {
                    dir: base.join(CACHE_DIR_NAME),
                    trusted: false,
                }
            }
        }
    }

    /// True when the directory passed the private checks and may be used.
    pub fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// The cache directory.
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    /// The cache file path for `asset_id`.
    ///
    /// The asset ID is the key, not the filename or tag: a replacement uploaded
    /// under the same name gets a new ID and therefore a new entry.
    pub fn cached_path(&self, asset_id: u64) -> PathBuf {
        self.dir.join(asset_id.to_string())
    }

    /// The cached file for `asset`, when it can be trusted and matches by size.
    ///
    /// A missing file, a symlink, a directory, a wrong-size file, or an
    /// untrusted cache is a miss and triggers a fresh download.
    pub fn lookup(&self, asset: &Asset) -> Option<PathBuf> {
        if !self.trusted {
            return None;
        }
        let path = self.cached_path(asset.id);
        let metadata = fs::symlink_metadata(&path).ok()?;
        if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() != asset.size
        {
            return None;
        }
        Some(path)
    }

    /// A staging file for a download.
    ///
    /// A trusted cache stages inside the cache directory, so publishing is an
    /// atomic rename within one filesystem. An untrusted cache stages in the
    /// private OS temp directory and is never published.
    pub fn staging_file(&self) -> Result<NamedTempFile> {
        if self.trusted {
            prepare_private_dir(&self.dir).context("Failed to prepare the cache directory")?;
            NamedTempFile::new_in(&self.dir).context("Failed to create a staging file")
        } else {
            NamedTempFile::new().context("Failed to create a staging file")
        }
    }

    /// Publish a completed, size-checked download, atomically replacing any
    /// existing entry. Only valid for a trusted cache.
    pub fn publish(&self, staging: NamedTempFile, asset_id: u64) -> Result<PathBuf> {
        let final_path = self.cached_path(asset_id);
        staging
            .persist(&final_path)
            .with_context(|| format!("Failed to publish asset {asset_id} to the cache"))?;
        Ok(final_path)
    }
}

/// The per-user private temp root, when the platform provides one.
#[cfg(unix)]
fn private_temp_root() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("XDG_RUNTIME_DIR") {
        let dir = PathBuf::from(dir);
        if verify_private_dir(&dir).is_ok() {
            return Some(dir);
        }
    }
    let temp = env::temp_dir();
    verify_private_dir(&temp).is_ok().then_some(temp)
}

/// On Windows the OS temp directory is per-user, but only when it actually
/// lives inside the user profile (`%LOCALAPPDATA%` / `%USERPROFILE%`). A temp
/// path pointing elsewhere is not trusted, so caching is disabled for it.
#[cfg(windows)]
fn private_temp_root() -> Option<PathBuf> {
    let temp = env::temp_dir();
    verify_private_dir(&temp).ok().map(|_| temp)
}

#[cfg(not(any(unix, windows)))]
fn private_temp_root() -> Option<PathBuf> {
    Some(env::temp_dir())
}

/// Create `dir` (recursively) with owner-only permissions where supported.
fn create_private_dir(dir: &std::path::Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(dir)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

/// Create the directory if needed, then verify it is private.
fn prepare_private_dir(dir: &std::path::Path) -> io::Result<()> {
    let existed = fs::symlink_metadata(dir).is_ok();
    create_private_dir(dir)?;
    // `DirBuilder::mode` may not reach the final component on every platform;
    // tighten a directory we just created explicitly.
    if !existed {
        #[cfg(unix)]
        set_dir_mode(dir, 0o700)?;
    }
    verify_private_dir(dir)
}

/// Set the permission bits of a directory (Unix only).
#[cfg(unix)]
fn set_dir_mode(dir: &std::path::Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(mode))
}

/// Verify a directory is safe to cache in.
///
/// Rejects symlinks and non-directories. On Unix, requires owner-only
/// permissions and that the directory is owned by the current user (proven by
/// creating a probe file and comparing ownership). On Windows, requires the
/// directory to live inside the user profile, where the OS applies per-user
/// ACLs. A probe file also confirms the directory is writable.
fn verify_private_dir(dir: &std::path::Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(dir)?;
    if metadata.file_type().is_symlink() {
        return Err(invalid("cache path is a symlink"));
    }
    if !metadata.is_dir() {
        return Err(invalid("cache path is not a directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 {
            return Err(invalid("cache directory is not private"));
        }
    }
    #[cfg(windows)]
    verify_inside_user_profile(dir)?;

    let probe = NamedTempFile::new_in(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let probe_uid = probe.as_file().metadata()?.uid();
        if probe_uid != metadata.uid() {
            probe.close().ok();
            return Err(invalid("cache directory is not owned by the current user"));
        }
    }
    probe.close()?;
    Ok(())
}

/// On Windows, establish that `dir` sits inside the per-user profile, where the
/// OS applies per-user ACLs. A cache outside it is not trusted.
#[cfg(windows)]
fn verify_inside_user_profile(dir: &std::path::Path) -> io::Result<()> {
    let dir = fs::canonicalize(dir)?;
    let inside = ["LOCALAPPDATA", "USERPROFILE"]
        .into_iter()
        .filter_map(env::var_os)
        .map(PathBuf::from)
        .filter_map(|root| fs::canonicalize(root).ok())
        .any(|root| dir.starts_with(root));
    if inside {
        Ok(())
    } else {
        Err(invalid(
            "cache directory is not inside the per-user profile directory",
        ))
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Create an atomically named private directory under `base` and keep it.
///
/// A random name under a shared temp root avoids colliding with a directory
/// another user could pre-create. Its mode is forced to owner-only before it is
/// trusted, so a permissive umask cannot leave it world-readable.
fn create_private_dir_in(base: &std::path::Path) -> io::Result<PathBuf> {
    let dir = tempfile::Builder::new()
        .prefix(SHARED_DIR_PREFIX)
        .tempdir_in(base)?;
    let path = dir.keep();
    #[cfg(unix)]
    set_dir_mode(&path, 0o700)?;
    verify_private_dir(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_at_trusts_a_private_temp_dir() {
        let dir = tempfile::TempDir::new().unwrap();
        // A TempDir root inherits the umask; use a child that Cache::at makes
        // owner-only, so the assertion holds on every platform.
        let cache_dir = dir.path().join("cache");
        let cache = Cache::at(cache_dir.clone());
        assert!(cache.is_trusted());
        assert_eq!(cache.dir(), cache_dir.as_path());
    }

    #[test]
    fn test_create_private_dir_is_reused() {
        let dir = tempfile::TempDir::new().unwrap();
        let nested = dir.path().join("cache");
        prepare_private_dir(&nested).unwrap();
        // A second call on the existing directory succeeds (idempotent).
        prepare_private_dir(&nested).unwrap();
        assert!(nested.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn test_verify_rejects_symlink() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::TempDir::new().unwrap();
        let target = dir.path().join("target");
        fs::create_dir(&target).unwrap();
        let link = dir.path().join("link");
        symlink(&target, &link).unwrap();

        assert!(
            verify_private_dir(&link).is_err(),
            "a symlink must be rejected"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_verify_rejects_non_private_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("shared");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();

        assert!(
            verify_private_dir(&path).is_err(),
            "group/other permissions must be rejected"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_create_private_dir_in_sets_owner_only_mode() {
        use std::os::unix::fs::PermissionsExt;

        let base = tempfile::TempDir::new().unwrap();
        // A permissive umask must not leak through to the created directory.
        let dir = create_private_dir_in(base.path()).unwrap();

        assert!(dir.starts_with(base.path()));
        let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "shared-root cache dir must be owner-only");
    }
}
