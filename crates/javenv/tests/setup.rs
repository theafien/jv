//! Shims, updates and the doctor. `PATH` in the registry is never touched: every
//! command gets another key.

use std::{
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU32, Ordering},
};

use javenv_core::Platform;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

const EXE: &str = std::env::consts::EXE_SUFFIX;

struct Fixture {
    dir: TempDir,
    key: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if cfg!(windows) {
            let key = format!("HKCU\\{}", self.key);
            let _ = Command::new("reg").args(["delete", &key, "/f"]).output();
        }
    }
}

/// Prints `text`, `JAVA_HOME` and its arguments.
fn script(dir: &Path, program: &str, text: &str) {
    fs::create_dir_all(dir).unwrap();
    let unix = format!("#!/bin/sh\necho \"{text} $JAVA_HOME $*\"\n");
    fs::write(dir.join(program), unix).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let permissions = fs::Permissions::from_mode(0o755);
        fs::set_permissions(dir.join(program), permissions).unwrap();
    }
    let windows = format!("@echo {text} %JAVA_HOME% %*\r\n");
    fs::write(dir.join(format!("{program}.cmd")), windows).unwrap();
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

impl Fixture {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
            key: format!("Software\\jv-test-{}-{count}", std::process::id()),
        };
        fs::create_dir(fixture.path("project")).unwrap();
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn bin(&self) -> PathBuf {
        self.path("home/bin")
    }

    fn java(&self, version: &str) {
        let name = format!("temurin-{version}-{}", Platform::current().unwrap());
        let bin = self.path("home/store/jdk").join(name).join("bin");
        fs::create_dir_all(&bin).unwrap();
        for program in ["java", "javac"] {
            fs::write(bin.join(format!("{program}{EXE}")), "").unwrap();
        }
    }

    /// Runs `program` in `folder`, with the folder of jv and `more` in `PATH`.
    fn run(&self, program: &Path, args: &[&str], folder: &str, more: &[PathBuf]) -> Output {
        let system = std::env::var_os("PATH").unwrap();
        let system = std::env::split_paths(&system).filter(|dir| {
            // The machine may have its own programs with these names.
            !["java", "mvn"].iter().any(|name| {
                ["", ".exe", ".cmd"]
                    .iter()
                    .any(|extension| dir.join(format!("{name}{extension}")).exists())
            })
        });
        let entries = more.iter().cloned().chain(system);
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(self.path(folder))
            .env("PATH", std::env::join_paths(entries).unwrap())
            .env("JV_HOME", self.path("home"))
            .env("JV_TEST_REGISTRY_KEY", &self.key);
        for name in [
            "JAVA_HOME",
            "MAVEN_HOME",
            "M2_HOME",
            "GRADLE_HOME",
            "GROOVY_HOME",
            "ANDROID_HOME",
            "JV_JAVA",
            "JV_MAVEN",
        ] {
            command.env_remove(name);
        }
        for name in ["JV_ADOPTIUM_URL", "JV_MAVEN_URL", "JV_GITHUB_URL"] {
            command.env(name, "http://127.0.0.1:1");
        }
        command.output().unwrap()
    }

    fn jv(&self, args: &[&str]) -> (String, String) {
        let program = Path::new(env!("CARGO_BIN_EXE_jv"));
        let output = self.run(program, args, "project", &[self.bin()]);
        let texts = (text(&output.stdout), text(&output.stderr));
        assert!(output.status.success(), "{args:?} {texts:?}");
        texts
    }

    fn mvn(&self, folder: &str, more: &[PathBuf]) -> Output {
        let shim = self.bin().join(format!("mvn{EXE}"));
        let mut entries = vec![self.bin()];
        entries.extend_from_slice(more);
        self.run(&shim, &["a b", "--version"], folder, &entries)
    }
}

