use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(author, version, about = "GitHub Release Downloader")]
pub struct Args {
    pub repo: Option<String>,

    #[command(subcommand)]
    pub command: Option<Command>,

    #[arg(short, long)]
    pub tag: Option<String>,

    #[arg(short, long)]
    pub list: bool,

    #[arg(short, long)]
    pub destination: Option<PathBuf>,

    #[arg(short, long)]
    pub bin_name: Option<String>,

    /// Rename the installed executable (does not change which file is
    /// extracted from the archive)
    #[arg(long)]
    pub rename: Option<String>,

    #[arg(long, conflicts_with = "select_all")]
    pub select: bool,

    #[arg(long, conflicts_with = "select")]
    pub select_all: bool,

    /// Require the asset name to contain every comma-separated keyword
    #[arg(long, value_name = "KEYWORDS")]
    pub include: Option<String>,

    #[arg(long)]
    pub exclude: Option<String>,

    #[arg(long = "no-decompress")]
    pub no_decompress: bool,

    #[arg(long = "no-ext-filter")]
    pub no_ext_filter: bool,

    #[arg(long)]
    pub force: bool,

    #[arg(long)]
    /// Simulate installation without downloading
    pub dry_run: bool,

    #[arg(short = 'y', long)]
    pub yes: bool,

    #[arg(long)]
    pub os: Option<String>,

    #[arg(long)]
    pub arch: Option<String>,

    /// Load environment variables (e.g. GITHUB_PAT) from a dotenv-style file.
    /// Variables already set in the environment are not overridden.
    #[arg(long, value_name = "FILE")]
    pub env_file: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Register a default install directory for future downloads
    Register {
        /// Default installation path
        path: PathBuf,
    },
    /// Remove an installed package
    Remove {
        /// Repository name (e.g., owner/repo)
        repo: String,
    },
    /// Show detailed information about an installed package
    Info {
        /// Repository name (e.g., owner/repo)
        repo: String,
    },
    /// List installed packages
    ListInstalled,
    /// List supported platforms
    ListPlatform,
    /// Manage settings stored in the state file
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

/// Settings manageable through `grd config`.
#[derive(Subcommand, Debug)]
pub enum ConfigCommand {
    /// Manage the GitHub personal access token used for API requests
    #[command(name = "github_pat")]
    GithubPat {
        #[command(subcommand)]
        action: GithubPatAction,
    },
    /// Manage the default install directory (same effect as `register`)
    #[command(name = "install_dir")]
    InstallDir {
        #[command(subcommand)]
        action: InstallDirAction,
    },
}

/// Actions on the `install_dir` setting.
#[derive(Subcommand, Debug)]
pub enum InstallDirAction {
    /// Store the default install directory in the state file
    Set {
        /// Default installation path
        path: PathBuf,
    },
    /// Remove the stored default install directory
    Unset,
}

/// Actions on the `github_pat` setting.
#[derive(Subcommand, Debug)]
pub enum GithubPatAction {
    /// Store a GitHub PAT in the state file
    Set {
        /// GitHub personal access token; read from stdin when omitted
        token: Option<String>,
    },
    /// Remove the stored GitHub PAT
    Unset,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_yes_flag_defaults_to_false() {
        let args = Args::parse_from(["grd", "owner/repo"]);
        assert!(!args.yes);
    }

    #[test]
    fn test_yes_flag_parses_as_true() {
        let args = Args::parse_from(["grd", "owner/repo", "--yes"]);
        assert!(args.yes);
    }

    #[test]
    fn test_yes_flag_short() {
        let args = Args::parse_from(["grd", "owner/repo", "-y"]);
        assert!(args.yes);
    }

    #[test]
    fn test_force_flag_defaults_to_false() {
        let args = Args::parse_from(["grd", "owner/repo"]);
        assert!(!args.force);
    }

    #[test]
    fn test_force_flag_parses_as_true() {
        let args = Args::parse_from(["grd", "owner/repo", "--force"]);
        assert!(args.force);
    }

    #[test]
    fn test_dry_run_flag_defaults_to_false() {
        let args = Args::parse_from(["grd", "owner/repo"]);
        assert!(!args.dry_run);
    }

    #[test]
    fn test_dry_run_flag_parses_as_true() {
        let args = Args::parse_from(["grd", "owner/repo", "--dry-run"]);
        assert!(args.dry_run);
    }

    #[test]
    fn test_info_subcommand_parses() {
        let args = Args::parse_from(["grd", "info", "owner/repo"]);
        assert!(args.command.is_some());
        let Command::Info { repo } = args.command.unwrap() else {
            unreachable!()
        };
        assert_eq!(repo, "owner/repo");
    }

    #[test]
    fn test_list_installed_subcommand_parses() {
        let args = Args::parse_from(["grd", "list-installed"]);
        assert!(args.command.is_some());
        assert!(matches!(args.command, Some(Command::ListInstalled)));
    }

    #[test]
    fn test_list_platform_subcommand_parses() {
        let args = Args::parse_from(["grd", "list-platform"]);
        assert!(args.command.is_some());
        assert!(matches!(args.command, Some(Command::ListPlatform)));
    }

    #[test]
    fn test_register_subcommand_parses() {
        let args = Args::parse_from(["grd", "register", "/usr/local/bin"]);
        assert!(args.repo.is_none());
        assert!(args.command.is_some());
        let Command::Register { path } = args.command.unwrap() else {
            unreachable!()
        };
        assert_eq!(path, PathBuf::from("/usr/local/bin"));
    }

