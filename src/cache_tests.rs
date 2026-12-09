//! Deterministic tests for the raw asset cache and the install identity check.
//!
//! A local HTTP fixture serves asset bytes and counts how many times the asset
//! body is fetched. Each test passes its own `TempDir`-backed cache into the
//! download layer, so cache state never leaks between runs and the process
//! environment is never mutated.

use std::{fs, path::Path};

use tempfile::TempDir;

use crate::{
    cache::Cache,
    config::configure_agent,
    download::download_asset,
    extract::extract_and_save,
    github::Asset,
    naming::Platform,
    test_support::{Fixture, cache_workspace, zip_with_entry},
};

fn agent() -> ureq::Agent {
    configure_agent("grd-cache-test", None)
}

fn make_asset(url: &str, id: u64, name: &str, body: &[u8]) -> Asset {
    Asset {
        id,
        name: name.to_string(),
        browser_download_url: url.to_string(),
        size: body.len() as u64,
    }
}

fn extract(cached: &Path, name: &str, out_name: &str, dest: &Path, no_decompress: bool) -> String {
    extract_and_save(
        cached,
        name,
        "app",
        out_name,
        dest,
        no_decompress,
        Platform::new("linux", "x86_64"),
    )
    .unwrap()
}

/// A private cache directory backed by a fresh `TempDir`.
///
/// `TempDir` roots inherit the umask and may not be owner-only, so create the
/// cache as a child that `Cache::at` makes private (0700). Assert it is trusted
/// so a setup regression fails loudly instead of silently disabling caching.
fn test_cache(dir: &TempDir) -> Cache {
    let cache = Cache::at(dir.path().join("cache"));
    assert!(cache.is_trusted(), "test fixture cache must be trusted");
    cache
}

#[test]
fn test_second_download_reuses_the_cached_bytes() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 101, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, &cache, false).unwrap();
    let second = download_asset(&agent(), &asset, &cache, false).unwrap();

    assert_eq!(server.gets(), 1, "the asset body must be fetched once");
    assert_eq!(first.cached_path().unwrap(), second.cached_path().unwrap());
    assert_eq!(fs::read(first.cached_path().unwrap()).unwrap(), body);
}

#[test]
fn test_changed_destination_reuses_the_cached_bytes() {
    let body = zip_with_entry("app", b"binary-bytes");
    let server = Fixture::serve(body.clone());
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 102, "app.zip", &body);

    let dest_a = TempDir::new().unwrap();
    let dest_b = TempDir::new().unwrap();

    for dest in [dest_a.path(), dest_b.path()] {
        let source = download_asset(&agent(), &asset, &cache, false).unwrap();
        let written = extract(
            source.cached_path().unwrap(),
            &asset.name,
            "app",
            dest,
            false,
        );
        assert_eq!(written, "app");
        assert_eq!(fs::read(dest.join("app")).unwrap(), b"binary-bytes");
    }

    assert_eq!(
        server.gets(),
        1,
        "reinstalling elsewhere must reuse the cache"
    );
}

#[test]
fn test_deleted_output_reuses_the_cached_bytes() {
    let body = zip_with_entry("app", b"binary-bytes");
    let server = Fixture::serve(body.clone());
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 103, "app.zip", &body);
    let dest = TempDir::new().unwrap();

    let source = download_asset(&agent(), &asset, &cache, false).unwrap();
    extract(
        source.cached_path().unwrap(),
        &asset.name,
        "app",
        dest.path(),
        false,
    );
    fs::remove_file(dest.path().join("app")).unwrap();

    let source_again = download_asset(&agent(), &asset, &cache, false).unwrap();
    extract(
        source_again.cached_path().unwrap(),
        &asset.name,
        "app",
        dest.path(),
        false,
    );

    assert!(dest.path().join("app").exists());
    assert_eq!(server.gets(), 1, "a re-install must reuse the cache");
}

#[test]
fn test_no_decompress_reuses_the_cached_bytes() {
    let body = zip_with_entry("app", b"binary-bytes");
    let server = Fixture::serve(body.clone());
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 104, "app.zip", &body);

    let extracted_dir = TempDir::new().unwrap();
    let source = download_asset(&agent(), &asset, &cache, false).unwrap();
    extract(
        source.cached_path().unwrap(),
        &asset.name,
        "app",
        extracted_dir.path(),
        false,
    );
    assert_eq!(
        fs::read(extracted_dir.path().join("app")).unwrap(),
        b"binary-bytes"
    );

    let raw_dir = TempDir::new().unwrap();
    let source_again = download_asset(&agent(), &asset, &cache, false).unwrap();
    let written = extract(
        source_again.cached_path().unwrap(),
        &asset.name,
        "app.zip",
        raw_dir.path(),
        true,
    );

    assert_eq!(written, "app.zip");
    assert_eq!(
        fs::read(raw_dir.path().join("app.zip")).unwrap(),
        body,
        "--no-decompress copies the cached bytes verbatim"
    );
    assert_eq!(
        server.gets(),
        1,
        "switching to --no-decompress must reuse the cache"
    );
}

