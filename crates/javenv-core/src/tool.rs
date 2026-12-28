use std::fmt;

/// What `jv` can install, other than Android packages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Jdk,
    Jre,
    Maven,
    Gradle,
    Groovy,
}

impl Tool {
    /// The name used in commands and on disk.
    pub fn id(self) -> &'static str {
        match self {
            Self::Jdk => "jdk",
            Self::Jre => "jre",
            Self::Maven => "maven",
            Self::Gradle => "gradle",
            Self::Groovy => "groovy",
        }
    }

    /// Whether this is a Java, which is specific to a vendor and a platform.
    pub fn is_java(self) -> bool {
        matches!(self, Self::Jdk | Self::Jre)
    }
}

impl fmt::Display for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Jdk => "JDK",
            Self::Jre => "JRE",
            Self::Maven => "Maven",
            Self::Gradle => "Gradle",
            Self::Groovy => "Groovy",
        })
    }
}
