//! Java from vendors other than Temurin.
//!
//! Zulu, Liberica and GraalVM are found with the Foojay API, which knows the files
//! of most vendors. Its version numbers have mistakes, such as swapped ones for
//! GraalVM, so versions are read from the file names. For Corretto it has no
//! checksums, so Amazon's own index is used. That has the newest release of each
//! line.

use std::collections::BTreeMap;

use javenv_core::{Arch, JavaVersion, Libc, Os, Platform, Tool, Vendor, Version};
use serde::Deserialize;
use serde_json::Value;

use crate::{Artifact, Checksum, Client, Error};

pub const FOOJAY_URL: &str = "https://api.foojay.io/disco/v3.0";
pub const AZUL_URL: &str = "https://cdn.azul.com";
pub const CORRETTO_URL: &str = "https://corretto.aws";
pub const CORRETTO_INDEX_URL: &str = "https://corretto.github.io";

#[derive(Debug, Clone)]
pub struct Release {
    pub version: JavaVersion,
    source: Source,
}

#[derive(Debug, Clone)]
enum Source {
    Known(Artifact),
    /// The address and the checksum need another request.
    Foojay {
        id: String,
        tool: Tool,
        platform: Platform,
    },
}

/// Every stable release of `tool` for `platform`.
pub async fn releases(
    client: &Client,
    tool: Tool,
    platform: Platform,
) -> Result<Vec<Release>, Error> {
    match tool.vendor() {
        Some(Vendor::Corretto) => corretto(client, tool, platform).await,
        Some(Vendor::Zulu) => foojay(client, tool, "zulu", platform).await,
        Some(Vendor::Liberica) => foojay(client, tool, "liberica", platform).await,
        Some(Vendor::GraalVm) => foojay(client, tool, "graalvm_community", platform).await,
        Some(Vendor::Temurin) | None => Ok(Vec::new()),
    }
}

#[derive(Deserialize)]
struct Foojay<T> {
    result: Vec<T>,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    filename: String,
}

#[derive(Deserialize)]
struct Details {
    direct_download_uri: String,
    checksum: String,
    checksum_type: String,
}

async fn foojay(
    client: &Client,
    tool: Tool,
    distribution: &str,
    platform: Platform,
) -> Result<Vec<Release>, Error> {
    let (os, archive) = match platform.os {
        Os::Windows => ("windows", "zip"),
        Os::Macos => ("macos", "tar.gz"),
        Os::Linux(Libc::Gnu) => ("linux&lib_c_type=glibc", "tar.gz"),
        Os::Linux(Libc::Musl) => ("linux&lib_c_type=musl", "tar.gz"),
    };
    let url = format!(
        "{FOOJAY_URL}/packages?distribution={distribution}&operating_system={os}\
         &architecture={}&archive_type={archive}&package_type={}&release_status=ga\
         &javafx_bundled=false&directly_downloadable=true",
        arch(platform),
        tool.id(),
    );
    let found: Option<Foojay<Package>> = client.json(&url).await?;
    // Zulu can have several builds of a version; the last one replaces the others.
    let mut newest = BTreeMap::new();
    for package in found.into_iter().flat_map(|found| found.result) {
        let Some((version, build)) = parse_name(tool, platform, &package.filename) else {
            continue;
        };
        let candidate = (build, package.id);
        let current = newest.entry(version).or_insert_with(|| candidate.clone());
        if candidate.0 > current.0 {
            *current = candidate;
        }
    }
    let release = |(version, (_, id))| Release {
        version,
        source: Source::Foojay { id, tool, platform },
    };
    Ok(newest.into_iter().map(release).collect())
}

fn arch(platform: Platform) -> &'static str {
    match platform.arch {
        Arch::X64 => "x64",
        Arch::Aarch64 => "aarch64",
    }
}

#[derive(Deserialize)]
struct IndexFile {
    checksum_sha256: String,
    resource: String,
}

