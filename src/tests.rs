use std::{
    env,
    path::{Path, PathBuf},
};

use clap::Parser;
use tempfile::TempDir;

use crate::{
    asset::{Selection, find_asset},
    cache::Cache,
    cli::{Args, Command},
    config::{configure_agent, get_auth_token, resolve_auth_token},
    download::download_asset,
    extract::extract_and_save,
    github::fetch_release_info,
    naming,
    state::State,
    test_support::cache_workspace,
};

#[test]
fn test_select_asset_from_real_repo() {
    let ua = format!("lucidfrontier45/grd-{}", env!("CARGO_PKG_VERSION"));
    let token = get_auth_token(None);
    let agent = configure_agent(&ua, token.as_deref());

    let release = fetch_release_info(&agent, "BurntSushi/ripgrep", Some("15.1.0")).unwrap();
    let os = env::consts::OS;
    let arch = env::consts::ARCH;

    match find_asset(&release.assets, os, arch, None, None, false).unwrap() {
        Selection::Exact(asset) => println!("Selected asset for {}-{}: {}", os, arch, asset.name),
        Selection::Multiple(matches) => println!("{} matches for {}-{}", matches.len(), os, arch),
        Selection::None => println!("No match for {}-{}", os, arch),
    }
}

/// Upgrade resolution accepts the owner-latest hint when it is a stable
/// release newer than the cached install in the same tag family and the
/// compare API confirms it is ahead — one or two requests instead of a
/// release-list walk.
#[test]
fn test_fetch_upgrade_release_accepts_verified_hint() {
    let ua = format!("lucidfrontier45/grd-{}", env!("CARGO_PKG_VERSION"));
    let token = get_auth_token(None);
    let agent = configure_agent(&ua, token.as_deref());

    let latest = fetch_release_info(&agent, "lucidfrontier45/grd", None).unwrap();
    let selected =
        crate::github::fetch_upgrade_release(&agent, "lucidfrontier45/grd", Some("0.1.0"), 5)
            .unwrap();
    assert_eq!(selected.tag_name, latest.tag_name);
}

/// A cached tag whose family has no stable release inside the scan window
/// must produce the bounded-scan error that names the settings key — never
/// a silent upgrade to an unrelated release stream.
#[test]
fn test_fetch_upgrade_release_reports_missing_family_within_scan_window() {
    let ua = format!("lucidfrontier45/grd-{}", env!("CARGO_PKG_VERSION"));
    let token = get_auth_token(None);
    let agent = configure_agent(&ua, token.as_deref());

    let err = crate::github::fetch_upgrade_release(
        &agent,
        "lucidfrontier45/grd",
        Some("grd-test-9.9.9"),
        5,
    )
    .expect_err("family 'grd-test-9' has no releases");
    let msg = err.to_string();
    assert!(msg.contains("stable_scan_limit"), "got: {msg}");
    assert!(msg.contains("grd-test-9"), "got: {msg}");
}

/// Goal regression against the real sharkdp/fd release: for a linux/x86_64
/// target, no ARM artifact (aarch64, arm64, 32-bit arm, EABI triples) may
/// appear among the selected matches. Pinned to v10.4.2 for determinism.
#[test]
fn test_fd_real_repo_linux_x86_64_no_arm_artifact() {
    let ua = format!("lucidfrontier45/grd-{}", env!("CARGO_PKG_VERSION"));
    let token = get_auth_token(None);
    let agent = configure_agent(&ua, token.as_deref());

    let release = fetch_release_info(&agent, "sharkdp/fd", Some("v10.4.2")).unwrap();
    let result = find_asset(&release.assets, "linux", "x86_64", None, None, false).unwrap();

    let is_arm = |name: &str| {
        let n = name.to_lowercase();
        n.contains("aarch64")
            || n.contains("arm64")
            || n.contains("-arm-")
            || n.contains("gnueabi")
            || n.contains("musleabi")
            || n.contains("armhf")
            || n.contains("armv7")
    };
    match result {
        Selection::Exact(asset) => {
            assert!(
                !is_arm(&asset.name),
                "ARM artifact selected: {}",
                asset.name
            )
        }
        Selection::Multiple(matches) => {
            let names: Vec<&str> = matches.iter().map(|a| a.name.as_str()).collect();
            assert!(
                names.iter().all(|n| !is_arm(n)),
                "ARM artifact in linux/x86_64 matches: {names:?}"
            );
            assert!(
                names.iter().any(|n| n.contains("x86_64-unknown-linux")),
                "x86_64 linux build missing from matches: {names:?}"
            );
        }
        Selection::None => panic!("no linux x86_64 match for sharkdp/fd v10.4.2"),
    }
}

