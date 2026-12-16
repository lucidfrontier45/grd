# Plan: Add `--include` keyword asset filter

## Goal

Add an `--include` keyword filter so asset selection only considers release assets
whose names contain every specified keyword, resolving issue #42 where
`grd dmtrKovalenko/fff` picks `fff-c-x86_64-pc-windows-msvc.zip` instead of
`fff-mcp-x86_64-pc-windows-msvc.exe`.

## Background

Issue #42 reports that on `dmtrKovalenko/fff` v0.12.1 (Windows/x86_64)
`fff-c-x86_64-pc-windows-msvc.zip`, `fff-c-x86_64-pc-windows-msvc.tar.gz`, and
`fff-mcp-x86_64-pc-windows-msvc.exe` all tie on the OS/arch score; the `.zip`
format tie-break then picks the `fff-c` zip. The issue proposes a "must keyword"
filter; we expose it as `--include`. `--exclude` already exists as a
case-insensitive substring filter applied before scoring (`is_blacklisted` inside
`passes_static_filters`), so `--include` is its positive counterpart.

Decisions confirmed:

- `--include <KEYWORDS>`: comma-separated, case-insensitive substring match, all
  words required (AND).
- Applied as a hard static filter in all modes (`Default`, `--select`,
  `--select-all`).
- Asset selection only — archive entry lookup (`--bin-name`) is untouched.
- Reject at startup when any `--exclude` word is a substring of any `--include`
  word (that guarantees zero matches).

## Approach

1. **CLI (`src/cli.rs`)**: Add `include: Option<String>` with
   `#[arg(long, value_name = "KEYWORDS")]` to `Args`, documented as requiring
   every comma-separated keyword in the chosen asset name.
2. **Parsing and validation (`src/asset.rs`)**:
   - Generalize the comma-splitting logic into a helper (trim, lowercase, drop
     empty segments) shared by `parse_blacklist` and the new include-word parser;
     reject an `--include` value that yields zero usable words so it can't
     silently become a no-op.
   - Add `validate_filter_conflicts(include: Option<&str>, exclude: Option<&str>) -> Result<()>`
     that bails when any exclude word is contained in any include word, naming
     the offending pair. Call it early in `main` so conflicts fail before any
     network/state work.
3. **Static filter (`src/asset.rs`)**:
   - Add `has_all_included_words(name, include_words)`
     (`include_words.iter().all(|w| name.contains(w))`) and extend
     `passes_static_filters` to require it. Both `collect_matches` and
     `interactive_select` funnel through `passes_static_filters`, covering all
     three selection modes and composing with `--exclude` and the extension
     allowlist.
   - Thread the include words through `select_asset`, `resolve_candidates`,
     `find_asset`, `select_default`, `select_filtered`,
     `select_interactive_all`, `interactive_select`, `collect_matches`, and
     `is_candidate`. Consider bundling parsed filter state (`exclude`,
     `include`, `no_ext_filter`) in a small struct to keep parameter lists
     manageable.
4. **Wiring (`src/main.rs`)**: Pass `args.include.as_deref()` into
   `asset::select_asset` in `pick_asset`; call `validate_filter_conflicts`
   during startup. No changes to `extract.rs`.
5. **Tests (`src/asset.rs` inline tests, `src/cli.rs` clap parse test,
   `src/tests.rs` real-repo regression)**:
   - Issue regression: fff v0.12.1 Windows asset list with `--include fff-mcp` on
     `windows`/`x86_64` selects `fff-mcp-x86_64-pc-windows-msvc.exe` instead of
     the zip.
   - AND semantics: `fff,mcp` matches, `fff,missing` yields `Selection::None`.
   - Case-insensitive matching.
   - Include filter active in the shared static-filter path used by all modes
     (assert via `collect_matches`/`resolve_candidates`, since interactive modes
     bail without a TTY).
   - Conflict validation: `include=fff-mcp, exclude=mcp` errors;
     `include=mcp, exclude=fff-mcp` is allowed; exact duplicates error.
   - Combined `--include` + `--exclude` still excludes matching assets;
     `--include` with no matching assets reports the existing no-match error.
6. **Docs**: Document `--include` and its conflict rule in `README.md` (Options
   list plus a short section near Extension Filter) and add a matching entry to
   `CONTEXT.md`.
7. **Verification**: Run the AGENTS.md sequence — `cargo check -q`,
   `cargo test -q`, `cargo clippy -q --fix --allow-dirty`,
   `cargo clippy -q -- -D warnings`.

## Trade-offs

- **Hard filter before scoring vs. score bonus**: Rejected scoring because the
  issue explicitly asks to enforce only assets with the specified keyword; a
  bonus could still pick a `fff-c` asset when no keyword-matching asset exists.
- **Substring vs. token-boundary matching**: Chose substring to mirror
  `--exclude`; boundary matching would be a separate feature.
- **Conflict check `exclude ⊆ include` vs. exact duplicates only**: Rejected
  exact-only because `--exclude mcp` under `--include fff-mcp` can never match
  anything; rejecting early gives a clear error instead of "no matching asset".
- **Applying in all modes**: Rejected default-only because hidden include-filtered
  assets in `--select-all` would contradict "enforce only assets with the
  keyword".
- **No archive-entry changes**: Keeps `--bin-name` lookup independent and matches
  the issue scope.

## Open questions

None. (Empty `--include` segments are dropped; an `--include` argument with no
usable words is treated as an error.)

## Next step

Add the `--include` field to `Args` in `src/cli.rs`, then implement
parsing/conflict validation and extend `passes_static_filters` in `src/asset.rs`.