#[test]
fn test_force_redownloads_and_replaces_the_entry() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 105, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(server.gets(), 1);

    let forced = download_asset(&agent(), &asset, &cache, true).unwrap();
    assert_eq!(server.gets(), 2, "--force must bypass the cache lookup");
    assert_eq!(forced.cached_path().unwrap(), first.cached_path().unwrap());
    assert_eq!(fs::read(forced.cached_path().unwrap()).unwrap(), body);
}

#[test]
fn test_cache_eviction_triggers_a_new_download() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 106, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(first.cached_path().unwrap().parent(), Some(cache.dir()));
    assert_eq!(server.gets(), 1);

    fs::remove_file(first.cached_path().unwrap()).unwrap();
    let second = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(server.gets(), 2, "a removed entry is a cache miss");
    assert_eq!(fs::read(second.cached_path().unwrap()).unwrap(), body);
}

#[test]
fn test_wrong_size_entry_is_downloaded_again() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 107, "app.tar.gz", &body);

    fs::write(cache.cached_path(asset.id), b"too-short").unwrap();

    let source = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(server.gets(), 1, "a wrong-size entry is a cache miss");
    assert_eq!(fs::read(source.cached_path().unwrap()).unwrap(), body);
}

#[test]
fn test_same_name_replacement_with_new_id_triggers_fresh_get() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);

    let original = make_asset(&server.url(), 201, "app.tar.gz", &body);
    let replacement = make_asset(&server.url(), 202, "app.tar.gz", &body);

    download_asset(&agent(), &original, &cache, false).unwrap();
    let replacement_source = download_asset(&agent(), &replacement, &cache, false).unwrap();

    assert_eq!(
        server.gets(),
        2,
        "a replacement under the same name has a new ID and must be fetched"
    );
    assert_ne!(
        cache.cached_path(original.id),
        cache.cached_path(replacement.id)
    );
    assert_eq!(
        fs::read(replacement_source.cached_path().unwrap()).unwrap(),
        body
    );

    // The original entry is still keyed by its own ID and reused.
    download_asset(&agent(), &original, &cache, false).unwrap();
    assert_eq!(server.gets(), 2);
}

#[test]
fn test_interrupted_download_keeps_the_valid_entry() {
    let body = b"raw-release-bytes".to_vec();
    let good = Fixture::serve(body.clone());
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);

    let asset = make_asset(&good.url(), 301, "app.tar.gz", &body);
    let path = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(good.gets(), 1);
    let cached_path = path.cached_path().unwrap().to_path_buf();

    // A truncated transfer must fail without replacing the valid entry.
    let truncated = Fixture::serve_truncated(body.clone(), Some(body.len() / 2));
    let interrupted = make_asset(&truncated.url(), 301, "app.tar.gz", &body);
    let err = download_asset(&agent(), &interrupted, &cache, true).unwrap_err();
    assert!(
        err.to_string().contains("expected"),
        "size mismatch must be reported: {err}"
    );
    assert_eq!(truncated.gets(), 1);
    assert_eq!(
        fs::read(&cached_path).unwrap(),
        body,
        "a failed download must not replace a valid entry"
    );
}

#[test]
fn test_interrupted_download_publishes_no_entry() {
    let body = b"raw-release-bytes".to_vec();
    let truncated = Fixture::serve_truncated(body.clone(), Some(body.len() / 2));
    let cache_dir = cache_workspace();
    let cache = test_cache(&cache_dir);

    let asset = make_asset(&truncated.url(), 302, "app.tar.gz", &body);
    let err = download_asset(&agent(), &asset, &cache, false).unwrap_err();
    assert!(
        err.to_string().contains("expected"),
        "size mismatch must be reported: {err}"
    );

    assert!(
        !cache.cached_path(asset.id).exists(),
        "an interrupted download must not publish a partial entry"
    );
}

#[test]
fn test_untrusted_cache_downloads_every_time() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache = Cache::disabled();
    assert!(!cache.is_trusted(), "a disabled cache is never trusted");

    let asset = make_asset(&server.url(), 501, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, &cache, false).unwrap();
    let second = download_asset(&agent(), &asset, &cache, false).unwrap();

    assert_eq!(server.gets(), 2, "an untrusted cache never reuses bytes");
    assert!(first.cached_path().is_none() && second.cached_path().is_none());
    let dest = TempDir::new().expect("output directory");
    crate::extract::install_download(
        &first,
        &asset.name,
        "app",
        "app.tar.gz",
        dest.path(),
        true,
        Platform::new("linux", "x86_64"),
    )
    .expect("save directly from the anonymous file handle");
    assert_eq!(fs::read(dest.path().join("app.tar.gz")).unwrap(), body);
}
