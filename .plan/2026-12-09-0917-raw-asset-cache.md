# Cache raw release assets in the OS temporary directory

## Goal

Avoid downloading the same GitHub release asset again by caching its unextracted bytes in the OS temporary directory, regardless of file size.

## Background

Today, small downloads are held in memory and large downloads use temporary files that do not survive the command. The install state can skip an already installed release, but it cannot reuse the raw asset when the output is missing, the destination changes, or the user switches to `--no-decompress`. Keep the raw asset cache separate from install state. Release metadata is still fetched normally; this is not an offline mode.

## Approach

1. **Look up the asset in a per-user cache.** Add the GitHub asset ID to the release metadata model and use it as the cache key under a `grd`-specific directory in the OS temporary directory. Do not key by filename or tag: a replacement uploaded under the same name has a different asset ID. Only look up the cache after normal release resolution and asset selection. Reuse an entry only if it is a regular file and its size matches the asset metadata.
2. **Publish only complete downloads.** Stream the response to a staging file in the cache directory and verify its size before atomically publishing it. A missing or wrong-size entry triggers a new download. `--force` bypasses both the existing install shortcut and the raw cache lookup, replacing the cached copy only after the new download succeeds. An interrupted or failed download must not publish a partial entry or replace a valid one.
3. **Use a disk-backed source for installation.** Read archives directly from the cached file and reopen it when extraction needs a second pass. With `--no-decompress`, copy the cached bytes to the resolved output path without moving or modifying the cache entry. Remove `--memory-limit` and its `-m` alias, the in-memory download path, and the corresponding README documentation. Document the cache location, its temporary nature, and the `--force` behavior. Use existing dependencies.
4. **Verify behavior with deterministic tests.** Use an isolated cache and a local HTTP fixture to count asset-body GETs. Verify that changing destinations, deleting the installed output, or switching to `--no-decompress` reuses the cached bytes without another asset GET. Cover `--force`, cache eviction, wrong-size entries, same-name assets with different IDs, and interrupted downloads. Keep tests under `src/`. Run `cargo check -q`, `cargo test -q`, `cargo clippy -q --fix --allow-dirty`, then `cargo clippy -q -- -D warnings`; fix failures and restart from the first check.

## Trade-offs

- Small assets incur disk I/O, but their bytes can be reused across invocations without holding the whole download in RAM. The former memory-only path cannot provide that reuse.
- The cache has no `grd`-managed expiry or size limit. This avoids adding a cleanup policy, but cache entries can accumulate until the OS or user removes them. Eviction is treated as a cache miss.
- The existing install-state shortcut remains separate: when no installation work is needed, `grd` does not download an asset just to fill the raw cache.

## Open questions

None.

## Next step

Once implementation is explicitly requested, add the GitHub asset ID to the metadata model and start with a test proving that a second install can reuse the raw asset without a second asset GET.
