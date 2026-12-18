<img src="./logo.png" width="500" alt="Logo">

GitHub Release Downloader

A command-line tool to download and install binaries from GitHub releases.

## Installation

### From crates.io

If published on crates.io:

```bash
cargo install grd
```

### From source

Ensure you have Rust installed, then:

```bash
cargo install --path .
```

### Prebuilt binaries

Download from [releases](https://github.com/lucidfrontier45/grd/releases).

### Docker

Use `grd` inside another Docker container.

```Dockerfile
COPY --from=ghcr.io/lucidfrontier45/grd:latest /bin/grd /bin/grd
```

## Usage

Download the latest release of a repository:

### Authentication

To avoid GitHub API rate limits (60 requests/hour unauthenticated vs 5000/hour authenticated), you can configure a GitHub Personal Access Token (PAT):

**Using environment variables:**

```bash
export GITHUB_PAT=your_token_here
# or
export GITHUB_TOKEN=your_token_here
```

**Using an env file:**

`grd` never loads an env file automatically. Pass one explicitly with
`--env-file`; the file uses dotenv-style `KEY=value` lines (see
[`.env.example`](.env.example)):

```bash
grd --env-file .env owner/repo
```

Variables that are already set in the environment are **not** overridden. The
`GITHUB_PAT` variable takes precedence over `GITHUB_TOKEN`.

**Using the settings file:**

Store the token persistently with the [`config`](#config) subcommand:

```bash
# Token read from stdin — keeps it out of shell history and process listings:
echo "your_token_here" | grd config github_pat set
# or paste interactively:
grd config github_pat set
# or pass it directly (lands in shell history and is visible in process listings):
grd config github_pat set your_token_here

grd config github_pat unset
```

The token is stored in plaintext in `~/.grd/state.toml` (owner-readable only
on Unix). Environment variables (`GITHUB_PAT`, then `GITHUB_TOKEN`) take
precedence over the stored value.

## Subcommands

### `register`

Set a default install directory for future downloads (persisted in state cache):

```bash
grd register /usr/local/bin
```

Equivalent to `grd config install_dir set /usr/local/bin`; clear it again with
`grd config install_dir unset`.

### `info`

Show detailed information about an installed package (from cache):

```bash
grd info owner/repo
```

Output format is machine-parseable key=value pairs separated by semicolons:
```
repo=owner/repo;tag=v1.0.0;asset=app-linux-x86_64.tar.gz;destination=/usr/local/bin;binary=/usr/local/bin/app;binary_exists=true
```

### `remove`

Remove an installed package and its state cache entry:

```bash
grd remove owner/repo
```

### `list-installed`

List all previously installed packages (from cache):

```bash
grd list-installed
```

### `list-platform`

List supported platform targets (OS/arch combinations):

```bash
grd list-platform
```

### `config`

Manage settings persisted in the state file (`~/.grd/state.toml`):

```bash
# Store a GitHub PAT (used when GITHUB_PAT/GITHUB_TOKEN is not set)
echo "your_token_here" | grd config github_pat set

# Remove the stored GitHub PAT
grd config github_pat unset

# Set the default install directory (same as `grd register <path>`)
grd config install_dir set /usr/local/bin

# Remove the stored default install directory
grd config install_dir unset
```

Passing the token as a direct argument is also supported, but it lands in
shell history and is briefly visible in process listings; piping it via stdin
is safer.

## Basic Commands

Download the latest release of a repository:

```bash
grd owner/repo
```

Download a specific version:

```bash
grd owner/repo --tag v1.0.0
```

List available versions:

```bash
grd owner/repo --list
```

List all previously installed packages (from cache):

```bash
grd list-installed
```

List supported platform targets:

```bash
grd list-platform
```

Specify destination directory:

```bash
grd owner/repo --destination /usr/local/bin
```

Download for a specific platform (explicit OS/arch):

```bash
grd owner/repo --os linux --arch aarch64 # arm64 is also accepted
grd owner/repo --os windows --arch x86_64 # amd64 and x64 are also accepted
```

Download without decompressing/extracting:

```bash
grd owner/repo --no-decompress
```

Disable the default extension allowlist (see [Extension Filter](#extension-filter) below):

```bash
grd owner/repo --no-ext-filter
```



## Raw Asset Cache

`grd` keeps the unextracted bytes of each downloaded release asset so the same
asset is not downloaded twice. Entries are keyed by GitHub's asset ID, not by
filename or tag, so a replacement uploaded under the same name is treated as a
distinct asset.

The cache lives in a per-user private directory:

- On Linux, an `XDG_RUNTIME_DIR` when set, else a private temp root; on macOS
  and Windows the per-user temp directory is used, with a `grd-cache` child.
- When only a shared temp root is available, `grd` creates a private directory
  with a random name atomically (forced to owner-only on Unix) and records its
  path in `~/.grd/state.toml` so later runs reuse it. `GRD_CACHE_DIR` overrides
  the location.
- On Unix, the cache is created with owner-only permissions and `grd`
  verifies its ownership, permissions, and parent directories. On Windows,
  `grd` checks the actual owners and ACLs of the cache and its parents; being
  under the user profile alone is not sufficient. When these checks fail,
  `grd` installs from an anonymous temporary file instead of reusing or
  publishing a cache entry.

- **When it is used**: the cache is consulted only after the release and asset
  have been selected. A cached file is reused when it still exists and its size
  matches the asset metadata; anything else falls back to a fresh download.
- **What it enables**: reinstalling into a new `--destination`, re-running after
  the installed binary was deleted, and switching to `--no-decompress` all reuse
  the cached bytes without downloading the asset again. With `--no-decompress`
  the bytes are copied to the output path; the cache entry is left untouched.
- **Temporary**: the cache is not managed by `grd`. It has no expiry or size
  limit, so entries accumulate until the OS or you remove them. A removed entry
  is simply a cache miss.
- **Bypass**: `--force` skips both the install shortcut and the cache lookup and
  downloads the asset again. The cached copy is replaced only once the new
  download completes with the expected size, so an interrupted or failed
  download never leaves a partial entry or overwrites a valid one.

The install shortcut (see [Version Cache](#version-cache)) is independent: when
no installation work is needed, `grd` exits without touching the raw cache or
downloading anything.

## Extension Filter

To avoid matching non-binary artifacts (checksums, signatures, license files,
manifests, package formats like `.dmg`/`.deb`/`.rpm`), `grd` applies a default
allowlist to asset names before OS/arch scoring.

**Default allowlist** (case-insensitive):

- `.exe`
- `.zip`
- `.tar.gz`
- `.tgz`
- `.tar.xz`

**Always allowed**, regardless of allowlist:

- Assets with **no extension** (e.g. `LICENSE`, `README`, `app`).
- Assets whose trailing dot-segments are **version literals** (e.g. `app-1.2.3`,
  `cli-rc1`, `myapp-v2.0.0-linux-x86_64`). A trailing segment counts as a
  version literal iff it contains at least one non-letter character; pure-letter
  segments (`gz`, `zip`, `dmg`, …) are always treated as extensions.

**Behavior change**: assets with `.dmg`, `.deb`, `.rpm`, `.pkg`, `.msi`,
`.AppImage`, `.sha256`, `.sig`, `.asc`, `.txt`, `.json`, `.yaml`, `.blockmap`,
`.pdb`, `.map`, `.wasm`, etc. no longer match by default — even when their
filename embeds OS/arch tokens. For example, `app-linux-x86_64.tar.gz.sha256`
is **filtered out** under the default behavior.

**Opt-out with `--no-ext-filter`**: a full opt-out (not a partial filter). All
extensions pass through to OS/arch scoring. With `--no-ext-filter`, the same
`app-linux-x86_64.tar.gz.sha256` asset would be kept as a candidate because it
contains `linux` + `x86_64`, yielding `Selection::Multiple` rather than `Exact`.

```bash
grd owner/repo --no-ext-filter
```

Note: `--no-ext-filter` only affects asset selection. The download/extraction
pipeline still only knows the 5 allowlisted formats above; selecting an
unrecognized format is the user's explicit opt-in.

## Include Filter

Use `--include` to require every selected asset name to contain all given
keywords (comma-separated, case-insensitive substring match):

```bash
grd dmtrKovalenko/fff --include fff-mcp
```

The filter is applied before OS/arch scoring and in all selection modes
(including `--select` and `--select-all`). It only affects asset selection;
archive entry lookup via `--bin-name` is unchanged. If an `--exclude` word is
a substring of an `--include` word, `grd` rejects the combination at startup
because no asset could satisfy both.

## libc Preference

On Linux targets, when a release ships both a glibc (`gnu`) and a musl asset for
the same architecture, `grd` picks the musl build. Musl binaries are statically
linked against musl libc and tend to run on more Linux distributions than glibc
builds do. Musl assets get a +1 scoring bonus on Linux only — Windows and macOS
scores are untouched.

The glibc asset stays visible under `--select`, listed just below the musl one:

```bash
grd owner/repo --select
```

**Opt-out with `--exclude`**: use `--exclude musl` to select the glibc build (and
`--exclude gnu` to be explicit about wanting musl). Exclusion is applied before
scoring, so it always wins over the preference. Matching is substring-based, so
`--exclude musl` also drops `musleabi`-named assets.

## Format Preference

When a release ships several assets that are tied on the primary OS/arch/musl
score, `grd` prefers the `.zip` archive. This applies on every OS and only breaks
genuine ties: an asset with a better platform match still wins. In particular, a
precisely-named `.tar.gz` (e.g. `app-x86_64-linux.tar.gz`) beats a vague `.zip`
(e.g. `app-linux.zip`), and a Linux musl `.tar.gz` still beats a glibc `.zip`
(see [libc Preference](#libc-preference)).

The preference ranks `.zip` above `.tar.gz`, `.tgz`, `.tar.xz`, and `.exe`. When
a tie contains no `.zip` — or more than one — the candidates remain tied and `grd`
still prints the matching list instead of guessing.

**Opt-out with `--exclude zip`**: exclusion is applied before scoring, so it
always wins over the preference and forces a tar/`.exe` asset:

```bash
grd owner/repo --exclude zip
```

## Version Resolution

With no `--tag`, `grd` never trusts GitHub's owner-controlled "Latest"
label blindly, but it also avoids walking a repository's entire release
list (which is slow on projects that publish nightly builds). Resolution is
cheapest-first:

1. **Latest-label hint**: the owner-marked release from `/releases/latest`
   (one request). It is accepted only when it is stable, belongs to the
   installed tag family and is not older than the installed version; when it
   claims to be a newer version, GitHub's compare API must additionally
   confirm that its tag is ahead of the installed one in git history. A tag
   the compare API contradicts is excluded from the fallback scan as well.
2. **Bounded release scan**: the release list is walked newest-first and the
   walk stops once `stable_scan_limit` stable releases have been seen. The
   newest stable release in the installed tag family wins (across all
   families for a fresh install). If the family has no stable release inside
   that window, `grd` errors instead of silently switching release streams.

`stable_scan_limit` lives in `~/.grd/state.toml` and defaults to `20`:

```toml
stable_scan_limit = 20
```

Raise it for repositories where the newest releases of your installed
version stream sit behind many newer releases of other streams.

## Version Cache

To avoid redundant downloads, `grd` caches the last-downloaded release version per
repository in `~/.grd/state.toml`:

- **When checked**: On every run *without* `--tag` or `--force`.
- **Conditions for a hit**: The recorded install must describe exactly this
  request — the GitHub asset ID, destination directory, output filename, and
  whether the result was extracted or saved raw (`--no-decompress`) — **and** the
  output file must still exist on disk. Entries written by older versions lack
  the asset ID and raw flag, so they never hit: the next install re-checks the
  output, refreshes the record, and reuses the raw cache when it can.
- **On hit**: Prints `Already at <asset> version <tag>` and exits without downloading.
- **On miss or not checked**: Proceeds to download, then updates the cache.
- **Bypass**: Use `--force` to skip the cache and force a fresh download.
- **Fault-tolerant**: A missing, corrupt, or unwritable cache file never blocks the
  download — warnings are printed to stderr and execution continues.
- **Format**: TOML keyed by `"owner/repo"`:
  ```toml
  [versions]
  "owner/repo" = { tag = "v1.0.0", asset = "app-linux-x86_64.tar.gz", asset_id = 123456789, destination = "/usr/local/bin", binary = "app", raw = false }
  ```
  - `asset_id` records the GitHub asset ID that was installed.
  - `destination` is mandatory and records where the binary was installed.
  - `binary` records the installed filename (e.g. `fd.exe` on Windows). Entries written before `--rename` existed omit it; `grd remove` and `grd info` then fall back to the repo basename.
  - `raw` records whether the asset was saved raw (`--no-decompress`) rather than extracted.
  - An optional `default_install_dir` at the top level may be set via `grd register <path>`. When `--destination` is not passed, newly downloaded releases use this path.
  - An optional `cache_dir` at the top level records a private raw-asset cache directory created under a shared temp root.
  - An optional `stable_scan_limit` at the top level bounds the release-list walk used to resolve "latest" (see [Version Resolution](#version-resolution)); invalid values (below 1, negative, non-integer) fall back to the default of 20 instead of corrupting the state file.
  - Paths kept in the state file must be valid UTF-8, because the file itself is TOML. A `--destination` or a registered install directory whose bytes are not valid UTF-8 is rejected with an error instead of being stored mangled, which would point later installs at a different directory.

## Options

- `repo`: GitHub repository (owner/repo)
- `--tag`: Specific version tag (defaults to latest)
- `list-installed`: List all previously downloaded releases from the local cache
- `list-platform`: Display supported OS/architecture combinations
- `--list`: List available releases
- `--destination`: Destination directory (default: current directory)
- `--bin-name`: The name of the binary to install (default: repo basename). It names the installed file — `app-bin`, or `app-bin.exe` on Windows — unless `--rename` is given, and it selects the archive entry: an exact match wins, while a platform-suffixed entry matches too (`app-bin` finds `app-bin-linux-x64` or `app-bin-windows-x64.exe`), with the best platform match winning when the archive holds several. A release that ships the binary directly, without an archive, is named after it as well.
- `--rename`: Install the extracted executable under a different filename. Does not change which file is picked from the archive, so `grd owner/prj --bin-name exe1 --rename exe2` extracts `exe1` and writes `exe2`. Also applies with `--no-decompress`.
- `--select`: Force manual selection from filtered (OS/arch-matched) candidates
- `--select-all`: Force manual selection from all available assets (ignores OS/arch filter)
- `--include`: Comma-separated keywords every selected asset name must contain (case-insensitive)
- `--exclude`: Comma-separated words to exclude from asset matching
- `--no-decompress`: Save downloaded file without decompressing/extracting it
- `--no-ext-filter`: Disable the default extension allowlist (see Extension Filter below)
- `--force`: Skip the version cache check and the raw asset cache, forcing a fresh download.
- `--dry-run`: Simulate installation without downloading. Resolves the release and asset, reports what would happen (e.g., `[dry-run] would install 'grd' to /usr/local/bin`), and exits without downloading, extracting, creating directories, or writing state. Never prompts; ignores `--force`.

- `-y / --yes`: Skip the upgrade confirmation prompt.
- `--os`: Target OS (windows, macos, linux). Defaults to auto-detection.
- `--arch`: Target architecture (x86_64, aarch64, loong64, amd64, x64, arm64, loongarch64). Defaults to auto-detection. Aliases: amd64 and x64 → x86_64; arm64 → aarch64; loongarch64 → loong64.
- `--env-file FILE`: Load environment variables (e.g. `GITHUB_PAT`) from a dotenv-style file before running. No env file is loaded when the option is absent, and variables that are already set in the environment are not overridden.

When default asset matching finds multiple candidates, `grd` prints matching assets and exits non-zero. Use filters or `--select` to choose interactively.

Remaining ties are genuine ambiguity — for example two assets of the same score and arch that differ only by extension. A `gnu`/`musl` pair on Linux is **not** a tie any more: the musl asset wins (see [libc Preference](#libc-preference)).

## Testing

The test suite automatically loads a `testing.env` file from the crate root
when it exists (`cargo test` runs with the crate root as the working
directory). Copy the template and fill in your token:

```bash
cp testing.env.example testing.env
```

`testing.env` is gitignored and is only ever read by the test suite — the
`grd` binary itself never loads an env file implicitly. Variables from the file
are used for `GITHUB_PAT`/`GITHUB_TOKEN` only when they are not already set in
the environment.

## Building

```bash
cargo clippy
cargo test
cargo build --release
```

## Git hooks

Set up a local git hook to run checks automatically using `pre-commit`.

- Install `pre-commit` (recommended: `pip`; or use `uv` if you manage tools that way):

```bash
# with pip (user install)
pip install --user pre-commit

# with uv (if you use `uv` to manage tools)
uv tool install pre-commit
```

- Install the git hook into this repository (generates the hook script under `.git/hooks`):

```bash
pre-commit install
```

- (Optional) Run all configured hooks once across the repo:

```bash
pre-commit run --all-files
```

This ensures linters and formatters configured in `.pre-commit-config.yaml` run automatically on commit.
