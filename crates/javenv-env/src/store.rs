use std::{
    fs, io,
    path::{Path, PathBuf},
};

use javenv_core::{Platform, Tool, Version};
use javenv_fetch::{Artifact, Client};

use crate::{
    Error, Home, Reporter,
    disk::{LockKind, create_dir, lock, remove_dir, remove_installed, rename, size},
};

#[derive(Debug, Clone)]
pub struct Installed<V> {
    pub version: V,
    /// The value for `JAVA_HOME`, `MAVEN_HOME` and so on.
    pub path: PathBuf,
    dir: PathBuf,
}

#[derive(Debug)]
pub struct Outcome {
    pub path: PathBuf,
    pub already_installed: bool,
}

/// The versions installed for one platform.
pub struct Store {
    home: Home,
    platform: Platform,
}

impl Store {
    pub fn new(home: Home, platform: Platform) -> Self {
        Self { home, platform }
    }

    /// The name of the folder for a version.
    fn name(&self, tool: Tool, version: &impl Version) -> String {
        match tool.vendor() {
            Some(vendor) => format!("{}-{version}-{}", vendor.id(), self.platform),
            None => version.to_string(),
        }
    }

    /// The opposite of [`Self::name`].
    fn version<V: Version>(&self, tool: Tool, name: &str) -> Option<V> {
        if let Some(vendor) = tool.vendor() {
            name.strip_prefix(vendor.id())?
                .strip_prefix('-')?
                .strip_suffix(&format!("-{}", self.platform))?
                .parse()
                .ok()
        } else {
            name.parse().ok()
        }
    }

    /// Installed versions, newest first.
    pub fn installed<V: Version>(&self, tool: Tool) -> Result<Vec<Installed<V>>, Error> {
        let root = self.home.store().join(tool.id());
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(Error::io(root)(error)),
        };
        let mut found = Vec::new();
        for entry in entries {
            let entry = entry.map_err(Error::io(&root))?;
            let dir = entry.path();
            let version: Option<V> = entry
                .file_name()
                .to_str()
                .and_then(|name| self.version(tool, name));
            if let (Some(version), Some(path)) = (version, tool_home(&dir, tool)) {
                found.push(Installed { version, path, dir });
            }
        }
        found.sort_by(|a, b| b.version.cmp(&a.version));
        Ok(found)
    }

    /// Installs a version. The store only ever receives complete installations:
    /// an interruption leaves files in the temporary folder at most.
    pub async fn install(
        &self,
        client: &Client,
        tool: Tool,
        version: &impl Version,
        artifact: &Artifact,
        reporter: &dyn Reporter,
    ) -> Result<Outcome, Error> {
        let name = self.name(tool, version);
        let root = self.home.store().join(tool.id());
        let dest = root.join(&name);

        let _cache = lock(&self.home, "cache", LockKind::Shared, reporter)?;
        let key = format!("{}-{name}", tool.id());
        let _lock = lock(&self.home, &key, LockKind::Exclusive, reporter)?;
        if let Some(path) = tool_home(&dest, tool) {
            return Ok(Outcome {
                path,
                already_installed: true,
            });
        }

        let downloads = self.home.downloads();
        create_dir(&downloads)?;
        create_dir(&root)?;
        let archive = downloads.join(format!("{key}.part"));
        let progress = |done, total| reporter.downloading(done, total);
        client.download(artifact, &archive, &progress).await?;

        reporter.extracting();
        let staging = self.home.temporary().join(&key);
        remove_dir(&staging)?;
        let result = javenv_fetch::extract(&archive, &artifact.file_name, &staging)
            .map_err(Error::from)
            .and_then(|()| {
                tool_home(&staging, tool).ok_or_else(|| Error::Incomplete(tool.to_string()))
            })
            .and_then(|_| {
                // Replaces a folder that is there but does not work.
                remove_dir(&dest)?;
                rename(&staging, &dest).map_err(Error::io(&dest))
            });
        let _ = fs::remove_file(&archive);
        if result.is_err() {
            let _ = remove_dir(&staging);
        }
        result?;
        Ok(Outcome {
            path: tool_home(&dest, tool).ok_or_else(|| Error::Incomplete(tool.to_string()))?,
            already_installed: false,
        })
    }

    /// Removes an installation completely, or not at all if it is in use.
    pub fn uninstall<V: Version>(
        &self,
        tool: Tool,
        installed: &Installed<V>,
        reporter: &dyn Reporter,
    ) -> Result<(), Error> {
        let key = format!("{}-{}", tool.id(), self.name(tool, &installed.version));
        let _cache = lock(&self.home, "cache", LockKind::Shared, reporter)?;
        let _lock = lock(&self.home, &key, LockKind::Exclusive, reporter)?;
        remove_installed(&installed.dir, &self.home.temporary().join(&key))
    }

    /// Deletes what interrupted commands left behind, and with `everything`
    /// also the release lists. Returns the number of bytes freed.
    pub fn clear_cache(&self, everything: bool, reporter: &dyn Reporter) -> Result<u64, Error> {
        let _cache = lock(&self.home, "cache", LockKind::Exclusive, reporter)?;
        let mut dirs = vec![self.home.temporary(), self.home.downloads()];
        if everything {
            dirs.push(self.home.metadata());
        }
        let mut freed = 0;
        for dir in dirs {
            freed += size(&dir);
            remove_dir(&dir)?;
        }
        Ok(freed)
    }
}

/// Finds a working installation in `dir`. On macOS, Java is inside a bundle.
fn tool_home(dir: &Path, tool: Tool) -> Option<PathBuf> {
    let program = match tool {
        Tool::Jdk(_) => format!("javac{}", std::env::consts::EXE_SUFFIX),
        Tool::Jre(_) => format!("java{}", std::env::consts::EXE_SUFFIX),
        // These scripts are there on every system, next to those for Windows.
        Tool::Maven => "mvn".to_owned(),
        Tool::Gradle => "gradle".to_owned(),
        Tool::Groovy => "groovy".to_owned(),
    };
    let works = |home: &PathBuf| home.join("bin").join(&program).is_file();
    let usual = [dir.join("Contents/Home"), dir.to_owned()];
    usual.into_iter().find(works).or_else(|| {
        // Some vendors have one more folder, such as `zulu-21.jdk`.
        let bundles = fs::read_dir(dir).ok()?.flatten();
        let mut homes = bundles.map(|entry| entry.path().join("Contents/Home"));
        homes.find(works)
    })
}
