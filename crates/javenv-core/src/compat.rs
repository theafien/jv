use crate::{Tool, ToolVersion, Version};

/// Whether a tool runs on some Java.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compatibility {
    Supported,
    /// Too new for this version of `jv` to know.
    Unknown,
    Unsupported,
}

/// The first Gradle that runs on each Java, from Gradle's compatibility matrix.
const GRADLE: [(u32, [u32; 2]); 20] = [
    (8, [2, 0]),
    (9, [4, 3]),
    (10, [4, 7]),
    (11, [5, 0]),
    (12, [5, 4]),
    (13, [6, 0]),
    (14, [6, 3]),
    (15, [6, 7]),
    (16, [7, 0]),
    (17, [7, 3]),
    (18, [7, 5]),
    (19, [7, 6]),
    (20, [8, 3]),
    (21, [8, 5]),
    (22, [8, 8]),
    (23, [8, 10]),
    (24, [8, 14]),
    (25, [9, 1]),
    (26, [9, 4]),
    (27, [9, 8]),
];

/// Whether `version` of `tool` runs on the Java line `java`.
///
/// This is about running the tool. Projects can still be compiled for other
/// versions, with toolchains.
pub fn java_support(tool: Tool, version: &ToolVersion, java: u32) -> Compatibility {
    let numbers = version.numbers();
    let oldest = match tool {
        Tool::Jdk(_) | Tool::Jre(_) => return Compatibility::Supported,
        Tool::Maven => {
            // Maven 4 moved to Java 17 during its alpha versions.
            let changed: ToolVersion = "4.0.0-alpha-13".parse().expect("the version is valid");
            if *version >= changed { 17 } else { 8 }
        }
        Tool::Gradle if numbers[0] >= 9 => 17,
        Tool::Gradle => 8,
        Tool::Groovy => match numbers[0] {
            0..=4 => 8,
            5 => 11,
            _ => 17,
        },
    };
    if java < oldest {
        return Compatibility::Unsupported;
    }
    if tool != Tool::Gradle {
        return Compatibility::Supported;
    }
    match GRADLE.iter().find(|(line, _)| *line == java) {
        None => Compatibility::Unknown,
        Some((_, first))
            if numbers >= first.as_slice() || numbers == [first[0]] && first[1] == 0 =>
        {
            Compatibility::Supported
        }
        Some(_) => Compatibility::Unsupported,
    }
}
