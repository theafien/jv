//! Android SDK packages, from the index that `sdkmanager` uses.

use std::{cmp::Ordering, collections::BTreeMap, fmt, str::FromStr};

use javenv_core::{Arch, Os, Platform};
use roxmltree::{Document, Node};
use sha1::{Digest, Sha1};

use crate::{Artifact, Checksum, Client, Error};

pub const URL: &str = "https://dl.google.com/android/repository";
const INDEX: &str = "repository2-3.xml";

/// A package revision, such as `36.0.0` or `37.0.0 rc1`.
#[derive(Debug, Clone)]
pub struct Revision {
    numbers: Vec<u32>,
    preview: Option<u32>,
}

impl Revision {
    fn key(&self) -> (&[u32], bool, Option<u32>) {
        let length = self
            .numbers
            .iter()
            .rposition(|n| *n != 0)
            .map_or(0, |i| i + 1);
        // A preview comes before the release itself.
        (
            &self.numbers[..length],
            self.preview.is_none(),
            self.preview,
        )
    }
}

impl FromStr for Revision {
    type Err = ();

    fn from_str(input: &str) -> Result<Self, ()> {
        let (numbers, preview) = match input.trim().split_once([' ', '-']) {
            Some((numbers, preview)) => (numbers, Some(preview)),
            None => (input.trim(), None),
        };
        let numbers: Result<_, _> = numbers.split('.').map(str::parse).collect();
        let preview = preview.map(|p| p.trim_start_matches("rc").parse());
        Ok(Self {
            numbers: numbers.map_err(drop)?,
            preview: preview.transpose().map_err(drop)?,
        })
    }
}

impl fmt::Display for Revision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let numbers: Vec<_> = self.numbers.iter().map(u32::to_string).collect();
        f.write_str(&numbers.join("."))?;
        match self.preview {
            Some(preview) => write!(f, " rc{preview}"),
            None => Ok(()),
        }
    }
}

impl Ord for Revision {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for Revision {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Revision {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Revision {}

#[derive(Debug, Clone)]
pub struct Package {
    /// The name `sdkmanager` uses, such as `platforms;android-36`.
    pub id: String,
    pub revision: Revision,
    pub stable: bool,
    pub obsolete: bool,
    /// Refers to [`Index::licenses`].
    pub license: Option<String>,
    pub dependencies: Vec<String>,
    pub artifact: Artifact,
}

#[derive(Debug, Clone)]
pub struct License {
    pub id: String,
    pub text: String,
}

impl License {
    /// Identifies the text in the SDK's `licenses` folder, where Gradle and
    /// `sdkmanager` look for it. They hash the text with its line breaks undone.
    pub fn hash(&self) -> String {
        crate::hex(&Sha1::digest(unwrap_lines(&self.text)))
    }
}

/// Packages available for one platform.
#[derive(Debug)]
pub struct Index {
    pub packages: Vec<Package>,
    pub licenses: BTreeMap<String, License>,
}

impl Index {
    pub async fn fetch(client: &Client, platform: Platform) -> Result<Self, Error> {
        let url = format!("{URL}/{INDEX}");
        let index = client
            .metadata(&url, |body| {
                let text = std::str::from_utf8(body).map_err(|e| e.to_string())?;
                Self::parse(text, URL, platform)
            })
            .await?;
        index.ok_or_else(|| Error::Response {
            url,
            reason: "the package index is missing".into(),
        })
    }

    fn parse(text: &str, base: &str, platform: Platform) -> Result<Self, String> {
        let document = Document::parse(text).map_err(|e| e.to_string())?;
        let root = document.root_element();
        let packages: Vec<_> = children(root, "remotePackage")
            .filter_map(|node| package(node, base, platform))
            .collect();
        if packages.is_empty() {
            return Err("it lists no packages for this system".into());
        }
        let licenses = children(root, "license")
            .filter_map(|node| {
                // It becomes the name of a file.
                let id = node.attribute("id").filter(|id| is_safe(id))?.to_owned();
                let text = node.text()?.to_owned();
                Some((id.clone(), License { id, text }))
            })
            .collect();
        Ok(Self { packages, licenses })
    }

