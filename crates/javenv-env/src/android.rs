use std::{
    fs, io,
    path::{Path, PathBuf},
};

use javenv_fetch::{
    Client,
    android::{License, Package, Revision},
};

use crate::{
    Error, Home, Reporter,
    disk::{LockKind, create_dir, lock, remove_dir, rename},
};

/// Every package has this file, and Google's tools read it.
const PROPERTIES: &str = "source.properties";

#[derive(Debug, Clone)]
pub struct InstalledPackage {
    pub id: String,
    pub revision: Revision,
    pub path: PathBuf,
}

/// The Android SDK managed by `jv`.
///
/// Unlike JDKs there is a single folder, because that is how Google's tools and
/// Gradle expect it: packages of different versions live side by side in it.
pub struct AndroidSdk {
    home: Home,
}

impl AndroidSdk {
    pub fn new(home: Home) -> Self {
        Self { home }
    }

    /// The value for `ANDROID_HOME`.
    pub fn root(&self) -> PathBuf {
        self.home.store().join("android-sdk")
    }

    fn path(&self, id: &str) -> PathBuf {
        self.root().join(id.split(';').collect::<PathBuf>())
    }

    /// Installed packages, ordered by id.
    pub fn installed(&self) -> Result<Vec<InstalledPackage>, Error> {
        let mut found = Vec::new();
        for (name, path) in folders(&self.root())? {
            if let Some(revision) = revision(&path) {
                found.push(InstalledPackage {
                    id: name,
                    revision,
                    path,
                });
                continue;
            }
            for (child, path) in folders(&path)? {
                if let Some(revision) = revision(&path) {
                    found.push(InstalledPackage {
                        id: format!("{name};{child}"),
                        revision,
                        path,
                    });
                }
            }
        }
        found.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(found)
    }

    /// Whether the user has accepted this exact text.
    pub fn is_accepted(&self, license: &License) -> bool {
        let hash = license.hash();
        fs::read_to_string(self.license_path(license))
            .is_ok_and(|text| text.lines().any(|line| line.trim() == hash))
    }

    /// Records that the user accepted `license`, where Gradle also looks for it.
    pub fn accept(&self, license: &License) -> Result<(), Error> {
        if self.is_accepted(license) {
            return Ok(());
        }
        let path = self.license_path(license);
        create_dir(&self.root().join("licenses"))?;
        let mut text = fs::read_to_string(&path).unwrap_or_default();
        text.push('\n');
        text.push_str(&license.hash());
        fs::write(&path, text).map_err(Error::io(&path))
    }

    fn license_path(&self, license: &License) -> PathBuf {
        self.root().join("licenses").join(&license.id)
    }

    /// Installs or updates a package. Returns `false` if there was nothing to do.
    pub async fn install(
        &self,
        client: &Client,
        package: &Package,
        license: Option<&License>,
        reporter: &dyn Reporter,
    ) -> Result<bool, Error> {
        if let Some(license) = license.filter(|license| !self.is_accepted(license)) {
            return Err(Error::License(license.id.clone()));
        }
        let key = format!("android-{}", package.id.replace(';', "-"));
        let _cache = lock(&self.home, "cache", LockKind::Shared, reporter)?;
        let _lock = lock(&self.home, &key, LockKind::Exclusive, reporter)?;
        let dest = self.path(&package.id);
        if revision(&dest).is_some_and(|installed| installed >= package.revision) {
            return Ok(false);
        }
        let downloads = self.home.downloads();
        create_dir(&downloads)?;
        create_dir(dest.parent().unwrap_or(&dest))?;
        let archive = downloads.join(format!("{key}.part"));
        let total = package.artifact.size;
        let progress = |done| reporter.downloading(done, total);
        client
            .download(&package.artifact, &archive, &progress)
            .await?;

        reporter.extracting();
        let staging = self.home.temporary().join(&key);
        remove_dir(&staging)?;
        let result = javenv_fetch::extract(&archive, &package.artifact.file_name, &staging)
            .map_err(Error::from)
            .and_then(|()| match revision(&staging) {
                Some(_) => self.replace(&staging, &dest, &key),
                None => Err(Error::Incomplete(package.id.clone())),
            });
        let _ = fs::remove_file(&archive);
        let _ = remove_dir(&staging);
        result.map(|()| true)
    }

    /// Moves `staging` to `dest`, bringing the old version back if that fails.
    fn replace(&self, staging: &Path, dest: &Path, key: &str) -> Result<(), Error> {
        if !dest.exists() {
            return rename(staging, dest).map_err(Error::io(dest));
        }
        let old = self.home.temporary().join(format!("{key}-old"));
        remove_dir(&old)?;
        rename(dest, &old).map_err(Error::in_use(dest))?;
        if let Err(error) = rename(staging, dest) {
            let _ = rename(&old, dest);
            return Err(Error::io(dest)(error));
        }
        // The update is done; `jv cache prune` removes the rest if this fails.
        let _ = remove_dir(&old);
        Ok(())
    }

    pub fn uninstall(
        &self,
        package: &InstalledPackage,
        reporter: &dyn Reporter,
    ) -> Result<(), Error> {
        let key = format!("android-{}", package.id.replace(';', "-"));
        let _cache = lock(&self.home, "cache", LockKind::Shared, reporter)?;
        let _lock = lock(&self.home, &key, LockKind::Exclusive, reporter)?;
        crate::disk::remove_installed(&package.path, &self.home.temporary().join(&key))
    }
}

fn folders(dir: &Path) -> Result<Vec<(String, PathBuf)>, Error> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Error::io(dir)(error)),
    };
    Ok(entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .collect())
}

fn revision(dir: &Path) -> Option<Revision> {
    let text = fs::read_to_string(dir.join(PROPERTIES)).ok()?;
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "Pkg.Revision")
        .and_then(|(_, value)| value.parse().ok())
}
