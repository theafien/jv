use std::{collections::BTreeMap, path::Path};

use serde::{Deserialize, Serialize};

use crate::{
    ConfigError, JavaVersion, Platform, Tool, ToolVersion, Version, VersionReq,
    config::{read, read_config},
};

const FORMAT: u32 = 1;
const HEADER: &str = "# Created by jv. Commit this file, and change it only with `jv lock`.\n";

/// The contents of `jv.lock`: the exact files behind the choices of a project,
/// for every platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    format: u32,
    #[serde(default, rename = "tool")]
    pub tools: Vec<LockedTool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedTool {
    /// As in [`Tool::id`].
    pub name: String,
    /// What the project asked for.
    pub request: String,
    pub version: String,
    /// By platform, or only [`LockedTool::ANY`].
    pub files: BTreeMap<String, LockedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedFile {
    pub url: String,
    pub checksum: String,
}

impl LockedTool {
    /// For files that work on every platform.
    pub const ANY: &'static str = "any";

    pub fn file(&self, platform: Platform) -> Option<&LockedFile> {
        self.files
            .get(&platform.to_string())
            .or_else(|| self.files.get(Self::ANY))
    }
}

/// Something that a project asks for.
#[derive(Debug, Clone)]
pub enum Request {
    Java(Tool, VersionReq<JavaVersion>),
    Tool(Tool, VersionReq<ToolVersion>),
}

impl Request {
    pub fn tool(&self) -> Tool {
        match self {
            Self::Java(tool, _) | Self::Tool(tool, _) => *tool,
        }
    }

    pub fn text(&self) -> String {
        match self {
            Self::Java(_, req) => req.to_string(),
            Self::Tool(_, req) => req.to_string(),
        }
    }
}

impl Lock {
    pub const FILE: &'static str = "jv.lock";

    pub fn new(tools: Vec<LockedTool>) -> Self {
        let format = FORMAT;
        Self { format, tools }
    }

    /// Reads `path`, or returns `None` if there is no such file.
    pub fn read(path: &Path) -> Result<Option<Self>, ConfigError> {
        #[derive(Deserialize)]
        struct Format {
            format: u32,
        }
        // Checked first, as the rest may look different in other formats.
        let format: Option<Format> = read_config(path)?;
        match format {
            None => Ok(None),
            Some(Format { format: FORMAT }) => read_config(path),
            Some(_) => Err(ConfigError::Invalid {
                path: path.to_owned(),
                reason: "it was created by another version of jv".into(),
            }),
        }
    }

    /// Whether writing this lock to `path` would change it.
    pub fn differs_from(&self, path: &Path) -> bool {
        // Git may have changed the line breaks.
        let current = read(path).ok().flatten().unwrap_or_default();
        current.replace("\r\n", "\n") != self.to_string()
    }

    /// What was locked for `request`, if it is still valid.
    pub fn find(&self, request: &Request) -> Option<&LockedTool> {
        match request {
            Request::Java(tool, req) => self.entry(*tool, req).map(|(entry, _)| entry),
            Request::Tool(tool, req) => self.entry(*tool, req).map(|(entry, _)| entry),
        }
    }

    pub(crate) fn version<V: Version>(&self, tool: Tool, req: &VersionReq<V>) -> Option<V> {
        self.entry(tool, req).map(|(_, version)| version)
    }

    fn entry<V: Version>(&self, tool: Tool, req: &VersionReq<V>) -> Option<(&LockedTool, V)> {
        let text = req.to_string();
        self.tools
            .iter()
            .filter(|entry| entry.name == tool.id() && entry.request == text)
            .find_map(|entry| {
                let version: V = entry.version.parse().ok()?;
                // Which lines have long-term support is not known here, so the
                // word of whoever created the lock is taken for that.
                let lts = [version.major()];
                req.matches(&version, &lts).then_some((entry, version))
            })
    }

    /// Whether this contains all of `requests` and nothing else.
    pub fn covers(&self, requests: &[Request]) -> bool {
        self.tools.len() == requests.len() && requests.iter().all(|r| self.find(r).is_some())
    }
}

impl std::fmt::Display for Lock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "{HEADER}format = {}", self.format)?;
        let quote = |text: &str| toml_edit::Value::from(text).to_string();
        for tool in &self.tools {
            write!(
                f,
                "\n[[tool]]\nname = {}\nrequest = {}\nversion = {}\n",
                quote(&tool.name),
                quote(&tool.request),
                quote(&tool.version)
            )?;
            for (platform, file) in &tool.files {
                write!(
                    f,
                    "\n[tool.files.{platform}]\nurl = {}\nchecksum = {}\n",
                    quote(&file.url),
                    quote(&file.checksum)
                )?;
            }
        }
        Ok(())
    }
}
