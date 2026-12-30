//! Where `jv` keeps what it installs.

mod android;
mod bin;
mod disk;
mod environment;
mod home;
mod path;
mod store;
mod venv;

use std::{io, path::PathBuf};

pub use android::{AndroidSdk, InstalledPackage};
pub use bin::Bin;
pub use environment::{Environment, find_program, is_same};
pub use home::Home;
pub use path::UserPath;
pub use store::{Installed, Outcome, Store};
pub use venv::Venv;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Fetch(#[from] javenv_fetch::Error),

    #[error("could not access {path}", path = path.display())]
    Io { path: PathBuf, source: io::Error },

    #[error("the downloaded archive does not contain a working {0}")]
    Incomplete(String),

    #[error(
        "{path} is a link, so writing there could change files elsewhere; \
         remove it if you do not know where it comes from",
        path = path.display()
    )]
    Link { path: PathBuf },

    #[error(
        "the installed {tool} {version} is not the file in jv.lock: it was installed from \
         another one, or the lock was changed. If you trust the lock, run \
         `jv {id} uninstall {version}{option}` and try again"
    )]
    Different {
        tool: String,
        id: &'static str,
        version: String,
        option: String,
    },

    #[error("the license `{0}` has not been accepted")]
    License(String),

    #[error("{path} already exists and was not created by jv", path = path.display())]
    NotOurs { path: PathBuf },

    #[error("could not replace or remove {path}; a program may still be using it", path = path.display())]
    InUse { path: PathBuf, source: io::Error },
}

impl Error {
    fn io(path: impl Into<PathBuf>) -> impl FnOnce(io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }

    fn in_use(path: impl Into<PathBuf>) -> impl FnOnce(io::Error) -> Self {
        let path = path.into();
        move |source| Self::InUse { path, source }
    }
}

/// Receives the progress of an installation.
pub trait Reporter {
    /// Another `jv` is working on the same thing.
    fn waiting(&self) {}
    fn downloading(&self, _done: u64, _total: Option<u64>) {}
    fn extracting(&self) {}
}
