//! Typed configuration: `serde` + TOML, strict on unknown keys, validated
//! before use.
//!
//! Every field has a documented default, but a value outside its range is an
//! error, never silently clamped.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::ConfigError;

/// Tab strip orientation. Both layouts exist at once; this is the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabLayout {
    /// Tabs across the top, Safari compact style.
    #[default]
    Horizontal,
    /// Tabs in a sidebar, Edge style.
    Vertical,
}

/// How traffic leaves the machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProxyMode {
    /// No proxy.
    #[default]
    Direct,
    /// An HTTP CONNECT proxy.
    Http {
        /// `host:port`, validated on load.
        url: String,
    },
    /// A SOCKS5 proxy.
    Socks5 {
        /// `host:port`, validated on load.
        url: String,
    },
    /// Tor through the embedded `arti` client.
    Tor,
}

/// Reader mode colour scheme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReaderTheme {
    /// White page, black text.
    #[default]
    Light,
    /// Warm paper.
    Sepia,
    /// Dark page, light text.
    Dark,
}

/// Chrome colour scheme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    /// Graphite chrome, light text.
    #[default]
    Dark,
    /// Light chrome, dark text.
    Light,
}

/// Tab strip and session behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TabConfig {
    /// Default tab strip orientation.
    pub layout: TabLayout,
    /// Hard cap on open tabs, including suspended ones.
    pub max_tabs: usize,
    /// Reopen the previous session on start.
    pub restore_session: bool,
}

impl Default for TabConfig {
    fn default() -> Self {
        Self {
            layout: TabLayout::Horizontal,
            max_tabs: 200,
            restore_session: true,
        }
    }
}

/// Sleeping tabs: freeze a tab that has been in the background for a while.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SleepingTabConfig {
    /// Enable automatic suspension.
    pub enabled: bool,
    /// Background time before suspension, in minutes.
    pub idle_minutes: u32,
    /// Also suspend pinned tabs. Off by default: users pin to keep them live.
    pub suspend_pinned: bool,
}

impl Default for SleepingTabConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            idle_minutes: 15,
            suspend_pinned: false,
        }
    }
}

/// Privacy and blocking behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrivacyConfig {
    /// Run the native filter engine.
    pub adblock: bool,
    /// Filter list URLs or local paths. Empty means the bundled defaults.
    pub filter_lists: Vec<String>,
    /// Upgrade HTTP to HTTPS and refuse plain HTTP.
    pub https_only: bool,
    /// Randomise canvas, audio and WebGL fingerprints per container.
    pub fingerprint_protection: bool,
    /// Give third-party cookies a partitioned jar instead of the site jar.
    pub total_cookie_protection: bool,
    /// Default proxy for new tabs.
    pub proxy: ProxyMode,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            adblock: true,
            filter_lists: Vec::new(),
            https_only: true,
            fingerprint_protection: true,
            total_cookie_protection: true,
            proxy: ProxyMode::Direct,
        }
    }
}

/// Resource limiter ceilings, Opera GX style.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResourceLimits {
    /// Process-wide soft RAM ceiling in MiB.
    pub ram_mb: u32,
    /// Worker threads the browser may use for network and parsing.
    pub cpu_threads: u16,
    /// Download ceiling in KiB/s. Zero means unlimited.
    pub download_kbps: u32,
    /// Upload ceiling in KiB/s. Zero means unlimited.
    pub upload_kbps: u32,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            ram_mb: 2048,
            cpu_threads: 4,
            download_kbps: 0,
            upload_kbps: 0,
        }
    }
}

/// Download manager behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DownloadConfig {
    /// Destination directory. `None` means the platform Downloads folder.
    pub directory: Option<PathBuf>,
    /// Parallel HTTP range connections per download.
    pub segments: u8,
    /// Verify SHA-256 when the server or the user supplies a digest.
    pub verify_sha256: bool,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            directory: None,
            segments: 4,
            verify_sha256: true,
        }
    }
}

