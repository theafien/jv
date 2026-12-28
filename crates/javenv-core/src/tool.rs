use std::{fmt, str::FromStr};

use crate::ParseError;

/// What `jv` can install, other than Android packages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Jdk(Vendor),
    Jre(Vendor),
    Maven,
    Gradle,
    Groovy,
}

/// Who builds a Java.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Vendor {
    #[default]
    Temurin,
    Zulu,
    Corretto,
    Liberica,
    /// The community edition.
    GraalVm,
}

impl Vendor {
    pub const ALL: [Self; 5] = [
        Self::Temurin,
        Self::Zulu,
        Self::Corretto,
        Self::Liberica,
        Self::GraalVm,
    ];

    /// The name used in files and commands.
    pub fn id(self) -> &'static str {
        match self {
            Self::Temurin => "temurin",
            Self::Zulu => "zulu",
            Self::Corretto => "corretto",
            Self::Liberica => "liberica",
            Self::GraalVm => "graalvm",
        }
    }
}

impl fmt::Display for Vendor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Temurin => "Temurin",
            Self::Zulu => "Zulu",
            Self::Corretto => "Corretto",
            Self::Liberica => "Liberica",
            Self::GraalVm => "GraalVM",
        })
    }
}

impl FromStr for Vendor {
    type Err = ParseError;

    fn from_str(input: &str) -> Result<Self, ParseError> {
        let mut vendors = Self::ALL.into_iter();
        vendors.find(|vendor| vendor.id() == input).ok_or_else(|| {
            let reason = "expected temurin, zulu, corretto, liberica or graalvm";
            ParseError::new("vendor", input, reason)
        })
    }
}

impl Tool {
    /// The name used in commands and on disk.
    pub fn id(self) -> &'static str {
        match self {
            Self::Jdk(_) => "jdk",
            Self::Jre(_) => "jre",
            Self::Maven => "maven",
            Self::Gradle => "gradle",
            Self::Groovy => "groovy",
        }
    }

    /// Whether this is a Java, which is specific to a vendor and a platform.
    pub fn is_java(self) -> bool {
        self.vendor().is_some()
    }

    pub fn vendor(self) -> Option<Vendor> {
        match self {
            Self::Jdk(vendor) | Self::Jre(vendor) => Some(vendor),
            Self::Maven | Self::Gradle | Self::Groovy => None,
        }
    }

    /// The same kind of Java from another vendor.
    pub fn with_vendor(self, vendor: Vendor) -> Self {
        match self {
            Self::Jdk(_) => Self::Jdk(vendor),
            Self::Jre(_) => Self::Jre(vendor),
            tool => tool,
        }
    }
}

impl fmt::Display for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The usual vendor goes without saying.
        if let Some(vendor) = self.vendor().filter(|v| *v != Vendor::default()) {
            write!(f, "{vendor} ")?;
        }
        f.write_str(match self {
            Self::Jdk(_) => "JDK",
            Self::Jre(_) => "JRE",
            Self::Maven => "Maven",
            Self::Gradle => "Gradle",
            Self::Groovy => "Groovy",
        })
    }
}
