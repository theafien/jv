use javenv_core::{JavaVersion, ToolVersion, Version, VersionReq};

const LTS: [u32; 5] = [8, 11, 17, 21, 25];
const JAVA: [&str; 8] = [
    "jdk8u514-b01",
    "17.0.21.1+2",
    "21.0.13+9",
    "21.0.13.1+2",
    "25.0.5.1+2",
    "26.0.2.1+1",
    "27.0.1.1+4",
    "28-ea+12",
];
const MAVEN: [&str; 7] = [
    "3.9.9",
    "3.9.16",
    "3.10.0-rc-1",
    "3.10.0",
    "3.10.3",
    "4.0.0-beta-5",
    "4.0.0-rc-7",
];

fn select<V: Version>(req: &str, versions: &[&str]) -> Option<String> {
    let versions: Vec<V> = versions.iter().map(|v| v.parse().unwrap()).collect();
    let req: VersionReq<V> = req.parse().unwrap();
    req.select(&versions, &LTS).map(V::to_string)
}

#[test]
fn selects_java() {
    for (req, expected) in [
        ("latest", Some("27.0.1.1+4")),
        ("lts", Some("25.0.5.1+2")),
        ("LTS", Some("25.0.5.1+2")),
        ("21", Some("21.0.13.1+2")),
        ("21.0", Some("21.0.13.1+2")),
        ("21.0.13", Some("21.0.13.1+2")),
        ("=21", Some("21.0.13.1+2")),
        ("21.0.13+9", Some("21.0.13+9")),
        ("8", Some("8.0.514+1")),
        ("1.8", Some("8.0.514+1")),
        ("8u514", Some("8.0.514+1")),
        (">=17,<22", Some("21.0.13.1+2")),
        (">= 17, < 21", Some("17.0.21.1+2")),
        ("<=21", Some("21.0.13.1+2")),
        (">21,<26", Some("25.0.5.1+2")),
        (">27", None),
        ("28", None),
        ("28-ea", Some("28-ea+12")),
        ("22", None),
    ] {
        assert_eq!(
            select::<JavaVersion>(req, &JAVA).as_deref(),
            expected,
            "{req}"
        );
    }
}

#[test]
fn selects_tools() {
    for (req, expected) in [
        ("latest", Some("3.10.3")),
        ("3", Some("3.10.3")),
        ("3.9", Some("3.9.16")),
        ("3.1", None),
        ("3.10.0", Some("3.10.0")),
        ("4", None),
        ("4.0.0-rc-7", Some("4.0.0-rc-7")),
    ] {
        assert_eq!(
            select::<ToolVersion>(req, &MAVEN).as_deref(),
            expected,
            "{req}"
        );
    }
}

#[test]
fn a_first_release_satisfies_a_longer_prefix() {
    assert_eq!(
        select::<JavaVersion>("21.0", &["21+35"]).as_deref(),
        Some("21+35")
    );
}

#[test]
fn display_round_trips() {
    for text in ["latest", "lts", "21", "21.0.13", ">=17,<22", "21.0.13.1+2"] {
        let req: VersionReq<JavaVersion> = text.parse().unwrap();
        assert_eq!(req.to_string(), text);
    }
}

#[test]
fn rejects_malformed_requirements() {
    for input in [
        "", " ", ">=", ">=17,", "17,18", ">=17 <22", ">=x", "21.", "newest",
    ] {
        assert!(
            input.parse::<VersionReq<JavaVersion>>().is_err(),
            "{input:?}"
        );
    }
}

#[test]
fn lts_is_only_for_java() {
    let error = "lts".parse::<VersionReq<ToolVersion>>().unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid version requirement `lts`: `lts` is only available for Java"
    );
}

#[test]
fn early_access_builds_must_be_named_in_full() {
    let versions = ["25.0.5.1+2", "25.0.6+6-ea-beta"];
    for (req, expected) in [
        ("lts", Some("25.0.5.1+2")),
        ("25.0.6", None),
        ("25.0.6+6", None),
        ("25.0.6+6-ea-beta", Some("25.0.6+6-ea-beta")),
    ] {
        assert_eq!(
            select::<JavaVersion>(req, &versions).as_deref(),
            expected,
            "{req}"
        );
    }
}

#[test]
fn a_rebuild_is_newer_than_the_original() {
    let versions = ["17.0.9+9", "17.0.9+9.1"];
    assert_eq!(
        select::<JavaVersion>("17", &versions).as_deref(),
        Some("17.0.9+9.1")
    );
    assert_eq!(
        select::<JavaVersion>("17.0.9+9", &versions).as_deref(),
        Some("17.0.9+9")
    );
}

#[test]
fn ea_names_any_early_access_build() {
    let versions = ["28+27-ea-beta", "28+29-ea-beta", "27.0.1.1+4"];
    assert_eq!(
        select::<JavaVersion>("28-ea", &versions).as_deref(),
        Some("28+29-ea-beta")
    );
    assert_eq!(select::<JavaVersion>("27-ea", &versions), None);
}

/// Skipping a line must never hide a version that would have matched.
#[test]
fn accepts_the_major_of_every_match() {
    for req in [
        "latest",
        "lts",
        "21",
        "21.0.13",
        "8u514",
        "1.8",
        ">=17,<22",
        ">21",
        "<21",
        ">21.0.1",
        "<21.0.13.1",
        "<=21.0",
        "28-ea",
    ] {
        let req: VersionReq<JavaVersion> = req.parse().unwrap();
        for version in JAVA {
            let version: JavaVersion = version.parse().unwrap();
            if req.matches(&version, &LTS) {
                assert!(req.accepts_major(version.major(), &LTS), "{req} {version}");
            }
        }
    }
    let req: VersionReq<JavaVersion> = "21".parse().unwrap();
    assert!(!req.accepts_major(17, &LTS));
}
