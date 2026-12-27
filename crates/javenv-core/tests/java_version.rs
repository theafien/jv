use javenv_core::{JavaVersion, Version};
use proptest::prelude::*;

fn java(text: &str) -> JavaVersion {
    text.parse().unwrap()
}

#[test]
fn reads_every_published_form() {
    for (input, expected) in [
        ("21", "21"),
        ("21.0.13.1+2", "21.0.13.1+2"),
        ("jdk-21.0.13.1+2", "21.0.13.1+2"),
        ("21.0.13+9-LTS", "21.0.13+9-LTS"),
        ("28-ea", "28-ea"),
        ("28-ea+12", "28-ea+12"),
        ("28-ea+12-1234", "28-ea+12-1234"),
        ("28-valhalla+1", "28-valhalla+1"),
        ("21+-custom", "21+-custom"),
        ("jdk-17.0.9+9.1", "17.0.9+9.1"),
        ("28+29-ea-beta", "28+29-ea-beta"),
        ("25.0.0+36", "25+36"),
        ("jdk8u514-b01", "8.0.514+1"),
        ("8u514-b01", "8.0.514+1"),
        ("8u514", "8.0.514"),
        ("8u514-ea-b01", "8.0.514-ea+1"),
        ("1.8.0_514-b01", "8.0.514+1"),
    ] {
        assert_eq!(java(input).to_string(), expected, "{input}");
    }
}

#[test]
fn orders_from_oldest_to_newest() {
    let ordered = [
        "8u514-b01",
        "8u514-b02",
        "11.0.33.1+1",
        "21-ea+1",
        "21-ea+10",
        "21",
        "21+35",
        "21.0.2",
        "21.0.13",
        "21.0.13+9",
        "21.0.13.1+2",
        "21.0.13.1+10",
        "22",
    ];
    for pair in ordered.windows(2) {
        assert!(java(pair[0]) < java(pair[1]), "{} < {}", pair[0], pair[1]);
    }
}

#[test]
fn knows_prereleases() {
    assert!(java("28-ea+12").is_prerelease());
    assert!(java("28+29-ea-beta").is_prerelease());
    assert!(!java("21.0.13+9-LTS").is_prerelease());
}

#[test]
fn rejects_malformed_versions() {
    for input in [
        "",
        " ",
        "jdk",
        "0",
        "a",
        "21.",
        ".21",
        "21..1",
        "+21",
        "-1",
        "21-",
        "21+",
        "21+x",
        "21-ea+",
        "21+1-",
        "21 ",
        "21.0_1",
        "u514",
        "8u",
        "8u514-b",
        "8u514-b1-b2",
        "1.8.0_",
        "99999999999",
        "21-é",
    ] {
        assert!(input.parse::<JavaVersion>().is_err(), "{input:?}");
    }
}

proptest! {
    #[test]
    fn never_panics(text in ".*") {
        let _ = text.parse::<JavaVersion>();
    }

    #[test]
    fn display_round_trips(
        text in "[1-9][0-9]?(\\.[0-9]{1,3}){0,4}(-[a-z]{1,4})?(\\+[0-9]{1,3}(-[A-Z]{1,4})?)?"
    ) {
        let version = java(&text);
        prop_assert_eq!(java(&version.to_string()), version);
    }
}
