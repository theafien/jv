use std::{env, path::PathBuf};

/// The folder that holds everything `jv` writes, other than project files.
#[derive(Debug, Clone)]
pub struct Home(PathBuf);

impl Home {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    /// `JV_HOME` if set, or the usual data folder of the system.
    pub fn from_env() -> Option<Self> {
        let dir = |name| {
            env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        if let Some(path) = dir("JV_HOME") {
            // Installed paths are printed and stored, so they must be absolute.
            return std::path::absolute(path).ok().map(Self);
        }
        let data = if cfg!(windows) {
            dir("LOCALAPPDATA")
        } else {
            dir("XDG_DATA_HOME")
                .filter(|path| path.is_absolute())
                .or_else(|| Some(env::home_dir()?.join(".local/share")))
        };
        Some(Self(data?.join("jv")))
    }

    /// Finished installations.
    pub fn store(&self) -> PathBuf {
        self.0.join("store")
    }

    /// Everything here can be deleted at any time.
    pub fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }

    pub fn metadata(&self) -> PathBuf {
        self.cache().join("metadata")
    }

    pub fn downloads(&self) -> PathBuf {
        self.cache().join("downloads")
    }

    /// Unfinished work, on the same volume as the store so that it can be moved
    /// there in one step.
    pub fn temporary(&self) -> PathBuf {
        self.0.join("tmp")
    }

    /// Versions to use where nothing else chooses them.
    pub fn config(&self) -> PathBuf {
        self.0.join("config.toml")
    }

    /// The only folder that has to be in `PATH`.
    pub fn bin(&self) -> PathBuf {
        self.0.join("bin")
    }

    pub fn locks(&self) -> PathBuf {
        self.0.join("locks")
    }
}
