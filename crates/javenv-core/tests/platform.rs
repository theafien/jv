use javenv_core::Platform;

#[test]
fn names_round_trip() {
    for name in [
        "windows-x64",
        "windows-aarch64",
        "macos-x64",
        "macos-aarch64",
        "linux-x64",
        "linux-aarch64",
        "linux-x64-musl",
        "linux-aarch64-musl",
    ] {
        assert_eq!(name.parse::<Platform>().unwrap().to_string(), name);
    }
}

#[test]
fn rejects_unknown_platforms() {
    for name in [
        "",
        "windows",
        "windows-x64-musl",
        "macos-x64-musl",
        "linux-riscv",
        "bsd-x64",
    ] {
        assert!(name.parse::<Platform>().is_err(), "{name:?}");
    }
}

#[test]
fn detects_the_current_platform() {
    let name = Platform::current().unwrap().to_string();
    assert!(name.starts_with(std::env::consts::OS), "{name}");
}
