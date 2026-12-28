//! Gradle releases, from the service that Gradle itself uses.

use javenv_core::ToolVersion;
use serde::Deserialize;

use crate::{Artifact, Checksum, Client, Error};

pub const URL: &str = "https://services.gradle.org";

#[derive(Debug, Clone)]
pub struct Release {
    pub version: ToolVersion,
    pub artifact: Artifact,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiRelease {
    version: String,
    download_url: String,
    checksum: Option<String>,
    broken: bool,
    snapshot: bool,
    nightly: bool,
    release_nightly: bool,
}

/// Every release and pre-release, without nightlies or withdrawn versions.
pub async fn releases(client: &Client) -> Result<Vec<Release>, Error> {
    let url = format!("{URL}/versions/all");
    let found: Vec<ApiRelease> = client.json(&url).await?.ok_or_else(|| Error::Response {
        url,
        reason: "the list of versions is missing".into(),
    })?;
    Ok(found
        .into_iter()
        .filter(|r| !(r.broken || r.snapshot || r.nightly || r.release_nightly))
        .filter_map(|release| {
            let file_name = release.download_url.rsplit('/').next()?.to_owned();
            Some(Release {
                version: release.version.parse().ok()?,
                artifact: Artifact {
                    url: release.download_url,
                    file_name,
                    checksum: Checksum::Sha256(release.checksum?),
                },
            })
        })
        .collect())
}

/// Whether `url` is where Gradle publishes `version`.
pub fn is_official(version: &ToolVersion, url: &str) -> bool {
    let name = format!("gradle-{version}-bin.zip");
    [
        format!("{URL}/distributions/{name}"),
        format!("{URL}/distributions-snapshots/{name}"),
    ]
    .iter()
    .any(|official| official == url)
}
