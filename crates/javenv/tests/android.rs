//! Runs `jv android` against a fake package server.

use std::{
    fs,
    io::{Cursor, Write},
    path::PathBuf,
};

use assert_cmd::Command;
use sha1::{Digest, Sha1};
use tempfile::TempDir;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

const LICENSE: &str = "Terms\n    of use.";

struct Fixture {
    server: MockServer,
    home: TempDir,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn archive(revision: &str) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in [
        (
            "any-name/source.properties",
            format!("Pkg.Desc=Test\nPkg.Revision={revision}\n"),
        ),
        (&format!("any-name/only-in-{revision}"), String::new()),
    ] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

impl Fixture {
    async fn new(packages: &[(&str, &str)]) -> Self {
        let fixture = Self {
            server: MockServer::start().await,
            home: tempfile::tempdir().unwrap(),
        };
        fixture.publish(packages, None).await;
        fixture
    }

    async fn publish(&self, packages: &[(&str, &str)], checksum: Option<&str>) {
        self.server.reset().await;
        let _ = fs::remove_dir_all(self.home.path().join("cache"));
        let mut xml = format!("<r><license id=\"test-license\">{LICENSE}</license>");
        for (id, revision) in packages {
            let archive = archive(revision);
            let actual = hex(&Sha1::digest(&archive));
            let file = format!("{}-{revision}.zip", id.replace(';', "-"));
            let mut numbers = revision.split('.');
            let mut tag = |name| {
                let number = numbers.next();
                number.map_or(String::new(), |n| format!("<{name}>{n}</{name}>"))
            };
            let revision = [tag("major"), tag("minor"), tag("micro")].concat();
            xml += &format!(
                "<remotePackage path=\"{id}\"><revision>{revision}</revision>\
                 <uses-license ref=\"test-license\"/><channelRef ref=\"channel-0\"/>\
                 <archives><archive><complete><size>{}</size>\
                 <checksum type=\"sha1\">{}</checksum><url>{file}</url>\
                 </complete></archive></archives></remotePackage>",
                archive.len(),
                checksum.unwrap_or(&actual),
            );
            Mock::given(path(format!("/{file}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(archive))
                .mount(&self.server)
                .await;
        }
        xml += "</r>";
        Mock::given(path("/repository2-3.xml"))
            .respond_with(ResponseTemplate::new(200).set_body_string(xml))
            .mount(&self.server)
            .await;
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_jv"))
            .arg("android")
            .args(args)
            .env("JV_HOME", self.home.path())
            .env("JV_ANDROID_URL", self.server.uri())
            .env("NO_PROXY", "127.0.0.1")
            .output()
            .unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        (
            output.status.success(),
            text(output.stdout),
            text(output.stderr),
        )
    }

    fn ok(&self, args: &[&str]) -> (String, String) {
        let (success, stdout, stderr) = self.run(args);
        assert!(success, "{args:?}\n{stdout}\n{stderr}");
        (stdout, stderr)
    }

    fn fails(&self, args: &[&str]) -> String {
        let (success, stdout, stderr) = self.run(args);
        assert!(!success, "{args:?}\n{stdout}");
        stderr
    }

    fn sdk(&self) -> PathBuf {
        self.home.path().join("store/android-sdk")
    }

    async fn downloads(&self) -> usize {
        let requests = self.server.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|r| r.url.path().ends_with(".zip"))
            .count()
    }
}

const PACKAGES: [(&str, &str); 5] = [
    ("platforms;android-36", "2"),
    ("build-tools;36.0.0", "36.0.0"),
    ("platform-tools", "36.0.2"),
    ("cmdline-tools;latest", "24.0"),
    ("ndk;28.2.13676358", "28.2.13676358"),
];

#[tokio::test(flavor = "multi_thread")]
async fn installs_nothing_until_the_license_is_accepted() {
    let jv = Fixture::new(&PACKAGES).await;
    let stderr = jv.fails(&["install", "36"]);
    assert!(
        stderr.contains("require accepting the license `test-license`"),
        "{stderr}"
    );
    assert!(!jv.sdk().exists());
    assert_eq!(jv.downloads().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn installs_what_an_api_level_needs() {
    let jv = Fixture::new(&PACKAGES).await;
    jv.ok(&["install", "36", "--accept-licenses"]);
    for folder in [
        "platforms/android-36",
        "build-tools/36.0.0",
        "platform-tools",
        "cmdline-tools/latest",
    ] {
        assert!(
            jv.sdk().join(folder).join("source.properties").is_file(),
            "{folder}"
        );
    }
    assert!(!jv.sdk().join("ndk").exists());
    let accepted = fs::read_to_string(jv.sdk().join("licenses/test-license")).unwrap();
    assert_eq!(accepted.trim(), hex(&Sha1::digest("Terms of use.")));

    // The license is remembered, and nothing is downloaded twice.
    let (_, stderr) = jv.ok(&["install", "36"]);
    assert_eq!(stderr.matches("Already installed").count(), 4, "{stderr}");
    assert_eq!(jv.downloads().await, 4);
    jv.ok(&["install", "ndk;28.2.13676358"]);
    assert!(jv.sdk().join("ndk/28.2.13676358").is_dir());
}

#[tokio::test(flavor = "multi_thread")]
async fn updates_replace_the_old_revision() {
    let jv = Fixture::new(&[("platform-tools", "36.0.2")]).await;
    jv.ok(&["install", "platform-tools", "--accept-licenses"]);
    jv.publish(&[("platform-tools", "36.0.10")], None).await;
    let (stdout, _) = jv.ok(&["list"]);
    assert!(
        stdout.contains("installed 36.0.2 (update available)"),
        "{stdout}"
    );
    jv.ok(&["install", "platform-tools"]);
    let folder = jv.sdk().join("platform-tools");
    assert!(folder.join("only-in-36.0.10").exists());
    assert!(!folder.join("only-in-36.0.2").exists());
    // An older index never downgrades.
    jv.publish(&[("platform-tools", "36.0.2")], None).await;
    jv.ok(&["install", "platform-tools"]);
    assert!(folder.join("only-in-36.0.10").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_checksum_keeps_the_installed_revision() {
    let jv = Fixture::new(&[("platform-tools", "36.0.2")]).await;
    jv.ok(&["install", "platform-tools", "--accept-licenses"]);
    jv.publish(&[("platform-tools", "37.0.0")], Some("00"))
        .await;
    let stderr = jv.fails(&["install", "platform-tools"]);
    assert!(
        stderr.contains("does not match its published checksum"),
        "{stderr}"
    );
    assert!(jv.sdk().join("platform-tools/only-in-36.0.2").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_and_uninstalls() {
    let jv = Fixture::new(&PACKAGES).await;
    jv.ok(&[
        "install",
        "platform-tools",
        "ndk;28.2.13676358",
        "--accept-licenses",
    ]);
    let (stdout, _) = jv.ok(&["list", "--installed", "--json"]);
    let rows: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let ids: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["package"])
        .collect();
    assert_eq!(ids, ["ndk;28.2.13676358", "platform-tools"]);
    let (stdout, _) = jv.ok(&["list", "platforms"]);
    assert!(stdout.starts_with("platforms;android-36 "), "{stdout}");
    assert_eq!(stdout.lines().count(), 1);

    let stderr = jv.fails(&["uninstall", "platform-tools", "typo"]);
    assert!(stderr.contains("`typo` is not installed"), "{stderr}");
    assert!(jv.sdk().join("platform-tools").exists());
    jv.ok(&["uninstall", "platform-tools", "ndk;28.2.13676358"]);
    assert_eq!(jv.ok(&["list", "--installed"]).0, "");

    let (stdout, _) = jv.ok(&["dir"]);
    assert_eq!(PathBuf::from(stdout.trim()), jv.sdk());
}

#[tokio::test(flavor = "multi_thread")]
async fn explains_unknown_names() {
    let jv = Fixture::new(&PACKAGES).await;
    assert!(
        jv.fails(&["install", "99"])
            .contains("no Android API level 99")
    );
    assert!(jv.fails(&["install", "nope"]).contains("no package `nope`"));
}

#[tokio::test(flavor = "multi_thread")]
async fn names_of_licenses_cannot_lead_outside() {
    let jv = Fixture::new(&[]).await;
    let zip = archive("36.0.2");
    let hash = hex(&Sha1::digest(&zip));
    let precious = jv.home.path().join("precious");
    fs::write(&precious, "precious").unwrap();
    // From store/android-sdk/licenses to the folder of the test.
    for id in ["../../../precious", "..\\..\\..\\precious"] {
        jv.server.reset().await;
        let _ = fs::remove_dir_all(jv.home.path().join("cache"));
        let xml = format!(
            "<r><license id=\"{id}\">x</license><remotePackage path=\"platform-tools\">\
             <revision><major>36</major></revision><uses-license ref=\"{id}\"/>\
             <channelRef ref=\"channel-0\"/><archives><archive><complete><size>1</size>\
             <checksum type=\"sha1\">{hash}</checksum><url>a.zip</url></complete></archive>\
             </archives></remotePackage></r>"
        );
        for (at, body) in [
            ("/repository2-3.xml", xml.into_bytes()),
            ("/a.zip", zip.clone()),
        ] {
            Mock::given(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
                .mount(&jv.server)
                .await;
        }
        jv.fails(&["install", "platform-tools", "--accept-licenses"]);
        assert_eq!(fs::read_to_string(&precious).unwrap(), "precious", "{id}");
    }
}
