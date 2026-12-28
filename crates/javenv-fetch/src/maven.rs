//! Distributions published in Maven Central: Maven itself and Groovy.

use futures_util::future::try_join_all;
use javenv_core::ToolVersion;
use roxmltree::Document;

use crate::{Artifact, Checksum, Client, Error};

pub const URL: &str = "https://repo.maven.apache.org/maven2";

/// Where a distribution is published.
#[derive(Debug)]
pub struct Distribution {
    /// Groups to look in. Groovy moved from one to another in version 4.
    groups: &'static [&'static str],
    artifact: &'static str,
    /// What follows the version in the file name.
    suffix: &'static str,
}

pub const MAVEN: Distribution = Distribution {
    groups: &["org/apache/maven"],
    artifact: "apache-maven",
    suffix: "-bin.zip",
};

pub const GROOVY: Distribution = Distribution {
    groups: &["org/apache/groovy", "org/codehaus/groovy"],
    artifact: "groovy-binary",
    suffix: ".zip",
};

impl Distribution {
    fn url(&self, group: &str, version: &str) -> String {
        let Self {
            artifact, suffix, ..
        } = self;
        format!("{URL}/{group}/{artifact}/{version}/{artifact}-{version}{suffix}")
    }

    /// Whether `url` is where `version` is published.
    pub fn is_official(&self, version: &ToolVersion, url: &str) -> bool {
        let version = version.to_string();
        self.groups
            .iter()
            .any(|group| self.url(group, &version) == url)
    }
}

#[derive(Debug, Clone)]
pub struct Release {
    pub version: ToolVersion,
    /// Address of the file.
    url: String,
}

/// Every published version, including pre-releases.
///
/// The `release` in the metadata is ignored: it can be a release candidate.
pub async fn releases(client: &Client, distribution: &Distribution) -> Result<Vec<Release>, Error> {
    let artifact = distribution.artifact;
    let lists = distribution.groups.iter().map(async |group| {
        let base = format!("{URL}/{group}/{artifact}");
        let url = format!("{base}/maven-metadata.xml");
        let versions = client.metadata(&url, versions).await?;
        let versions = versions.ok_or_else(|| Error::Response {
            url,
            reason: "the list of versions is missing".into(),
        })?;
        Ok(versions.into_iter().filter_map(move |version| {
            Some(Release {
                url: distribution.url(group, &version),
                version: version.parse().ok()?,
            })
        }))
    });
    Ok(try_join_all(lists).await?.into_iter().flatten().collect())
}

fn versions(body: &[u8]) -> Result<Vec<String>, String> {
    let text = std::str::from_utf8(body).map_err(|e| e.to_string())?;
    let document = Document::parse(text).map_err(|e| e.to_string())?;
    let names = document.descendants().filter(|n| n.has_tag_name("version"));
    Ok(names
        .filter_map(|n| Some(n.text()?.trim().to_owned()))
        .collect())
}

impl Release {
    /// Finds the strongest checksum published for this release.
    pub async fn artifact(&self, client: &Client) -> Result<Artifact, Error> {
        let file_name = self.url.rsplit('/').next().unwrap_or_default().to_owned();
        type Kind = fn(String) -> Checksum;
        // Before 2019 or so, only SHA-1 was published.
        let kinds: [(&str, usize, Kind); 2] = [
            ("sha512", 128, Checksum::Sha512),
            ("sha1", 40, Checksum::Sha1),
        ];
        for (extension, length, kind) in kinds {
            let url = format!("{}.{extension}", self.url);
            let hash = client.metadata(&url, |body| checksum(body, length)).await?;
            if let Some(hash) = hash {
                return Ok(Artifact {
                    url: self.url.clone(),
                    file_name,
                    checksum: kind(hash),
                });
            }
        }
        Err(Error::Unverified(file_name))
    }
}

/// Some files have the name of the archive after the checksum.
fn checksum(body: &[u8], length: usize) -> Result<String, String> {
    std::str::from_utf8(body)
        .ok()
        .and_then(|text| text.split_whitespace().next())
        .filter(|hash| hash.len() == length && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
        .ok_or_else(|| "it is not a checksum".into())
}
