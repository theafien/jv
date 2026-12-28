//! Core types shared by every part of `jv`.

mod compat;
mod config;
mod error;
mod java_version;
mod lock;
mod platform;
mod project;
mod tool;
mod tool_version;
mod version;
mod version_req;

pub use compat::{Compatibility, java_support};
pub use config::{Config, ConfigError, Mirrors, Network, UserConfig, read_config};
pub use error::ParseError;
pub use java_version::JavaVersion;
pub use lock::{Lock, LockedFile, LockedTool, Request};
pub use platform::{Arch, Libc, Os, Platform};
pub use project::{Choice, Origin, Overrides, Project};
pub use tool::{Tool, Vendor};
pub use tool_version::ToolVersion;
pub use version::Version;
pub use version_req::VersionReq;
