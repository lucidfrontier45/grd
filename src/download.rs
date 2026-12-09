use std::{
    io::{self, IsTerminal, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use indicatif::{ProgressBar, ProgressStyle};
use tempfile::NamedTempFile;
use ureq::Agent;

use crate::{cache::Cache, github::Asset};

/// Where the raw asset bytes came from for this install.
///
/// A cached file is persisted and reusable across runs; a temporary file backs
/// a single install when the cache cannot be trusted and is removed on drop.
#[derive(Debug)]
pub enum DownloadSource {
    Cached(PathBuf),
    Temporary(NamedTempFile),
}

impl DownloadSource {
    /// The on-disk path to read the asset from.
    pub fn path(&self) -> &Path {
        match self {
            Self::Cached(path) => path,
            Self::Temporary(file) => file.path(),
        }
    }
}

/// Ensure the raw bytes for `asset` are available, downloading them when
/// needed, and return the source to install from.
///
/// A cached entry whose size matches the asset metadata is reused unless
/// `force` is set. The response streams to a staging file and is published
/// atomically only once its size matches the asset metadata, so a failed or
/// interrupted download never leaves a partial entry or replaces a valid one —
/// even under `--force`. When the cache is untrusted the bytes go to a private
/// temporary file and are never cached.
pub fn download_asset(
    agent: &Agent,
    asset: &Asset,
    cache: &Cache,
    force: bool,
) -> Result<DownloadSource> {
    if !force && let Some(path) = cache.lookup(asset) {
        println!("Using cached asset '{}'", asset.name);
        return Ok(DownloadSource::Cached(path));
    }

    println!("Downloading...");
    let pb = progress_bar(asset.size)?;

    let mut response = agent
        .get(&asset.browser_download_url)
        .call()
        .context("Failed to download asset")?;
    let mut reader = response.body_mut().as_reader();

    let mut staging = cache.staging_file()?;
    let written = stream_to(&mut reader, staging.as_file_mut(), &pb)?;
    pb.finish_with_message("Downloaded");

    if written != asset.size {
        bail!(
            "downloaded {written} bytes but expected {} for '{}'",
            asset.size,
            asset.name
        );
    }

    if cache.is_trusted() {
        let path = cache.publish(staging, asset.id)?;
        Ok(DownloadSource::Cached(path))
    } else {
        Ok(DownloadSource::Temporary(staging))
    }
}

/// A progress bar for `total` bytes, or a hidden one when stderr is not a
/// terminal (piped output, tests).
fn progress_bar(total: u64) -> Result<ProgressBar> {
    if !std::io::stderr().is_terminal() {
        return Ok(ProgressBar::hidden());
    }
    let pb = ProgressBar::new(total);
    pb.set_style(
        ProgressStyle::with_template(
            "[{elapsed_precise}] {bar:40.cyan/blue} {bytes}/{total_bytes} ({eta})",
        )
        .context("Failed to create progress style")?
        .progress_chars("#>–"),
    );
    Ok(pb)
}

/// Copy the whole stream into `writer`, advancing `pb`, and return the number
/// of bytes written.
fn stream_to<R: Read>(
    reader: &mut R,
    writer: &mut impl io::Write,
    pb: &ProgressBar,
) -> Result<u64> {
    let mut buf = [0; 8192];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .context("Failed to read from download stream")?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&buf[..n])
            .context("Failed to write to the staging file")?;
        pb.inc(n as u64);
        total += n as u64;
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stream_to_counts_bytes() {
        let mut input: &[u8] = b"hello world";
        let mut output = Vec::new();
        let pb = ProgressBar::hidden();
        let written = stream_to(&mut input, &mut output, &pb).unwrap();
        assert_eq!(written, 11);
        assert_eq!(output, b"hello world");
    }
}
