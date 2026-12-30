//! `jv.lock`, offline use and mirrors, against a fake server that stands in for
//! all the official ones.

use std::{
    fs,
    io::{Cursor, Write},
    path::PathBuf,
    process::Output,
};

use assert_cmd::Command;
use javenv_core::Platform;
use sha2::{Digest, Sha256, Sha512};
use tempfile::TempDir;
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::path, matchers::path_regex};

const PROJECT: &str = "[java]\nversion = \"21\"\n\n[tools]\nmaven = \"3.9\"\n";
const MAVEN: &str = "/org/apache/maven/apache-maven";
const MIRRORS: [&str; 5] = [
    "JV_ADOPTIUM_URL",
    "JV_GITHUB_URL",
    "JV_MAVEN_URL",
    "JV_GRADLE_URL",
    "JV_ANDROID_URL",
];

struct Fixture {
    server: MockServer,
    dir: TempDir,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn archive(programs: &[&str]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    for program in programs {
        writer
            .start_file(format!("top/bin/{program}"), options)
            .unwrap();
        writer.write_all(b"program").unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn jdk() -> Vec<u8> {
    let suffix = std::env::consts::EXE_SUFFIX;
    archive(&[&format!("java{suffix}"), &format!("javac{suffix}")])
}

impl Fixture {
    async fn new() -> Self {
        let fixture = Self {
            server: MockServer::start().await,
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(fixture.project()).unwrap();
        fixture.file("jv.toml", PROJECT);
        fixture.publish("21.0.13+9", "3.9.15").await;
        fixture
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn file(&self, name: &str, text: &str) {
        fs::write(self.project().join(name), text).unwrap();
    }

    fn lock(&self) -> String {
        fs::read_to_string(self.project().join("jv.lock")).unwrap()
    }

    async fn serve(&self, at: &str, body: impl Into<Vec<u8>>) {
        Mock::given(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&self.server)
            .await;
    }

    /// Publishes a JDK, for all platforms but one, and a Maven.
    async fn publish(&self, java: &'static str, maven: &str) {
        self.server.reset().await;
        let _ = fs::remove_dir_all(self.dir.path().join("home/cache"));
        let lines = r#"{"available_lts_releases":[21],"available_releases":[21],"tip_version":21}"#;
        self.serve("/info/available_releases", lines).await;
        let hash = hex(&Sha256::digest(jdk()));
        Mock::given(path("/assets/feature_releases/21/ga"))
            .respond_with(move |request: &Request| {
                let query = |name| {
                    let mut pairs = request.url.query_pairs();
                    pairs.find(|(key, _)| key == name).unwrap().1.into_owned()
                };
                let (os, arch) = (query("os"), query("architecture"));
                if os == "alpine-linux" && arch == "aarch64" {
                    return ResponseTemplate::new(404);
                }
                let tag = format!("jdk-{}", java.replace('+', "%2B"));
                let url = "https://github.com/adoptium/temurin21-binaries/releases/download";
                ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                    "release_name": format!("jdk-{java}"),
                    "binaries": [{"package": {
                        "link": format!("{url}/{tag}/OpenJDK21U-jdk_{arch}_{os}_hotspot_21.0.13_9.zip"),
                        "name": "jdk.zip",
                        "checksum": hash,
                    }}],
                }]))
            })
            .mount(&self.server)
            .await;
        let xml = format!("<metadata><version>{maven}</version></metadata>");
        self.serve(&format!("{MAVEN}/maven-metadata.xml"), xml)
            .await;
        let hash = hex(&Sha512::digest(archive(&["mvn"])));
        let file = format!("{MAVEN}/{maven}/apache-maven-{maven}-bin.zip");
        self.serve(&format!("{file}.sha512"), hash).await;
        self.serve_files().await;
    }

    /// Only the files themselves, not the lists of versions.
    async fn serve_files(&self) {
        Mock::given(path_regex("^/adoptium/.*zip$"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(jdk()))
            .mount(&self.server)
            .await;
        Mock::given(path_regex("^/org/apache/maven/.*zip$"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(archive(&["mvn"])))
            .mount(&self.server)
            .await;
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_jv"));
        command
            .args(args)
            .current_dir(self.project())
            .env("JV_HOME", self.dir.path().join("home"))
            .env("NO_PROXY", "127.0.0.1");
        for name in ["JV_JAVA", "JV_MAVEN", "JV_OFFLINE", "JV_LOCKED"] {
            command.env_remove(name);
        }
        for name in MIRRORS {
            command.env(name, self.server.uri());
        }
        command
    }

    fn ok(&self, args: &[&str]) -> (String, String) {
        let output = self.command(args).output().unwrap();
        let (stdout, stderr) = texts(&output);
        assert!(output.status.success(), "{args:?}\n{stdout}\n{stderr}");
        (stdout, stderr)
    }

    fn fails(&self, args: &[&str]) -> String {
        let output = self.command(args).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?} {:?}",
            texts(&output)
        );
        texts(&output).1
    }

    fn installed(&self, tool: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.dir.path().join("home/store").join(tool)) else {
            return Vec::new();
        };
        let name = |entry: std::io::Result<fs::DirEntry>| entry.unwrap().file_name();
        let mut names: Vec<_> = entries
            .map(|entry| name(entry).into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

fn texts(output: &Output) -> (String, String) {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (text(&output.stdout), text(&output.stderr))
}

#[tokio::test(flavor = "multi_thread")]
async fn locks_every_platform_and_installs_only_from_the_lock() {
    let jv = Fixture::new().await;
    let (stdout, stderr) = jv.ok(&["lock"]);
    assert!(
        stdout.contains("21.0.13+9") && stdout.contains("3.9.15"),
        "{stdout}"
    );
    assert!(
        stderr.contains("does not exist for linux-aarch64-musl"),
        "{stderr}"
    );
    let lock = jv.lock();
    for platform in Platform::all() {
        let expected = platform.to_string() != "linux-aarch64-musl";
        assert_eq!(lock.contains(&format!("[tool.files.{platform}]")), expected);
    }
    // Official addresses, so that it works for people with other mirrors.
    assert!(lock.contains("https://github.com/adoptium/") && !lock.contains("127.0.0.1"));
    assert_eq!(jv.installed("jdk"), [""; 0]);

    // The lists of versions are not needed anymore.
    jv.server.reset().await;
    jv.serve_files().await;
    fs::remove_dir_all(jv.dir.path().join("home")).unwrap();
    jv.ok(&["sync", "--locked"]);
    assert!(jv.installed("jdk")[0].contains("21.0.13+9"));
    assert_eq!(jv.installed("maven"), ["3.9.15"]);
    assert!(jv.project().join(".jvenv/java/bin").is_dir());
    assert_eq!(jv.lock(), lock);
}

#[tokio::test(flavor = "multi_thread")]
async fn locked_refuses_to_change_anything() {
    let jv = Fixture::new().await;
    assert!(jv.fails(&["sync", "--locked"]).contains("is missing"));
    jv.ok(&["lock"]);
    let lock = jv.lock();
    jv.file("jv.toml", &PROJECT.replace("3.9", "3.8"));
    for command in [
        &["sync", "--locked"][..],
        &["--locked", "mvn"],
        &["lock", "--locked"],
    ] {
        assert!(jv.fails(command).contains("does not match the project"));
    }
    let output = jv
        .command(&["sync"])
        .env("JV_LOCKED", "1")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(jv.lock(), lock);
    assert_eq!(jv.installed("maven"), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_versions_until_asked_to_upgrade() {
    let jv = Fixture::new().await;
    jv.ok(&["sync"]);
    jv.publish("21.0.13.1+2", "3.9.16").await;
    let before = jv.lock();
    jv.ok(&["lock"]);
    jv.ok(&["sync"]);
    assert_eq!(jv.lock(), before);
    let (stdout, _) = jv.ok(&["which", "java"]);
    assert!(stdout.contains("21.0.13+9"), "{stdout}");

    // A change to one tool does not touch the others.
    jv.file("jv.toml", &PROJECT.replace("3.9", "3"));
    jv.ok(&["sync"]);
    let lock = jv.lock();
    assert!(
        lock.contains("version = \"21.0.13+9\"") && lock.contains("3.9.16"),
        "{lock}"
    );

    jv.ok(&["lock", "--upgrade"]);
    assert!(jv.lock().contains("version = \"21.0.13.1+2\""));
    jv.ok(&["sync"]);
    let (stdout, _) = jv.ok(&["which", "java"]);
    assert!(stdout.contains("21.0.13.1+2"), "{stdout}");
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_files_that_are_not_official() {
    let jv = Fixture::new().await;
    jv.ok(&["lock"]);
    let good = jv.lock();
    let evil = "https://evil.example.com/adoptium/";
    for (from, to, expected) in [
        ("https://github.com/adoptium/", evil, "unexpected address"),
        ("jdk-21.0.13%2B9/", "jdk-21.0.2%2B13/", "unexpected address"),
        ("maven/3.9.15/", "maven/3.9.14/", "unexpected address"),
        (
            "checksum = \"sha256:",
            "checksum = \"md5:",
            "wrong checksum format",
        ),
        ("format = 1", "format = 2", "another version of jv"),
    ] {
        jv.file("jv.lock", &good.replace(from, to));
        let stderr = jv.fails(&["sync", "--locked"]);
        assert!(stderr.contains(expected), "{from}\n{stderr}");
        assert_eq!(jv.installed("jdk"), [""; 0]);
        let _ = fs::remove_dir_all(jv.dir.path().join("home"));
    }
    let hash = hex(&Sha256::digest(jdk()));
    jv.file("jv.lock", &good.replace(&hash, &"0".repeat(64)));
    let stderr = jv.fails(&["sync", "--locked"]);
    assert!(
        stderr.contains("does not match its published checksum"),
        "{stderr}"
    );
    assert_eq!(jv.installed("jdk"), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn works_offline_with_what_is_installed() {
    let jv = Fixture::new().await;
    let stderr = jv.fails(&["sync", "--offline"]);
    assert!(
        stderr.contains("`--offline` prevents downloading it"),
        "{stderr}"
    );
    jv.ok(&["sync"]);
    let count = jv.server.received_requests().await.unwrap().len();
    jv.ok(&["--offline", "sync"]);
    jv.ok(&["jdk", "list", "--offline"]);
    let output = jv
        .command(&["maven", "install", "3.9"])
        .env("JV_OFFLINE", "1")
        .output();
    assert!(output.unwrap().status.success());
    assert_eq!(jv.server.received_requests().await.unwrap().len(), count);
}

#[tokio::test(flavor = "multi_thread")]
async fn mirrors_belong_to_the_user_not_to_the_project() {
    let jv = Fixture::new().await;
    let uri = jv.server.uri();
    let mirrors = format!("[mirrors]\nadoptium = '{uri}'\ngithub = '{uri}/'\nmaven = '{uri}'\n");
    let run = || {
        let mut command = jv.command(&["sync"]);
        for name in MIRRORS {
            command.env_remove(name);
        }
        command.output().unwrap()
    };
    jv.file("jv.toml", &format!("{PROJECT}{mirrors}"));
    assert!(texts(&run()).1.contains("unknown field `mirrors`"));
    jv.file("jv.toml", PROJECT);
    fs::create_dir_all(jv.dir.path().join("home")).unwrap();
    fs::write(jv.dir.path().join("home/config.toml"), mirrors).unwrap();
    let output = run();
    assert!(output.status.success(), "{:?}", texts(&output));
    assert_eq!(jv.installed("maven"), ["3.9.15"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn projects_without_a_lock_do_not_get_one_by_running() {
    let jv = Fixture::new().await;
    jv.ok(&["venv"]);
    assert!(!jv.project().join("jv.lock").exists());
    // Personal choices are not for everyone, so they are not locked.
    jv.file("jv.toml", "[tools]\nmaven = '3.9'");
    jv.ok(&["use", "--global", "jdk@21"]);
    let (_, stderr) = jv.ok(&["lock"]);
    assert!(!jv.lock().contains("jdk"));
    assert!(stderr.contains("does not choose a Java"), "{stderr}");
    fs::remove_file(jv.project().join("jv.toml")).unwrap();
    assert!(jv.fails(&["lock"]).contains("jv init"));
}

#[tokio::test(flavor = "multi_thread")]
async fn uses_the_configured_proxy() {
    let jv = Fixture::new().await;
    fs::create_dir_all(jv.dir.path().join("home")).unwrap();
    let config = format!("[network]\nproxy = '{}'", jv.server.uri());
    fs::write(jv.dir.path().join("home/config.toml"), config).unwrap();
    // This name does not exist, so only the proxy can answer.
    let mut command = jv.command(&["maven", "install"]);
    command.env("JV_MAVEN_URL", "http://mirror.invalid");
    let output = command.output().unwrap();
    assert!(output.status.success(), "{:?}", texts(&output));
    assert_eq!(jv.installed("maven"), ["3.9.15"]);
}

/// The part of the lock for the JDK of one platform.
fn entry<'a>(lock: &'a str, platform: &str) -> &'a str {
    let start = lock.find(&format!("[tool.files.{platform}]\n")).unwrap();
    let rest = &lock[start..];
    let rest = &rest[rest.find('\n').unwrap() + 1..];
    &rest[..rest.find("\n\n").unwrap()]
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_files_for_another_platform_or_kind() {
    let jv = Fixture::new().await;
    jv.ok(&["lock"]);
    let good = jv.lock();
    let platform = Platform::current().unwrap().to_string();
    let other = if platform.starts_with("macos") {
        "linux-x64"
    } else {
        "macos-x64"
    };
    let ours = entry(&good, &platform);
    let jre = ours.replace("-jdk_", "-jre_");
    for wrong in [entry(&good, other), &jre] {
        jv.file("jv.lock", &good.replace(ours, wrong));
        let stderr = jv.fails(&["sync", "--locked"]);
        assert!(stderr.contains("unexpected address"), "{stderr}");
        assert_eq!(jv.installed("jdk"), [""; 0]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn installed_versions_must_be_those_of_the_lock() {
    let jv = Fixture::new().await;
    jv.ok(&["sync"]);
    let good = jv.lock();
    let count = async || jv.server.received_requests().await.unwrap().len();
    let before = count().await;
    jv.ok(&["sync", "--locked"]);
    assert_eq!(
        count().await,
        before,
        "what is known to be right is not downloaded again"
    );

    // The same version, but not the same file.
    let hash = hex(&Sha256::digest(jdk()));
    jv.file("jv.lock", &good.replace(&hash, &"0".repeat(64)));
    for command in [&["sync", "--locked"][..], &["run", "java"]] {
        let stderr = jv.fails(command);
        assert!(stderr.contains("is not the file in jv.lock"), "{stderr}");
        assert!(stderr.contains("jv jdk uninstall"), "{stderr}");
    }

    // Older versions of jv did not record what they installed.
    jv.file("jv.lock", &good);
    let store = jv.dir.path().join("home/store/jdk");
    let home = fs::read_dir(store).unwrap().next().unwrap().unwrap().path();
    let _ = fs::remove_file(home.join(".jv-checksum"));
    fs::write(home.join("bin/unknown"), "").unwrap();
    jv.ok(&["sync", "--locked"]);
    assert!(
        !home.join("bin/unknown").exists(),
        "it was not installed again"
    );
    assert!(count().await > before);
}
