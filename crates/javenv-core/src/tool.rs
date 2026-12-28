use std::fmt;

/// What `jv` can install.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Jdk,
    Jre,
}

impl Tool {
    /// The name used in commands and on disk.
    pub fn id(self) -> &'static str {
        match self {
            Self::Jdk => "jdk",
            Self::Jre => "jre",
        }
    }
}

impl fmt::Display for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Jdk => "JDK",
            Self::Jre => "JRE",
        })
    }
}