/// Lite mode: less bandwidth, fewer requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LiteModeConfig {
    /// Master switch.
    pub enabled: bool,
    /// Render text only: no images, media or fonts.
    pub text_only: bool,
    /// Drop third-party fonts and heavy scripts even when not text-only.
    pub block_third_party_fonts: bool,
    /// Advertise Brotli/Zstd and prefer compressed responses.
    pub compress: bool,
}

impl Default for LiteModeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            text_only: false,
            block_third_party_fonts: true,
            compress: true,
        }
    }
}

/// Look and feel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppearanceConfig {
    /// Force a dark theme on sites that only ship a light one.
    pub force_dark: bool,
    /// Reader mode theme.
    pub reader_theme: ReaderTheme,
    /// Default page zoom, percent.
    pub default_zoom_percent: u16,
    /// Chrome colour scheme.
    pub theme: ThemePreference,
    /// Accent colour as `#rrggbb`; the theme default when absent.
    pub accent: Option<String>,
    /// Turn off hover and focus transitions.
    pub reduce_motion: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            force_dark: false,
            reader_theme: ReaderTheme::Light,
            default_zoom_percent: 100,
            theme: ThemePreference::Dark,
            accent: None,
            reduce_motion: false,
        }
    }
}

/// Network stack options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkConfig {
    /// DNS-over-HTTPS resolver URL. `None` uses the system resolver.
    pub doh_url: Option<String>,
    /// Enable HTTP/3 (QUIC) where the server offers it.
    pub http3: bool,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            doh_url: None,
            http3: true,
        }
    }
}

/// The whole configuration file.
///
/// Unknown keys are rejected: a typo in `config.toml` fails loudly instead of
/// silently keeping the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Tab strip and session.
    pub tabs: TabConfig,
    /// Sleeping tabs.
    pub sleeping_tabs: SleepingTabConfig,
    /// Privacy and blocking.
    pub privacy: PrivacyConfig,
    /// Resource ceilings.
    pub limits: ResourceLimits,
    /// Download manager.
    pub downloads: DownloadConfig,
    /// Lite mode.
    pub lite_mode: LiteModeConfig,
    /// Appearance.
    pub appearance: AppearanceConfig,
    /// Network stack.
    pub network: NetworkConfig,
}

