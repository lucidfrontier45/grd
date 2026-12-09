//! Deterministic tests for the raw asset cache.
//!
//! A local HTTP fixture serves asset bytes and counts how many times the asset
//! body is fetched. Each test pins `GRD_CACHE_DIR` to an isolated directory, so
//! cache state never leaks between runs. The `env_lock` guard serializes tests
//! that mutate process-global environment variables.

use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use tempfile::TempDir;

use crate::{
    cache,
    config::configure_agent,
    download::download_asset,
    extract::extract_and_save,
    github::Asset,
    naming::Platform,
    state::env_lock,
};

/// Isolated cache directory for one test; removed on drop.
struct CacheDirGuard {
    _lock: MutexGuard<'static, ()>,
    dir: TempDir,
}

impl CacheDirGuard {
    fn new() -> Self {
        let lock = env_lock().lock().unwrap();
        let dir = TempDir::new().unwrap();
        // SAFETY: the guard holds `env_lock`, which serializes every test that
        // mutates GRD_CACHE_DIR or GRD_STATE_PATH.
        unsafe {
            std::env::set_var("GRD_CACHE_DIR", dir.path());
        }
        Self { _lock: lock, dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }
}

impl Drop for CacheDirGuard {
    fn drop(&mut self) {
        // SAFETY: the mutex guard held in this struct is still alive here, so
        // the environment update stays serialized.
        unsafe {
            std::env::remove_var("GRD_CACHE_DIR");
        }
    }
}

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

#[test]
fn test_second_download_reuses_the_cached_bytes() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let _cache = CacheDirGuard::new();
    let asset = make_asset(&server.url(), 101, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, false).unwrap();
    let second = download_asset(&agent(), &asset, false).unwrap();

    assert_eq!(server.gets(), 1, "the asset body must be fetched once");
    assert_eq!(first, second);
    assert_eq!(fs::read(&first).unwrap(), body);
}

#[test]
fn test_changed_destination_reuses_the_cached_bytes() {
    let body = zip_with_entry("app", b"binary-bytes");
    let server = Fixture::serve(body.clone());
    let _cache = CacheDirGuard::new();
    let asset = make_asset(&server.url(), 102, "app.zip", &body);

    let dest_a = TempDir::new().unwrap();
    let dest_b = TempDir::new().unwrap();

    for dest in [dest_a.path(), dest_b.path()] {
        let cached = download_asset(&agent(), &asset, false).unwrap();
        let written = extract(&cached, &asset.name, "app", dest, false);
        assert_eq!(written, "app");
        assert_eq!(fs::read(dest.join("app")).unwrap(), b"binary-bytes");
    }

    assert_eq!(server.gets(), 1, "reinstalling elsewhere must reuse the cache");
}

#[test]
fn test_deleted_output_reuses_the_cached_bytes() {
    let body = zip_with_entry("app", b"binary-bytes");
    let server = Fixture::serve(body.clone());
    let _cache = CacheDirGuard::new();
    let asset = make_asset(&server.url(), 103, "app.zip", &body);
    let dest = TempDir::new().unwrap();

    let cached = download_asset(&agent(), &asset, false).unwrap();
    extract(&cached, &asset.name, "app", dest.path(), false);
    fs::remove_file(dest.path().join("app")).unwrap();

    let cached_again = download_asset(&agent(), &asset, false).unwrap();
    extract(&cached_again, &asset.name, "app", dest.path(), false);

    assert!(dest.path().join("app").exists());
    assert_eq!(server.gets(), 1, "a re-install must reuse the cache");
}

#[test]
fn test_no_decompress_reuses_the_cached_bytes() {
    let body = zip_with_entry("app", b"binary-bytes");
    let server = Fixture::serve(body.clone());
    let _cache = CacheDirGuard::new();
    let asset = make_asset(&server.url(), 104, "app.zip", &body);

    let extracted_dir = TempDir::new().unwrap();
    let cached = download_asset(&agent(), &asset, false).unwrap();
    extract(&cached, &asset.name, "app", extracted_dir.path(), false);
    assert_eq!(
        fs::read(extracted_dir.path().join("app")).unwrap(),
        b"binary-bytes"
    );

    let raw_dir = TempDir::new().unwrap();
    let cached_again = download_asset(&agent(), &asset, false).unwrap();
    let written = extract(&cached_again, &asset.name, "app.zip", raw_dir.path(), true);

    assert_eq!(written, "app.zip");
    assert_eq!(
        fs::read(raw_dir.path().join("app.zip")).unwrap(),
        body,
        "--no-decompress copies the cached bytes verbatim"
    );
    assert_eq!(server.gets(), 1, "switching to --no-decompress must reuse the cache");
}