#[test]
fn shims_follow_the_folder() {
    let jv = Fixture::new();
    jv.java("17.0.9+9");
    jv.java("21.0.13+9");
    script(&jv.path("home/store/maven/3.9.16/bin"), "mvn", "maven-3.9");
    script(&jv.path("home/store/maven/3.10.3/bin"), "mvn", "maven-3.10");
    for (folder, java, maven) in [("a", "17", "3.9"), ("b", "21", "3.10")] {
        fs::create_dir(jv.path(folder)).unwrap();
        let text = format!("[java]\nversion = '{java}'\n[tools]\nmaven = '{maven}'");
        fs::write(jv.path(folder).join("jv.toml"), text).unwrap();
    }
    jv.jv(&["shims", "enable"]);
    for (folder, java, maven) in [("a", "17.0.9", "3.9"), ("b", "21.0.13", "3.10")] {
        let output = jv.mvn(folder, &[]);
        let stdout = text(&output.stdout);
        assert!(stdout.starts_with(&format!("maven-{maven} ")), "{stdout}");
        assert!(
            stdout.contains(java) && stdout.contains("--version"),
            "{stdout}"
        );
        // Other programs read what these print.
        assert_eq!(text(&output.stderr), "");
    }
    jv.jv(&["shims", "disable"]);
    assert_eq!(fs::read_dir(jv.bin()).unwrap().count(), 0);
}

#[test]
fn shims_leave_folders_without_choices_alone() {
    let jv = Fixture::new();
    jv.java("21.0.13+9");
    script(&jv.path("home/store/maven/3.9.16/bin"), "mvn", "ours");
    script(&jv.path("system"), "mvn", "system");
    jv.jv(&["shims", "enable"]);
    let output = jv.mvn("project", &[jv.path("system")]);
    assert!(text(&output.stdout).starts_with("system "), "{output:?}");
    assert!(!text(&output.stdout).contains("temurin"), "{output:?}");
    // With nothing else on the machine, what is installed is better than nothing.
    let output = jv.mvn("project", &[]);
    assert!(text(&output.stdout).starts_with("ours "), "{output:?}");

    // A project that only chooses a Java gets that with the Maven of the system.
    fs::write(jv.path("project/jv.toml"), "[java]\nversion = '21'").unwrap();
    let output = jv.mvn("project", &[jv.path("system")]);
    let stdout = text(&output.stdout);
    assert!(
        stdout.starts_with("system ") && stdout.contains("21.0.13"),
        "{stdout}"
    );
}

#[test]
fn a_missing_program_does_not_call_its_own_shim_forever() {
    let jv = Fixture::new();
    jv.java("21.0.13+9");
    jv.jv(&["shims", "enable"]);
    let shim = jv.bin().join(format!("jshell{EXE}"));
    let output = jv.run(&shim, &[], "project", &[jv.bin()]);
    assert!(
        text(&output.stderr).contains("there is no program `jshell`"),
        "{output:?}"
    );
}

#[test]
fn installing_puts_the_folder_in_the_path() {
    let jv = Fixture::new();
    let (_, stderr) = jv.jv(&["self", "install"]);
    assert!(jv.bin().join(format!("jv{EXE}")).is_file());
    // It already is in the PATH of the test.
    assert!(!stderr.contains("PATH"), "{stderr}");
    let program = jv.bin().join(format!("jv{EXE}"));
    let output = jv.run(&program, &["self", "install"], "project", &[]);
    let stderr = text(&output.stderr);
    if cfg!(windows) {
        assert!(stderr.contains("Added it to your PATH"), "{stderr}");
        let key = format!("HKCU\\{}", jv.key);
        let query = Command::new("reg")
            .args(["query", &key, "/v", "Path"])
            .output();
        let stdout = text(&query.unwrap().stdout);
        assert!(
            stdout.contains("REG_EXPAND_SZ") && stdout.contains("home\\bin"),
            "{stdout}"
        );
    } else {
        assert!(stderr.contains("export PATH=\""), "{stderr}");
    }
}

