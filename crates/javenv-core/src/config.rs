use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, Error as _},
};

use crate::{JavaVersion, Tool, ToolVersion, Vendor, Version, VersionReq};

/// The contents of `jv.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub java: Java,
    pub tools: Tools,
}

/// The contents of the user's `config.toml`. Only here can addresses be changed: a
/// project that could do so would decide where programs come from.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserConfig {
    pub java: Java,
    pub tools: Tools,
    pub mirrors: Mirrors,
    pub network: Network,
}

/// Addresses to use instead of the official ones.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mirrors {
    pub adoptium: Option<String>,
    pub github: Option<String>,
    pub maven: Option<String>,
    pub gradle: Option<String>,
    pub android: Option<String>,
    pub foojay: Option<String>,
    pub azul: Option<String>,
    /// For both the files and their index.
    pub corretto: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Network {
    pub proxy: Option<String>,
    /// A PEM file with certificates to trust besides those of the system.
    pub certificates: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Java {
    pub version: Option<VersionReq<JavaVersion>>,
    #[serde(deserialize_with = "kind")]
    /// With any vendor.
    pub kind: Option<Tool>,
    #[serde(deserialize_with = "vendor")]
    pub vendor: Option<Vendor>,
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

/// Reads a [`Config`] or a [`UserConfig`], or returns `None` if there is no file.
pub fn read_config<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, ConfigError> {
    let Some(text) = read(path)? else {
        return Ok(None);
    };
    let config = toml_edit::de::from_str(&text).map_err(|error| ConfigError::Invalid {
        path: path.to_owned(),
        reason: error.to_string().trim_end().to_owned(),
    })?;
    Ok(Some(config))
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
        "jdk" => Ok(Some(Tool::Jdk(Vendor::default()))),
        "jre" => Ok(Some(Tool::Jre(Vendor::default()))),
        _ => Err(D::Error::custom("expected \"jdk\" or \"jre\"")),
    }
}

fn vendor<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Vendor>, D::Error> {
    let text = String::deserialize(deserializer)?;
    text.parse().map(Some).map_err(D::Error::custom)
}

impl Runtime {
    pub fn get(&self, tool: Tool) -> Option<&VersionReq<JavaVersion>> {
        match tool {
            Tool::Maven => self.maven.as_ref(),
            Tool::Gradle => self.gradle.as_ref(),
            Tool::Groovy => self.groovy.as_ref(),
            Tool::Jdk(_) | Tool::Jre(_) => None,
        }
    }

    pub(crate) fn get_mut(&mut self, tool: Tool) -> Option<&mut VersionReq<JavaVersion>> {
        match tool {
            Tool::Maven => self.maven.as_mut(),
            Tool::Gradle => self.gradle.as_mut(),
            Tool::Groovy => self.groovy.as_mut(),
            Tool::Jdk(_) | Tool::Jre(_) => None,
        }
    }
}
