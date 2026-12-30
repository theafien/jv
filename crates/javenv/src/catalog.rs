//! Where each tool finds its versions.

use std::collections::BTreeMap;

use anyhow::Result;
use futures_util::future::try_join_all;
use javenv_core::{
    Choice, JavaVersion, LockedTool, Platform, Project, Tool, ToolVersion, Vendor, Version,
    VersionReq,
};
use javenv_fetch::{
    Artifact,
    adoptium::{self, Adoptium, Depth, KNOWN_LTS},
    gradle, maven, vendors,
};

use crate::Session;

/// Which versions to look for. Catalogs may return others as well.
pub struct Query<'a, V> {
    pub req: Option<&'a VersionReq<V>>,
    /// Every version, instead of at least the newest of each line.
    pub all: bool,
    pub pre: bool,
}

pub struct Available<V> {
    pub versions: Vec<V>,
    pub lts: Vec<u32>,
}

/// With the names of platforms, or [`LockedTool::ANY`].
pub type Files = BTreeMap<String, Artifact>;

pub trait Catalog {
    type Version: Version;

    /// What `install` uses when no version is given.
    const DEFAULT: &'static str;

    /// What `project` chooses for this tool.
    fn choice<'a>(&self, project: &'a Project) -> Option<&'a Choice<Self::Version>>;

    /// How many numbers identify a release line, such as 1 for Java `21`.
    fn line_length(&self) -> usize;

    async fn available(
        &self,
        session: &Session,
        query: &Query<'_, Self::Version>,
    ) -> Result<Available<Self::Version>>;

    /// The newest version that satisfies `req`, and its file.
    async fn newest(
        &self,
        session: &Session,
        req: &VersionReq<Self::Version>,
    ) -> Result<Option<(Self::Version, Artifact)>>;

    /// The newest version that satisfies `req`, and its files by platform.
    async fn files(
        &self,
        session: &Session,
        req: &VersionReq<Self::Version>,
    ) -> Result<Option<(Self::Version, Files)>>;

    /// Whether `version` is really published at `url`, for the platform with this
    /// name or for [`LockedTool::ANY`].
    fn is_official(&self, platform: &str, version: &Self::Version, url: &str) -> bool;

    /// What to do when nothing satisfies `req`.
    async fn advice(
        &self,
        session: &Session,
        req: &VersionReq<Self::Version>,
    ) -> Result<Option<String>>;
}

/// JDKs or JREs.
pub struct Java(pub Tool);

impl Java {
    /// Whether this comes from the source with all details, and not from [`vendors`].
    fn is_temurin(&self) -> bool {
        self.0.vendor() == Some(Vendor::Temurin)
    }

    fn api(session: &Session) -> Adoptium<'_> {
        Adoptium::new(&session.client)
    }
}

impl Catalog for Java {
    type Version = JavaVersion;
    const DEFAULT: &'static str = "lts";

    fn choice<'a>(&self, project: &'a Project) -> Option<&'a Choice<JavaVersion>> {
        project
            .java
            .as_ref()
            .filter(|_| project.java_kind == self.0)
    }

    fn line_length(&self) -> usize {
        1
    }

    async fn available(
        &self,
        session: &Session,
        query: &Query<'_, JavaVersion>,
    ) -> Result<Available<JavaVersion>> {
        if !self.is_temurin() {
            let releases = vendors::releases(&session.client, self.0, session.platform).await?;
            return Ok(Available {
                versions: releases.into_iter().map(|r| r.version).collect(),
                lts: KNOWN_LTS.to_vec(),
            });
        }
        let api = Self::api(session);
        let lines = api.lines().await?;
        let mut majors = lines.majors(query.pre);
        if let Some(req) = query.req {
            majors.retain(|major| req.accepts_major(*major, &lines.lts));
        }
        let depth = if query.all { Depth::All } else { Depth::Recent };
        let releases = api
            .releases(&majors, self.0, session.platform, query.pre, depth)
            .await?;
        Ok(Available {
            versions: releases.into_iter().map(|r| r.version).collect(),
            lts: lines.lts,
        })
    }

    /// Asks about one line at a time, newest first, until one has a match.
    async fn newest(
        &self,
        session: &Session,
        req: &VersionReq<JavaVersion>,
    ) -> Result<Option<(JavaVersion, Artifact)>> {
        if !self.is_temurin() {
            let releases = vendors::releases(&session.client, self.0, session.platform).await?;
            let matching = releases
                .into_iter()
                .filter(|r| req.matches(&r.version, &KNOWN_LTS));
            let Some(release) = matching.max_by(|a, b| a.version.cmp(&b.version)) else {
                return Ok(None);
            };
            let artifact = release.artifact(&session.client).await?;
            return Ok(Some((release.version, artifact)));
        }
        let api = Self::api(session);
        let lines = api.lines().await?;
        let pre = req.is_prerelease();
        for major in lines.majors(pre) {
            if !req.accepts_major(major, &lines.lts) {
                continue;
            }
            let found = api
                .releases(&[major], self.0, session.platform, pre, Depth::All)
                .await?
                .into_iter()
                .filter(|release| req.matches(&release.version, &lines.lts))
                .max_by(|a, b| a.version.cmp(&b.version));
            if let Some(release) = found {
                return Ok(Some((release.version, release.artifact)));
            }
        }
        Ok(None)
    }

    /// Platforms that do not have the version of this one are left out.
    async fn files(
        &self,
        session: &Session,
        req: &VersionReq<JavaVersion>,
    ) -> Result<Option<(JavaVersion, Files)>> {
        let Some((version, _)) = self.newest(session, req).await? else {
            return Ok(None);
        };
        if !self.is_temurin() {
            let client = &session.client;
            let platforms = Platform::all().map(async |platform| {
                let releases = vendors::releases(client, self.0, platform).await?;
                let Some(release) = releases.into_iter().find(|r| r.version == version) else {
                    return Ok(None);
                };
                let artifact = release.artifact(client).await?;
                Ok::<_, javenv_fetch::Error>(Some((platform.to_string(), artifact)))
            });
            let files = try_join_all(platforms).await?;
            return Ok(Some((version, files.into_iter().flatten().collect())));
        }
        let api = Self::api(session);
        let (majors, pre) = ([version.major()], version.is_prerelease());
        let platforms = Platform::all().map(async |platform| {
            let releases = api.releases(&majors, self.0, platform, pre, Depth::All);
            let mut releases = releases.await?.into_iter();
            let found = releases.find(|release| release.version == version);
            Ok::<_, javenv_fetch::Error>(found.map(|r| (platform.to_string(), r.artifact)))
        });
        let files = try_join_all(platforms).await?;
        Ok(Some((version, files.into_iter().flatten().collect())))
    }

    fn is_official(&self, platform: &str, version: &JavaVersion, url: &str) -> bool {
        let Ok(platform) = platform.parse() else {
            return false;
        };
        if self.is_temurin() {
            adoptium::is_official(self.0, platform, version, url)
        } else {
            vendors::is_official(self.0, platform, version, url)
        }
    }

    async fn advice(
        &self,
        session: &Session,
        req: &VersionReq<JavaVersion>,
    ) -> Result<Option<String>> {
        let Tool::Jre(vendor) = self.0 else {
            return Ok(None);
        };
        let jdk = Self(Tool::Jdk(vendor)).newest(session, req).await?;
        let option = if vendor == Vendor::default() {
            String::new()
        } else {
            format!(" --vendor {}", vendor.id())
        };
        Ok(jdk.map(|_| format!("but there is a JDK: run `jv jdk install \"{req}\"{option}`")))
    }
}

