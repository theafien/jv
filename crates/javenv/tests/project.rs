//! Commands for projects, with programs that only print how they were run.
//! Nothing here uses the network, except where a test starts a server.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Output,
};

use assert_cmd::Command;
use javenv_core::Platform;
use tempfile::TempDir;

struct Fixture {
    dir: TempDir,
}

const UNIX_SCRIPT: &str = "#!/bin/sh\necho \"JAVA_HOME=$JAVA_HOME\"\nfor arg in \"$@\"; do echo \"ARG=$arg\"; done\nexit ${FAKE_EXIT:-0}\n";
const WINDOWS_SCRIPT: &str = "@echo off\r\necho JAVA_HOME=%JAVA_HOME%\r\n:next\r\nif \"%~1\"==\"\" goto end\r\necho ARG=%1\r\nshift\r\ngoto next\r\n:end\r\nif defined FAKE_EXIT exit /b %FAKE_EXIT%\r\nexit /b 0\r\n";

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(fixture.project()).unwrap();
        fixture
    }

    fn root(&self) -> PathBuf {
        // On macOS the temporary folder is behind a link.
        let root = fs::canonicalize(self.dir.path()).unwrap();
        let text = root.to_str().unwrap();
        PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text))
    }

    fn project(&self) -> PathBuf {
        self.root().join("project")
    }

    fn file(&self, name: &str, text: &str) {
        write(&self.project().join(name), text);
    }

    fn java(&self, kind: &str, version: &str) -> PathBuf {
        let name = format!("temurin-{version}-{}", Platform::current().unwrap());
        let home = self.root().join("home").join("store").join(kind).join(name);
        for program in ["java", "javac"] {
            let program = format!("bin/{program}{}", std::env::consts::EXE_SUFFIX);
            write(&home.join(program), UNIX_SCRIPT);
        }
        home
    }

    fn tool(&self, tool: &str, version: &str) -> PathBuf {
        let home = self
            .root()
            .join("home")
            .join("store")
            .join(tool)
            .join(version);
        let program = if tool == "maven" { "mvn" } else { tool };
        write(&home.join("bin").join(program), UNIX_SCRIPT);
        let extension = if tool == "maven" { "cmd" } else { "bat" };
        write(
            &home.join(format!("bin/{program}.{extension}")),
            WINDOWS_SCRIPT,
        );
        home
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_jv"));
        command
            .args(args)
            .current_dir(self.project())
            .env("JV_HOME", self.root().join("home"));
        for name in ["JV_JAVA", "JV_MAVEN", "JV_GRADLE", "JV_GROOVY", "JAVA_HOME"] {
            command.env_remove(name);
        }
        // Any attempt to download fails at once.
        for name in ["JV_ADOPTIUM_URL", "JV_MAVEN_URL", "JV_GRADLE_URL"] {
            command.env(name, "http://127.0.0.1:1");
        }
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> (String, String) {
        let output = self.run(args);
        let (stdout, stderr) = texts(&output);
        assert!(output.status.success(), "{args:?}\n{stdout}\n{stderr}");
        (stdout, stderr)
    }

    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?} {:?}",
            texts(&output)
        );
        texts(&output).1
    }
}

/// Without the quotes that Windows scripts receive around arguments.
fn texts(output: &Output) -> (String, String) {
    let line = |line: &str| match line.strip_prefix("ARG=") {
        Some(argument) => format!("ARG={}\n", argument.trim_matches('"')),
        None => format!("{line}\n"),
    };
    let text =
        |bytes: &[u8]| -> String { String::from_utf8_lossy(bytes).lines().map(line).collect() };
    (text(&output.stdout), text(&output.stderr))
}

fn java_home(path: &Path) -> String {
    format!("JAVA_HOME={}\n", path.display())
}