/// Issue #42 regression against the real dmtrKovalenko/fff release:
/// `--include fff-mcp` must pick the mcp executable instead of the fff-c zip.
#[test]
fn test_fff_real_repo_include_selects_mcp() {
    let ua = format!("lucidfrontier45/grd-{}", env!("CARGO_PKG_VERSION"));
    let token = get_auth_token(None);
    let agent = configure_agent(&ua, token.as_deref());

    let release = fetch_release_info(&agent, "dmtrKovalenko/fff", Some("v0.12.1")).unwrap();
    let result = find_asset(
        &release.assets,
        "windows",
        "x86_64",
        Some("fff-mcp"),
        None,
        false,
    )
    .unwrap();

    match result {
        Selection::Exact(asset) => {
            assert_eq!(asset.name, "fff-mcp-x86_64-pc-windows-msvc.exe")
        }
        other => panic!("expected fff-mcp windows executable, got {other:?}"),
    }
}

#[test]
fn test_integration_download_extract_save() {
    let ua = format!("lucidfrontier45/grd-{}", env!("CARGO_PKG_VERSION"));
    let token = get_auth_token(None);
    let agent = configure_agent(&ua, token.as_deref());

    let release = fetch_release_info(&agent, "BurntSushi/ripgrep", Some("15.1.0")).unwrap();
    let os = env::consts::OS;
    let arch = env::consts::ARCH;

    // Skip if multiple or no matches
    let asset = match find_asset(&release.assets, os, arch, None, None, false).unwrap() {
        Selection::Exact(a) => a,
        _ => {
            println!("Skipping test: no unique match for {}-{}", os, arch);
            return;
        }
    };

    dbg!(&asset);
    let cache_dir = cache_workspace();
    let cache = Cache::at(cache_dir.path().join("cache"));
    assert!(cache.is_trusted(), "test fixture cache must be trusted");
    let source = download_asset(&agent, &asset, &cache, false).unwrap();

    let temp_dir = TempDir::new().unwrap();
    let dest_dir = temp_dir.path();

    // The lookup name decides: `rg` on unix, `rg.exe` on Windows.
    let out_name = if cfg!(windows) { "rg.exe" } else { "rg" };
    let result = extract_and_save(
        source.cached_path().expect("verified cache output"),
        &asset.name,
        "rg",
        out_name,
        dest_dir,
        false,
        naming::Platform::new(env::consts::OS, env::consts::ARCH),
    );
    let extracted_name = result.unwrap();
    assert_eq!(extracted_name, out_name);

    let extracted_path = dest_dir.join(&extracted_name);
    assert!(extracted_path.exists());
}

