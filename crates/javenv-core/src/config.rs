use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Deserializer, de::Error as _};

use crate::{JavaVersion, Tool, ToolVersion, Version, VersionReq};

/// The contents of `jv.toml`, or of the user's `config.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub java: Java,
    pub tools: Tools,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Java {
    pub version: Option<VersionReq<JavaVersion>>,
    #[serde(deserialize_with = "kind")]
    pub kind: Option<Tool>,
    #[serde(deserialize_with = "vendor")]
    vendor: (),
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tools {
    pub maven: Option<VersionReq<ToolVersion>>,
    pub gradle: Option<VersionReq<ToolVersion>>,
    pub groovy: Option<VersionReq<ToolVersion>>,
    pub runtime: Runtime,
}

/// The Java that runs each tool, when it is not the one of the project.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Runtime {
    pub maven: Option<VersionReq<JavaVersion>>,
    pub gradle: Option<VersionReq<JavaVersion>>,
    pub groovy: Option<VersionReq<JavaVersion>>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read {path}", path = path.display())]
    Io { path: PathBuf, source: io::Error },

    #[error("{path} is not valid: {reason}", path = path.display())]
    Invalid { path: PathBuf, reason: String },
}

impl Config {
    /// Reads `path`, or returns `None` if there is no such file.
    pub fn read(path: &Path) -> Result<Option<Self>, ConfigError> {
        let Some(text) = read(path)? else {
            return Ok(None);
        };
        let config = toml_edit::de::from_str(&text).map_err(|error| ConfigError::Invalid {
            path: path.to_owned(),
            reason: error.to_string().trim_end().to_owned(),
        })?;
        Ok(Some(config))
    }
}

/// The text of a file, or `None` if it does not exist.
pub(crate) fn read(path: &Path) -> Result<Option<String>, ConfigError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

impl<'de, V: Version> Deserialize<'de> for VersionReq<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Numbers are refused: TOML would read `3.10` as `3.1`.
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(D::Error::custom)
    }
}

fn kind<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Tool>, D::Error> {
    match String::deserialize(deserializer)?.as_str() {
        "jdk" => Ok(Some(Tool::Jdk)),
        "jre" => Ok(Some(Tool::Jre)),
        _ => Err(D::Error::custom("expected \"jdk\" or \"jre\"")),
    }
}

/// Only accepted so that files stay valid when there are more vendors.
fn vendor<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    if String::deserialize(deserializer)? == "temurin" {
        return Ok(());
    }
    Err(D::Error::custom("only \"temurin\" is supported for now"))
}