#[test]
fn runs_the_versions_of_the_project() {
    let jv = Fixture::new();
    let java = jv.java("jdk", "17.0.9+9");
    jv.java("jdk", "21.0.13+9");
    jv.tool("maven", "3.9.16");
    jv.tool("maven", "3.10.3");
    jv.file("jv.toml", "[java]\nversion = '17'\n[tools]\nmaven = '3.9'");
    let (stdout, _) = jv.ok(&["mvn", "-q", "--version", "-Dx=a b", "x&y", "100%", "--java"]);
    let args = "ARG=-q\nARG=--version\nARG=-Dx=a b\nARG=x&y\nARG=100%\nARG=--java\n";
    assert_eq!(stdout, java_home(&java) + args);
    assert_eq!(
        jv.ok(&["run", "mvn", "-q"]).0,
        java_home(&java) + "ARG=-q\n"
    );

    let (stdout, _) = jv.ok(&["which", "mvn"]);
    assert!(stdout.contains("3.9.16"), "{stdout}");
    let (stdout, _) = jv.ok(&["which", "--maven", "3.10", "mvn"]);
    assert!(stdout.contains("3.10.3"), "{stdout}");
    let (stdout, stderr) = jv.ok(&["which", "java"]);
    assert!(stdout.contains("17.0.9"), "{stdout}");
    assert!(stderr.contains("jv.toml"), "{stderr}");
}

#[test]
fn choices_for_one_command_win() {
    let jv = Fixture::new();
    let old = jv.java("jdk", "17.0.9+9");
    let new = jv.java("jdk", "21.0.13+9");
    jv.tool("maven", "3.9.16");
    jv.file("jv.toml", "[java]\nversion = '17'");
    assert_eq!(jv.ok(&["mvn"]).0, java_home(&old));
    assert_eq!(jv.ok(&["run", "--java", "21", "mvn"]).0, java_home(&new));
    let output = jv.command(&["mvn"]).env("JV_JAVA", "21").output().unwrap();
    assert_eq!(texts(&output).0, java_home(&new));
}

#[test]
fn returns_the_exit_code_of_the_program() {
    let jv = Fixture::new();
    jv.java("jdk", "21.0.13+9");
    jv.tool("maven", "3.9.16");
    let output = jv.command(&["mvn"]).env("FAKE_EXIT", "7").output().unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert!(
        jv.fails(&["run", "no-such-program"])
            .contains("no-such-program")
    );
}

#[test]
fn runs_scripts_of_the_project() {
    let jv = Fixture::new();
    let java = jv.java("jdk", "21.0.13+9");
    jv.file("mvnw", UNIX_SCRIPT);
    jv.file("mvnw.cmd", WINDOWS_SCRIPT);
    assert_eq!(
        jv.ok(&["run", "./mvnw", "x"]).0,
        java_home(&java) + "ARG=x\n"
    );
}

#[test]
fn refuses_a_java_that_cannot_run_the_tool() {
    let jv = Fixture::new();
    jv.java("jdk", "8.0.514+1");
    let new = jv.java("jdk", "21.0.13+9");
    jv.tool("gradle", "9.9.4");
    let project = "[java]\nversion = '8'\n[tools]\ngradle = '9'\n";
    jv.file("jv.toml", project);
    let stderr = jv.fails(&["gradlew", "build"]);
    assert!(
        stderr.contains("Gradle 9.9.4 does not run on Java 8"),
        "{stderr}"
    );
    assert!(
        stderr.contains("[tools.runtime]\n  gradle = \"25\""),
        "{stderr}"
    );

    // Another Java runs Gradle, which is told about the one of the project.
    jv.file(
        "jv.toml",
        &format!("{project}[tools.runtime]\ngradle = '21'"),
    );
    let (stdout, _) = jv.ok(&["gradlew", "build"]);
    assert!(stdout.starts_with(&java_home(&new)), "{stdout}");
    let argument = "ARG=-Porg.gradle.java.installations.paths=";
    assert!(
        stdout.contains(argument) && stdout.contains("8.0.514"),
        "{stdout}"
    );
    assert!(stdout.ends_with("ARG=build\n"), "{stdout}");
}

