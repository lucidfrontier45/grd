//! Raw release-asset cache in the OS temporary directory.
//!
//! Cached files are keyed by the GitHub asset ID and validated by size before
//! reuse. The cache is not managed by `grd`: entries live until the OS or the
//! user removes them, and any failure to read one is treated as a cache miss.
//! It is deliberately independent of the install state, so the same raw bytes
//! can back an install into a new destination, a re-install after the output
//! was deleted, or a `--no-decompress` save.

use std::{env, fs, io, path::PathBuf};

use crate::github::Asset;

/// Environment variable overriding the cache directory. Used by tests to keep
/// runs isolated from the real system temporary directory.
const CACHE_DIR_ENV: &str = "GRD_CACHE_DIR";

/// Directory name under the OS temporary directory.
const CACHE_DIR_NAME: &str = "grd-cache";

/// The directory that holds cached raw assets.
pub fn cache_dir() -> PathBuf {
    match env::var_os(CACHE_DIR_ENV) {
        Some(dir) => PathBuf::from(dir),
        None => env::temp_dir().join(CACHE_DIR_NAME),
    }
}

/// The cache file path for `asset_id`.
///
/// The GitHub asset ID is the key, not the filename or tag: a replacement
/// uploaded under the same name gets a new ID and therefore a new entry.
pub fn cached_path(asset_id: u64) -> PathBuf {
    cache_dir().join(asset_id.to_string())
}

/// The cached file for `asset`, when it is safe to reuse.
///
/// An entry is reused only when it is a regular file whose size matches the
/// asset metadata. A missing file, a wrong-size file, or a directory is a
/// cache miss and triggers a fresh download.
pub fn lookup(asset: &Asset) -> Option<PathBuf> {
    let path = cached_path(asset.id);
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() != asset.size {
        return None;
    }
    Some(path)
}

/// Ensure the cache directory exists.
pub fn ensure_dir() -> io::Result<()> {
    fs::create_dir_all(cache_dir())
}
