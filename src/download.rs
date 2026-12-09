use std::{
    io::{self, IsTerminal, Read},
    path::PathBuf,
};

use anyhow::{Context, Result, bail};
use indicatif::{ProgressBar, ProgressStyle};
use tempfile::NamedTempFile;
use ureq::Agent;

use crate::{cache, github::Asset};

/// Ensure the raw bytes for `asset` are cached, downloading them when needed,
/// and return the path to the cached file.
///
/// A cached entry whose size matches the asset metadata is reused unless
/// `force` is set. The response is streamed to a staging file inside the cache
/// directory and published (atomically) only once its size matches the asset
/// metadata, so a failed or interrupted download never leaves a partial entry
/// or replaces a valid one — even under `--force`.
pub fn download_asset(agent: &Agent, asset: &Asset, force: bool) -> Result<PathBuf> {
    if !force
        && let Some(path) = cache::lookup(asset)
    {
        println!("Using cached asset '{}'", asset.name);
        return Ok(path);
    }

    cache::ensure_dir().context("Failed to create cache directory")?;

    println!("Downloading...");
    let pb = progress_bar(asset.size)?;

    let mut response = agent
        .get(&asset.browser_download_url)
        .call()
        .context("Failed to download asset")?;
    let mut reader = response.body_mut().as_reader();

    let mut staging =
        NamedTempFile::new_in(cache::cache_dir()).context("Failed to create staging file")?;
    let written = stream_to(&mut reader, staging.as_file_mut(), &pb)?;
    pb.finish_with_message("Downloaded");

    if written != asset.size {
        bail!(
            "downloaded {written} bytes but expected {} for '{}'",
            asset.size,
            asset.name
        );
    }

    let final_path = cache::cached_path(asset.id);
    staging
        .persist(&final_path)
        .with_context(|| format!("Failed to publish '{}' to the cache", asset.name))?;
    Ok(final_path)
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
fn stream_to<R: Read>(reader: &mut R, writer: &mut impl io::Write, pb: &ProgressBar) -> Result<u64> {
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
