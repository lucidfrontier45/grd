//! Deterministic tests for the raw asset cache and the install identity check.
//!
//! A local HTTP fixture serves asset bytes and counts how many times the asset
//! body is fetched. Each test passes its own `TempDir`-backed cache into the
//! download layer, so cache state never leaks between runs and the process
//! environment is never mutated.

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use tempfile::TempDir;

use crate::{
    cache::Cache,
    config::configure_agent,
    download::download_asset,
    extract::extract_and_save,
    github::Asset,
    naming::Platform,
    state::{InstallRecord, State},
};

/// A local HTTP server that serves `body` at `/asset` and counts the GETs.
struct Fixture {
    port: u16,
    gets: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Fixture {
    fn serve(body: Vec<u8>) -> Self {
        Self::serve_truncated(body, None)
    }

    /// Serve only the first `truncate_at` bytes while keeping the asset's
    /// advertised size, modelling an interrupted transfer.
    fn serve_truncated(body: Vec<u8>, truncate_at: Option<usize>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let gets = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));

        let gets_thread = Arc::clone(&gets);
        let shutdown_thread = Arc::clone(&shutdown);
        let handle = thread::spawn(move || {
            for stream in listener.incoming() {
                if shutdown_thread.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { break };
                let request = read_request(&mut stream);
                if request.starts_with("GET /asset") {
                    gets_thread.fetch_add(1, Ordering::SeqCst);
                    let payload = match truncate_at {
                        Some(n) => &body[..n.min(body.len())],
                        None => &body[..],
                    };
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(payload);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        Self {
            port,
            gets,
            shutdown,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/asset", self.port)
    }

    fn gets(&self) -> usize {
        self.gets.load(Ordering::SeqCst)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Wake the blocking accept so the thread can observe the shutdown flag.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Read one HTTP request head (up to the blank line).
fn read_request(stream: &mut TcpStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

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

/// Build a single-entry `.zip` holding `content`.
fn zip_with_entry(entry: &str, content: &[u8]) -> Vec<u8> {
    use zip::write::SimpleFileOptions;

    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        writer
            .start_file(entry, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(content).unwrap();
        writer.finish().unwrap();
    }
    buf.into_inner()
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
    let cache_dir = TempDir::new().unwrap();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 101, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, &cache, false).unwrap();
    let second = download_asset(&agent(), &asset, &cache, false).unwrap();

    assert_eq!(server.gets(), 1, "the asset body must be fetched once");
    assert_eq!(first.path(), second.path());
    assert_eq!(fs::read(first.path()).unwrap(), body);
}

#[test]
fn test_changed_destination_reuses_the_cached_bytes() {
    let body = zip_with_entry("app", b"binary-bytes");
    let server = Fixture::serve(body.clone());
    let cache_dir = TempDir::new().unwrap();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 102, "app.zip", &body);

    let dest_a = TempDir::new().unwrap();
    let dest_b = TempDir::new().unwrap();

    for dest in [dest_a.path(), dest_b.path()] {
        let source = download_asset(&agent(), &asset, &cache, false).unwrap();
        let written = extract(source.path(), &asset.name, "app", dest, false);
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
    let cache_dir = TempDir::new().unwrap();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 103, "app.zip", &body);
    let dest = TempDir::new().unwrap();

    let source = download_asset(&agent(), &asset, &cache, false).unwrap();
    extract(source.path(), &asset.name, "app", dest.path(), false);
    fs::remove_file(dest.path().join("app")).unwrap();

    let source_again = download_asset(&agent(), &asset, &cache, false).unwrap();
    extract(source_again.path(), &asset.name, "app", dest.path(), false);

    assert!(dest.path().join("app").exists());
    assert_eq!(server.gets(), 1, "a re-install must reuse the cache");
}

#[test]
fn test_no_decompress_reuses_the_cached_bytes() {
    let body = zip_with_entry("app", b"binary-bytes");
    let server = Fixture::serve(body.clone());
    let cache_dir = TempDir::new().unwrap();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 104, "app.zip", &body);

    let extracted_dir = TempDir::new().unwrap();
    let source = download_asset(&agent(), &asset, &cache, false).unwrap();
    extract(
        source.path(),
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
        source_again.path(),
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

/// Install-path regression: an install made with `--rename` must not be
/// reported as up to date for a later `--no-decompress` request, and that
/// request must reuse the cached bytes without a second asset GET.
#[test]
fn test_rename_then_no_decompress_refreshes_and_reuses() {
    let body = zip_with_entry("app", b"binary-bytes");
    let server = Fixture::serve(body.clone());
    let cache_dir = TempDir::new().unwrap();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 401, "app.zip", &body);
    let dest = TempDir::new().unwrap();
    let dest_str = dest.path().to_str().unwrap();
    let tag = "v1.0.0";

    // Run 1: extract with --rename tool.
    let source = download_asset(&agent(), &asset, &cache, false).unwrap();
    let written = extract(source.path(), &asset.name, "tool", dest.path(), false);
    assert_eq!(written, "tool");
    assert_eq!(fs::read(dest.path().join("tool")).unwrap(), b"binary-bytes");

    let mut state = State::default();
    state
        .record_install(&InstallRecord {
            repo: "owner/repo",
            asset: &asset.name,
            tag,
            asset_id: asset.id,
            destination: dest.path(),
            binary: "tool",
            raw: false,
        })
        .unwrap();
    assert_eq!(server.gets(), 1);

    // Run 2: the same asset, but saved raw under the archive name. The
    // recorded install (output `tool`, extracted) must not match.
    let cached = state.get_cached("owner/repo").unwrap();
    assert!(
        !cached.matches_install(tag, asset.id, dest_str, "app.zip", true),
        "a raw save must not be treated as already installed"
    );

    let source_again = download_asset(&agent(), &asset, &cache, false).unwrap();
    let written = extract(
        source_again.path(),
        &asset.name,
        "app.zip",
        dest.path(),
        true,
    );
    assert_eq!(written, "app.zip");
    assert_eq!(fs::read(dest.path().join("app.zip")).unwrap(), body);
    assert_eq!(
        server.gets(),
        1,
        "switching to --no-decompress must reuse the cached bytes"
    );
}

#[test]
fn test_force_redownloads_and_replaces_the_entry() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache_dir = TempDir::new().unwrap();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 105, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(server.gets(), 1);

    let forced = download_asset(&agent(), &asset, &cache, true).unwrap();
    assert_eq!(server.gets(), 2, "--force must bypass the cache lookup");
    assert_eq!(forced.path(), first.path());
    assert_eq!(fs::read(forced.path()).unwrap(), body);
}

#[test]
fn test_cache_eviction_triggers_a_new_download() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache_dir = TempDir::new().unwrap();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 106, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(first.path().parent(), Some(cache.dir()));
    assert_eq!(server.gets(), 1);

    fs::remove_file(first.path()).unwrap();
    let second = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(server.gets(), 2, "a removed entry is a cache miss");
    assert_eq!(fs::read(second.path()).unwrap(), body);
}

#[test]
fn test_wrong_size_entry_is_downloaded_again() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache_dir = TempDir::new().unwrap();
    let cache = test_cache(&cache_dir);
    let asset = make_asset(&server.url(), 107, "app.tar.gz", &body);

    fs::write(cache.cached_path(asset.id), b"too-short").unwrap();

    let source = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(server.gets(), 1, "a wrong-size entry is a cache miss");
    assert_eq!(fs::read(source.path()).unwrap(), body);
}

#[test]
fn test_same_name_replacement_with_new_id_triggers_fresh_get() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let cache_dir = TempDir::new().unwrap();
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
    assert_eq!(fs::read(replacement_source.path()).unwrap(), body);

    // The original entry is still keyed by its own ID and reused.
    download_asset(&agent(), &original, &cache, false).unwrap();
    assert_eq!(server.gets(), 2);
}

#[test]
fn test_interrupted_download_keeps_the_valid_entry() {
    let body = b"raw-release-bytes".to_vec();
    let good = Fixture::serve(body.clone());
    let cache_dir = TempDir::new().unwrap();
    let cache = test_cache(&cache_dir);

    let asset = make_asset(&good.url(), 301, "app.tar.gz", &body);
    let path = download_asset(&agent(), &asset, &cache, false).unwrap();
    assert_eq!(good.gets(), 1);
    let cached_path = path.path().to_path_buf();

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
    let cache_dir = TempDir::new().unwrap();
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
    assert_ne!(
        first.path(),
        second.path(),
        "each install gets its own temporary file"
    );
    assert_eq!(fs::read(first.path()).unwrap(), body);
}