    /// The best package called `id`: stable ones first, then the newest.
    pub fn find(&self, id: &str, preview: bool) -> Option<&Package> {
        self.packages
            .iter()
            .filter(|p| p.id == id && (preview || p.stable))
            .max_by(|a, b| {
                (a.stable, !a.obsolete, &a.revision).cmp(&(b.stable, !b.obsolete, &b.revision))
            })
    }

    /// What is needed to build for an API level such as `36`: its platform,
    /// matching build tools and the command-line programs. Without a level, uses
    /// the newest one.
    pub fn for_api(&self, level: Option<&str>) -> Option<Vec<&Package>> {
        let newest = |prefix: &str, accept: &dyn Fn(&[u32]) -> bool| {
            self.packages
                .iter()
                .filter(|p| p.stable && !p.obsolete)
                .filter_map(|p| Some((numbers(p.id.strip_prefix(prefix)?)?, p)))
                .filter(|(numbers, _)| accept(numbers))
                .max_by(|a, b| a.0.cmp(&b.0))
        };
        let platform = "platforms;android-";
        let (api, platform) = match level {
            None => newest(platform, &|_| true)?,
            Some(level) => {
                let wanted = numbers(level)?;
                newest(platform, &|n| n == wanted)
                    // Since 37, platforms are called `android-37.0`.
                    .or_else(|| newest(platform, &|n| n.starts_with(&wanted)))?
            }
        };
        let tools = newest("build-tools;", &|n| n[0] == api[0])
            .or_else(|| newest("build-tools;", &|_| true))?;
        Some(vec![
            platform,
            tools.1,
            self.find("platform-tools", false)?,
            self.find("cmdline-tools;latest", false)?,
        ])
    }

    /// The newest package of each kind, such as `ndk` or `platforms`.
    pub fn newest_of_each_kind(&self, preview: bool) -> Vec<&Package> {
        // Platforms and sources are numbered by API level; their revision only
        // counts the updates to that level.
        let key = |p: &Package| match p.id.split_once(";android-") {
            Some((_, level)) => (numbers(level), p.revision.clone()),
            None => (None, p.revision.clone()),
        };
        let mut newest: BTreeMap<&str, &Package> = BTreeMap::new();
        for package in &self.packages {
            if package.obsolete || !(preview || package.stable) {
                continue;
            }
            let kind = package.id.split(';').next().unwrap_or_default();
            let best = newest.entry(kind).or_insert(package);
            if key(package) > key(best) {
                *best = package;
            }
        }
        newest.into_values().collect()
    }

    /// `packages` and everything they depend on, without repetition. Fails with
    /// the name of a missing dependency.
    pub fn with_dependencies<'a>(
        &'a self,
        packages: Vec<&'a Package>,
        preview: bool,
    ) -> Result<Vec<&'a Package>, String> {
        let mut result: Vec<&Package> = Vec::new();
        let mut pending = packages;
        while let Some(package) = pending.pop() {
            if result.iter().any(|p| p.id == package.id) {
                continue;
            }
            result.push(package);
            for id in &package.dependencies {
                let found = self.find(id, preview || !package.stable);
                pending.push(found.ok_or_else(|| id.clone())?);
            }
        }
        result.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(result)
    }
}

fn children<'a, 'b: 'a>(node: Node<'a, 'b>, name: &'a str) -> impl Iterator<Item = Node<'a, 'b>> {
    node.children().filter(move |c| c.tag_name().name() == name)
}

fn child_text<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    let child = node.children().find(|c| c.tag_name().name() == name)?;
    child.text().map(str::trim)
}

