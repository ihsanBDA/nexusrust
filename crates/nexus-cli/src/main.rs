#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! NexusRust entrypoint.
//!
//! With no subcommand it opens the browser window. `--no-window` runs the same
//! startup path without creating a window, which is what a headless CI machine
//! uses.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use nexus_core::{Config, ConfigError, TabManager};

mod memory;

#[cfg(feature = "gui")]
mod browser;

/// Diagnostics failure.
#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Storage(#[from] nexus_storage::StorageError),
    #[error(transparent)]
    Net(#[from] nexus_net::NetError),
    #[error(transparent)]
    Tabs(#[from] nexus_core::TabError),
    #[cfg(feature = "gui")]
    #[error("browser: {0}")]
    Browser(String),
    #[cfg(feature = "gui")]
    #[error("not a valid URL: {0}")]
    Url(String),
    #[cfg(not(feature = "gui"))]
    #[error("this build has no window support; rebuild with `--features gui`")]
    NoGui,
}

#[derive(Debug, Parser)]
#[command(
    name = "nexus",
    version,
    about = "NexusRust: a lean, private desktop browser",
    long_about = None
)]
struct Cli {
    /// Start without a window: load the profile, restore the session, report,
    /// exit. Used by CI.
    #[arg(long)]
    no_window: bool,

    /// Page to open at startup, in addition to the restored session.
    #[arg(long, value_name = "URL")]
    url: Option<String>,

