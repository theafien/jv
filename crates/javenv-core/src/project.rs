use std::{
    fmt,
    path::{Path, PathBuf},
};

use crate::{
    Config, ConfigError, JavaVersion, ParseError, Tool, ToolVersion, Vendor, Version, VersionReq,
    config::{Runtime, UserConfig, read, read_config},
    lock::{Lock, Request},
};

/// Where a version was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    CommandLine,
    Variable(&'static str),
    File(PathBuf),
    /// Nothing was chosen.
    Default,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CommandLine => f.write_str("the command line"),
            Self::Variable(name) => write!(f, "the variable {name}"),
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Default => f.write_str("the default"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Choice<V> {
    pub req: VersionReq<V>,
    pub origin: Origin,
}

/// Versions given on the command line.
#[derive(Debug, Default)]
pub struct Overrides {
    pub java: Option<VersionReq<JavaVersion>>,
    pub maven: Option<VersionReq<ToolVersion>>,
    pub gradle: Option<VersionReq<ToolVersion>>,
    pub groovy: Option<VersionReq<ToolVersion>>,
}

/// The versions that apply to a folder.
#[derive(Debug)]
pub struct Project {
    /// The folder with `jv.toml`, if there is one.
    pub root: Option<PathBuf>,
    pub java: Option<Choice<JavaVersion>>,
    /// [`Tool::Jdk`] or [`Tool::Jre`], from the chosen vendor.
    pub java_kind: Tool,
    maven: Option<Choice<ToolVersion>>,
    gradle: Option<Choice<ToolVersion>>,
    groovy: Option<Choice<ToolVersion>>,
    runtime: Runtime,
    user_runtime: Runtime,
    user_config: PathBuf,
    /// Things that the user should know about.
    pub warnings: Vec<String>,
}

impl Project {
    pub const FILE: &'static str = "jv.toml";

    /// Finds the versions for `dir`. In order of precedence: the command line,
    /// variables, `jv.toml`, files of other version managers, wrappers of Maven
    /// and Gradle, and the user's own configuration.
    pub fn load(
        dir: &Path,
        overrides: Overrides,
        variable: impl Fn(&str) -> Option<String>,
        user_config: &Path,
    ) -> Result<Self, ConfigError> {
        let mut warnings = Vec::new();
        let file = nearest(dir, Self::FILE);
        let config = match &file {
            Some(path) => read_config(path)?.unwrap_or_default(),
            None => Config::default(),
        };
        let user: UserConfig = read_config(user_config)?.unwrap_or_default();
        let others = Others::find(dir, &mut warnings)?;
        let wrappers = [
            wrapper(
                dir,
                ".mvn/wrapper/maven-wrapper.properties",
                "apache-maven-",
            )?,
            wrapper(dir, "gradle/wrapper/gradle-wrapper.properties", "gradle-")?,
        ];

        let others_vendor = others.vendor;
        let project = file.clone().unwrap_or_default();
        let java = [
            given_on_command_line(overrides.java),
            from_variable("JV_JAVA", &variable)?,
            from_file(config.java.version, &project),
            others.java,
            from_file(user.java.version, user_config),
        ];
        let [maven_wrapper, gradle_wrapper] = wrappers;
        let mut tool = |name: &str, key, given, config, other, wrapper: Option<Choice<_>>, user| {
            let choice = [
                given_on_command_line(given),
                from_variable(key, &variable)?,
                from_file(config, &project),
                other,
                wrapper.clone(),
                from_file(user, user_config),
            ]
            .into_iter()
            .flatten()
            .next();
            if let (Some(choice), Some(wrapper)) = (&choice, &wrapper)
                && choice.origin != wrapper.origin
                && !choice.req.includes(&wrapper.req)
            {
                warnings.push(format!(
                    "using {name} {} from {}, but the project's wrapper uses {}",
                    choice.req, choice.origin, wrapper.req
                ));
            }
            Ok::<_, ConfigError>(choice)
        };
        let maven = tool(
            "Maven",
            "JV_MAVEN",
            overrides.maven,
            config.tools.maven,
            others.maven,
            maven_wrapper,
            user.tools.maven,
        )?;
        let gradle = tool(
            "Gradle",
            "JV_GRADLE",
            overrides.gradle,
            config.tools.gradle,
            others.gradle,
            gradle_wrapper,
            user.tools.gradle,
        )?;
        let groovy = tool(
            "Groovy",
            "JV_GROOVY",
            overrides.groovy,
            config.tools.groovy,
            others.groovy,
            None,
            user.tools.groovy,
        )?;
        let java = java.into_iter().flatten().next();
        let kind = config.java.kind.or(user.java.kind);
        let kind = kind.unwrap_or(Tool::Jdk(Vendor::default()));
        // Files such as .sdkmanrc name the vendor next to the version.
        let vendor = others_vendor
            .filter(|(_, origin)| java.as_ref().is_some_and(|java| java.origin == *origin))
            .map(|(vendor, _)| vendor)
            .or(config.java.vendor)
            .or(user.java.vendor)
            .unwrap_or_default();
        Ok(Self {
            root: file.and_then(|path| path.parent().map(Path::to_owned)),
            java,
            java_kind: kind.with_vendor(vendor),
            maven,
            gradle,
            groovy,
            runtime: config.tools.runtime,
            user_runtime: user.tools.runtime,
            user_config: user_config.to_owned(),
            warnings,
        })
    }

    /// The version chosen for Maven, Gradle or Groovy.
    pub fn tool(&self, tool: Tool) -> Option<&Choice<ToolVersion>> {
        match tool {
            Tool::Maven => self.maven.as_ref(),
            Tool::Gradle => self.gradle.as_ref(),
            Tool::Groovy => self.groovy.as_ref(),
            Tool::Jdk(_) | Tool::Jre(_) => None,
        }
    }

    /// The Java that must run `tool`, if not the one of the project.
    pub fn runtime(&self, tool: Tool) -> Option<&VersionReq<JavaVersion>> {
        self.runtime
            .get(tool)
            .or_else(|| self.user_runtime.get(tool))
    }

    /// What runs tools that do not use the Java of the project: always a JDK.
    pub fn runtime_kind(&self) -> Tool {
        Tool::Jdk(self.java_kind.vendor().unwrap_or_default())
    }

    /// Whether everyone who works on the project makes this choice.
    pub fn is_shared(&self, origin: &Origin) -> bool {
        matches!(origin, Origin::File(path) if *path != self.user_config)
    }

    /// What `jv.lock` has to contain.
    pub fn lockable(&self) -> Vec<Request> {
        let java = self.java.as_ref().filter(|c| self.is_shared(&c.origin));
        let mut requests = Vec::new();
        requests.extend(java.map(|c| Request::Java(self.java_kind, c.req.clone())));
        for tool in [Tool::Maven, Tool::Gradle, Tool::Groovy] {
            let choice = self.tool(tool).filter(|c| self.is_shared(&c.origin));
            requests.extend(choice.map(|c| Request::Tool(tool, c.req.clone())));
            let runtime = self.runtime.get(tool);
            requests.extend(runtime.map(|req| Request::Java(self.runtime_kind(), req.clone())));
        }
        requests.sort_by_key(|r| (r.tool().id(), r.text()));
        requests.dedup_by_key(|r| (r.tool().id(), r.text()));
        requests
    }

    /// Uses the exact versions in `lock` for the choices that it covers.
    pub fn apply(&mut self, lock: &Lock) {
        let kind = self.runtime_kind();
        if let Some(choice) = self.java.as_ref().filter(|c| self.is_shared(&c.origin))
            && let Some(version) = lock.version(self.java_kind, &choice.req)
        {
            let req = VersionReq::exact(version);
            let origin = choice.origin.clone();
            self.java = Some(Choice { req, origin });
        }
        for tool in [Tool::Maven, Tool::Gradle, Tool::Groovy] {
            if let Some(choice) = self.tool(tool).filter(|c| self.is_shared(&c.origin))
                && let Some(version) = lock.version(tool, &choice.req)
            {
                let req = VersionReq::exact(version);
                let origin = choice.origin.clone();
                *self.tool_mut(tool) = Some(Choice { req, origin });
            }
            if let Some(req) = self.runtime.get_mut(tool)
                && let Some(version) = lock.version(kind, req)
            {
                *req = VersionReq::exact(version);
            }
        }
    }

    fn tool_mut(&mut self, tool: Tool) -> &mut Option<Choice<ToolVersion>> {
        match tool {
            Tool::Gradle => &mut self.gradle,
            Tool::Groovy => &mut self.groovy,
            _ => &mut self.maven,
        }
    }
}

/// The closest `name` in `dir` or in the folders that contain it.
fn nearest(dir: &Path, name: &str) -> Option<PathBuf> {
    dir.ancestors()
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn given_on_command_line<V>(req: Option<VersionReq<V>>) -> Option<Choice<V>> {
    let origin = Origin::CommandLine;
    req.map(|req| Choice { req, origin })
}

fn from_file<V>(req: Option<VersionReq<V>>, path: &Path) -> Option<Choice<V>> {
    let origin = Origin::File(path.to_owned());
    req.map(|req| Choice { req, origin })
}

fn from_variable<V: Version>(
    name: &'static str,
    variable: impl Fn(&str) -> Option<String>,
) -> Result<Option<Choice<V>>, ConfigError> {
    let Some(text) = variable(name).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let req = text
        .parse()
        .map_err(|error| invalid(Path::new(name), error))?;
    let origin = Origin::Variable(name);
    Ok(Some(Choice { req, origin }))
}

fn invalid(path: &Path, error: ParseError) -> ConfigError {
    ConfigError::Invalid {
        path: path.to_owned(),
        reason: error.to_string(),
    }
}

/// Choices in the files of jenv and SDKMAN.
#[derive(Default)]
struct Others {
    java: Option<Choice<JavaVersion>>,
    vendor: Option<(Vendor, Origin)>,
    maven: Option<Choice<ToolVersion>>,
    gradle: Option<Choice<ToolVersion>>,
    groovy: Option<Choice<ToolVersion>>,
}

impl Others {
    fn find(dir: &Path, warnings: &mut Vec<String>) -> Result<Self, ConfigError> {
        let mut found = Self::default();
        if let Some(path) = nearest(dir, ".sdkmanrc")
            && let Some(text) = read(&path)?
        {
            for line in text.lines() {
                let line = line.split('#').next().unwrap_or_default();
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                let value = value.trim();
                match key.trim() {
                    "java" => {
                        // Such as `21.0.2-tem`.
                        let (version, vendor) = value.rsplit_once('-').unwrap_or((value, "tem"));
                        let known = match vendor {
                            "tem" => Some(Vendor::Temurin),
                            "zulu" => Some(Vendor::Zulu),
                            "amzn" => Some(Vendor::Corretto),
                            "librca" => Some(Vendor::Liberica),
                            "graalce" => Some(Vendor::GraalVm),
                            _ => None,
                        };
                        if known.is_none() {
                            warnings.push(format!(
                                "{} asks for the vendor `{vendor}`; using Temurin instead",
                                path.display()
                            ));
                        }
                        let origin = Origin::File(path.clone());
                        found.vendor = Some((known.unwrap_or_default(), origin));
                        found.java = Some(parse(version, &path)?);
                    }
                    "maven" => found.maven = Some(parse(value, &path)?),
                    "gradle" => found.gradle = Some(parse_exact(value, &path)?),
                    "groovy" => found.groovy = Some(parse(value, &path)?),
                    _ => {}
                }
            }
        }
        if let Some(path) = nearest(dir, ".java-version")
            && let Some(text) = read(&path)?
            && let Some(line) = text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.starts_with('#'))
        {
            // jenv may put a vendor first, such as `temurin64-21.0.2`.
            let version = match line.split_once('-') {
                Some((name, rest)) if name.starts_with(|c: char| c.is_alphabetic()) => {
                    let name = name.trim_end_matches("64");
                    let vendor = Vendor::ALL.into_iter().find(|v| v.id() == name);
                    found.vendor = vendor.map(|v| (v, Origin::File(path.clone())));
                    rest
                }
                _ => line,
            };
            found.java = Some(parse(version, &path)?);
        }
        Ok(found)
    }
}

fn parse<V: Version>(text: &str, path: &Path) -> Result<Choice<V>, ConfigError> {
    let origin = Origin::File(path.to_owned());
    let req = text.parse().map_err(|error| invalid(path, error))?;
    Ok(Choice { req, origin })
}

/// Like [`parse`], but `8.5` does not mean `8.5.1`.
fn parse_exact<V: Version>(text: &str, path: &Path) -> Result<Choice<V>, ConfigError> {
    let origin = Origin::File(path.to_owned());
    let version = text.parse().map_err(|error| invalid(path, error))?;
    let req = VersionReq::exact(version);
    Ok(Choice { req, origin })
}

/// The version in the address of the wrapper's distribution, such as
/// `https\://services.gradle.org/distributions/gradle-8.5-bin.zip`.
fn wrapper(
    dir: &Path,
    name: &str,
    prefix: &str,
) -> Result<Option<Choice<ToolVersion>>, ConfigError> {
    let Some(path) = nearest(dir, name) else {
        return Ok(None);
    };
    let text = read(&path)?.unwrap_or_default();
    let version = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "distributionUrl")
        .and_then(|(_, url)| url.trim().rsplit('/').next()?.strip_prefix(prefix))
        .and_then(|name| {
            name.strip_suffix("-bin.zip")
                .or_else(|| name.strip_suffix("-all.zip"))
                .or_else(|| name.strip_suffix("-bin.tar.gz"))
        });
    // Other distributions, such as the Maven daemon, are not handled by `jv`.
    version
        .map(|version| parse_exact(version, &path))
        .transpose()
}
