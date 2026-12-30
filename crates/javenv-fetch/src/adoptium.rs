//! Eclipse Temurin builds, from the Adoptium API.

use futures_util::{StreamExt, TryStreamExt, stream};
use javenv_core::{Arch, JavaVersion, Libc, Os, Platform, Tool, Version};
use serde::Deserialize;

use crate::{Artifact, Checksum, Client, Error};

pub const URL: &str = "https://api.adoptium.net/v3";

/// Long-term support lines, for when the server cannot be asked.
pub const KNOWN_LTS: [u32; 5] = [8, 11, 17, 21, 25];

const PAGE_SIZE: usize = 20;
const PARALLEL_REQUESTS: usize = 8;

/// How many releases of each line to ask for.
#[derive(Debug, Clone, Copy)]
pub enum Depth {
    /// At least the newest one, with a single request.
    Recent,
    All,
}

#[derive(Debug, Clone)]
pub struct Release {
    pub version: JavaVersion,
    pub artifact: Artifact,
}

/// The Java lines that exist.
#[derive(Debug, Clone, Deserialize)]
pub struct Lines {
    #[serde(rename = "available_lts_releases")]
    pub lts: Vec<u32>,
    #[serde(rename = "available_releases")]
    released: Vec<u32>,
    #[serde(rename = "tip_version")]
    tip: u32,
}

impl Lines {
    /// Newest first. Lines without a stable release are included on request.
    pub fn majors(&self, early_access: bool) -> Vec<u32> {
        let mut majors = self.released.clone();
        if early_access {
            let newest = majors.iter().copied().max().unwrap_or(self.tip);
            majors.extend(newest + 1..=self.tip);
        }
        majors.sort_unstable_by(|a, b| b.cmp(a));
        majors
    }
}

pub struct Adoptium<'a> {
    client: &'a Client,
}

impl<'a> Adoptium<'a> {
    pub fn new(client: &'a Client) -> Self {
        Self { client }
    }

    pub async fn lines(&self) -> Result<Lines, Error> {
        let url = format!("{URL}/info/available_releases");
        let lines = self.client.json(&url).await?;
        lines.ok_or_else(|| Error::Response {
            url,
            reason: "the list of Java versions is missing".into(),
        })
    }

    /// Every release of the given lines for `platform`.
    pub async fn releases(
        &self,
        majors: &[u32],
        tool: Tool,
        platform: Platform,
        early_access: bool,
        depth: Depth,
    ) -> Result<Vec<Release>, Error> {
        let channels: &[&str] = if early_access { &["ga", "ea"] } else { &["ga"] };
        let requests: Vec<_> = majors
            .iter()
            .flat_map(|major| channels.iter().map(move |channel| (*major, *channel)))
            .collect();
        let lists: Vec<_> = stream::iter(requests)
            .map(|(major, channel)| self.line(major, channel, tool, platform, depth))
            .buffer_unordered(PARALLEL_REQUESTS)
            .try_collect()
            .await?;
        Ok(lists.into_iter().flatten().collect())
    }

    async fn line(
        &self,
        major: u32,
        channel: &str,
        tool: Tool,
        platform: Platform,
        depth: Depth,
    ) -> Result<Vec<Release>, Error> {
        let (os, arch) = names(platform);
        let mut releases = Vec::new();
        for page in 0.. {
            let url = format!(
                "{URL}/assets/feature_releases/{major}/{channel}?architecture={arch}&heap_size=normal\
                 &image_type={}&jvm_impl=hotspot&os={os}&page={page}&page_size={PAGE_SIZE}\
                 &project=jdk&sort_order=DESC&vendor=eclipse",
                tool.id(),
            );
            let found: Vec<ApiRelease> = self.client.json(&url).await?.unwrap_or_default();
            let is_last = found.len() < PAGE_SIZE;
            releases.extend(found.into_iter().filter_map(ApiRelease::into_release));
            // There are hundreds of early access builds; only recent ones matter.
            if is_last || channel == "ea" || matches!(depth, Depth::Recent) {
                break;
            }
        }
        Ok(releases)
    }
}

/// What Adoptium calls the system and the processor.
fn names(platform: Platform) -> (&'static str, &'static str) {
    let os = match platform.os {
        Os::Windows => "windows",
        Os::Macos => "mac",
        Os::Linux(Libc::Gnu) => "linux",
        Os::Linux(Libc::Musl) => "alpine-linux",
    };
    let arch = match platform.arch {
        Arch::X64 => "x64",
        Arch::Aarch64 => "aarch64",
    };
    (os, arch)
}

