use javenv_core::{ToolVersion, Version};
use proptest::prelude::*;

fn tool(text: &str) -> ToolVersion {
    text.parse().unwrap()
}

#[test]
fn orders_from_oldest_to_newest() {
    let ordered = [
        "2.1.0-M1",
        "2.1.0",
        "3.0-alpha-2",
        "3.0-alpha-7",
        "3.0-beta-1",
        "3.0",
        "3.0.1",
        "3.9.9",
        "3.9.10",
        "3.10.0-rc-1",
        "3.10.0",
        "4.0.0-alpha-2",
        "4.0.0-alpha-13",
        "4.0.0-beta-5",
        "4.0.0-rc-1",
        "4.0.0-rc-7",
        "4.0.0-SNAPSHOT",
        "4.0.0",
        "8.0-20230101000000+0000",
        "8.0-milestone-3",
        "8.0-milestone-8",
        "8.0-milestone-8a",
        "8.0-milestone-9",
        "8.0-rc-1",
        "8.0",
    ];
    for pair in ordered.windows(2) {
        assert!(tool(pair[0]) < tool(pair[1]), "{} < {}", pair[0], pair[1]);
    }
}

#[test]
fn only_plain_numbers_are_stable() {
    assert!(!tool("3.10.3").is_prerelease());
    for text in [
        "4.0.0-rc-7",
        "2.1.0-M1",
        "0.9-preview-1",
        "8.0-20230101000000+0000",
    ] {
        assert!(tool(text).is_prerelease(), "{text}");
    }
}

#[test]
fn keeps_the_published_text() {
    assert_eq!(tool("8.0"), tool("8.0.0"));
    assert_eq!(tool("8.0").to_string(), "8.0");
    assert_eq!(tool("2.1.0-M1").to_string(), "2.1.0-M1");
}

#[test]
fn rejects_malformed_versions() {
    for input in [
        "", "v3", "3.", "3..9", "3.9-", "3.9 ", "3.9/../x", "3.9-../x",
    ] {
        assert!(input.parse::<ToolVersion>().is_err(), "{input:?}");
    }
}

proptest! {
    #[test]
    fn never_panics(text in ".*") {
        let _ = text.parse::<ToolVersion>();
    }

    #[test]
    fn ordering_is_consistent(
        mut versions in prop::collection::vec("[0-9](\\.[0-2]){0,2}(-(rc|M|alpha|x)-?[0-9]{0,2}a?)?", 3)
            .prop_map(|v| v.iter().map(|t| tool(t)).collect::<Vec<_>>())
    ) {
        versions.sort();
        prop_assert!(versions[0] <= versions[1] && versions[1] <= versions[2]);
        prop_assert!(versions[0] <= versions[2]);
    }
}