    /// Configuration file for the window. Built-in defaults when omitted.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check the build, the defaults and an optional config file.
    Doctor {
        /// Config file to validate.
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Print the resource limits that apply to a new profile.
    Limits,
    /// Print the effective configuration as TOML.
    Config {
        /// Config file to load instead of the built-in defaults.
        #[arg(long, alias = "config")]
        path: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("nexus: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), CliError> {
    match cli.command {
        Some(Command::Doctor { config }) => doctor(config.as_deref()),
        Some(Command::Limits) => {
            print_limits();
            Ok(())
        }
        Some(Command::Config { path }) => {
            let config = match path {
                Some(path) => load_config(&path)?,
                None => Config::default(),
            };
            print!("{}", config.to_toml_string()?);
            Ok(())
        }
        None if cli.no_window => headless(cli.config.as_deref()),
        None => start_window(cli.url.as_deref(), cli.config.as_deref()),
    }
}

#[cfg(feature = "gui")]
fn start_window(url: Option<&str>, config_path: Option<&Path>) -> Result<(), CliError> {
    let start = match url {
        Some(raw) => Some(url::Url::parse(raw).map_err(|_| CliError::Url(raw.to_owned()))?),
        None => None,
    };
    let config = match config_path {
        Some(path) => load_config(path)?,
        None => Config::default(),
    };
    config.validate()?;
    browser::run(config, data_dir(), start).map_err(CliError::Browser)
}

#[cfg(not(feature = "gui"))]
fn start_window(_url: Option<&str>, _config: Option<&Path>) -> Result<(), CliError> {
    Err(CliError::NoGui)
}

/// Startup without a window: the same session store and tab manager the window
/// would use, so a broken profile fails here and not on a user's screen.
fn headless(config_path: Option<&Path>) -> Result<(), CliError> {
    use nexus_storage::{RedbSessionStore, SessionStore};

    let config = match config_path {
        Some(path) => load_config(path)?,
        None => Config::default(),
    };
    config.validate()?;
    let mut tabs = TabManager::new(config.tabs.max_tabs)?;
    let directory = data_dir();
    let store = RedbSessionStore::open(directory.join("session.redb"))?;

    if config.tabs.restore_session {
        if let Some(session) = store.load()? {
            for saved in &session.tabs {
                if tabs
                    .open(
                        nexus_core::ProfileId::new(1),
                        saved.container,
                        Some(saved.url.clone()),
                        0,
                    )
                    .is_err()
                {
                    break;
                }
            }
            let ids: Vec<_> = tabs.tabs().iter().map(|tab| tab.id).collect();
            let index = session.active_index.min(ids.len().saturating_sub(1));
            if let Some(id) = ids.get(index).copied() {
                tabs.activate(id, 0)?;
            }
        }
    }

    let mut filter = nexus_net::AdblockFilter::new();
    nexus_net::load_starter(&mut filter)?;
    let stats = nexus_net::load_dir(&directory.join("filters"), &mut filter)?;

    println!("window: skipped (--no-window)");
    println!("profile: {}", directory.display());
    println!("config: ok");
    println!("tabs restored: {}", tabs.tabs().len());
    println!("filters: {} lists, {} rules", stats.lists, stats.rules);
    Ok(())
}

fn doctor(config: Option<&Path>) -> Result<(), CliError> {
    println!("NexusRust {}", env!("CARGO_PKG_VERSION"));
    println!(
        "target: {}-{}",
        std::env::consts::ARCH,
        std::env::consts::OS
    );
    println!();

    let config = match config {
        Some(path) => load_config(path)?,
        None => Config::default(),
    };
    config.validate()?;
    println!("config: ok");
    println!("telemetry: none (not implemented, by design)");
    match memory::memory_pressure_mb() {
        Some(mb) => println!("memory: {mb} MB resident"),
        None => println!("memory: unavailable on this platform"),
    }

    #[cfg(feature = "gui")]
    {
        let capabilities = nexus_engine::wry_backend::capabilities();
        println!("engine: {}", capabilities.name);
        println!(
            "request interception: {}",
            if capabilities.request_interception {
                "in-engine"
            } else {
                "loopback proxy"
            }
        );
    }
    #[cfg(not(feature = "gui"))]
    println!("engine: not built (no gui feature)");

    println!("crates: core, net, storage, privacy, engine, ui, ext");
    Ok(())
}

fn load_config(path: &Path) -> Result<Config, CliError> {
    let text = std::fs::read_to_string(path).map_err(|source| CliError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(Config::from_toml(&text)?)
}

fn print_limits() {
    let limits = nexus_core::ResourceLimits::default();
    let sleeping = nexus_core::SleepingTabConfig::default();
    println!("ram_mb = {}", limits.ram_mb);
    println!("cpu_threads = {}", limits.cpu_threads);
    println!("download_kbps = {}", limits.download_kbps);
    println!("upload_kbps = {}", limits.upload_kbps);
    println!("sleep_after_minutes = {}", sleeping.idle_minutes);
    println!("sleep_enabled = {}", sleeping.enabled);
}

/// Profile directory: `NEXUS_DATA_DIR`, then the platform's user-data location
/// (`%LOCALAPPDATA%\nexus` on Windows, `XDG_DATA_HOME/nexus` or
/// `$HOME/.local/share/nexus` on Unix), then a temporary directory.
fn data_dir() -> PathBuf {
    if let Some(explicit) = std::env::var_os("NEXUS_DATA_DIR") {
        return PathBuf::from(explicit);
    }
    // Windows keeps user data in LOCALAPPDATA. A shell without HOME used to
    // fall through to %TEMP%, which is not a profile anyone wants to keep.
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("nexus");
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("nexus");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("nexus");
    }
    #[cfg(windows)]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        return PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join("nexus");
    }
    std::env::temp_dir().join("nexus")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_subcommand_parses() {
        let cli = Cli::try_parse_from(["nexus", "limits"]).expect("valid command line");
        assert!(matches!(cli.command, Some(Command::Limits)));
        assert!(!cli.no_window);
    }

    #[test]
    fn doctor_accepts_a_config_path() {
        let cli = Cli::try_parse_from(["nexus", "doctor", "--config", "/tmp/nexus.toml"])
            .expect("valid command line");
        match cli.command {
            Some(Command::Doctor { config }) => {
                assert_eq!(config, Some(PathBuf::from("/tmp/nexus.toml")));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn url_flag_is_parsed() {
        let cli = Cli::try_parse_from(["nexus", "--url", "https://example.org/"])
            .expect("valid command line");
        assert_eq!(cli.url.as_deref(), Some("https://example.org/"));
        assert!(cli.command.is_none());
    }

    #[test]
    fn no_window_without_a_subcommand_is_headless() {
        let cli = Cli::try_parse_from(["nexus", "--no-window"]).expect("valid command line");
        assert!(cli.no_window);
        assert!(cli.command.is_none());
    }
}