#[derive(Deserialize)]
struct ApiRelease {
    release_name: String,
    binaries: Vec<ApiBinary>,
}

#[derive(Deserialize)]
struct ApiBinary {
    package: Option<ApiPackage>,
}

#[derive(Deserialize)]
struct ApiPackage {
    link: String,
    name: String,
    checksum: Option<String>,
}

impl ApiRelease {
    /// Skips nightlies, whose names carry no version, and files that cannot be
    /// verified.
    fn into_release(self) -> Option<Release> {
        let version = self.release_name.parse().ok()?;
        let package = self.binaries.into_iter().find_map(|b| b.package)?;
        Some(Release {
            version,
            artifact: Artifact {
                url: package.link,
                file_name: package.name,
                checksum: Checksum::Sha256(package.checksum?),
            },
        })
    }
}

/// Where the files are; the API only refers to them.
pub const FILES_URL: &str = "https://github.com";

/// Whether `url` is the file that Adoptium published for `version` of `tool`.
pub fn is_official(tool: Tool, platform: Platform, version: &JavaVersion, url: &str) -> bool {
    let release = || {
        let project = url.strip_prefix(FILES_URL)?.strip_prefix("/adoptium/")?;
        let (repository, path) = project.split_once("/releases/download/")?;
        let (tag, file) = path.split_once('/')?;
        let expected = format!("temurin{}-binaries", version.major());
        let is_plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
        // Such as `OpenJDK21U-jdk_x64_linux_hotspot_21.0.13_9.tar.gz`.
        let (os, arch) = names(platform);
        let kind = format!("-{}_{arch}_{os}_hotspot_", tool.id());
        let is_safe = repository == expected && file.contains(&kind) && file.bytes().all(is_plain);
        let tag = tag.replace("%2B", "+");
        is_safe.then(|| tag.parse::<JavaVersion>().ok())?
    };
    release().is_some_and(|published| published == *version)
}

#[cfg(test)]
mod tests {
    use javenv_core::Vendor;

    use super::*;

    #[test]
    fn recognizes_official_files() {
        let check_for = |tool, platform: &str, version: &str, url: &str| {
            let (platform, version) = (platform.parse().unwrap(), version.parse().unwrap());
            is_official(tool, platform, &version, url)
        };
        let jdk = Tool::Jdk(Vendor::Temurin);
        let check = |version: &str, url: &str| check_for(jdk, "linux-x64", version, url);
        let base = "https://github.com/adoptium/temurin21-binaries/releases/download";
        let file = "OpenJDK21U-jdk_x64_linux_hotspot_21.0.13.1_2.tar.gz";
        assert!(check(
            "21.0.13.1+2",
            &format!("{base}/jdk-21.0.13.1%2B2/{file}")
        ));
        let old = "https://github.com/adoptium/temurin8-binaries/releases/download/jdk8u514-b01/OpenJDK8U-jdk_x64_linux_hotspot_8u514b01.tar.gz";
        assert!(check("8.0.514+1", old));
        let good = format!("{base}/jdk-21.0.13.1%2B2/{file}");
        for platform in Platform::all() {
            let expected = platform.to_string() == "linux-x64";
            let found = check_for(jdk, &platform.to_string(), "21.0.13.1+2", &good);
            assert_eq!(found, expected, "{platform}");
        }
        let jre = Tool::Jre(Vendor::Temurin);
        assert!(!check_for(jre, "linux-x64", "21.0.13.1+2", &good));
        for url in [
            // Another version under the name of this one.
            format!("{base}/jdk-21.0.2%2B13/{file}"),
            format!("{base}/jdk-21.0.13.1%2B2/../../evil/{file}"),
            format!("{base}/jdk-21.0.13.1%2B2/{file}?x"),
            format!("{base}/jdk-21.0.13.1%2B2/"),
            format!(
                "https://github.com.evil.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/{file}"
            ),
            format!(
                "https://github.com/evil/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/{file}"
            ),
            format!("https://github.com/adoptium/other/releases/download/jdk-21.0.13.1%2B2/{file}"),
        ] {
            assert!(!check("21.0.13.1+2", &url), "{url}");
        }
    }
}
