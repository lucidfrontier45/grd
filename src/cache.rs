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

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use tempfile::NamedTempFile;

use crate::{github::Asset, state::State};

#[cfg(windows)]
mod windows;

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
        match prepare_private_dir(&dir) {
            Ok(dir) => Self { dir, trusted: true },
            Err(e) => {
                eprintln!(
                    "Warning: cache directory {dir:?} is not private ({e}); caching disabled"
                );
                Self {
                    dir,
                    trusted: false,
                }
            }
        }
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
        if let Some(path) = state.get_cache_dir()
            && let Ok(dir) = verify_private_dir(Path::new(path))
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.uid() != user_id() || metadata.mode() & 0o022 != 0 {
                return None;
            }
        }
        #[cfg(windows)]
        windows::verify_entry(&path, &metadata).ok()?;
        Some(path)
    }

    /// A staging file for a download.
    ///
    /// A trusted cache stages inside the cache directory, so publishing is an
    /// atomic rename within one filesystem. If the location or the new file
    /// cannot be verified, the caller downloads to an anonymous file instead.
    pub(crate) fn staging_file(&self) -> Option<NamedTempFile> {
        if !self.trusted {
            return None;
        }
        let stage = || -> io::Result<NamedTempFile> {
            verify_private_dir(&self.dir)?;
            let file = NamedTempFile::new_in(&self.dir)?;
            #[cfg(windows)]
            windows::verify_entry(file.path(), &file.as_file().metadata()?)?;
            Ok(file)
        };
        match stage() {
            Ok(file) => Some(file),
            Err(e) => {
                eprintln!("Warning: cannot stage asset in the cache ({e}); using a temporary file");
                None
            }
        }
    }

    /// Publish a completed, size-checked download, atomically replacing any
    /// existing entry. Only valid for a trusted cache.
    pub(crate) fn publish(&self, staging: NamedTempFile, asset_id: u64) -> Result<PathBuf> {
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
    env::var_os("XDG_RUNTIME_DIR")
        .and_then(|dir| verify_private_dir(Path::new(&dir)).ok())
        .or_else(|| verify_private_dir(&env::temp_dir()).ok())
}

#[cfg(windows)]
fn private_temp_root() -> Option<PathBuf> {
    verify_private_dir(&env::temp_dir()).ok()
}

#[cfg(not(any(unix, windows)))]
fn private_temp_root() -> Option<PathBuf> {
    Some(env::temp_dir())
}

/// Create the directory if needed, then verify it is private.
fn prepare_private_dir(dir: &Path) -> io::Result<PathBuf> {
    if !matches!(fs::symlink_metadata(dir), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return verify_private_dir(dir);
    }
    let name = dir
        .file_name()
        .ok_or_else(|| invalid("cache path has no final component"))?;
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = if parent.exists() {
        parent.canonicalize()?
    } else {
        prepare_private_dir(parent)?
    };
    verify_parent_chain(&parent)?;
    let dir = parent.join(name);
    match create_dir(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    verify_private_dir(&dir)
}

#[cfg(unix)]
fn create_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn create_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir(dir)
}

/// Verify a directory and return the canonical path so subsequent I/O does
/// not traverse the original aliases.
fn verify_private_dir(dir: &Path) -> io::Result<PathBuf> {
    let metadata = fs::symlink_metadata(dir)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(invalid("cache path is not a real directory"));
    }
    #[cfg(windows)]
    windows::reject_reparse_point(&metadata)?;
    let dir = dir.canonicalize()?;
    verify_parent_chain(
        dir.parent()
            .ok_or_else(|| invalid("cannot cache at a filesystem root"))?,
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::symlink_metadata(&dir)?;
        if !metadata.is_dir() || metadata.uid() != user_id() || metadata.mode() & 0o077 != 0 {
            return Err(invalid(
                "cache directory must be private and owned by the current user",
            ));
        }
    }
    #[cfg(windows)]
    windows::verify_entry(&dir, &fs::symlink_metadata(&dir)?)?;
    Ok(dir)
}

#[cfg(unix)]
fn user_id() -> u32 {
    // SAFETY: geteuid takes no arguments and has no caller invariants.
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn verify_parent_chain(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let uid = user_id();
    for path in dir.ancestors() {
        let metadata = fs::symlink_metadata(path)?;
        let owner = metadata.uid();
        // Trusted owners and sticky semantics allow /tmp, but not an ordinary
        // group/world-writable parent that can replace a private child.
        if !metadata.is_dir()
            || owner != 0 && owner != uid
            || metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0
        {
            return Err(invalid("cache parent can be replaced by another user"));
        }
    }
    Ok(())
}

#[cfg(windows)]
use windows::verify_parent_chain;

#[cfg(not(any(unix, windows)))]
fn verify_parent_chain(_dir: &Path) -> io::Result<()> {
    Err(invalid(
        "cache permissions cannot be verified on this platform",
    ))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Create an atomically named private directory under `base` and keep it.
///
/// A random name under a shared temp root avoids colliding with a directory
/// another user could pre-create. Its mode is forced to owner-only before it is
/// trusted, so a permissive umask cannot leave it world-readable.
fn create_private_dir_in(base: &Path) -> io::Result<PathBuf> {
    let base = base.canonicalize()?;
    verify_parent_chain(&base)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(SHARED_DIR_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir_in(base)?;
    verify_private_dir(dir.path())?;
    Ok(dir.keep())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_at_trusts_a_private_temp_dir() {
        let dir = crate::test_support::cache_workspace();
        // A TempDir root inherits the umask; use a child that Cache::at makes
        // owner-only, so the assertion holds on every platform.
        let cache_dir = dir.path().join("cache");
        let cache = Cache::at(cache_dir.clone());
        assert!(cache.is_trusted());
        assert_eq!(cache.dir(), cache_dir.canonicalize().expect("cache exists"));
    }

    #[test]
    fn test_create_private_dir_is_reused() {
        let dir = crate::test_support::cache_workspace();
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
    fn test_cache_rejects_a_replaceable_parent() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::TempDir::new().expect("fixture root");
        let parent = dir.path().join("parent");
        fs::create_dir(&parent).expect("fixture parent");
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o777))
            .expect("make parent writable");
        let cache = Cache::at(parent.join("cache"));
        assert!(!cache.is_trusted());
        assert!(
            !cache.dir().exists(),
            "reject the parent before creating anything"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_create_private_dir_in_sets_owner_only_mode() {
        use std::os::unix::fs::PermissionsExt;

        let base = tempfile::TempDir::new().unwrap();
        // A permissive umask must not leak through to the created directory.
        let dir = create_private_dir_in(base.path()).unwrap();

        assert!(dir.starts_with(base.path().canonicalize().expect("fixture root exists")));
        let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "shared-root cache dir must be owner-only");
    }
}
