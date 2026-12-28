//! Runs `jv` against a fake Adoptium server.

use std::{
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    process::Output,
};

use assert_cmd::Command;
use javenv_core::Platform;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path, path_regex, query_param},
};

struct Fixture {
    server: MockServer,
    home: TempDir,
}

/// How the fake server describes a release.
struct Build {
    version: &'static str,
    checksum: Option<&'static str>,
}

fn build(version: &'static str) -> Build {
    Build {
        version,
        checksum: None,
    }
}

impl Fixture {
    async fn new() -> Self {
        let fixture = Self {
            server: MockServer::start().await,
            home: tempfile::tempdir().unwrap(),
        };
        Mock::given(path("/info/available_releases"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"available_lts_releases":[17,21],"available_releases":[17,21,22],"tip_version":23}"#,
                "application/json",
            ))
            .mount(&fixture.server)
            .await;
        fixture
    }

    async fn publish(&self, tool: &str, major: u32, channel: &str, builds: &[Build]) {
        let archive = java_archive(tool);
        let actual = hex(&Sha256::digest(&archive));
        let name = if cfg!(windows) {
            "java.zip"
        } else {
            "java.tar.gz"
        };
        let releases: Vec<_> = builds
            .iter()
            .map(|build| {
                serde_json::json!({
                    "release_name": build.version,
                    "binaries": [{"package": {
                        "link": format!("{}/files/{}", self.server.uri(), build.version.replace('+', "_")),
                        "name": name,
                        "size": archive.len(),
                        "checksum": build.checksum.unwrap_or(&actual),
                    }}],
                })
            })
            .collect();
        Mock::given(path(format!("/assets/feature_releases/{major}/{channel}")))
            .and(query_param("image_type", tool))
            .respond_with(ResponseTemplate::new(200).set_body_json(releases))
            .mount(&self.server)
            .await;
    }

    async fn serve_files(&self, tool: &str) {
        Mock::given(method("GET"))
            .and(path_regex("^/files/"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(java_archive(tool)))
            .mount(&self.server)
            .await;
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_jv"));
        command
            .args(args)
            .env("JV_HOME", self.home.path())
            .env("JV_ADOPTIUM_URL", self.server.uri())
            .env("NO_PROXY", "127.0.0.1");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> (String, String) {
        let output = self.run(args);
        let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
        let (stdout, stderr) = (text(&output.stdout), text(&output.stderr));
        assert!(output.status.success(), "{args:?}\n{stdout}\n{stderr}");
        (stdout, stderr)
    }

    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    /// Names of the installed folders of `tool`.
    fn store(&self, tool: &str) -> Vec<String> {
        entries(&self.home.path().join("store").join(tool))
    }

    fn assert_no_leftovers(&self) {
        assert_eq!(entries(&self.home.path().join("tmp")), [""; 0]);
        assert_eq!(entries(&self.home.path().join("cache/downloads")), [""; 0]);
    }
}

fn entries(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// An archive in the format and layout used on this system.
fn java_archive(tool: &str) -> Vec<u8> {
    let bin = if cfg!(target_os = "macos") {
        "jdk-21/Contents/Home/bin"
    } else {
        "jdk-21/bin"
    };
    let programs: &[&str] = if tool == "jdk" {
        &["java", "javac"]
    } else {
        &["java"]
    };
    let names = programs
        .iter()
        .map(|program| format!("{bin}/{program}{}", std::env::consts::EXE_SUFFIX));
    if cfg!(windows) {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in names {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"program").unwrap();
        }
        writer.finish().unwrap().into_inner()
    } else {
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(gzip);
        for name in names {
            let mut header = tar::Header::new_gnu();
            header.set_size(7);
            header.set_mode(0o755);
            builder
                .append_data(&mut header, name, b"program".as_slice())
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }
}

fn folder(version: &str) -> String {
    format!("temurin-{version}-{}", Platform::current().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn installs_the_newest_match_and_uninstalls_it() {
    let jv = Fixture::new().await;
    let builds = [build("jdk-21.0.13+9"), build("jdk-21.0.13.1+2")];
    jv.publish("jdk", 21, "ga", &builds).await;
    jv.serve_files("jdk").await;

    let (_, stderr) = jv.ok(&["jdk", "install", "21"]);
    assert!(stderr.contains("Installed JDK 21.0.13.1+2 at "), "{stderr}");
    assert_eq!(jv.store("jdk"), [folder("21.0.13.1+2")]);
    jv.assert_no_leftovers();

    let (_, stderr) = jv.ok(&["jdk", "install", "21"]);
    assert!(stderr.contains("Already installed"), "{stderr}");

    let (stdout, _) = jv.ok(&["jdk", "list", "--installed", "--json"]);
    let rows: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(rows[0]["version"], "21.0.13.1+2");
    let java_home = PathBuf::from(rows[0]["path"].as_str().unwrap());
    assert!(java_home.join("bin").is_dir());

    // JDKs and JREs are separate.
    assert!(
        jv.fails(&["jre", "uninstall", "21"])
            .contains("no installed JRE")
    );
    jv.ok(&["jdk", "uninstall", "21"]);
    assert_eq!(jv.store("jdk"), [""; 0]);
    jv.assert_no_leftovers();
}

#[tokio::test(flavor = "multi_thread")]
async fn installs_the_newest_lts_by_default() {
    let jv = Fixture::new().await;
    jv.publish("jre", 21, "ga", &[build("jdk-21.0.13+9")]).await;
    jv.publish("jre", 22, "ga", &[build("jdk-22.0.2+9")]).await;
    jv.serve_files("jre").await;
    jv.ok(&["jre", "install"]);
    assert_eq!(jv.store("jre"), [folder("21.0.13+9")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_a_wrong_checksum() {
    let jv = Fixture::new().await;
    let bad = Build {
        version: "jdk-21.0.13+9",
        checksum: Some("00"),
    };
    jv.publish("jdk", 21, "ga", &[bad]).await;
    jv.serve_files("jdk").await;
    let stderr = jv.fails(&["jdk", "install", "21"]);
    assert!(
        stderr.contains("does not match its published checksum"),
        "{stderr}"
    );
    assert_eq!(jv.store("jdk"), [""; 0]);
    jv.assert_no_leftovers();
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_an_archive_without_the_compiler() {
    let jv = Fixture::new().await;
    // The checksum is right, but the file is a JRE published as a JDK.
    let checksum: &'static str = hex(&Sha256::digest(java_archive("jre"))).leak();
    let wrong = Build {
        version: "jdk-21.0.13+9",
        checksum: Some(checksum),
    };
    jv.publish("jdk", 21, "ga", &[wrong]).await;
    jv.serve_files("jre").await;
    let stderr = jv.fails(&["jdk", "install", "21"]);
    assert!(
        stderr.contains("does not contain a working JDK"),
        "{stderr}"
    );
    assert_eq!(jv.store("jdk"), [""; 0]);
    jv.assert_no_leftovers();
}

#[tokio::test(flavor = "multi_thread")]
async fn retries_after_server_errors() {
    let jv = Fixture::new().await;
    jv.publish("jdk", 21, "ga", &[build("jdk-21.0.13+9")]).await;
    Mock::given(path_regex("^/files/"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(2)
        .with_priority(1)
        .mount(&jv.server)
        .await;
    jv.serve_files("jdk").await;
    jv.ok(&["jdk", "install", "21"]);
    assert_eq!(jv.store("jdk").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_up_when_the_connection_keeps_dropping() {
    let jv = Fixture::new().await;
    // Promises 1000 bytes, sends 7 and hangs up, every time.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = std::io::Read::read(&mut stream, &mut [0; 1024]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\npartial");
        }
    });
    let release = serde_json::json!([{
        "release_name": "jdk-21.0.13+9",
        "binaries": [{"package": {
            "link": format!("http://{address}/java.zip"),
            "name": "java.zip", "size": 1000, "checksum": "00",
        }}],
    }]);
    Mock::given(path("/assets/feature_releases/21/ga"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release))
        .mount(&jv.server)
        .await;
    let stderr = jv.fails(&["jdk", "install", "21"]);
    assert!(stderr.contains("could not download"), "{stderr}");
    assert_eq!(jv.store("jdk"), [""; 0]);
    jv.assert_no_leftovers();
}

#[tokio::test(flavor = "multi_thread")]
async fn cleans_up_after_an_interrupted_install() {
    let jv = Fixture::new().await;
    jv.publish("jdk", 21, "ga", &[build("jdk-21.0.13+9")]).await;
    jv.serve_files("jdk").await;
    let key = format!("jdk-{}", folder("21.0.13+9"));
    let staging = jv.home.path().join("tmp").join(&key);
    let downloads = jv.home.path().join("cache/downloads");
    fs::create_dir_all(staging.join("bin")).unwrap();
    fs::write(staging.join("bin/stale"), "x").unwrap();
    fs::create_dir_all(&downloads).unwrap();
    fs::write(downloads.join(format!("{key}.part")), "half").unwrap();

    jv.ok(&["jdk", "install", "21"]);
    jv.assert_no_leftovers();
    let installed = jv.home.path().join("store/jdk").join(folder("21.0.13+9"));
    assert!(!installed.join("bin/stale").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_installs_at_once_do_not_conflict() {
    let jv = Fixture::new().await;
    jv.publish("jdk", 21, "ga", &[build("jdk-21.0.13+9")]).await;
    jv.serve_files("jdk").await;
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| jv.ok(&["jdk", "install", "21"]));
        }
    });
    assert_eq!(jv.store("jdk"), [folder("21.0.13+9")]);
    jv.assert_no_leftovers();
}

#[tokio::test(flavor = "multi_thread")]
async fn suggests_the_jdk_when_there_is_no_jre() {
    let jv = Fixture::new().await;
    jv.publish("jdk", 22, "ga", &[build("jdk-22.0.2+9")]).await;
    let stderr = jv.fails(&["jre", "install", "22"]);
    assert!(stderr.contains("jv jdk install \"22\""), "{stderr}");
    let stderr = jv.fails(&["jdk", "install", "99"]);
    assert!(stderr.contains("there is no JDK 99"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_with_filters() {
    let jv = Fixture::new().await;
    let builds = [
        build("jdk-21.0.13+9"),
        build("jdk-21.0.13.1+2"),
        build("jdk-21.0.2+13"),
    ];
    jv.publish("jdk", 21, "ga", &builds).await;
    jv.publish("jdk", 22, "ga", &[build("jdk-22.0.2+9")]).await;
    let nightly = "jdk23u-2026-10-12-08-52-beta";
    jv.publish(
        "jdk",
        23,
        "ea",
        &[build("jdk-23+5-ea-beta"), build(nightly)],
    )
    .await;
    jv.serve_files("jdk").await;
    jv.ok(&["jdk", "install", "21.0.2"]);

    let versions = |args: &[&str]| -> Vec<String> {
        let (stdout, _) = jv.ok(&[&["jdk", "list"], args].concat());
        let first = |line: &str| line.split_whitespace().next().unwrap().to_owned();
        stdout.lines().map(first).collect()
    };
    assert_eq!(versions(&[]), ["22.0.2+9", "21.0.13.1+2", "21.0.2+13"]);
    let all = ["22.0.2+9", "21.0.13.1+2", "21.0.13+9", "21.0.2+13"];
    assert_eq!(versions(&["--all"]), all);
    assert_eq!(versions(&["21"]), all[1..]);
    assert_eq!(versions(&["lts"]), all[1..]);
    assert_eq!(versions(&["--installed"]), ["21.0.2+13"]);
    assert_eq!(versions(&["--pre"])[0], "23+5-ea-beta");
    assert_eq!(versions(&["23", "--pre"]), ["23+5-ea-beta"]);
    assert_eq!(versions(&["23-ea"]), ["23+5-ea-beta"]);
    assert_eq!(versions(&["23"]), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_which_version_to_uninstall() {
    let jv = Fixture::new().await;
    let builds = [build("jdk-21.0.13+9"), build("jdk-21.0.13.1+2")];
    jv.publish("jdk", 21, "ga", &builds).await;
    jv.serve_files("jdk").await;
    jv.ok(&["jdk", "install", "21.0.13+9", "21.0.13.1+2"]);
    let stderr = jv.fails(&["jdk", "uninstall", "21"]);
    assert!(stderr.contains("21.0.13.1+2, 21.0.13+9"), "{stderr}");
    assert_eq!(jv.store("jdk").len(), 2);
    jv.ok(&["jdk", "uninstall", "21.0.13+9"]);
    assert_eq!(jv.store("jdk"), [folder("21.0.13.1+2")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn uses_old_metadata_when_offline() {
    let jv = Fixture::new().await;
    jv.publish("jdk", 21, "ga", &[build("jdk-21.0.13+9")]).await;
    jv.ok(&["jdk", "list", "21"]);
    let metadata = jv.home.path().join("cache/metadata");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 60 * 60);
    for name in entries(&metadata) {
        let file = fs::File::options().write(true).open(metadata.join(name));
        file.unwrap().set_modified(old).unwrap();
    }
    jv.server.reset().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&jv.server)
        .await;
    let (stdout, stderr) = jv.ok(&["jdk", "list", "21"]);
    assert!(stdout.starts_with("21.0.13+9"), "{stdout}");
    assert!(stderr.contains("from 2 hours ago"), "{stderr}");

    jv.ok(&["cache", "clean"]);
    assert!(
        jv.fails(&["jdk", "list", "21"])
            .contains("could not download")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn prune_keeps_metadata_and_installations() {
    let jv = Fixture::new().await;
    jv.publish("jdk", 21, "ga", &[build("jdk-21.0.13+9")]).await;
    jv.serve_files("jdk").await;
    jv.ok(&["jdk", "install", "21"]);
    fs::write(jv.home.path().join("cache/downloads/old.part"), "half").unwrap();
    jv.ok(&["cache", "prune"]);
    jv.assert_no_leftovers();
    assert!(!entries(&jv.home.path().join("cache/metadata")).is_empty());
    jv.ok(&["cache", "clean"]);
    assert_eq!(entries(&jv.home.path().join("cache/metadata")), [""; 0]);
    assert_eq!(jv.store("jdk").len(), 1);

    let (stdout, _) = jv.ok(&["cache", "dir"]);
    assert_eq!(PathBuf::from(stdout.trim()), jv.home.path().join("cache"));
}

/// A running program must not lose half of its files.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn does_not_partially_remove_a_version_in_use() {
    let jv = Fixture::new().await;
    jv.publish("jdk", 21, "ga", &[build("jdk-21.0.13+9")]).await;
    jv.serve_files("jdk").await;
    jv.ok(&["jdk", "install", "21"]);
    let bin = jv
        .home
        .path()
        .join("store/jdk")
        .join(folder("21.0.13+9"))
        .join("bin");
    let open = fs::File::open(bin.join("java.exe")).unwrap();
    let stderr = jv.fails(&["jdk", "uninstall", "21"]);
    assert!(stderr.contains("may still be using it"), "{stderr}");
    assert_eq!(entries(&bin), ["java.exe", "javac.exe"]);
    drop(open);
    jv.ok(&["jdk", "uninstall", "21"]);
}