async fn corretto(client: &Client, tool: Tool, platform: Platform) -> Result<Vec<Release>, Error> {
    let url =
        format!("{CORRETTO_INDEX_URL}/corretto-downloads/latest_links/indexmap_with_checksum.json");
    // By system, processor, kind, line and format. Parts of it for other uses look
    // different, so only what is needed is interpreted.
    let index: Option<Value> = client.json(&url).await?;
    let (os, archive) = match platform.os {
        Os::Windows => ("windows", "zip"),
        Os::Macos => ("macos", "tar.gz"),
        Os::Linux(Libc::Gnu) => ("linux", "tar.gz"),
        Os::Linux(Libc::Musl) => ("alpine", "tar.gz"),
    };
    let lines = index.as_ref().and_then(|index| {
        index
            .get(os)?
            .get(arch(platform))?
            .get(tool.id())?
            .as_object()
    });
    let release = |formats: &Value| {
        let file = IndexFile::deserialize(formats.get(archive)?).ok()?;
        let url = format!("{CORRETTO_URL}{}", file.resource);
        let file_name = url.rsplit('/').next()?.to_owned();
        let (version, _) = parse_name(tool, platform, &file_name)?;
        let artifact = Artifact {
            checksum: format!("sha256:{}", file.checksum_sha256).parse().ok()?,
            url,
            file_name,
        };
        Some(Release {
            version,
            source: Source::Known(artifact),
        })
    };
    let files = lines.into_iter().flat_map(|lines| lines.values());
    Ok(files.filter_map(release).collect())
}

impl Release {
    pub async fn artifact(&self, client: &Client) -> Result<Artifact, Error> {
        let (id, tool, platform) = match &self.source {
            Source::Known(artifact) => return Ok(artifact.clone()),
            Source::Foojay { id, tool, platform } => (id, *tool, *platform),
        };
        let page = format!("{FOOJAY_URL}/ids/{id}");
        let found: Option<Foojay<Details>> = client.json(&page).await?;
        let details = found.and_then(|found| found.result.into_iter().next());
        let details = details.ok_or_else(|| Error::Response {
            url: page.clone(),
            reason: "the package is missing".into(),
        })?;
        let url = details.direct_download_uri;
        if !is_official(tool, platform, &self.version, &url) {
            return Err(Error::Response {
                url: page,
                reason: format!("{url} is not where {tool} {} is published", self.version),
            });
        }
        let file_name = url.rsplit('/').next().unwrap_or_default().to_owned();
        let checksum = format!("{}:{}", details.checksum_type, details.checksum);
        let checksum = match checksum.parse::<Checksum>() {
            Ok(checksum) => checksum,
            // GraalVM has files with the checksum next to its downloads.
            Err(()) => {
                let sha256 = |body: &[u8]| {
                    let text = std::str::from_utf8(body).unwrap_or_default();
                    let hash = text.split_whitespace().next().unwrap_or_default();
                    let checksum = format!("sha256:{hash}").parse();
                    checksum.map_err(|()| "it is not a checksum".to_owned())
                };
                let found = client.metadata(&format!("{url}.sha256"), sha256).await?;
                found.ok_or_else(|| Error::Unverified(file_name.clone()))?
            }
        };
        Ok(Artifact {
            url,
            file_name,
            checksum,
        })
    }
}

