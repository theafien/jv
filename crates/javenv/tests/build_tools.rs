//! Runs `jv maven`, `jv gradle` and `jv groovy` against a fake server.

use std::{
    fs,
    io::{Cursor, Write},
    path::PathBuf,
};

use assert_cmd::Command;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use tempfile::TempDir;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

struct Fixture {
    server: MockServer,
    home: TempDir,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn archive(program: &str) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    let name = format!("{program}-1.0/bin/{program}");
    writer.start_file(name, options).unwrap();
    writer.write_all(b"#!/bin/sh\n").unwrap();
    writer.finish().unwrap().into_inner()
}

const MAVEN: &str = "/org/apache/maven/apache-maven";
const GROOVY: &str = "/org/apache/groovy/groovy-binary";
const OLD_GROOVY: &str = "/org/codehaus/groovy/groovy-binary";

impl Fixture {
    async fn new() -> Self {
        Self {
            server: MockServer::start().await,
            home: tempfile::tempdir().unwrap(),
        }
    }

    async fn serve(&self, at: &str, body: impl Into<Vec<u8>>) {
        Mock::given(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&self.server)
            .await;
    }

    async fn metadata(&self, at: &str, versions: &[&str]) {
        let versions: String = versions
            .iter()
            .map(|v| format!("<version>{v}</version>"))
            .collect();
        let xml = format!(
            "<metadata><versioning><release>9.0.0-rc-1</release>\
             <versions>{versions}</versions></versioning></metadata>"
        );
        self.serve(&format!("{at}/maven-metadata.xml"), xml).await;
    }

    async fn gradle(&self, releases: &[(&str, &str)]) {
        let zip = archive("gradle");
        let hash = hex(&Sha256::digest(&zip));
        let releases: Vec<_> = releases
            .iter()
            .map(|(version, flag)| {
                serde_json::json!({
                    "version": version,
                    "downloadUrl": format!("{}/gradle-{version}-bin.zip", self.server.uri()),
                    "checksum": hash,
                    "broken": *flag == "broken",
                    "snapshot": *flag == "snapshot",
                    "nightly": *flag == "nightly",
                    "releaseNightly": false,
                })
            })
            .collect();
        let json = serde_json::to_vec(&releases).unwrap();
        self.serve("/versions/all", json).await;
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_jv"))
            .args(args)
            .env("JV_HOME", self.home.path())
            .env("JV_MAVEN_URL", self.server.uri())
            .env("JV_GRADLE_URL", self.server.uri())
            .env("NO_PROXY", "127.0.0.1")
            .output()
            .unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        let (stdout, stderr) = (text(output.stdout), text(output.stderr));
        (output.status.success(), stdout, stderr)
    }

    fn ok(&self, args: &[&str]) -> String {
        let (success, stdout, stderr) = self.run(args);
        assert!(success, "{args:?}\n{stdout}\n{stderr}");
        stdout
    }

    fn fails(&self, args: &[&str]) -> String {
        let (success, stdout, stderr) = self.run(args);
        assert!(!success, "{args:?}\n{stdout}");
        stderr
    }

    /// The first column of `list`.
    fn versions(&self, args: &[&str]) -> Vec<String> {
        let first = |line: &str| line.split_whitespace().next().unwrap().to_owned();
        self.ok(args).lines().map(first).collect()
    }

