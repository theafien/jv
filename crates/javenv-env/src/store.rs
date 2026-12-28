use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use javenv_core::{JavaVersion, Platform, Tool};
use javenv_fetch::{Client, adoptium};

use crate::Home;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Fetch(#[from] javenv_fetch::Error),

    #[error("could not access {path}", path = path.display())]
    Io { path: PathBuf, source: io::Error },

    #[error("the downloaded archive does not contain a {0}")]
    Incomplete(Tool),

    #[error("could not remove {path}; a program may still be using it", path = path.display())]
    InUse { path: PathBuf, source: io::Error },
}

impl Error {
    fn io(path: impl Into<PathBuf>) -> impl FnOnce(io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}

/// Receives the progress of an installation.
pub trait Reporter {
    /// Another `jv` is working on the same thing.
    fn waiting(&self) {}
    fn downloading(&self, _done: u64, _total: u64) {}
    fn extracting(&self) {}
}

#[derive(Debug, Clone)]
pub struct Installed {
    pub version: JavaVersion,
    /// The value for `JAVA_HOME`.
    pub java_home: PathBuf,
    dir: PathBuf,
}

#[derive(Debug)]
pub struct Outcome {
    pub java_home: PathBuf,
    pub already_installed: bool,
}

/// The installed JDKs and JREs for one platform.
pub struct Store {
    home: Home,
    platform: Platform,
}

impl Store {
    pub fn new(home: Home, platform: Platform) -> Self {
        Self { home, platform }
    }

    fn name(&self, version: &JavaVersion) -> String {
        format!("{}-{version}-{}", adoptium::VENDOR, self.platform)
    }

    /// Installed versions, newest first.
    pub fn installed(&self, tool: Tool) -> Result<Vec<Installed>, Error> {
        let root = self.home.store().join(tool.id());
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(Error::io(root)(error)),
        };
        let suffix = format!("-{}", self.platform);
        let mut found = Vec::new();
        for entry in entries {
            let dir = entry.map_err(Error::io(&root))?.path();
            let version = dir
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix(adoptium::VENDOR)?.strip_prefix('-'))
                .and_then(|name| name.strip_suffix(&suffix)?.parse().ok());
            if let (Some(version), Some(java_home)) = (version, java_home(&dir, tool)) {
                found.push(Installed {
                    version,
                    java_home,
                    dir,
                });
            }
        }
        found.sort_by(|a, b| b.version.cmp(&a.version));
        Ok(found)
    }

    /// Installs `release`. The store only ever receives complete installations:
    /// an interruption leaves files in the temporary folder at most.
    pub async fn install(
        &self,
        client: &Client,
        tool: Tool,
        release: &adoptium::Release,
        reporter: &dyn Reporter,
    ) -> Result<Outcome, Error> {
        let name = self.name(&release.version);
        let root = self.home.store().join(tool.id());
        let dest = root.join(&name);

        let _cache = self.lock("cache", LockKind::Shared, reporter)?;
        let key = format!("{}-{name}", tool.id());
        let _lock = self.lock(&key, LockKind::Exclusive, reporter)?;
        if let Some(java_home) = java_home(&dest, tool) {
            return Ok(Outcome {
                java_home,
                already_installed: true,
            });
        }

        let downloads = self.home.downloads();
        create_dir(&downloads)?;
        create_dir(&root)?;
        let archive = downloads.join(format!("{key}.part"));
        let total = release.artifact.size;
        let progress = |done| reporter.downloading(done, total);
        client
            .download(&release.artifact, &archive, &progress)
            .await?;

        reporter.extracting();
        let staging = self.home.temporary().join(&key);
        remove_dir(&staging)?;
        let result = javenv_fetch::extract(&archive, &release.artifact.file_name, &staging)
            .map_err(Error::from)
            .and_then(|()| java_home(&staging, tool).ok_or(Error::Incomplete(tool)))
            .and_then(|_| {
                // Replaces a folder that is there but is not a working Java.
                remove_dir(&dest)?;
                rename(&staging, &dest).map_err(Error::io(&dest))
            });
        let _ = fs::remove_file(&archive);
        if result.is_err() {
            let _ = remove_dir(&staging);
        }
        result?;
        Ok(Outcome {
            java_home: java_home(&dest, tool).ok_or(Error::Incomplete(tool))?,
            already_installed: false,
        })
    }

    /// Removes an installation completely, or not at all if it is in use.
    pub fn uninstall(
        &self,
        tool: Tool,
        installed: &Installed,
        reporter: &dyn Reporter,
    ) -> Result<(), Error> {
        let key = format!("{}-{}", tool.id(), self.name(&installed.version));
        let _cache = self.lock("cache", LockKind::Shared, reporter)?;
        let _lock = self.lock(&key, LockKind::Exclusive, reporter)?;
        let trash = self.home.temporary().join(&key);
        create_dir(&self.home.temporary())?;
        remove_dir(&trash)?;
        // Moving fails as a whole when a file is open; deleting would not.
        rename(&installed.dir, &trash).map_err(|source| Error::InUse {
            path: installed.dir.clone(),
            source,
        })?;
        remove_dir(&trash)
    }

    /// Deletes what interrupted commands left behind, and with `everything`
    /// also the release lists. Returns the number of bytes freed.
    pub fn clear_cache(&self, everything: bool, reporter: &dyn Reporter) -> Result<u64, Error> {
        let _cache = self.lock("cache", LockKind::Exclusive, reporter)?;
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

    fn lock(&self, key: &str, kind: LockKind, reporter: &dyn Reporter) -> Result<File, Error> {
        let dir = self.home.locks();
        create_dir(&dir)?;
        let path = dir.join(format!("{key}.lock"));
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(Error::io(&path))?;
        let attempt = match kind {
            LockKind::Shared => file.try_lock_shared(),
            LockKind::Exclusive => file.try_lock(),
        };
        match attempt {
            Ok(()) => Ok(()),
            Err(TryLockError::WouldBlock) => {
                reporter.waiting();
                match kind {
                    LockKind::Shared => file.lock_shared(),
                    LockKind::Exclusive => file.lock(),
                }
            }
            Err(TryLockError::Error(error)) => Err(error),
        }
        .map_err(Error::io(&path))?;
        Ok(file)
    }
}

#[derive(Clone, Copy)]
enum LockKind {
    Shared,
    Exclusive,
}

/// Finds a working Java in `dir`. On macOS it is inside a bundle.
fn java_home(dir: &Path, tool: Tool) -> Option<PathBuf> {
    let program = match tool {
        Tool::Jdk => "javac",
        Tool::Jre => "java",
    };
    let program = format!("bin/{program}{}", std::env::consts::EXE_SUFFIX);
    [dir.join("Contents/Home"), dir.to_owned()]
        .into_iter()
        .find(|home| home.join(&program).is_file())
}

fn create_dir(path: &Path) -> Result<(), Error> {
    fs::create_dir_all(path).map_err(Error::io(path))
}

fn remove_dir(path: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::io(path)(error)),
        _ => Ok(()),
    }
}

/// Antivirus programs on Windows briefly hold files that were just written.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut delay = Duration::from_millis(50);
    loop {
        match fs::rename(from, to) {
            Err(error)
                if cfg!(windows)
                    && error.kind() == io::ErrorKind::PermissionDenied
                    && delay < Duration::from_secs(2) =>
            {
                thread::sleep(delay);
                delay *= 2;
            }
            result => return result,
        }
    }
}

fn size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(metadata) if metadata.is_dir() => size(&entry.path()),
            Ok(metadata) => metadata.len(),
            Err(_) => 0,
        })
        .sum()
}