/// Reads the version of `tool` from the name of a file, and the number that the
/// vendor gives to the build, if there is one. `None` for files for another platform
/// and for other kinds of files, such as those with JavaFX or CRaC.
fn parse_name(tool: Tool, platform: Platform, name: &str) -> Option<(JavaVersion, Vec<u32>)> {
    let kind = tool.id();
    let numbers = |text: &str| -> Option<Vec<u32>> {
        text.split('.').map(|part| part.parse().ok()).collect()
    };
    let version = |text: &str| text.parse::<JavaVersion>().ok();
    // What follows the version has to start with one of these.
    let fits = |rest: &str, names: &[&str], end: &str| {
        let mut names = names.iter().filter_map(|name| rest.strip_prefix(name));
        names.any(|rest| rest.starts_with(end))
    };
    let arch = arch(platform);
    let musl = platform.os == Os::Linux(Libc::Musl);
    let (version, build) = match tool.vendor()? {
        Vendor::Temurin => return None,
        // zulu21.54.201-ca-jdk21.0.13.1-win_x64.zip
        Vendor::Zulu => {
            let (build, rest) = name.strip_prefix("zulu")?.split_once('-')?;
            let rest = rest.strip_prefix("ca-")?.strip_prefix(kind)?;
            let (text, rest) = rest.split_once('-')?;
            let names: &[_] = match platform.os {
                Os::Windows => &["win_"],
                // Both are used.
                Os::Macos => &["macosx_", "macos_"],
                Os::Linux(Libc::Gnu) => &["linux_"],
                Os::Linux(Libc::Musl) => &["linux_musl_"],
            };
            if !fits(rest, names, &format!("{arch}.")) {
                return None;
            }
            (version(text)?, numbers(build)?)
        }
        // amazon-corretto-21.0.13.1.2-windows-x64-jdk.zip and, for Java 8,
        // amazon-corretto-8.514.01.1-windows-x64-jdk.zip
        Vendor::Corretto => {
            let rest = name.strip_prefix("amazon-corretto-")?;
            let is_jre = rest.contains("-jre.");
            if is_jre != matches!(tool, Tool::Jre(_)) {
                return None;
            }
            let (text, rest) = rest.split_once('-')?;
            let name = match platform.os {
                Os::Windows => "windows-",
                Os::Macos => "macosx-",
                Os::Linux(Libc::Gnu) => "linux-",
                Os::Linux(Libc::Musl) => "alpine-linux-",
            };
            if !fits(rest, &[name], arch) {
                return None;
            }
            let mut numbers = numbers(text)?;
            if numbers[0] == 8 {
                numbers.insert(1, 0);
            }
            let numbers: Vec<_> = numbers.iter().map(u32::to_string).collect();
            (version(&numbers.join("."))?, Vec::new())
        }
        // bellsoft-jdk21.0.13.1+5-windows-amd64.zip and bellsoft-jdk8u514+5-...
        Vendor::Liberica => {
            let rest = name.strip_prefix("bellsoft-")?.strip_prefix(kind)?;
            let (text, rest) = rest.split_once('-')?;
            let os = match platform.os {
                Os::Windows => "windows-",
                Os::Macos => "macos-",
                Os::Linux(_) => "linux-",
            };
            // Anything after these marks another kind of file.
            let arch = match platform.arch {
                Arch::X64 if !musl => "amd64",
                _ => arch,
            };
            let end = if musl { "-musl." } else { "." };
            if !fits(rest, &[os], &format!("{arch}{end}")) {
                return None;
            }
            let version = match text.split_once('+') {
                Some((update, build)) if update.contains('u') => {
                    version(&format!("{update}-b{build}"))
                }
                _ => version(text),
            };
            (version?, Vec::new())
        }
        // graalvm-community-jdk-21.0.2_windows-x64_bin.zip and, since 25,
        // graalvm-community-jdk-25i6-25.0.5.1_windows-x64_bin.zip
        Vendor::GraalVm => {
            let rest = name.strip_prefix("graalvm-community-")?;
            let rest = rest.strip_prefix(kind)?.strip_prefix('-')?;
            let (text, rest) = rest.split_once('_')?;
            let os = match platform.os {
                Os::Windows => "windows-",
                Os::Macos => "macos-",
                Os::Linux(Libc::Gnu) => "linux-",
                Os::Linux(Libc::Musl) => return None,
            };
            if !fits(rest, &[os], &format!("{arch}_")) {
                return None;
            }
            (version(text.rsplit('-').next()?)?, Vec::new())
        }
    };
    (version.major() >= 8 && !version.is_prerelease()).then_some((version, build))
}