    fn installed(&self, tool: &str, version: &str) -> PathBuf {
        self.home.path().join("store").join(tool).join(version)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn installs_the_newest_stable_maven() {
    let jv = Fixture::new().await;
    let versions = ["3.9.9", "3.9.16", "3.10.3", "4.0.0-rc-7"];
    jv.metadata(MAVEN, &versions).await;
    let zip = archive("mvn");
    let hash = hex(&Sha512::digest(&zip));
    for version in ["3.9.16", "3.10.3"] {
        let file = format!("{MAVEN}/{version}/apache-maven-{version}-bin.zip");
        jv.serve(&format!("{file}.sha512"), hash.clone()).await;
        jv.serve(&file, zip.clone()).await;
    }
    assert_eq!(jv.versions(&["maven", "list"]), ["3.10.3", "3.9.16"]);
    assert_eq!(jv.versions(&["maven", "list", "3.9"]), ["3.9.16", "3.9.9"]);
    let with_pre = ["4.0.0-rc-7", "3.10.3", "3.9.16"];
    assert_eq!(jv.versions(&["maven", "list", "--pre"]), with_pre);

    jv.ok(&["maven", "install", "3.9"]);
    jv.ok(&["maven", "install"]);
    assert!(jv.installed("maven", "3.9.16").join("bin/mvn").is_file());
    assert!(jv.installed("maven", "3.10.3").join("bin/mvn").is_file());
    let installed = ["maven", "list", "--installed"];
    assert_eq!(jv.versions(&installed), ["3.10.3", "3.9.16"]);

    let stderr = jv.fails(&["maven", "install", "4"]);
    assert!(
        stderr.contains("there is a pre-release: 4.0.0-rc-7"),
        "{stderr}"
    );
    let stderr = jv.fails(&["maven", "install", "7"]);
    assert!(stderr.contains("see `jv maven list`"), "{stderr}");

    jv.ok(&["maven", "uninstall", "3.9"]);
    assert!(!jv.installed("maven", "3.9.16").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_groovy_in_both_groups() {
    let jv = Fixture::new().await;
    jv.metadata(GROOVY, &["4.0.34", "6.0.2", "7.0.0-alpha-1"])
        .await;
    jv.metadata(OLD_GROOVY, &["2.4.21", "3.0.25"]).await;
    let zip = archive("groovy");
    let file = format!("{GROOVY}/6.0.2/groovy-binary-6.0.2.zip");
    let hash = hex(&Sha512::digest(&zip));
    jv.serve(&format!("{file}.sha512"), hash).await;
    jv.serve(&file, zip.clone()).await;
    // Old versions only have SHA-1, sometimes followed by the file name.
    let file = format!("{OLD_GROOVY}/3.0.25/groovy-binary-3.0.25.zip");
    let hash = format!("{}  groovy-binary-3.0.25.zip\n", hex(&Sha1::digest(&zip)));
    jv.serve(&format!("{file}.sha1"), hash).await;
    jv.serve(&file, zip).await;

    let all = ["6.0.2", "4.0.34", "3.0.25", "2.4.21"];
    assert_eq!(jv.versions(&["groovy", "list"]), all);
    jv.ok(&["groovy", "install", "6", "3"]);
    assert!(jv.installed("groovy", "6.0.2").is_dir());
    assert!(jv.installed("groovy", "3.0.25").is_dir());

    let stderr = jv.fails(&["groovy", "install", "2.4"]);
    assert!(stderr.contains("has no published checksum"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn never_falls_back_to_sha1_when_sha512_is_wrong() {
    let jv = Fixture::new().await;
    jv.metadata(MAVEN, &["3.9.16"]).await;
    let zip = archive("mvn");
    let file = format!("{MAVEN}/3.9.16/apache-maven-3.9.16-bin.zip");
    jv.serve(&format!("{file}.sha512"), "0".repeat(128)).await;
    let sha1 = hex(&Sha1::digest(&zip));
    jv.serve(&format!("{file}.sha1"), sha1).await;
    jv.serve(&file, zip).await;
    let stderr = jv.fails(&["maven", "install"]);
    assert!(
        stderr.contains("does not match its published checksum"),
        "{stderr}"
    );
    assert!(!jv.installed("maven", "3.9.16").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_instead_of_a_checksum_is_an_error() {
    let jv = Fixture::new().await;
    jv.metadata(MAVEN, &["3.9.16"]).await;
    let file = format!("{MAVEN}/3.9.16/apache-maven-3.9.16-bin.zip.sha512");
    jv.serve(&file, "<html>Sign in to the network</html>").await;
    let stderr = jv.fails(&["maven", "install"]);
    assert!(stderr.contains("it is not a checksum"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn installs_gradle_and_skips_withdrawn_releases() {
    let jv = Fixture::new().await;
    jv.gradle(&[
        ("9.9.5", "broken"),
        ("9.9.4", ""),
        ("9.9.0", ""),
        ("8.14.9", ""),
        ("10.0-20261211000000+0000", "nightly"),
        ("10.0-milestone-1", ""),
    ])
    .await;
    let file = "/gradle-9.9.4-bin.zip";
    jv.serve(file, archive("gradle")).await;
    assert_eq!(jv.versions(&["gradle", "list"]), ["9.9.4", "8.14.9"]);
    let with_pre = ["10.0-milestone-1", "9.9.4", "9.9.0", "8.14.9"];
    assert_eq!(jv.versions(&["gradle", "list", "--all", "--pre"]), with_pre);
    jv.ok(&["gradle", "install", "9"]);
    let bin = jv.installed("gradle", "9.9.4").join("bin/gradle");
    assert!(bin.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&bin).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "the script must be executable");
    }
    let json = jv.ok(&["gradle", "list", "--installed", "--json"]);
    let rows: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(rows[0]["version"], "9.9.4");
    assert!(rows[0].get("lts").is_none());
    assert!(
        fs::metadata(rows[0]["path"].as_str().unwrap())
            .unwrap()
            .is_dir()
    );
}
