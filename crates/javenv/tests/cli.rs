use assert_cmd::Command;

fn jv() -> Command {
    Command::new(env!("CARGO_BIN_EXE_jv"))
}

#[test]
fn version_uses_the_command_name() {
    jv().arg("--version")
        .assert()
        .success()
        .stdout(format!("jv {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn unknown_command_is_a_usage_error() {
    jv().arg("does-not-exist").assert().code(2);
}