#[test]
fn describes_the_project_java_to_maven() {
    let jv = Fixture::new();
    let old = jv.java("jdk", "8.0.514+1");
    jv.java("jdk", "21.0.13+9");
    jv.tool("maven", "3.9.16");
    jv.file(
        "jv.toml",
        "[java]\nversion = '8'\n[tools.runtime]\nmaven = '21'",
    );
    let (stdout, _) = jv.ok(&["mvn", "verify"]);
    let mut args = stdout.lines().skip(1).map(|line| &line[4..]);
    assert_eq!(args.next(), Some("--global-toolchains"));
    let text = fs::read_to_string(args.next().unwrap()).unwrap();
    let expected = format!("<jdkHome>{}</jdkHome>", old.display());
    assert!(
        text.contains(&expected) && text.contains("<version>8</version>"),
        "{text}"
    );
    assert_eq!(args.next(), Some("verify"));
}

#[test]
fn takes_a_suitable_java_when_nobody_chose_one() {
    let jv = Fixture::new();
    let old = jv.java("jdk", "17.0.9+9");
    let new = jv.java("jdk", "25.0.5+2");
    jv.tool("gradle", "8.5");
    jv.tool("gradle", "9.9.4");
    let wrapper = "distributionUrl=https\\://services.gradle.org/distributions/gradle-8.5-bin.zip";
    jv.file("gradle/wrapper/gradle-wrapper.properties", wrapper);
    assert_eq!(jv.ok(&["gradlew"]).0, java_home(&old));
    let (stdout, stderr) = jv.ok(&["run", "--gradle", "9", "gradle"]);
    assert_eq!(stdout, java_home(&new));
    assert!(stderr.contains("wrapper uses 8.5"), "{stderr}");
}

#[test]
fn warns_about_compiling_with_a_jre() {
    let jv = Fixture::new();
    jv.java("jre", "21.0.13+9");
    jv.tool("maven", "3.9.16");
    jv.tool("groovy", "6.0.2");
    jv.file("jv.toml", "[java]\nversion = '21'\nkind = 'jre'");
    assert!(jv.ok(&["mvn"]).1.contains("cannot compile with a JRE"));
    assert_eq!(jv.ok(&["run", "groovy"]).1, "");
}

#[test]
fn use_edits_the_closest_file_and_keeps_comments() {
    let jv = Fixture::new();
    jv.ok(&["use", "jdk@21", "maven@3.10"]);
    let read = || fs::read_to_string(jv.project().join("jv.toml")).unwrap();
    assert_eq!(
        read(),
        "[java]\nversion = \"21\"\n\n[tools]\nmaven = \"3.10\"\n"
    );

    let text =
        "# Ours\n[java]\nversion = \"17\" # for the server\n\n[tools.runtime]\ngradle = \"21\"\n";
    jv.file("jv.toml", text);
    fs::create_dir(jv.project().join("module")).unwrap();
    let mut command = jv.command(&["use", "jre@8u514", "gradle@9"]);
    let output = command.current_dir(jv.project().join("module")).output();
    assert!(output.unwrap().status.success());
    let text = read();
    assert!(
        text.contains("# Ours\n[java]\nversion = \"8.0.514\" # for the server\nkind = \"jre\""),
        "{text}"
    );
    assert!(
        text.contains("gradle = \"9\"") && text.contains("[tools.runtime]\ngradle = \"21\""),
        "{text}"
    );
    jv.ok(&["use", "jdk@21"]);
    assert!(read().contains("kind = \"jdk\""));

    let before = read();
    for wrong in ["maven", "maven@x", "ant@1", "maven@lts"] {
        jv.fails(&["use", "jdk@11", wrong]);
    }
    assert_eq!(read(), before);
}

#[test]
fn global_choices_apply_where_there_are_no_others() {
    let jv = Fixture::new();
    let old = jv.java("jdk", "17.0.9+9");
    let new = jv.java("jdk", "21.0.13+9");
    jv.tool("maven", "3.9.16");
    jv.ok(&["use", "--global", "jdk@17"]);
    assert_eq!(jv.ok(&["mvn"]).0, java_home(&old));
    assert!(!jv.project().join("jv.toml").exists());
    jv.file(".java-version", "21");
    assert_eq!(jv.ok(&["mvn"]).0, java_home(&new));
}

