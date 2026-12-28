//! Releases of `jv` itself.

use javenv_core::{Platform, ToolVersion};

use crate::{Artifact, Checksum, Client, Error};

const URL: &str = "https://github.com/theafien/jv/releases";
const SUMS: &str = "SHA256SUMS";

#[derive(Debug)]
pub struct Release {
    pub version: ToolVersion,
    pub artifact: Artifact,
}

/// The newest release for `platform`, or `None` if there is none.
pub async fn latest(client: &Client, platform: Platform) -> Result<Option<Release>, Error> {
    let url = format!("{URL}/latest/download/{SUMS}");
    let sums = |body: &[u8]| String::from_utf8(body.to_vec()).map_err(|e| e.to_string());
    let text = client.metadata(&url, sums).await?;
    Ok(text.and_then(|text| find(&text, platform)))
}

/// Finds the line of `platform`, such as `<hash>  jv-0.1.0-linux-x64.tar.gz`. The
/// version is in the name.
fn find(sums: &str, platform: Platform) -> Option<Release> {
    // The programs for Linux work with any C library.
    let platform = platform.to_string();
    let platform = platform.trim_end_matches("-musl");
    sums.lines().find_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        let name = name.trim_start().trim_start_matches('*');
        let version = [".zip", ".tar.gz"]
            .iter()
            .find_map(|extension| name.strip_suffix(extension))?
            .strip_prefix("jv-")?
            .strip_suffix(platform)?
            .strip_suffix('-')?;
        Some(Release {
            version: version.parse().ok()?,
            artifact: Artifact {
                url: format!("{URL}/download/v{version}/{name}"),
                file_name: name.to_owned(),
                checksum: format!("sha256:{hash}").parse::<Checksum>().ok()?,
            },
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_file_for_the_platform() {
        let hash = "0".repeat(64);
        let sums = format!(
            "{hash}  jv-0.2.0-linux-aarch64.tar.gz\n{hash} *jv-0.2.0-linux-x64.tar.gz\n\
             {hash}  jv-0.2.0-windows-x64.zip\nbad  jv-0.2.0-macos-x64.tar.gz\n"
        );
        let find = |platform: &str| find(&sums, platform.parse().unwrap());
        let release = find("linux-x64").unwrap();
        assert_eq!(release.version.to_string(), "0.2.0");
        assert!(
            release
                .artifact
                .url
                .ends_with("/v0.2.0/jv-0.2.0-linux-x64.tar.gz")
        );
        let musl = find("linux-aarch64-musl").unwrap();
        assert_eq!(musl.artifact.file_name, "jv-0.2.0-linux-aarch64.tar.gz");
        assert!(find("windows-x64").is_some());
        assert!(find("windows-aarch64").is_none());
        // Without a valid checksum it cannot be verified.
        assert!(find("macos-x64").is_none());
    }
}
