# Domain Glossary

## Platform

A combination of **Operating System** and **Architecture** that identifies a target environment.

### Operating System (OS)
The target OS for a binary asset. Supported values:

| Canonical | Aliases |
|-----------|---------|
| `linux`   | — |
| `macos`   | — |
| `windows` | `win`, `win32`, `win64` |

### Architecture (Arch)
The target CPU architecture for a binary asset. Supported values:

| Canonical | Aliases |
|-----------|---------|
| `x86_64`  | `amd64`, `x64` |
| `aarch64` | `arm64` |
| `loong64` | `loongarch64` |

### Default Architecture
When an asset filename contains an OS indicator but **no explicit architecture**, `grd` assumes one:

| OS      | Default Arch | Rationale |
|---------|-------------|-----------|
| linux   | `x86_64`    | Dominant in server/desktop Linux |
| macos   | `aarch64`   | Apple Silicon is now default for macOS releases |
| windows | `x86_64`    | Dominant in Windows ecosystems |

This avoids false negatives for projects that omit the arch from asset names (common when only one arch is shipped).

An asset that **does** contain an explicit arch pattern (e.g. `x86_64`, `aarch64`, `arm64`, `loong64`, `i386`, `armv7`) is always matched against its stated arch; the default-arch fallback only applies when no arch pattern is detected.

### Known Architecture Patterns
Release filenames commonly embed any of these substrings, which `has_explicit_arch_pattern` recognizes so that the default-arch fallback does not falsely match assets built for other architectures:

- `x86_64`, `amd64`, `x64`, `aarch64`, `arm64`, `loong64`, `loongarch64`
- `i686`, `i386`, `x86` (32-bit x86)
- `armhf`, `armv7` (32-bit ARM)
- bare `arm` token and `gnueabi`/`musleabi` triples (e.g. `arm-unknown-linux-gnueabihf`, `arm-unknown-linux-musleabihf` — the naming sharkdp/fd uses for 32-bit ARM)
- `riscv64`, `riscv32` (RISC-V)
- `ppc64le`, `ppc64`, `powerpc` (PowerPC)
- `s390x` (IBM Z)
- `mips64`, `mips` (MIPS)
- `win64`, `win32` (Windows-platform-derived)

## Asset
A downloadable file in a GitHub Release. Each asset has:
- `name` – filename (e.g. `app-linux-x86_64.tar.gz`)
- `browser_download_url` – download URL
- `size` – bytes

## Selection
The result of matching assets against a target OS + arch:

| Variant    | Meaning |
|------------|---------|
| `Exact`    | Exactly one match |
| `Multiple` | More than one match; user must select |
| `None`     | No match found |

## Version Cache
Persistent state at `~/.grd/state.toml` keyed by `"owner/repo"`, recording the last-downloaded version to skip re-downloads.

Paths kept in the cache (the install destination and the default install directory) must be valid UTF-8, because the cache is TOML. A path whose bytes are not valid UTF-8 is rejected at the boundary instead of being stored lossily — a lossy rendering (U+FFFD) would point later installs at a different directory.

## Extension Filter
A default allowlist applied to asset names **before** OS/arch scoring, so non-binary artifacts (checksums, signatures, license files, manifests, package formats like `.dmg`/`.deb`/`.rpm`) never reach selection.

| Aspect | Behavior |
|--------|----------|
| Allowlist | `.exe`, `.zip`, `.tar.gz`, `.tgz`, `.tar.xz` (case-insensitive) |
| Always allowed | Files with no extension, and version-literal tails (e.g. `app-1.2.3`, `cli-rc1`) |
| Filter scope | Selection only — extraction pipeline still only knows the 5 allowlisted formats |
| Opt-out | `--no-ext-filter` (disables the filter; previous behavior restored) |

## Include Filter
A filter requiring every selected asset name to contain all given keywords, applied **before** OS/arch scoring in every selection mode.

| Aspect | Behavior |
|--------|----------|
| Matching | Case-insensitive substring; every comma-separated word must match (AND) |
| Scope | Asset selection only — archive entry lookup (`--bin-name`) is unaffected |
| Modes | Default, `--select`, `--select-all` |
| Conflict | Rejected at startup when any `--exclude` word is a substring of any `--include` word |

## Format Preference
A format-based tie-break applied **after** the primary OS/arch/musl score: among assets sharing the top score, a lone `.zip` is selected. It ranks `.zip` above `.tar.gz`, `.tgz`, `.tar.xz`, and `.exe`, on every OS.

| Aspect | Behavior |
|--------|----------|
| Scope | Tie-break only — never outranks a better OS/arch/musl score |
| Preferred | `.zip` over `.tar.gz` / `.tgz` / `.tar.xz` / `.exe` |
| Interaction | musl `.tar.gz` still beats glibc `.zip`; precise `.tar.gz` still beats vague `.zip` |
| Unchanged | `.tar.gz` vs `.tar.xz` (no zip) still yields `Multiple` |
| Opt-out | `--exclude zip` |

## Binary Name
The filename of an installed executable. It resolves independently of **which** archive entry gets extracted, in this precedence order:

| Aspect | Behavior |
|--------|----------|
| `--rename` | Output filename only — does not change which archive entry is extracted |
| `--bin-name` | Selects the archive entry, and names the output when `--rename` is absent |
| Default | Repository basename (`grd owner/fd` → `fd`) |
| Windows | A trailing `.exe` is stripped then re-appended, so `--rename fd.exe` and `--rename fd` agree |
| `--no-decompress` | No extraction happens; the output is the asset name unless `--rename` is given |
| Bare asset | A release that ships the binary directly, without an archive, is named after the lookup name too |
| Containment | `--rename` rejects empty values and any `/`, `\`, or `..` — `dest.join(name)` would otherwise escape the destination. `--bin-name` may contain a path (`pkg/bin/app`); only its last component becomes the installed filename |
| Recorded as | `binary` in `state.toml`, so `remove` / `info` locate custom-named installs |

The archive entry is never parsed for a platform suffix: the installed name comes
from the lookup name, not from the entry's own filename.

## Archive Entry Lookup
Which entry inside a downloaded archive is extracted. Two rules, in order:

| Aspect | Behavior |
|--------|----------|
| Exact match | The entry path ends with the lookup name at a path-component boundary (`pi` matches `pi-bolt-linux-x64/pi`, never `LICENSE.pi`) |
| Platform suffix | Otherwise the entry's basename starts with the lookup name: `app-bin` matches `app-bin-linux-x64`. Candidates are ranked with the same OS/arch/musl score used for assets; the best one wins, a tie is an error |
| Qualification | A suffixed candidate must name the target OS or carry a `-`/`_` tag, so `pi` never matches `pilot` |
| Windows | A trailing `.exe` is ignored while matching (`fd` finds `fd.exe`) |
| Saved as | The lookup name, never the entry's own filename |