#[test]
fn list_marks_the_version_in_use() {
    let jv = Fixture::new();
    jv.java("jdk", "17.0.9+9");
    jv.java("jdk", "21.0.13+9");
    jv.file("jv.toml", "[java]\nversion = '17'");
    let (stdout, _) = jv.ok(&["jdk", "list", "--installed"]);
    let lines: Vec<_> = stdout.lines().collect();
    assert!(
        !lines[0].contains("in use") && lines[1].contains("in use"),
        "{stdout}"
    );
    let (stdout, _) = jv.ok(&["jdk", "list", "--installed", "--json"]);
    let rows: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(rows[0]["in_use"].is_null());
    assert!(rows[1]["in_use"].as_str().unwrap().ends_with("jv.toml"));
    jv.file("jv.toml", "[java");
    assert!(
        jv.ok(&["jdk", "list", "--installed"])
            .1
            .contains("is not valid")
    );
}

#[test]
fn init_reads_what_the_project_already_says() {
    let jv = Fixture::new();
    jv.file("build.gradle.kts", "");
    let wrapper = "distributionUrl=https\\://services.gradle.org/distributions/gradle-8.5-bin.zip";
    jv.file("gradle/wrapper/gradle-wrapper.properties", wrapper);
    jv.ok(&["init"]);
    let text = fs::read_to_string(jv.project().join("jv.toml")).unwrap();
    // The newest LTS that Gradle 8.5 supports.
    assert_eq!(
        text,
        "[java]\nversion = \"21\"\n\n[tools]\ngradle = \"8.5\"\n"
    );
    assert!(jv.fails(&["init"]).contains("already exists"));
}

#[test]
fn the_environment_follows_the_project() {
    let jv = Fixture::new();
    jv.java("jdk", "17.0.9+9");
    jv.java("jdk", "21.0.13+9");
    jv.tool("maven", "3.9.16");
    jv.file("jv.toml", "[java]\nversion = '17'\n[tools]\nmaven = '3.9'");
    let link = || fs::canonicalize(jv.project().join(".jvenv/java")).unwrap();
    let points_to = |version: &str| link().to_str().unwrap().contains(version);
    jv.ok(&["venv"]);
    assert!(points_to("17.0.9"));
    // Choices for one command do not change it, but those of the project do.
    jv.ok(&["run", "--java", "21", "mvn"]);
    assert!(points_to("17.0.9"));
    jv.ok(&["use", "jdk@21"]);
    jv.ok(&["mvn"]);
    assert!(points_to("21.0.13"));
}

/// Runs `script` in a shell, after creating an environment.
fn in_shell(program: &str, args: &[&str], script: &str) -> Option<(String, PathBuf)> {
    let jv = Fixture::new();
    jv.java("jdk", "21.0.13+9");
    jv.tool("maven", "3.9.16");
    jv.file("jv.toml", "[java]\nversion = '21'\n[tools]\nmaven = '3.9'");
    jv.ok(&["venv"]);
    let output = std::process::Command::new(program)
        .args(args)
        .arg(script)
        .current_dir(jv.project())
        .env("JAVA_HOME", "before")
        .env_remove("MAVEN_HOME")
        .output()
        .ok()?;
    let (stdout, stderr) = texts(&output);
    assert_eq!(stderr, "", "{program}");
    Some((stdout, jv.project()))
}

