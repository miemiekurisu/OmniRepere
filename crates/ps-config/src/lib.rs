use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const DEFAULT_ENDPOINT_NAME: &str = "personal-searchd.sock";
pub const MAX_ENDPOINT_NAME_LEN: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub ipc: IpcConfig,
    pub data: DataConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcConfig {
    /// Local socket name: named pipe on Windows, unix socket path on Unix.
    pub endpoint_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataConfig {
    pub data_dir: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ipc: IpcConfig {
                endpoint_name: DEFAULT_ENDPOINT_NAME.to_owned(),
            },
            data: DataConfig {
                data_dir: PathBuf::from("data"),
            },
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("config parse error: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("config validation error: {0}")]
    Validation(String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    #[serde(default)]
    ipc: FileIpc,
    #[serde(default)]
    data: FileData,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileIpc {
    endpoint_name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    data_dir: Option<String>,
}

impl Config {
    /// Load config from `file`. A missing/None path yields defaults.
    pub fn load(file: Option<&Path>) -> Result<Self, ConfigError> {
        let Some(file) = file else {
            return Ok(Self::default());
        };
        let raw = match std::fs::read_to_string(file) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        Self::parse(&raw)
    }

    pub fn parse(raw: &str) -> Result<Self, ConfigError> {
        let file: FileConfig = toml::from_str(raw)?;
        let endpoint_name = match file.ipc.endpoint_name {
            None => DEFAULT_ENDPOINT_NAME.to_owned(),
            Some(name) if name.is_empty() => {
                return Err(ConfigError::Validation(
                    "ipc.endpoint_name must not be empty".into(),
                ));
            }
            Some(name) if name.len() > MAX_ENDPOINT_NAME_LEN => {
                return Err(ConfigError::Validation(format!(
                    "ipc.endpoint_name longer than {MAX_ENDPOINT_NAME_LEN} bytes"
                )));
            }
            Some(name) => name,
        };
        let data_dir = match &file.data.data_dir {
            None => PathBuf::from("data"),
            Some(dir) if dir.is_empty() => {
                return Err(ConfigError::Validation(
                    "data.data_dir must not be empty".into(),
                ));
            }
            Some(dir) => PathBuf::from(dir),
        };
        Ok(Self {
            ipc: IpcConfig { endpoint_name },
            data: DataConfig { data_dir },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Config {
        Config::default()
    }

    #[test]
    fn load_none_yields_defaults() {
        assert_eq!(Config::load(None).unwrap(), defaults());
    }

    #[test]
    fn load_missing_file_yields_defaults() {
        let path = Path::new("_nonexistent-config.toml");
        assert_eq!(Config::load(Some(path)).unwrap(), defaults());
    }

    #[test]
    fn parse_defaults_when_empty() {
        assert_eq!(Config::parse("").unwrap(), defaults());
    }

    #[test]
    fn parse_overrides() {
        let cfg = Config::parse("[ipc]\nendpoint_name = \"foo\"\n[data]\ndata_dir = \"D:/idx\"\n")
            .unwrap();
        assert_eq!(cfg.ipc.endpoint_name, "foo");
        assert_eq!(cfg.data.data_dir, PathBuf::from("D:/idx"));
    }

    #[test]
    fn parse_empty_endpoint_rejected() {
        assert!(matches!(
            Config::parse("[ipc]\nendpoint_name = \"\"\n"),
            Err(ConfigError::Validation(_))
        ));
    }

    #[test]
    fn parse_too_long_endpoint_rejected() {
        let name = "x".repeat(MAX_ENDPOINT_NAME_LEN + 1);
        let raw = format!("[ipc]\nendpoint_name = \"{name}\"\n");
        assert!(matches!(
            Config::parse(&raw),
            Err(ConfigError::Validation(_))
        ));
    }

    #[test]
    fn parse_max_length_endpoint_accepted() {
        let name = "x".repeat(MAX_ENDPOINT_NAME_LEN);
        let raw = format!("[ipc]\nendpoint_name = \"{name}\"\n");
        assert_eq!(Config::parse(&raw).unwrap().ipc.endpoint_name, name);
    }

    #[test]
    fn parse_empty_data_dir_rejected() {
        assert!(matches!(
            Config::parse("[data]\ndata_dir = \"\"\n"),
            Err(ConfigError::Validation(_))
        ));
    }

    #[test]
    fn parse_invalid_toml_rejected() {
        assert!(matches!(
            Config::parse("not [valid toml"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn parse_unknown_field_rejected() {
        assert!(matches!(
            Config::parse("[ipc]\nbogus = 1\n"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn parse_min_and_max_endpoint_boundary() {
        let one = "[ipc]\nendpoint_name = \"a\"\n";
        assert_eq!(Config::parse(one).unwrap().ipc.endpoint_name, "a");
    }
}
