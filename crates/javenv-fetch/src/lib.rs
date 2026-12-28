//! Finds releases, downloads them with verification and extracts them.

pub mod adoptium;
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
    /// SHA-256, in hexadecimal.
    pub sha256: String,
}