impl Config {
    /// Parses TOML and validates the result.
    pub fn from_toml(input: &str) -> Result<Self, ConfigError> {
        let config: Self =
            toml::from_str(input).map_err(|err| ConfigError::Parse(err.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    /// Serialises to TOML.
    pub fn to_toml_string(&self) -> Result<String, ConfigError> {
        toml::to_string(self).map_err(|err| ConfigError::Parse(err.to_string()))
    }

    /// Checks every range. Called by [`Self::from_toml`] and by the UI on save.
    pub fn validate(&self) -> Result<(), ConfigError> {
        match &self.privacy.proxy {
            ProxyMode::Http { url } | ProxyMode::Socks5 { url } => {
                if !valid_host_port(url) {
                    return Err(ConfigError::Invalid(format!(
                        "privacy.proxy.url must be host:port, got {url:?}"
                    )));
                }
            }
            ProxyMode::Direct | ProxyMode::Tor => {}
        }
        if let Some(accent) = &self.appearance.accent {
            let valid = accent.len() == 7
                && accent.starts_with('#')
                && accent[1..].chars().all(|c| c.is_ascii_hexdigit());
            if !valid {
                return Err(ConfigError::Invalid(format!(
                    "appearance.accent must look like #rrggbb, got {accent:?}"
                )));
            }
        }
        if self.tabs.max_tabs == 0 || self.tabs.max_tabs > 1_000 {
            return Err(ConfigError::Invalid(format!(
                "tabs.max_tabs must be in 1..=1000, got {}",
                self.tabs.max_tabs
            )));
        }
        if self.sleeping_tabs.idle_minutes == 0 || self.sleeping_tabs.idle_minutes > 1_440 {
            return Err(ConfigError::Invalid(format!(
                "sleeping_tabs.idle_minutes must be in 1..=1440, got {}",
                self.sleeping_tabs.idle_minutes
            )));
        }
        if self.limits.ram_mb < 64 || self.limits.ram_mb > 262_144 {
            return Err(ConfigError::Invalid(format!(
                "limits.ram_mb must be in 64..=262144, got {}",
                self.limits.ram_mb
            )));
        }
        if self.limits.cpu_threads == 0 || self.limits.cpu_threads > 256 {
            return Err(ConfigError::Invalid(format!(
                "limits.cpu_threads must be in 1..=256, got {}",
                self.limits.cpu_threads
            )));
        }
        if self.downloads.segments == 0 || self.downloads.segments > 16 {
            return Err(ConfigError::Invalid(format!(
                "downloads.segments must be in 1..=16, got {}",
                self.downloads.segments
            )));
        }
        if !(25..=500).contains(&self.appearance.default_zoom_percent) {
            return Err(ConfigError::Invalid(format!(
                "appearance.default_zoom_percent must be in 25..=500, got {}",
                self.appearance.default_zoom_percent
            )));
        }
        match &self.privacy.proxy {
            ProxyMode::Direct | ProxyMode::Tor => {}
            ProxyMode::Http { url } | ProxyMode::Socks5 { url } => {
                if url.trim().is_empty() || !url.contains(':') {
                    return Err(ConfigError::Invalid(format!(
                        "privacy.proxy.url must be host:port, got {url:?}"
                    )));
                }
            }
        }
        if let Some(doh) = &self.network.doh_url {
            if !doh.starts_with("https://") {
                return Err(ConfigError::Invalid(format!(
                    "network.doh_url must be an https URL, got {doh:?}"
                )));
            }
        }
        for list in &self.privacy.filter_lists {
            if list.trim().is_empty() {
                return Err(ConfigError::Invalid(
                    "privacy.filter_lists contains an empty entry".to_owned(),
                ));
            }
        }
        Ok(())
    }
}

/// `host:port` with a sane port number; no scheme, no path.
fn valid_host_port(value: &str) -> bool {
    let Some((host, port)) = value.rsplit_once(':') else {
        return false;
    };
    !host.is_empty()
        && !port.is_empty()
        && port.chars().all(|c| c.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|port| port > 0)
        && !value.contains('/')
}

/// Persistence of [`Config`], implemented by the CLI and the UI.
pub trait ConfigStore: Send + Sync {
    /// Reads, parses and validates the configuration.
    fn load(&self) -> Result<Config, ConfigError>;
    /// Validates, then writes the configuration.
    fn save(&self, config: &Config) -> Result<(), ConfigError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        assert_eq!(Config::default().validate(), Ok(()));
    }

    #[test]
    fn defaults_survive_a_toml_round_trip() {
        let text = Config::default()
            .to_toml_string()
            .expect("default config serialises");
        assert_eq!(Config::from_toml(&text), Ok(Config::default()));
    }

    #[test]
    fn unknown_key_is_rejected_not_ignored() {
        let err =
            Config::from_toml("[privacy]\nadblockd = true\n").expect_err("typo must be rejected");
        assert!(
            matches!(err, ConfigError::Parse(_)),
            "expected Parse, got {err:?}"
        );
    }

    #[test]
    fn out_of_range_zoom_is_rejected() {
        let err = Config::from_toml("[appearance]\ndefault_zoom_percent = 900\n")
            .expect_err("zoom above 500 must be rejected");
        assert!(matches!(err, ConfigError::Invalid(_)));
    }

    #[test]
    fn proxy_without_port_is_rejected() {
        let err = Config::from_toml("[privacy.proxy]\nkind = \"socks5\"\nurl = \"localhost\"\n")
            .expect_err("proxy needs host:port");
        assert!(matches!(err, ConfigError::Invalid(_)));
    }

    #[test]
    fn zero_segments_is_rejected() {
        let err = Config::from_toml("[downloads]\nsegments = 0\n")
            .expect_err("zero segments cannot download");
        assert!(matches!(err, ConfigError::Invalid(_)));
    }
}