/// Maven, Gradle or Groovy.
pub struct BuildTool(pub Tool);

enum Release {
    Gradle(gradle::Release),
    Maven(maven::Release),
}

impl Release {
    fn version(&self) -> &ToolVersion {
        match self {
            Self::Gradle(release) => &release.version,
            Self::Maven(release) => &release.version,
        }
    }
}

impl BuildTool {
    fn distribution(&self) -> &'static maven::Distribution {
        if self.0 == Tool::Groovy {
            &maven::GROOVY
        } else {
            &maven::MAVEN
        }
    }

    async fn releases(&self, session: &Session) -> Result<Vec<Release>> {
        let client = &session.client;
        if self.0 == Tool::Gradle {
            let releases = gradle::releases(client).await?;
            return Ok(releases.into_iter().map(Release::Gradle).collect());
        }
        let releases = maven::releases(client, self.distribution()).await?;
        Ok(releases.into_iter().map(Release::Maven).collect())
    }
}

impl Catalog for BuildTool {
    type Version = ToolVersion;
    const DEFAULT: &'static str = "latest";

    fn choice<'a>(&self, project: &'a Project) -> Option<&'a Choice<ToolVersion>> {
        project.tool(self.0)
    }

    /// Maven and Groovy maintain lines such as 3.9 and 3.10 at the same time.
    fn line_length(&self) -> usize {
        if self.0 == Tool::Gradle { 1 } else { 2 }
    }

    async fn available(
        &self,
        session: &Session,
        _: &Query<'_, ToolVersion>,
    ) -> Result<Available<ToolVersion>> {
        let releases = self.releases(session).await?;
        Ok(Available {
            versions: releases.iter().map(|r| r.version().clone()).collect(),
            lts: Vec::new(),
        })
    }

    async fn newest(
        &self,
        session: &Session,
        req: &VersionReq<ToolVersion>,
    ) -> Result<Option<(ToolVersion, Artifact)>> {
        let found = self
            .releases(session)
            .await?
            .into_iter()
            .filter(|release| req.matches(release.version(), &[]))
            .max_by(|a, b| a.version().cmp(b.version()));
        Ok(match found {
            None => None,
            Some(Release::Gradle(release)) => Some((release.version, release.artifact)),
            Some(Release::Maven(release)) => {
                let artifact = release.artifact(&session.client).await?;
                Some((release.version, artifact))
            }
        })
    }

    async fn files(
        &self,
        session: &Session,
        req: &VersionReq<ToolVersion>,
    ) -> Result<Option<(ToolVersion, Files)>> {
        let newest = self.newest(session, req).await?;
        Ok(newest.map(|(version, artifact)| {
            let files = [(LockedTool::ANY.to_owned(), artifact)];
            (version, files.into())
        }))
    }

    fn is_official(&self, platform: &str, version: &ToolVersion, url: &str) -> bool {
        if platform != LockedTool::ANY {
            return false;
        }
        if self.0 == Tool::Gradle {
            gradle::is_official(version, url)
        } else {
            self.distribution().is_official(version, url)
        }
    }

    async fn advice(
        &self,
        session: &Session,
        req: &VersionReq<ToolVersion>,
    ) -> Result<Option<String>> {
        // `4` does not select 4.0.0-rc-7, which is worth explaining.
        let releases = self.releases(session).await?;
        let newest = releases
            .iter()
            .map(Release::version)
            .filter(|version| req.matches_ignoring_prerelease(version))
            .max();
        Ok(newest.map(|version| format!("but there is a pre-release: {version}")))
    }
}

/// Long-term support lines for when only installed versions are considered.
pub fn known_lts(tool: Tool) -> Vec<u32> {
    if tool.is_java() {
        KNOWN_LTS.to_vec()
    } else {
        Vec::new()
    }
}
