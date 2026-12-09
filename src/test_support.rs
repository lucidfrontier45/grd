use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// Some Windows runners use a shared temp root. Put cache fixtures directly
/// under the user profile there, so they exercise actual ACL verification.
pub fn cache_workspace() -> tempfile::TempDir {
    #[cfg(windows)]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        return tempfile::tempdir_in(profile).expect("create user-owned cache workspace");
    }
    tempfile::tempdir().expect("create cache workspace")
}

/// A local HTTP server that serves `body` at `/asset` and counts the GETs.
pub struct Fixture {
    port: u16,
    gets: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Fixture {
    pub fn serve(body: Vec<u8>) -> Self {
        Self::serve_truncated(body, None)
    }

    /// Serve only the first `truncate_at` bytes while keeping the asset's
    /// advertised size, modelling an interrupted transfer.
    pub fn serve_truncated(body: Vec<u8>, truncate_at: Option<usize>) -> Self {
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

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/asset", self.port)
    }

    pub fn gets(&self) -> usize {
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

/// Build a single-entry `.zip` holding `content`.
pub fn zip_with_entry(entry: &str, content: &[u8]) -> Vec<u8> {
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