/// Whether `url` is where the vendor publishes `version` of `tool`.
pub fn is_official(tool: Tool, platform: Platform, version: &JavaVersion, url: &str) -> bool {
    let github = |project: &str| format!("https://github.com/{project}/releases/download/");
    let (base, folders) = match tool.vendor() {
        Some(Vendor::Zulu) => (format!("{AZUL_URL}/zulu/bin/"), 0),
        Some(Vendor::Corretto) => (format!("{CORRETTO_URL}/downloads/resources/"), 1),
        Some(Vendor::Liberica) => (github("bell-sw/Liberica"), 1),
        Some(Vendor::GraalVm) => (github("graalvm/graalvm-ce-builds"), 1),
        Some(Vendor::Temurin) | None => return false,
    };
    let is_plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+');
    let Some(path) = url.strip_prefix(&base) else {
        return false;
    };
    let parts: Vec<_> = path.split('/').collect();
    let is_safe = |part: &&str| {
        !part.is_empty() && !part.contains("..") && part.bytes().all(is_plain) && *part != "."
    };
    parts.len() == folders + 1
        && parts.iter().all(is_safe)
        && parse_name(tool, platform, parts[folders]).is_some_and(|(found, _)| found == *version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(vendor: Vendor, name: &str) -> Option<String> {
        let tool = if name.contains("jre") {
            Tool::Jre(vendor)
        } else {
            Tool::Jdk(vendor)
        };
        // The platform that the name mentions.
        let platform =
            Platform::all().find(|platform| parse_name(tool, *platform, name).is_some())?;
        parse_name(tool, platform, name).map(|(version, _)| version.to_string())
    }

    #[test]
    fn reads_versions_from_names() {
        use Vendor::{Corretto, GraalVm, Liberica, Zulu};
        for (vendor, name, expected) in [
            (
                Zulu,
                "zulu21.54.201-ca-jdk21.0.13.1-win_x64.zip",
                "21.0.13.1",
            ),
            (
                Zulu,
                "zulu8.98.0.201-ca-jre8.0.514-linux_x64.tar.gz",
                "8.0.514",
            ),
            (
                Corretto,
                "amazon-corretto-21.0.13.1.2-linux-x64.tar.gz",
                "21.0.13.1.2",
            ),
            (
                Corretto,
                "amazon-corretto-8.514.01.1-windows-x64-jdk.zip",
                "8.0.514.1.1",
            ),
            (
                Corretto,
                "amazon-corretto-8.514.01.1-windows-x64-jre.zip",
                "8.0.514.1.1",
            ),
            (
                Liberica,
                "bellsoft-jdk21.0.13.1+5-windows-amd64.zip",
                "21.0.13.1+5",
            ),
            (
                Liberica,
                "bellsoft-jdk8u514+5-linux-x64-musl.tar.gz",
                "8.0.514+5",
            ),
            (
                GraalVm,
                "graalvm-community-jdk-21.0.2_linux-x64_bin.tar.gz",
                "21.0.2",
            ),
            (
                GraalVm,
                "graalvm-community-jdk-25i6-25.0.5.1_macos-x64_bin.tar.gz",
                "25.0.5.1",
            ),
        ] {
            assert_eq!(read(vendor, name).as_deref(), Some(expected), "{name}");
        }
        for (vendor, name) in [
            (Zulu, "zulu21.54.201-ca-fx-jdk21.0.13.1-win_x64.zip"),
            (Zulu, "zulu21.54.201-ca-crac-jdk21.0.13.1-linux_x64.tar.gz"),
            (Zulu, "zulu1.6.0_42-6.2.0.9-x86lx64.zip"),
            (Zulu, "zulu7.56.0.11-ca-jdk7.0.352-win_x64.zip"),
            (
                Liberica,
                "bellsoft-jdk21.0.13.1+5-windows-amd64-full.zip.txt/../x",
            ),
            (Liberica, "openjdk-21.0.2.zip"),
            (GraalVm, "graalvm-ce-java17-windows-amd64-22.3.0.zip"),
        ] {
            assert_eq!(read(vendor, name), None, "{name}");
        }
        let jre = Tool::Jre(Vendor::Corretto);
        let linux = "linux-x64".parse().unwrap();
        assert!(parse_name(jre, linux, "amazon-corretto-21.0.13.1.2-linux-x64.tar.gz").is_none());
    }

    /// Every name belongs to one platform, as published.
    #[test]
    fn tells_platforms_apart() {
        use Vendor::{Corretto, GraalVm, Liberica, Zulu};
        for (vendor, start, ends) in [
            (
                Zulu,
                "zulu21.54.201-ca-jdk21.0.13.1-",
                [
                    ("windows-x64", "win_x64.zip"),
                    ("macos-aarch64", "macosx_aarch64.tar.gz"),
                    ("macos-aarch64", "macos_aarch64.tar.gz"),
                    ("linux-x64", "linux_x64.tar.gz"),
                    ("linux-x64-musl", "linux_musl_x64.tar.gz"),
                ],
            ),
            (
                Corretto,
                "amazon-corretto-21.0.13.1.2-",
                [
                    ("windows-x64", "windows-x64-jdk.zip"),
                    ("macos-aarch64", "macosx-aarch64.tar.gz"),
                    ("linux-aarch64", "linux-aarch64.tar.gz"),
                    ("linux-x64", "linux-x64.tar.gz"),
                    ("linux-x64-musl", "alpine-linux-x64.tar.gz"),
                ],
            ),
            (
                Liberica,
                "bellsoft-jdk21.0.13.1+5-",
                [
                    ("windows-x64", "windows-amd64.zip"),
                    ("macos-aarch64", "macos-aarch64.tar.gz"),
                    ("linux-x64", "linux-amd64.tar.gz"),
                    ("linux-x64-musl", "linux-x64-musl.tar.gz"),
                    ("linux-aarch64-musl", "linux-aarch64-musl.tar.gz"),
                ],
            ),
            (
                GraalVm,
                "graalvm-community-jdk-21.0.2_",
                [
                    ("windows-x64", "windows-x64_bin.zip"),
                    ("macos-x64", "macos-x64_bin.tar.gz"),
                    ("macos-aarch64", "macos-aarch64_bin.tar.gz"),
                    ("linux-x64", "linux-x64_bin.tar.gz"),
                    ("linux-aarch64", "linux-aarch64_bin.tar.gz"),
                ],
            ),
        ] {
            for (expected, end) in ends {
                let name = format!("{start}{end}");
                let found = Platform::all()
                    .filter(|platform| parse_name(Tool::Jdk(vendor), *platform, &name).is_some());
                let found: Vec<_> = found.map(|platform| platform.to_string()).collect();
                assert_eq!(found, [expected], "{name}");
            }
        }
    }

    #[test]
    fn recognizes_official_files() {
        let check = |vendor, version: &str, url: &str| {
            let platform = "windows-x64".parse().unwrap();
            is_official(Tool::Jdk(vendor), platform, &version.parse().unwrap(), url)
        };
        let zulu = "zulu21.54.201-ca-jdk21.0.13.1-win_x64.zip";
        let good = format!("https://cdn.azul.com/zulu/bin/{zulu}");
        assert!(check(Vendor::Zulu, "21.0.13.1", &good));
        let liberica = "https://github.com/bell-sw/Liberica/releases/download/8u514+5/\
                        bellsoft-jdk8u514+5-windows-amd64.zip";
        assert!(check(Vendor::Liberica, "8.0.514+5", liberica));
        assert!(!check(Vendor::Zulu, "21.0.2", &good));
        assert!(!check(Vendor::Corretto, "21.0.13.1", &good));
        for url in [
            format!("https://cdn.azul.com.evil.com/zulu/bin/{zulu}"),
            format!("https://cdn.azul.com/zulu/bin/../../evil/{zulu}"),
            format!("https://cdn.azul.com/zulu/bin/x/{zulu}"),
            format!("https://cdn.azul.com/zulu/bin/{zulu}?x=1"),
            format!("https://github.com/evil/Liberica/releases/download/x/{zulu}"),
        ] {
            assert!(!check(Vendor::Zulu, "21.0.13.1", &url), "{url}");
        }
    }
}
