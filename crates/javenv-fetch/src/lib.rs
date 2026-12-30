//! Finds releases, downloads them with verification and extracts them.

use std::{fmt, str::FromStr};

pub mod adoptium;
pub mod android;
mod archive;
mod client;
mod error;
pub mod gradle;
pub mod jv;
pub mod maven;
pub mod vendors;

pub use archive::extract;
pub use client::{Client, Settings};
pub use error::Error;

/// A file to download.
#[derive(Debug, Clone)]
pub struct Artifact {
    pub url: String,
    pub file_name: String,

    pub checksum: Checksum,
}

/// A published hash, in hexadecimal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checksum {
    /// Only used when nothing better is published: by Google for Android, and
    /// for old versions of Maven and Groovy.
    Sha1(String),
    Sha256(String),
    Sha512(String),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl fmt::Display for Checksum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sha1(hash) => write!(f, "sha1:{hash}"),
            Self::Sha256(hash) => write!(f, "sha256:{hash}"),
            Self::Sha512(hash) => write!(f, "sha512:{hash}"),
        }
    }
}

impl FromStr for Checksum {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let (kind, hash) = text.split_once(':').ok_or(())?;
        let (kind, length): (fn(String) -> Self, _) = match kind {
            "sha1" => (Self::Sha1, 40),
            "sha256" => (Self::Sha256, 64),
            "sha512" => (Self::Sha512, 128),
            _ => return Err(()),
        };
        if hash.len() != length || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(());
        }
        Ok(kind(hash.to_owned()))
    }
}
