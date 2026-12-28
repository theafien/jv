//! Finds releases, downloads them with verification and extracts them.

pub mod adoptium;
pub mod android;
mod archive;
mod client;
mod error;

pub use archive::extract;
pub use client::Client;
pub use error::Error;

/// A file to download.
#[derive(Debug, Clone)]
pub struct Artifact {
    pub url: String,
    pub file_name: String,
    pub size: u64,

    pub checksum: Checksum,
}

/// A published hash, in hexadecimal.
#[derive(Debug, Clone)]
pub enum Checksum {
    /// Only used by Google for Android packages.
    Sha1(String),
    Sha256(String),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