#[test]
fn test_force_redownloads_and_replaces_the_entry() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let _cache = CacheDirGuard::new();
    let asset = make_asset(&server.url(), 105, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, false).unwrap();
    assert_eq!(server.gets(), 1);

    let forced = download_asset(&agent(), &asset, true).unwrap();
    assert_eq!(server.gets(), 2, "--force must bypass the cache lookup");
    assert_eq!(forced, first);
    assert_eq!(fs::read(&forced).unwrap(), body);
}

#[test]
fn test_cache_eviction_triggers_a_new_download() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let guard = CacheDirGuard::new();
    let asset = make_asset(&server.url(), 106, "app.tar.gz", &body);

    let first = download_asset(&agent(), &asset, false).unwrap();
    assert_eq!(first.parent(), Some(guard.path()));
    assert_eq!(server.gets(), 1);

    fs::remove_file(&first).unwrap();
    let second = download_asset(&agent(), &asset, false).unwrap();
    assert_eq!(server.gets(), 2, "a removed entry is a cache miss");
    assert_eq!(fs::read(&second).unwrap(), body);
}

#[test]
fn test_wrong_size_entry_is_downloaded_again() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let guard = CacheDirGuard::new();
    let asset = make_asset(&server.url(), 107, "app.tar.gz", &body);

    fs::create_dir_all(guard.path()).unwrap();
    fs::write(cache::cached_path(asset.id), b"too-short").unwrap();

    let path = download_asset(&agent(), &asset, false).unwrap();
    assert_eq!(server.gets(), 1, "a wrong-size entry is a cache miss");
    assert_eq!(fs::read(&path).unwrap(), body);
}

#[test]
fn test_same_name_different_id_are_distinct_entries() {
    let body = b"raw-release-bytes".to_vec();
    let server = Fixture::serve(body.clone());
    let _cache = CacheDirGuard::new();

    let first = make_asset(&server.url(), 201, "app.tar.gz", &body);
    let replacement = make_asset(&server.url(), 202, "app.tar.gz", &body);

    download_asset(&agent(), &first, false).unwrap();
    let second_path = download_asset(&agent(), &replacement, false).unwrap();

    assert_eq!(
        server.gets(),
        2,
        "a replacement under the same name has a different ID and must not reuse the entry"
    );
    assert_ne!(cache::cached_path(first.id), cache::cached_path(replacement.id));
    assert_eq!(fs::read(&second_path).unwrap(), body);

    // The original entry is still keyed by its own ID and reused.
    download_asset(&agent(), &first, false).unwrap();
    assert_eq!(server.gets(), 2);
}

#[test]
fn test_interrupted_download_keeps_the_valid_entry() {
    let body = b"raw-release-bytes".to_vec();
    let good = Fixture::serve(body.clone());
    let _cache = CacheDirGuard::new();

    let asset = make_asset(&good.url(), 301, "app.tar.gz", &body);
    let path = download_asset(&agent(), &asset, false).unwrap();
    assert_eq!(good.gets(), 1);

    // A truncated transfer must fail without replacing the valid entry.
    let truncated = Fixture::serve_truncated(body.clone(), Some(body.len() / 2));
    let interrupted = make_asset(&truncated.url(), 301, "app.tar.gz", &body);
    let err = download_asset(&agent(), &interrupted, true).unwrap_err();
    assert!(
        err.to_string().contains("expected"),
        "size mismatch must be reported: {err}"
    );
    assert_eq!(truncated.gets(), 1);
    assert_eq!(
        fs::read(&path).unwrap(),
        body,
        "a failed download must not replace a valid entry"
    );
}

#[test]
fn test_interrupted_download_publishes_no_entry() {
    let body = b"raw-release-bytes".to_vec();
    let truncated = Fixture::serve_truncated(body.clone(), Some(body.len() / 2));
    let _cache = CacheDirGuard::new();

    let asset = make_asset(&truncated.url(), 302, "app.tar.gz", &body);
    let err = download_asset(&agent(), &asset, false).unwrap_err();
    assert!(
        err.to_string().contains("expected"),
        "size mismatch must be reported: {err}"
    );

    assert!(
        !cache::cached_path(asset.id).exists(),
        "an interrupted download must not publish a partial entry"
    );
}