/// `--rename` changes the on-disk filename without changing which archive
/// entry is extracted.
#[test]
fn test_integration_download_extract_save_renamed() {
    let ua = format!("lucidfrontier45/grd-{}", env!("CARGO_PKG_VERSION"));
    let token = get_auth_token(None);
    let agent = configure_agent(&ua, token.as_deref());

    let release = fetch_release_info(&agent, "BurntSushi/ripgrep", Some("15.1.0")).unwrap();
    let os = env::consts::OS;
    let arch = env::consts::ARCH;

    let asset = match find_asset(&release.assets, os, arch, None, None, false).unwrap() {
        Selection::Exact(a) => a,
        _ => {
            println!("Skipping test: no unique match for {}-{}", os, arch);
            return;
        }
    };

    let cache_dir = cache_workspace();
    let cache = Cache::at(cache_dir.path().join("cache"));
    assert!(cache.is_trusted(), "test fixture cache must be trusted");
    let source = download_asset(&agent, &asset, &cache, false).unwrap();

    let temp_dir = TempDir::new().unwrap();
    let dest_dir = temp_dir.path();

    let out_name = if cfg!(windows) {
        "rg-renamed.exe"
    } else {
        "rg-renamed"
    };
    let result = extract_and_save(
        source.cached_path().expect("verified cache output"),
        &asset.name,
        "rg",
        out_name,
        dest_dir,
        false,
        naming::Platform::new(env::consts::OS, env::consts::ARCH),
    );
    let written = result.unwrap();
    assert_eq!(written, out_name);
    assert!(dest_dir.join(&written).exists(), "renamed binary missing");
    assert!(
        !dest_dir.join("rg").exists(),
        "the lookup name must not be written alongside the rename value"
    );
}

/// Build a single-entry `.zip` (nested names allowed) holding `content`.
fn zip_with_entry(entry: &str, content: &[u8]) -> Vec<u8> {
    use std::io::Write;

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

/// Write `bytes` to a temporary file that lives for the test.
fn write_asset(bytes: impl Into<Vec<u8>>) -> tempfile::NamedTempFile {
    use std::io::Write;

    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&bytes.into()).unwrap();
    file.flush().unwrap();
    file
}

/// Regression: with the default lookup name (the repo basename `a`) and no
/// `--bin-name`, a Windows target must find `a.exe` in the archive and write
/// it under the lookup name.
#[test]
fn test_default_lookup_finds_exe_in_zip_on_windows_target() {
    let source = write_asset(zip_with_entry("a-0.1/a.exe", b"binary-bytes"));
    let dir = TempDir::new().unwrap();
    let dest = dir.path();

    let written = extract_and_save(
        source.path(),
        "a.zip",
        "a",
        "a.exe",
        dest,
        false,
        naming::Platform::new("windows", "x86_64"),
    )
    .unwrap();

    assert_eq!(written, "a.exe");
    assert_eq!(std::fs::read(dest.join("a.exe")).unwrap(), b"binary-bytes");
}

/// A platform-suffixed binary is selected by `--bin-name` and written
/// under that name: `app-bin` finds `app-bin-linux-x64`.
#[test]
fn test_bin_name_matches_platform_suffix() {
    let source = write_asset(zip_with_entry("app-1.0/app-bin-linux-x64", b"binary-bytes"));
    let dir = TempDir::new().unwrap();
    let dest = dir.path();

    let written = extract_and_save(
        source.path(),
        "app.zip",
        "app-bin",
        "app-bin",
        dest,
        false,
        naming::Platform::new("linux", "x86_64"),
    )
    .unwrap();

    assert_eq!(written, "app-bin");
    assert_eq!(
        std::fs::read(dest.join("app-bin")).unwrap(),
        b"binary-bytes"
    );
}

/// The same on a Windows target, where the installed name carries `.exe`.
#[test]
fn test_bin_name_matches_platform_suffix_on_windows() {
    let source = write_asset(zip_with_entry(
        "app-1.0/app-bin-windows-x64.exe",
        b"binary-bytes",
    ));
    let dir = TempDir::new().unwrap();
    let dest = dir.path();

    let written = extract_and_save(
        source.path(),
        "app.zip",
        "app-bin",
        "app-bin.exe",
        dest,
        false,
        naming::Platform::new("windows", "x86_64"),
    )
    .unwrap();

    assert_eq!(written, "app-bin.exe");
    assert_eq!(
        std::fs::read(dest.join("app-bin.exe")).unwrap(),
        b"binary-bytes"
    );
}

