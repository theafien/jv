//! Java from other vendors, against a fake server that stands in for all of them.

use std::{
    fs,
    io::{Cursor, Write},
    path::PathBuf,
};

use assert_cmd::Command;
use javenv_core::Platform;
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path, matchers::query_param};

struct Fixture {
    server: MockServer,
    dir: TempDir,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn java() -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    for program in ["java", "javac"] {
        let name = format!("top/bin/{program}{}", std::env::consts::EXE_SUFFIX);
        writer.start_file(name, options).unwrap();
        writer.write_all(b"program").unwrap();
    }
    writer.finish().unwrap().into_inner()
}

impl Fixture {
    async fn new() -> Self {
        let fixture = Self {
            server: MockServer::start().await,
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(fixture.path("project")).unwrap();
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    async fn serve(&self, at: &str, body: Vec<u8>) {
        Mock::given(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&self.server)
            .await;
    }

    /// Publishes files, given by name, address and checksum.
    async fn foojay(&self, distribution: &str, files: &[(&str, &str, &str)]) {
        let list = files.iter().enumerate().map(|(i, (name, _, _))| {
            // The version is wrong on purpose, as it sometimes is.
            json!({"id": format!("{distribution}{i}"), "filename": here(name), "java_version": "99"})
        });
        let list = json!({"result": list.collect::<Vec<Value>>()});
        Mock::given(path("/packages"))
            .and(query_param("distribution", distribution))
            .and(query_param("package_type", "jdk"))
            .respond_with(ResponseTemplate::new(200).set_body_json(list))
            .mount(&self.server)
            .await;
        for (i, (name, url, checksum)) in files.iter().enumerate() {
            let (kind, hash) = checksum.split_once(':').unwrap_or(("", ""));
            let details = json!({"result": [{
                "direct_download_uri": format!("{url}/{}", here(name)),
                "checksum": hash,
                "checksum_type": kind,
            }]});
            let at = format!("/ids/{distribution}{i}");
            self.serve(&at, serde_json::to_vec(&details).unwrap()).await;
        }
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_jv"));
        command
            .args(args)
            .current_dir(self.path("project"))
            .env("JV_HOME", self.path("home"))
            .env("NO_PROXY", "127.0.0.1")
            .env_remove("JV_JAVA");
        for name in ["FOOJAY", "AZUL", "CORRETTO", "GITHUB", "ADOPTIUM"] {
            command.env(format!("JV_{name}_URL"), self.server.uri());
        }
        let output = command.output().unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        (
            output.status.success(),
            text(output.stdout),
            text(output.stderr),
        )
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

    fn installed(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.path("home/store/jdk")) else {
            return Vec::new();
        };
        let platform = format!("-{}", Platform::current().unwrap());
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .map(|name| name.strip_suffix(&platform).unwrap().to_owned())
            .collect();
        names.sort();
        names
    }
}

/// The name of a file for Windows, changed to that for the current platform.
fn here(name: &str) -> String {
    let platform = Platform::current().unwrap().to_string();
    let mut parts = platform.split('-');
    let (os, arch) = (parts.next().unwrap(), parts.next().unwrap());
    let (zulu, mac) = match os {
        "windows" => ("win", "windows"),
        "macos" => ("macosx", "macosx"),
        _ => ("linux", "linux"),
    };
    let amd = if arch == "x64" { "amd64" } else { arch };
    name.replace("win_x64", &format!("{zulu}_{arch}"))
        .replace("windows-amd64", &format!("{os}-{amd}"))
        .replace("windows-x64-jdk", &format!("{mac}-{arch}-jdk"))
        .replace("windows-x64_bin", &format!("{os}-{arch}_bin"))
}

const ZULU: &str = "https://cdn.azul.com/zulu/bin";

async fn zulu(jv: &Fixture) {
    let sha256 = format!("sha256:{}", hex(&Sha256::digest(java())));
    let files = [
        (
            "zulu21.54.201-ca-jdk21.0.13.1-win_x64.zip",
            ZULU,
            sha256.as_str(),
        ),
        (
            "zulu21.54.99-ca-jdk21.0.13.1-win_x64.zip",
            ZULU,
            "sha256:00",
        ),
        (
            "zulu21.54.300-ca-crac-jdk21.0.14-win_x64.zip",
            ZULU,
            "sha256:00",
        ),
        (
            "zulu17.70.201-ca-jdk17.0.21.1-win_x64.zip",
            ZULU,
            sha256.as_str(),
        ),
    ];
    jv.foojay("zulu", &files).await;
    for file in [files[0].0, files[3].0] {
        jv.serve(&format!("/zulu/bin/{}", here(file)), java()).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn vendors_live_side_by_side() {
    let jv = Fixture::new().await;
    zulu(&jv).await;
    let sha1 = format!("sha1:{}", hex(&Sha1::digest(java())));
    let url = "https://github.com/bell-sw/Liberica/releases/download/21.0.13.1+5";
    let file = "bellsoft-jdk21.0.13.1+5-windows-amd64.zip";
    jv.foojay("liberica", &[(file, url, &sha1)]).await;
    let at = format!(
        "/bell-sw/Liberica/releases/download/21.0.13.1+5/{}",
        here(file)
    );
    jv.serve(&at, java()).await;

    let stdout = jv.ok(&["jdk", "list", "--vendor", "zulu"]);
    let versions: Vec<_> = stdout
        .lines()
        .map(|l| l.split(' ').next().unwrap())
        .collect();
    assert_eq!(versions, ["21.0.13.1", "17.0.21.1"]);
    jv.ok(&["jdk", "install", "21", "--vendor", "zulu"]);
    jv.ok(&["jdk", "install", "21", "--vendor", "liberica"]);
    assert_eq!(jv.installed(), ["liberica-21.0.13.1+5", "zulu-21.0.13.1"]);

    let stdout = jv.ok(&["jdk", "list", "--installed"]);
    assert!(
        stdout.contains(" zulu ") && stdout.contains(" liberica "),
        "{stdout}"
    );
    let stderr = jv.fails(&["jdk", "uninstall", "21"]);
    assert!(
        stderr.contains("21.0.13.1 --vendor zulu, 21.0.13.1+5 --vendor liberica"),
        "{stderr}"
    );
    jv.ok(&["jdk", "uninstall", "21", "--vendor", "liberica"]);
    jv.ok(&["jdk", "uninstall", "21"]);
    assert_eq!(jv.installed(), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn projects_choose_and_lock_a_vendor() {
    let jv = Fixture::new().await;
    zulu(&jv).await;
    jv.ok(&["use", "jdk@21", "--vendor", "zulu"]);
    let text = fs::read_to_string(jv.path("project/jv.toml")).unwrap();
    assert_eq!(text, "[java]\nversion = \"21\"\nvendor = \"zulu\"\n");
    jv.ok(&["lock"]);
    let lock = fs::read_to_string(jv.path("project/jv.lock")).unwrap();
    assert!(
        lock.contains("name = \"jdk\"\nvendor = \"zulu\"\n"),
        "{lock}"
    );
    assert!(
        lock.contains("https://cdn.azul.com/zulu/bin/zulu21.54.201-"),
        "{lock}"
    );
    jv.ok(&["sync", "--locked"]);
    assert_eq!(jv.installed(), ["zulu-21.0.13.1"]);
    assert!(jv.ok(&["which", "java"]).contains("zulu-21.0.13.1"));
    // The project decides for other commands too.
    jv.ok(&["jdk", "install", "17"]);
    assert_eq!(jv.installed(), ["zulu-17.0.21.1", "zulu-21.0.13.1"]);

    jv.ok(&["use", "--vendor", "corretto"]);
    assert!(
        jv.fails(&["sync", "--locked"])
            .contains("does not match the project")
    );
    let evil = lock.replace("https://cdn.azul.com/", "https://cdn.evil.com/");
    fs::write(jv.path("project/jv.lock"), evil).unwrap();
    jv.ok(&["use", "--vendor", "zulu"]);
    fs::remove_dir_all(jv.path("home/store")).unwrap();
    assert!(
        jv.fails(&["sync", "--locked"])
            .contains("unexpected address")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn corretto_comes_from_the_index_of_amazon() {
    let jv = Fixture::new().await;
    let platform = Platform::current().unwrap().to_string();
    let (os, arch) = platform.split_once('-').unwrap();
    let format = if cfg!(windows) { "zip" } else { "tar.gz" };
    // The real files for other systems are not zip files, but the name decides.
    let resource =
        &here("/downloads/resources/21.0.13.1.2/amazon-corretto-21.0.13.1.2-windows-x64-jdk.zip");
    let index = json!({"al2": "in another format", os: {arch: {"jdk": {"8": "too", "21": {format: {
        "checksum_sha256": hex(&Sha256::digest(java())),
        "resource": resource,
    }}}}}});
    let at = "/corretto-downloads/latest_links/indexmap_with_checksum.json";
    jv.serve(at, serde_json::to_vec(&index).unwrap()).await;
    jv.serve(resource, java()).await;
    jv.ok(&["jdk", "install", "21.0.13", "--vendor", "corretto"]);
    assert_eq!(jv.installed(), ["corretto-21.0.13.1.2"]);
    let stderr = jv.fails(&["jre", "install", "21", "--vendor", "corretto"]);
    assert!(
        stderr.contains("jv jdk install \"21\" --vendor corretto"),
        "{stderr}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn never_installs_without_a_checksum_or_from_elsewhere() {
    let jv = Fixture::new().await;
    let base = "https://github.com/graalvm/graalvm-ce-builds/releases/download/jdk-21.0.2";
    let file = "graalvm-community-jdk-21.0.2_windows-x64_bin.zip";
    let other = "graalvm-community-jdk-25i6-25.0.5.1_windows-x64_bin.zip";
    let files = [
        (file, base, ""),
        (other, "https://evil.example.com", "sha256:00"),
    ];
    jv.foojay("graalvm_community", &files).await;
    let at = format!(
        "/graalvm/graalvm-ce-builds/releases/download/jdk-21.0.2/{}",
        here(file)
    );
    jv.serve(&at, java()).await;
    let stderr = jv.fails(&["jdk", "install", "21", "--vendor", "graalvm"]);
    assert!(stderr.contains("has no published checksum"), "{stderr}");
    let stderr = jv.fails(&["jdk", "install", "25", "--vendor", "graalvm"]);
    assert!(
        stderr.contains("is not where GraalVM JDK 25.0.5.1 is published"),
        "{stderr}"
    );
    assert_eq!(jv.installed(), [""; 0]);

    // The vendor may publish it next to the file.
    let _ = fs::remove_dir_all(jv.path("home/cache"));
    let hash = hex(&Sha256::digest(java()));
    jv.serve(&format!("{at}.sha256"), hash.into_bytes()).await;
    jv.ok(&["jdk", "install", "21", "--vendor", "graalvm"]);
    assert_eq!(jv.installed(), ["graalvm-21.0.2"]);
}
