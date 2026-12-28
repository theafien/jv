use std::{io, path::PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not start the HTTP client")]
    Setup(#[source] reqwest::Error),

    #[error("could not download {url}")]
    Http { url: String, source: reqwest::Error },

    #[error("unexpected response from {url}: {reason}")]
    Response { url: String, reason: String },

    #[error(
        "{file} does not match its published checksum\n  expected {expected}\n  received {actual}"
    )]
    Checksum {
        file: String,
        expected: String,
        actual: String,
    },

    #[error("{0} is needed, but `--offline` prevents downloading it")]
    Offline(String),

    #[error("{0} has no published checksum, so it cannot be verified")]
    Unverified(String),

    #[error("refusing to extract unsafe path `{0}`")]
    UnsafePath(String),

    #[error("unsupported archive: {0}")]
    Archive(String),

    #[error("could not access {path}", path = path.display())]
    Io { path: PathBuf, source: io::Error },
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}