/// The `.exe` candidate is Windows-only: a non-Windows target must not match
/// `a.exe` when looking up `a`.
#[test]
fn test_default_lookup_ignores_exe_in_zip_off_windows_target() {
    let source = write_asset(zip_with_entry("a-0.1/a.exe", b"binary-bytes"));
    let dir = TempDir::new().unwrap();

    let result = extract_and_save(
        source.path(),
        "a.zip",
        "a",
        "a",
        dir.path(),
        false,
        naming::Platform::new("linux", "x86_64"),
    );

    assert!(result.is_err());
}

#[test]
fn test_confirm_upgrade_accepts_y() {
    let mut input = std::io::Cursor::new("y\n");
    assert!(crate::confirm_upgrade_impl("v1.0.0", "v2.0.0", &mut input));
}

#[test]
fn test_confirm_upgrade_accepts_y_uppercase() {
    let mut input = std::io::Cursor::new("Y\n");
    assert!(crate::confirm_upgrade_impl("v1.0.0", "v2.0.0", &mut input));
}

#[test]
fn test_confirm_upgrade_rejects_n() {
    let mut input = std::io::Cursor::new("n\n");
    assert!(!crate::confirm_upgrade_impl("v1.0.0", "v2.0.0", &mut input));
}

#[test]
fn test_confirm_upgrade_defaults_to_no() {
    let mut input = std::io::Cursor::new("\n");
    assert!(!crate::confirm_upgrade_impl("v1.0.0", "v2.0.0", &mut input));
}

#[test]
fn test_confirm_upgrade_rejects_arbitrary() {
    let mut input = std::io::Cursor::new("maybe\n");
    assert!(!crate::confirm_upgrade_impl("v1.0.0", "v2.0.0", &mut input));
}

fn with_state_path(dir: &TempDir, f: impl FnOnce()) {
    let _lock = crate::state::env_lock().lock().unwrap();
    let state_path = dir.path().join("state.toml");
    unsafe {
        env::set_var("GRD_STATE_PATH", &state_path);
    }
    f();
    unsafe {
        env::remove_var("GRD_STATE_PATH");
    }
}

#[test]
fn test_github_pat_read_back_from_state_file() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let mut state = State::default();
        state.set_github_pat("ghp_from_state_file_0123456789abcdef");
        state.save().unwrap();

        assert_eq!(
            State::load().get_github_pat(),
            Some("ghp_from_state_file_0123456789abcdef")
        );
        // resolve_auth_token with a None env side sidesteps GITHUB_PAT and
        // GITHUB_TOKEN entirely, so the assertion runs even when a
        // contributor exports a token; the env-wins half is covered by the
        // resolve_auth_token unit tests in config.rs.
        assert_eq!(
            resolve_auth_token(None, State::load().get_github_pat()).as_deref(),
            Some("ghp_from_state_file_0123456789abcdef")
        );
    });
}

#[test]
fn test_save_returns_err_when_state_dir_cannot_be_created() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        // A plain file blocks the state directory from being created, so
        // save() must fail instead of silently losing the write.
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, "not a directory").unwrap();
        unsafe {
            // Safety: with_state_path holds the env lock for GRD_STATE_PATH.
            env::set_var("GRD_STATE_PATH", blocker.join("state.toml"));
        }

        let state = State::default();
        let result = state.save();
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("failed to create state directory"),
            "expected directory-creation failure"
        );
    });
}

#[test]
fn test_remove_deletes_file_and_state_entry() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_cached(
                "test/repo",
                "file.tar.gz",
                "v1.0.0",
                dir.path(),
                if cfg!(windows) { "repo.exe" } else { "repo" },
            )
            .unwrap();
        state.save().unwrap();

        let bin_name = if cfg!(windows) { "repo.exe" } else { "repo" };
        let binary_path = dir.path().join(bin_name);
        std::fs::write(&binary_path, "dummy").unwrap();

        let mut cache = State::load();
        let entry = cache.remove_cached("test/repo").unwrap();
        let dest = entry.destination;
        let target = std::path::PathBuf::from(&dest).join(bin_name);
        std::fs::remove_file(&target).unwrap();
        cache.save().unwrap();

        assert!(!binary_path.exists());
        let loaded = State::load();
        assert!(loaded.get_cached("test/repo").is_none());
    });
}