/// Whether a name from the index can be the name of a file or folder.
fn is_safe(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// `None` for packages that do not run on `platform` or cannot be understood.
fn package(node: Node, base: &str, platform: Platform) -> Option<Package> {
    let id = node.attribute("path")?;
    // The id becomes a path inside the SDK.
    if !id.split(';').all(is_safe) {
        return None;
    }
    let revision = children(node, "revision").next()?;
    let number = |name| child_text(revision, name)?.parse().ok();
    let preview = number("preview");
    let numbers = ["major", "minor", "micro"]
        .into_iter()
        .map_while(number)
        .collect();
    let reference = |name| {
        node.children()
            .find(|c| c.tag_name().name() == name)?
            .attribute("ref")
    };
    Some(Package {
        id: id.to_owned(),
        revision: Revision { numbers, preview },
        // Google also puts release candidates in the stable channel.
        stable: reference("channelRef") == Some("channel-0") && preview.is_none(),
        obsolete: node.attribute("obsolete") == Some("true"),
        license: reference("uses-license").map(str::to_owned),
        dependencies: children(node, "dependencies")
            .flat_map(|n| n.children().filter_map(|d| d.attribute("path")))
            .map(str::to_owned)
            .collect(),
        artifact: artifact(node, base, platform)?,
    })
}

fn artifact(node: Node, base: &str, platform: Platform) -> Option<Artifact> {
    let os = match platform.os {
        Os::Windows => "windows",
        Os::Macos => "macosx",
        Os::Linux(_) => "linux",
    };
    let arch = match platform.arch {
        Arch::X64 => "x64",
        Arch::Aarch64 => "aarch64",
    };
    // Windows and macOS on ARM can also run programs for x64.
    let emulates = !matches!(platform.os, Os::Linux(_));
    let (_, archive) = children(children(node, "archives").next()?, "archive")
        .filter(|a| child_text(*a, "host-os").is_none_or(|host| host == os))
        .filter_map(|a| match child_text(a, "host-arch") {
            Some(host) if host == arch => Some((2, a)),
            None => Some((1, a)),
            Some("x64") if emulates => Some((0, a)),
            Some(_) => None,
        })
        .max_by_key(|(preference, _)| *preference)?;
    let complete = children(archive, "complete").next()?;
    let checksum = children(complete, "checksum").next()?;
    let checksum = match checksum.attribute("type") {
        // Older indexes have no type and always mean SHA-1.
        Some("sha1") | None => Checksum::Sha1(checksum.text()?.trim().to_owned()),
        Some("sha-256" | "sha256") => Checksum::Sha256(checksum.text()?.trim().to_owned()),
        Some(_) => return None,
    };
    let file_name = child_text(complete, "url")?;
    Some(Artifact {
        url: format!("{base}/{file_name}"),
        file_name: file_name.to_owned(),
        checksum,
    })
}

/// Reads `36.0.0`. Previews and extension levels such as `36-ext18` are refused.
fn numbers(text: &str) -> Option<Vec<u32>> {
    text.split('.').map(|part| part.parse().ok()).collect()
}

/// The same transformation as `TrimStringAdapter` in Google's `sdklib`.
fn unwrap_lines(text: &str) -> String {
    let mut previous = None;
    let mut trimmed = Vec::new();
    for c in text.chars() {
        let after_space = previous.is_some_and(char::is_whitespace);
        if !(after_space && matches!(c, ' ' | '\t')) {
            trimmed.push(c);
        }
        previous = Some(c);
    }
    let mut result = String::with_capacity(trimmed.len());
    for (i, c) in trimmed.iter().enumerate() {
        let is_break = |c: Option<&char>| c == Some(&'\n');
        let alone = !is_break(i.checked_sub(1).and_then(|i| trimmed.get(i)))
            && !is_break(trimmed.get(i + 1));
        let c = if *c == '\n' && alone { ' ' } else { *c };
        if !(c == ' ' && result.ends_with(' ')) {
            result.push(c);
        }
    }
    result.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = include_str!("../tests/android.xml");

    fn index(platform: &str) -> Index {
        Index::parse(XML, "https://example.com", platform.parse().unwrap()).unwrap()
    }

    fn ids(packages: &[&Package]) -> Vec<String> {
        packages.iter().map(|p| p.id.clone()).collect()
    }

    #[test]
    fn chooses_the_archive_for_the_system() {
        for (platform, expected) in [
            ("windows-x64", "tools-win.zip"),
            ("windows-aarch64", "tools-win.zip"),
            ("linux-x64", "tools-linux.zip"),
            ("macos-x64", "tools-mac_x86_64.zip"),
            ("macos-aarch64", "tools-mac_arm64.zip"),
        ] {
            let index = index(platform);
            let package = index.find("cmdline-tools;latest", false).unwrap();
            assert_eq!(package.artifact.file_name, expected, "{platform}");
        }
    }

    #[test]
    fn selects_what_an_api_level_needs() {
        let index = index("linux-x64");
        let common = ["platform-tools", "cmdline-tools;latest"];
        for (level, platform, tools) in [
            (Some("36"), "platforms;android-36", "build-tools;36.1.0"),
            (Some("36.1"), "platforms;android-36.1", "build-tools;36.1.0"),
            (Some("37"), "platforms;android-37.1", "build-tools;37.0.0"),
            (Some("35"), "platforms;android-35", "build-tools;37.0.0"),
            (None, "platforms;android-37.1", "build-tools;37.0.0"),
        ] {
            let packages = ids(&index.for_api(level).unwrap());
            assert_eq!(
                packages,
                [&[platform, tools][..], &common].concat(),
                "{level:?}"
            );
        }
        assert!(index.for_api(Some("38")).is_none());
        assert!(index.for_api(Some("nope")).is_none());
    }

    #[test]
    fn prefers_stable_packages() {
        let index = index("linux-x64");
        let revision = |preview| {
            index
                .find("platform-tools", preview)
                .unwrap()
                .revision
                .to_string()
        };
        assert_eq!(revision(false), "36.0.2");
        assert_eq!(revision(true), "36.0.2");
        assert!(index.find("build-tools;38.0.0-rc1", false).is_none());
        let preview = index.find("build-tools;38.0.0-rc1", true).unwrap();
        assert_eq!(preview.revision.to_string(), "38.0.0 rc1");
    }

    #[test]
    fn finds_the_newest_of_each_kind() {
        let index = index("linux-x64");
        let newest = ids(&index.newest_of_each_kind(false));
        assert!(
            newest.contains(&"platforms;android-37.1".to_owned()),
            "{newest:?}"
        );
        assert!(
            newest.contains(&"build-tools;37.0.0".to_owned()),
            "{newest:?}"
        );
        assert_eq!(
            newest
                .iter()
                .filter(|id| id.starts_with("platforms"))
                .count(),
            1
        );
    }

    #[test]
    fn includes_dependencies() {
        let index = index("linux-x64");
        let package = index.find("extras;needs-tools", false).unwrap();
        let packages = index.with_dependencies(vec![package], false).unwrap();
        assert_eq!(ids(&packages), ["extras;needs-tools", "platform-tools"]);
        let package = index.find("extras;broken", false).unwrap();
        let missing = index.with_dependencies(vec![package], false).unwrap_err();
        assert_eq!(missing, "does-not-exist");
    }

    #[test]
    fn ignores_ids_that_are_not_safe_paths() {
        assert!(XML.contains("path=\"../evil\""));
        assert!(
            !index("linux-x64")
                .packages
                .iter()
                .any(|p| p.id.contains("evil"))
        );
    }

    #[test]
    fn orders_revisions() {
        let revision = |text: &str| text.parse::<Revision>().unwrap();
        assert!(revision("36.0.0 rc1") < revision("36.0.0-rc2"));
        assert!(revision("36.0.0 rc2") < revision("36.0.0"));
        assert!(revision("36.0.9") < revision("36.0.10"));
        assert_eq!(revision("24.0"), revision("24"));
        assert!("abc".parse::<Revision>().is_err());
    }

    #[test]
    fn undoes_line_breaks_like_sdklib() {
        let text = "\n  Terms  and\n   conditions \n\n\t1. First\n item\n";
        assert_eq!(unwrap_lines(text), "Terms and conditions \n\n1. First item");
    }
}
