//! How the server was asked to run, read from the environment.

use crate::app::Config;

/// Shortest `LINKS_TOKEN` the server accepts.
pub const MIN_TOKEN_LEN: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub config: Config,
    pub port: u16,
    /// True to listen on every interface (`0.0.0.0`), false for this machine only.
    pub listen_all: bool,
}

impl Settings {
    /// The address to listen on, `127.0.0.1` or `0.0.0.0`.
    pub fn host(&self) -> &'static str {
        if self.listen_all {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        }
    }

    /// Reads `LINKS_TOKEN` (required, at least 16 characters), `LINKS_DATA_DIR` (default
    /// `data`), `LINKS_PORT` (default `8080`), and `LINKS_HOST` (`127.0.0.1` by default, or
    /// `0.0.0.0`). The error is the message to show.
    pub fn from_env() -> Result<Self, String> {
        Settings::from_vars(|name| std::env::var(name).ok())
    }

    /// Like `from_env`, reading each variable with `var`.
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let non_empty = |name| var(name).filter(|v| !v.is_empty());
        let token = var("LINKS_TOKEN").unwrap_or_default();
        if token.len() < MIN_TOKEN_LEN {
            return Err(format!(
                "set LINKS_TOKEN to a secret of at least {MIN_TOKEN_LEN} characters"
            ));
        }
        let data_dir = non_empty("LINKS_DATA_DIR").unwrap_or_else(|| "data".to_string());
        let port_text = non_empty("LINKS_PORT").unwrap_or_else(|| "8080".to_string());
        let port = port_text
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| port_text.parse::<u16>().ok())
            .flatten()
            .filter(|&p| p != 0)
            .ok_or_else(|| {
                format!("LINKS_PORT must be a number from 1 to 65535, not '{port_text}'")
            })?;
        let host = non_empty("LINKS_HOST").unwrap_or_else(|| "127.0.0.1".to_string());
        if host != "127.0.0.1" && host != "0.0.0.0" {
            return Err(format!(
                "LINKS_HOST must be 127.0.0.1 or 0.0.0.0, not '{host}'"
            ));
        }
        Ok(Settings {
            config: Config {
                data_dir: data_dir.into(),
                token,
            },
            port,
            listen_all: host == "0.0.0.0",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn settings(vars: &[(&str, &str)]) -> Result<Settings, String> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Settings::from_vars(|name| vars.get(name).cloned())
    }

    fn error(vars: &[(&str, &str)]) -> String {
        settings(vars).err().unwrap_or_default()
    }

    const TOKEN: (&str, &str) = ("LINKS_TOKEN", "0123456789abcdef");

    #[test]
    fn settings_default_to_port_8080_on_localhost_with_data_in_data() {
        assert_eq!(
            settings(&[TOKEN]).unwrap(),
            Settings {
                config: Config {
                    data_dir: "data".into(),
                    token: "0123456789abcdef".into()
                },
                port: 8080,
                listen_all: false,
            }
        );
        let empty = settings(&[
            TOKEN,
            ("LINKS_PORT", ""),
            ("LINKS_HOST", ""),
            ("LINKS_DATA_DIR", ""),
        ]);
        assert_eq!(empty, settings(&[TOKEN]));
    }

    #[test]
    fn settings_read_the_port_host_and_data_folder() {
        let s = settings(&[
            TOKEN,
            ("LINKS_PORT", "9000"),
            ("LINKS_HOST", "0.0.0.0"),
            ("LINKS_DATA_DIR", "/var/lib/links"),
        ])
        .unwrap();
        assert_eq!(s.port, 9000);
        assert!(s.listen_all);
        assert_eq!(s.host(), "0.0.0.0");
        assert_eq!(s.config.data_dir, std::path::Path::new("/var/lib/links"));
        assert_eq!(
            settings(&[TOKEN, ("LINKS_PORT", "65535")]).unwrap().port,
            65535
        );
        assert_eq!(settings(&[TOKEN, ("LINKS_PORT", "1")]).unwrap().port, 1);
    }

    #[test]
    fn the_server_wont_start_without_a_long_enough_token_or_with_a_bad_port_or_host() {
        assert!(error(&[]).contains("LINKS_TOKEN"));
        assert!(error(&[("LINKS_TOKEN", "short")]).contains("LINKS_TOKEN"));
        assert!(error(&[("LINKS_TOKEN", "0123456789abcde")]).contains("LINKS_TOKEN"));
        for port in ["70000", "65536", "0", "+80", "-1", "80a", "http"] {
            assert!(
                error(&[TOKEN, ("LINKS_PORT", port)]).contains("LINKS_PORT"),
                "{port}"
            );
        }
        assert!(
            error(&[TOKEN, ("LINKS_PORT", "80"), ("LINKS_HOST", "example.com")])
                .contains("LINKS_HOST")
        );
        assert!(error(&[TOKEN, ("LINKS_HOST", "localhost")]).contains("LINKS_HOST"));
    }
}