#[cfg(unix)]
#[test]
fn activates_in_unix_shells() {
    let script = "set -e; source .jvenv/bin/activate; source .jvenv/bin/activate
        echo \"$JAVA_HOME\"; mvn hello
        deactivate; echo \"$JAVA_HOME [${MAVEN_HOME-unset}]\"; command -v mvn || true";
    let mut shells = 0;
    for shell in ["bash", "zsh"] {
        let Some((stdout, project)) = in_shell(shell, &["-c"], script) else {
            continue;
        };
        shells += 1;
        let java = project.join(".jvenv/java");
        let java = java.display();
        let expected = format!("{java}\nJAVA_HOME={java}\nARG=hello\nbefore [unset]\n");
        assert!(stdout.starts_with(&expected), "{shell}\n{stdout}");
        assert!(!stdout.contains("store/maven"), "{shell}\n{stdout}");
    }
    assert!(shells > 0);
}

#[cfg(windows)]
#[test]
fn activates_in_windows_shells() {
    let powershell = ".jvenv\\bin\\activate.ps1; .jvenv\\bin\\activate.ps1; $env:JAVA_HOME; \
        mvn hello; deactivate; \"$env:JAVA_HOME [$env:MAVEN_HOME]\"";
    let args = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"];
    let (stdout, project) = in_shell("powershell", &args, powershell).unwrap();
    let java = project.join(".jvenv\\java");
    let java = java.display();
    let expected = format!("{java}\nJAVA_HOME={java}\nARG=hello\nbefore []\n");
    assert_eq!(stdout, expected);

    let jv = Fixture::new();
    jv.java("jdk", "21.0.13+9");
    jv.tool("maven", "3.9.16");
    jv.file("jv.toml", "[tools]\nmaven = '3.9'");
    jv.ok(&["venv"]);
    let script = "@echo off\r\ncall .jvenv\\bin\\activate.bat\r\necho %JAVA_HOME%\r\n\
        call mvn hello\r\ncall .jvenv\\bin\\deactivate.bat\r\necho %JAVA_HOME% [%MAVEN_HOME%]\r\n";
    jv.file("test.bat", script);
    let output = std::process::Command::new("cmd")
        .args(["/d", "/c", ".\\test.bat"])
        .current_dir(jv.project())
        .env("JAVA_HOME", "before")
        .env_remove("MAVEN_HOME")
        .output()
        .unwrap();
    let java = jv.project().join(".jvenv\\java");
    let java = java.display();
    let expected = format!("{java}\nJAVA_HOME={java}\nARG=hello\nbefore []\n");
    assert_eq!(texts(&output).0, expected);
}

/// Gradle leaves a daemon running. It keeps its own output from the daemon, but
/// cannot know about other copies of it, which would keep a pipe open.
#[cfg(windows)]
mod background {
    use std::{
        os::windows::io::AsRawHandle,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

    const ROLE: &str = "JV_TEST_ROLE";
    const PAUSE: Duration = Duration::from_secs(8);

    /// Not a test: the program and its daemon, when run by the test below.
    #[test]
    // Not waiting for the daemon is the point.
    #[allow(unsafe_code, clippy::zombie_processes)]
    fn helper() {
        match std::env::var(ROLE).as_deref() {
            Ok("daemon") => std::thread::sleep(PAUSE),
            Ok("program") => {
                let own = [
                    std::io::stdin().as_raw_handle(),
                    std::io::stdout().as_raw_handle(),
                    std::io::stderr().as_raw_handle(),
                ];
                for handle in own {
                    // SAFETY: changes a flag of a handle that this process owns.
                    unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
                }
                let program = std::env::current_exe().unwrap();
                Command::new(program)
                    .args(["--exact", "background::helper"])
                    .env(ROLE, "daemon")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap();
            }
            _ => {}
        }
    }

    #[test]
    fn output_ends_with_the_program_and_not_with_its_daemon() {
        let jv = super::Fixture::new();
        jv.java("jdk", "21.0.13+9");
        let program = std::env::current_exe().unwrap();
        let program = program.to_str().unwrap();
        let mut command = jv.command(&["run", program, "--exact", "background::helper"]);
        let start = Instant::now();
        let output = command.env(ROLE, "program").output().unwrap();
        assert!(output.status.success());
        assert!(start.elapsed() < PAUSE, "waited for the daemon");
    }
}