#[test]
fn doctor_explains_what_is_wrong() {
    let jv = Fixture::new();
    let (stdout, _) = jv.jv(&["doctor"]);
    assert!(stdout.contains("shims are off"), "{stdout}");
    assert!(stdout.contains("No problems found"), "{stdout}");

    jv.jv(&["shims", "enable"]);
    script(&jv.path("system"), "java", "system");
    let project = "[java]\nversion = '21'\n[tools]\nmaven = '3.9'";
    fs::write(jv.path("project/jv.toml"), project).unwrap();
    fs::write(jv.path("project/jv.lock"), "format = 1\n").unwrap();
    let program = Path::new(env!("CARGO_BIN_EXE_jv"));
    let entries = [jv.path("system"), jv.bin()];
    let output = jv.run(program, &["doctor"], "project", &entries);
    let stdout = text(&output.stdout);
    assert!(stdout.contains("problem  `java` runs "), "{stdout}");
    assert!(
        stdout.contains("ok       `mvn` follows the folder"),
        "{stdout}"
    );
    assert!(stdout.contains("JDK 21, chosen by "), "{stdout}");
    assert!(stdout.contains("jv.lock does not match"), "{stdout}");
    assert!(stdout.contains("Found 2 problems."), "{stdout}");
    if cfg!(windows) {
        assert!(stdout.contains("Windows puts before yours"), "{stdout}");
    }

    let output = jv.run(program, &["doctor"], "project", &[]);
    assert!(text(&output.stdout).contains("is not in PATH"));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn publish(server: &MockServer, version: &str, program: &[u8], hash: Option<&str>) {
    server.reset().await;
    let platform = Platform::current().unwrap().to_string();
    let platform = platform.trim_end_matches("-musl");
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    let folder = format!("jv-{version}-{platform}");
    writer
        .start_file(format!("{folder}/jv{EXE}"), options)
        .unwrap();
    writer.write_all(program).unwrap();
    let archive = writer.finish().unwrap().into_inner();
    let actual = hex(&Sha256::digest(&archive));
    let sums = format!("{}  {folder}.zip\n", hash.unwrap_or(&actual));
    for (at, body) in [
        ("latest/download/SHA256SUMS".to_owned(), sums.into_bytes()),
        (format!("download/v{version}/{folder}.zip"), archive),
    ] {
        Mock::given(path(format!("/theafien/jv/releases/{at}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(server)
            .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn updates_itself_and_its_shims_while_running() {
    let server = MockServer::start().await;
    let jv = Fixture::new();
    jv.jv(&["self", "install"]);
    jv.jv(&["shims", "enable"]);
    let program = jv.bin().join(format!("jv{EXE}"));
    let original = fs::read(&program).unwrap();
    let update_once = |program: &Path| {
        let _ = fs::remove_dir_all(jv.path("home/cache"));
        let output = Command::new(program)
            .args(["self", "update"])
            .env("JV_HOME", jv.path("home"))
            .env("JV_TEST_REGISTRY_KEY", &jv.key)
            .env("JV_GITHUB_URL", server.uri())
            .env("NO_PROXY", "127.0.0.1")
            .output()
            .unwrap();
        let stderr = format!("{}\n{}", output.status, text(&output.stderr));
        (output.status.success(), stderr)
    };
    // Some antivirus programs keep new programs from the network at first.
    let update = |program: &Path| {
        let attempts = std::iter::repeat_with(|| update_once(program)).take(5);
        let mut results = attempts.skip_while(|(_, stderr)| stderr.contains("could not download"));
        results.next().expect("the server cannot be reached")
    };
    let (_, stderr) = update(&program);
    assert!(stderr.contains("there is no release"), "{stderr}");
    publish(&server, "0.0.1", b"old", None).await;
    let (_, stderr) = update(&program);
    assert!(stderr.contains("is the newest version"), "{stderr}");
    publish(&server, "9.9.9", b"new", Some(&"0".repeat(64))).await;
    let (success, stderr) = update(&program);
    assert!(
        !success && stderr.contains("does not match its published"),
        "{stderr}"
    );
    assert_eq!(fs::read(&program).unwrap(), original);

    publish(&server, "9.9.9", b"new", None).await;
    // Programs installed in other ways are not ours to replace.
    let (success, stderr) = update(Path::new(env!("CARGO_BIN_EXE_jv")));
    assert!(
        !success && stderr.contains("was not installed by"),
        "{stderr}"
    );
    let (success, stderr) = update(&program);
    assert!(success, "{stderr}");
    assert_eq!(fs::read(&program).unwrap(), b"new");
    let shim = jv.bin().join(format!("java{EXE}"));
    assert_eq!(fs::read(shim).unwrap(), b"new");
}
