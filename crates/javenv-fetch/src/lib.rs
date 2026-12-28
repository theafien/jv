//! Finds releases, downloads them with verification and extracts them.

pub mod adoptium;
pub mod android;
mod archive;
mod client;
mod error;
pub mod gradle;
pub mod maven;

pub use archive::extract;
pub use client::Client;
pub use error::Error;

/// A file to download.
#[derive(Debug, Clone)]
pub struct Artifact {
    pub url: String,
    pub file_name: String,

    pub checksum: Checksum,
}

/// A published hash, in hexadecimal.
#[derive(Debug, Clone)]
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