#[test]
fn test_remove_warns_when_binary_missing() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_cached(
                "test/repo",
                "file.tar.gz",
                "v1.0.0",
                dir.path(),
                if cfg!(windows) { "repo.exe" } else { "repo" },
            )
            .unwrap();
        state.save().unwrap();

        let bin_name = if cfg!(windows) { "repo.exe" } else { "repo" };
        let binary_path = dir.path().join(bin_name);

        let mut cache = State::load();
        let entry = cache.remove_cached("test/repo").unwrap();
        let dest = entry.destination;
        let target = std::path::PathBuf::from(&dest).join(bin_name);

        // Binary doesn't exist — should warn (we can't capture stderr easily, but we check it doesn't panic)
        if target.exists() {
            std::fs::remove_file(&target).unwrap();
        }
        cache.save().unwrap();

        assert!(!binary_path.exists());
        let loaded = State::load();
        assert!(loaded.get_cached("test/repo").is_none());
    });
}

/// `remove` must target the recorded filename, not the repo basename — a
/// custom `--rename` install is otherwise undeletable.
#[test]
fn test_remove_uses_recorded_renamed_filename() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_cached(
                "test/repo",
                "file.tar.gz",
                "v1.0.0",
                dir.path(),
                "custom-name",
            )
            .unwrap();
        state.save().unwrap();

        let renamed_path = dir.path().join("custom-name");
        std::fs::write(&renamed_path, "dummy").unwrap();

        let mut cache = State::load();
        let entry = cache.remove_cached("test/repo").unwrap();
        let filename = entry.installed_filename("test/repo");
        assert_eq!(filename, "custom-name");

        let target = std::path::PathBuf::from(&entry.destination).join(&filename);
        assert!(target.exists(), "recorded filename should resolve on disk");
        std::fs::remove_file(&target).unwrap();
        cache.save().unwrap();

        assert!(!renamed_path.exists());
        assert!(State::load().get_cached("test/repo").is_none());
    });
}

/// A legacy state entry (no `binary`) still resolves to the repo basename.
#[test]
fn test_remove_legacy_entry_without_binary() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        // Store the legacy TOML shape directly to guarantee no `binary` key.
        let legacy = format!(
            "[versions]\n\"test/repo\" = {{ tag = \"v1.0.0\", asset = \"file.tar.gz\", destination = {:?} }}\n",
            dir.path().display().to_string()
        );
        std::fs::write(std::env::var("GRD_STATE_PATH").unwrap(), legacy).unwrap();

        let mut cache = State::load();
        let entry = cache.remove_cached("test/repo").unwrap();
        assert!(entry.binary.is_none());

        let expected = if cfg!(windows) { "repo.exe" } else { "repo" };
        assert_eq!(entry.installed_filename("test/repo"), expected);
    });
}

#[test]
fn test_remove_no_state_entry() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let mut cache = State::load();
        let entry = cache.remove_cached("test/repo");
        assert!(entry.is_none());
        // Verify no crash — should just warn and exit
    });
}

#[test]
fn test_remove_subcommand_parses() {
    let args = Args::try_parse_from(["grd", "remove", "owner/repo"]).unwrap();
    assert!(args.command.is_some());
    let Command::Remove { repo } = args.command.unwrap() else {
        unreachable!()
    };
    assert_eq!(repo, "owner/repo");
}

#[test]
fn test_remove_subcommand_not_set_by_default() {
    let args = Args::try_parse_from(["grd", "owner/repo"]).unwrap();
    assert!(args.command.is_none());
}