    #[test]
    fn test_register_subcommand_defaults_to_none() {
        let args = Args::parse_from(["grd", "owner/repo"]);
        assert!(args.command.is_none());
    }

    #[test]
    fn test_destination_defaults_to_none() {
        let args = Args::parse_from(["grd", "owner/repo"]);
        assert!(args.destination.is_none());
    }

    #[test]
    fn test_destination_flag_parses() {
        let args = Args::parse_from(["grd", "owner/repo", "-d", "/tmp"]);
        assert_eq!(args.destination, Some(PathBuf::from("/tmp")));
    }

    #[test]
    fn test_no_ext_filter_defaults_to_false() {
        let args = Args::parse_from(["grd", "owner/repo"]);
        assert!(!args.no_ext_filter);
    }

    #[test]
    fn test_no_ext_filter_parses_as_true() {
        let args = Args::parse_from(["grd", "owner/repo", "--no-ext-filter"]);
        assert!(args.no_ext_filter);
    }

    #[test]
    fn test_include_defaults_to_none() {
        let args = Args::parse_from(["grd", "owner/repo"]);
        assert!(args.include.is_none());
    }

    #[test]
    fn test_include_flag_parses() {
        let args = Args::parse_from(["grd", "owner/repo", "--include", "fff-mcp"]);
        assert_eq!(args.include.as_deref(), Some("fff-mcp"));
    }

    #[test]
    fn test_select_all_flag_parses_as_true() {
        let args = Args::parse_from(["grd", "owner/repo", "--select-all"]);
        assert!(args.select_all);
    }

    #[test]
    fn test_select_conflicts_with_select_all() {
        let err = Args::try_parse_from(["grd", "owner/repo", "--select", "--select-all"])
            .expect_err("--select and --select-all must conflict");
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn test_rename_defaults_to_none() {
        let args = Args::parse_from(["grd", "owner/repo"]);
        assert!(args.rename.is_none());
    }

    #[test]
    fn test_rename_flag_parses() {
        let args = Args::parse_from(["grd", "owner/repo", "--rename", "renamed"]);
        assert_eq!(args.rename.as_deref(), Some("renamed"));
    }

    #[test]
    fn test_rename_coexists_with_bin_name() {
        let args = Args::parse_from(["grd", "owner/prj", "--bin-name", "exe1", "--rename", "exe2"]);
        assert_eq!(args.bin_name.as_deref(), Some("exe1"));
        assert_eq!(args.rename.as_deref(), Some("exe2"));
    }

    #[test]
    fn test_env_file_defaults_to_none() {
        let args = Args::parse_from(["grd", "owner/repo"]);
        assert!(args.env_file.is_none());
    }

    #[test]
    fn test_env_file_flag_parses() {
        let args = Args::parse_from(["grd", "owner/repo", "--env-file", ".env"]);
        assert_eq!(args.env_file, Some(PathBuf::from(".env")));
    }

    #[test]
    fn test_env_file_flag_works_with_subcommands() {
        let args = Args::parse_from(["grd", "--env-file", "secrets.env", "list-installed"]);
        assert_eq!(args.env_file, Some(PathBuf::from("secrets.env")));
        assert!(matches!(args.command, Some(Command::ListInstalled)));
    }

    #[test]
    fn test_config_github_pat_set_parses() {
        let args = Args::parse_from(["grd", "config", "github_pat", "set", "ghp_example"]);
        let Some(Command::Config {
            command:
                ConfigCommand::GithubPat {
                    action: GithubPatAction::Set { token },
                },
        }) = args.command
        else {
            panic!("expected 'config github_pat set'");
        };
        assert_eq!(token.as_deref(), Some("ghp_example"));
    }

    #[test]
    fn test_config_github_pat_set_token_optional_for_stdin() {
        let args = Args::parse_from(["grd", "config", "github_pat", "set"]);
        let Some(Command::Config {
            command:
                ConfigCommand::GithubPat {
                    action: GithubPatAction::Set { token },
                },
        }) = args.command
        else {
            panic!("expected 'config github_pat set'");
        };
        assert_eq!(token, None);
    }

    #[test]
    fn test_config_github_pat_unset_parses() {
        let args = Args::parse_from(["grd", "config", "github_pat", "unset"]);
        assert!(matches!(
            args.command,
            Some(Command::Config {
                command: ConfigCommand::GithubPat {
                    action: GithubPatAction::Unset,
                }
            })
        ));
    }

    #[test]
    fn test_config_install_dir_set_parses() {
        let args = Args::parse_from(["grd", "config", "install_dir", "set", "/opt/bin"]);
        let Some(Command::Config {
            command:
                ConfigCommand::InstallDir {
                    action: InstallDirAction::Set { path },
                },
        }) = args.command
        else {
            panic!("expected 'config install_dir set'");
        };
        assert_eq!(path, PathBuf::from("/opt/bin"));
    }

    #[test]
    fn test_config_install_dir_unset_parses() {
        let args = Args::parse_from(["grd", "config", "install_dir", "unset"]);
        assert!(matches!(
            args.command,
            Some(Command::Config {
                command: ConfigCommand::InstallDir {
                    action: InstallDirAction::Unset,
                }
            })
        ));
    }

    #[test]
    fn test_config_install_dir_set_requires_a_path() {
        let err = Args::try_parse_from(["grd", "config", "install_dir", "set"])
            .expect_err("missing path must be rejected");
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn test_config_github_pat_rejects_unknown_action() {
        let err = Args::try_parse_from(["grd", "config", "github_pat", "bogus"])
            .expect_err("unknown action must be rejected");
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidSubcommand);
    }
}
