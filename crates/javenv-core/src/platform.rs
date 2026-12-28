use std::{fmt, str::FromStr};

use crate::ParseError;

/// The system an artifact runs on, written as `windows-x64` or `linux-x64-musl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Os {
    Windows,
    Macos,
    Linux(Libc),
}

/// JDKs for Alpine and other musl systems are published separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Libc {
    Gnu,
    Musl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Arch {
    X64,
    Aarch64,
}

impl Platform {
    /// Every supported platform.
    pub fn all() -> impl Iterator<Item = Self> {
        let systems = [
            Os::Windows,
            Os::Macos,
            Os::Linux(Libc::Gnu),
            Os::Linux(Libc::Musl),
        ];
        systems
            .into_iter()
            .flat_map(|os| [Arch::X64, Arch::Aarch64].map(|arch| Self { os, arch }))
    }

    /// The platform `jv` is running on.
    pub fn current() -> Result<Self, ParseError> {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let unsupported = |name| ParseError::new("platform", name, "it is not supported");
        Ok(Self {
            os: match os {
                "windows" => Os::Windows,
                "macos" => Os::Macos,
                "linux" => Os::Linux(host_libc()),
                _ => return Err(unsupported(os)),
            },
            arch: match arch {
                "x86_64" => Arch::X64,
                "aarch64" => Arch::Aarch64,
                _ => return Err(unsupported(arch)),
            },
        })
    }
}

/// Looks at the host instead of the build target, because a static musl build
/// of `jv` also runs on glibc systems.
fn host_libc() -> Libc {
    let has_loader = |prefix: &str| {
        ["/lib", "/lib64"].iter().any(|dir| {
            std::fs::read_dir(dir).is_ok_and(|entries| {
                entries
                    .flatten()
                    .any(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
            })
        })
    };
    // A glibc system may have musl installed as well, so glibc wins.
    if !has_loader("ld-linux-") && has_loader("ld-musl-") {
        Libc::Musl
    } else {
        Libc::Gnu
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (os, suffix) = match self.os {
            Os::Windows => ("windows", ""),
            Os::Macos => ("macos", ""),
            Os::Linux(Libc::Gnu) => ("linux", ""),
            Os::Linux(Libc::Musl) => ("linux", "-musl"),
        };
        let arch = match self.arch {
            Arch::X64 => "x64",
            Arch::Aarch64 => "aarch64",
        };
        write!(f, "{os}-{arch}{suffix}")
    }
}

impl FromStr for Platform {
    type Err = ParseError;

    fn from_str(input: &str) -> Result<Self, ParseError> {
        let error = || ParseError::new("platform", input, "expected a name like `linux-x64`");
        let (os, arch) = input.split_once('-').ok_or_else(error)?;
        let (arch, musl) = match arch.strip_suffix("-musl") {
            Some(arch) => (arch, true),
            None => (arch, false),
        };
        Ok(Self {
            os: match (os, musl) {
                ("windows", false) => Os::Windows,
                ("macos", false) => Os::Macos,
                ("linux", false) => Os::Linux(Libc::Gnu),
                ("linux", true) => Os::Linux(Libc::Musl),
                _ => return Err(error()),
            },
            arch: match arch {
                "x64" => Arch::X64,
                "aarch64" => Arch::Aarch64,
                _ => return Err(error()),
            },
        })
    }
}