#[test]
fn test_list_installed_displays_installed_packages() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_cached(
                "owner/repo",
                "foo-linux.tar.gz",
                "v1.0.0",
                Path::new(""),
                "",
            )
            .unwrap();
        state
            .set_cached("other/app", "bar-macos.zip", "v2.3.1", Path::new(""), "")
            .unwrap();
        state.save().unwrap();

        let cache = State::load();
        assert_eq!(cache.versions.len(), 2);

        let entry1 = cache.get_cached("owner/repo").unwrap();
        assert_eq!(entry1.tag, "v1.0.0");
        assert_eq!(entry1.asset, "foo-linux.tar.gz");

        let entry2 = cache.get_cached("other/app").unwrap();
        assert_eq!(entry2.tag, "v2.3.1");
        assert_eq!(entry2.asset, "bar-macos.zip");
    });
}

#[test]
fn test_list_installed_empty_state() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let cache = State::load();
        assert!(cache.versions.is_empty());
    });
}

#[test]
fn test_register_subcommand_persists_to_state() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        // Simulate what main.rs does on "grd register /custom/path"
        let mut state = State::default();
        state
            .set_default_install_dir(Path::new("/custom/path"))
            .unwrap();
        state.save().unwrap();

        let loaded = State::load();
        assert_eq!(loaded.get_default_install_dir(), Some("/custom/path"));
    });
}

#[test]
fn test_install_dir_set_persists_to_state() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        // Same setting that "grd register /custom/path" writes, reached via
        // "grd config install_dir set /custom/path".
        let mut state = State::default();
        state
            .set_default_install_dir(Path::new("/custom/path"))
            .unwrap();
        state.save().unwrap();

        let loaded = State::load();
        assert_eq!(loaded.get_default_install_dir(), Some("/custom/path"));
    });
}

#[test]
fn test_install_dir_unset_clears_state() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_default_install_dir(Path::new("/custom/path"))
            .unwrap();
        state.save().unwrap();

        // "grd config install_dir unset" only clears when a value exists.
        let mut loaded = State::load();
        loaded.clear_default_install_dir();
        loaded.save().unwrap();

        assert_eq!(State::load().get_default_install_dir(), None);
    });
}

#[test]
fn test_destination_falls_back_to_registered_dir() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_default_install_dir(Path::new("/registered/path"))
            .unwrap();
        state.save().unwrap();

        // When --destination is None, the fallback logic should pick up the registered dir
        let dest = None::<std::path::PathBuf>;
        let resolved = match dest {
            Some(d) => d,
            None => State::load()
                .get_default_install_dir()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(".")),
        };
        assert_eq!(resolved, PathBuf::from("/registered/path"));
    });
}

#[test]
fn test_destination_falls_back_to_default_install_path_when_no_registered_dir() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let state = State::load();
        assert!(state.get_default_install_dir().is_none());

        let dest = None::<std::path::PathBuf>;
        let resolved = match dest {
            Some(d) => d,
            None => State::load()
                .get_default_install_dir()
                .map(PathBuf::from)
                .unwrap_or_else(State::default_install_path),
        };
        let expected = State::default_install_path();
        assert_eq!(resolved, expected);
    });
}

#[test]
fn test_list_installed_does_not_modify_state() {
    let dir = TempDir::new().unwrap();
    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_cached("owner/repo", "foo.tar.gz", "v1.0.0", Path::new(""), "")
            .unwrap();
        state.save().unwrap();

        let before = std::fs::read_to_string(std::env::var("GRD_STATE_PATH").unwrap()).unwrap();

        // Simulate read-only access: load state but don't save
        let _cache = State::load();
        assert_eq!(_cache.versions.len(), 1);

        let after = std::fs::read_to_string(std::env::var("GRD_STATE_PATH").unwrap()).unwrap();

        assert_eq!(before, after);
    });
}

#[test]
fn test_tag_cache_hit_conditions_met() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("bin");
    std::fs::create_dir_all(&dest).unwrap();
    let bin_name = if cfg!(windows) { "repo.exe" } else { "repo" };
    let binary_path = dest.join(bin_name);
    std::fs::write(&binary_path, "dummy").unwrap();

    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_cached(
                "owner/repo",
                "asset.tar.gz",
                "v1.0.0",
                &dest,
                if cfg!(windows) { "repo.exe" } else { "repo" },
            )
            .unwrap();
        state.save().unwrap();

        let args = Args::try_parse_from(["grd", "owner/repo", "--tag", "v1.0.0"]).unwrap();
        assert!(!args.force);
        assert_eq!(args.tag.as_deref(), Some("v1.0.0"));

        let cache = State::load();
        let cached = cache.get_cached("owner/repo").unwrap();

        // Core condition: cached tag/asset match --tag args AND binary exists
        assert_eq!(cached.tag, "v1.0.0", "cached tag should match --tag value");
        assert_eq!(cached.asset, "asset.tar.gz", "cached asset should match");
        assert!(binary_path.exists(), "binary should exist at expected path");

        // main() would now early-return with "Already at ..."
    });
}

#[test]
fn test_tag_cache_miss_allows_download() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("bin");
    std::fs::create_dir_all(&dest).unwrap();
    let bin_name = if cfg!(windows) { "repo.exe" } else { "repo" };
    let binary_path = dest.join(bin_name);
    std::fs::write(&binary_path, "dummy").unwrap();

    with_state_path(&dir, || {
        let mut state = State::default();
        // Cached at v0.9.0
        state
            .set_cached(
                "owner/repo",
                "asset.tar.gz",
                "v0.9.0",
                &dest,
                if cfg!(windows) { "repo.exe" } else { "repo" },
            )
            .unwrap();
        state.save().unwrap();

        let args = Args::try_parse_from(["grd", "owner/repo", "--tag", "v1.0.0"]).unwrap();

        let cache = State::load();
        let cached = cache.get_cached("owner/repo").unwrap();

        // Tag differs → cache miss → proceed to download (no upgrade prompt for --tag)
        assert_ne!(
            cached.tag,
            args.tag.as_deref().unwrap(),
            "cached tag should differ from --tag value"
        );
    });
}

#[test]
fn test_tag_force_flag_bypasses_cache_check() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("bin");
    std::fs::create_dir_all(&dest).unwrap();
    let bin_name = if cfg!(windows) { "repo.exe" } else { "repo" };
    let binary_path = dest.join(bin_name);
    std::fs::write(&binary_path, "dummy").unwrap();

    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_cached(
                "owner/repo",
                "asset.tar.gz",
                "v1.0.0",
                &dest,
                if cfg!(windows) { "repo.exe" } else { "repo" },
            )
            .unwrap();
        state.save().unwrap();

        let args =
            Args::try_parse_from(["grd", "owner/repo", "--tag", "v1.0.0", "--force"]).unwrap();
        assert!(args.force);

        // --force bypasses the cache check entirely, so even though tag and
        // binary match, main() will proceed to download
    });
}

#[test]
fn test_info_subcommand_displays_cached_entry() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("bin");
    std::fs::create_dir_all(&dest).unwrap();
    let installed_name = if cfg!(windows) { "myapp.exe" } else { "myapp" };
    let binary_path = dest.join(installed_name);
    std::fs::write(&binary_path, "fake binary").unwrap();

    with_state_path(&dir, || {
        let mut state = State::default();
        state
            .set_cached(
                "owner/repo",
                "myapp.zip",
                "v1.0.0",
                &dest,
                if cfg!(windows) { "myapp.exe" } else { "myapp" },
            )
            .unwrap();
        state.save().unwrap();

        let args = Args::try_parse_from(["grd", "info", "owner/repo"]).unwrap();
        let Command::Info { repo } = args.command.unwrap() else {
            unreachable!()
        };
        assert_eq!(repo, "owner/repo");

        let cache = State::load();
        let entry = cache.get_cached(&repo).unwrap();
        assert_eq!(entry.tag, "v1.0.0");
        assert_eq!(entry.asset, "myapp.zip");
        assert_eq!(&entry.destination, dest.to_str().unwrap());
        // info resolves the binary through the recorded filename, not the repo basename
        assert_eq!(entry.installed_filename(&repo), installed_name);

        assert!(binary_path.exists());
    });
}
