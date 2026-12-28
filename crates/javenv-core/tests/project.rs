use std::fs;

use javenv_core::{
    Compatibility, Origin, Overrides, Project, Tool, ToolVersion, Vendor, java_support,
};
use tempfile::TempDir;

struct Folder(TempDir);

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = Self(tempfile::tempdir().unwrap());
        for (name, text) in files {
            let path = folder.0.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        folder
    }

    fn load_with(
        &self,
        overrides: Overrides,
        variables: &[(&str, &str)],
    ) -> Result<Project, String> {
        let dir = self.0.path().join("a/b");
        fs::create_dir_all(&dir).unwrap();
        let variable = |name: &str| {
            let found = variables.iter().find(|(key, _)| *key == name);
            found.map(|(_, value)| (*value).to_owned())
        };
        Project::load(&dir, overrides, variable, &self.0.path().join("user.toml"))
            .map_err(|error| error.to_string())
    }

    fn load(&self) -> Project {
        self.load_with(Overrides::default(), &[]).unwrap()
    }
}

fn java(project: &Project) -> (String, Origin) {
    let choice = project.java.as_ref().unwrap();
    (choice.req.to_string(), choice.origin.clone())
}

fn tool(project: &Project, tool: Tool) -> Option<String> {
    project.tool(tool).map(|choice| choice.req.to_string())
}

const GRADLE_WRAPPER: (&str, &str) = (
    "gradle/wrapper/gradle-wrapper.properties",
    "distributionBase=GRADLE_USER_HOME\n\
     distributionUrl=https\\://services.gradle.org/distributions/gradle-8.5-all.zip\n",
);
const MAVEN_WRAPPER: (&str, &str) = (
    ".mvn/wrapper/maven-wrapper.properties",
    "distributionUrl=https://repo.maven.apache.org/maven2/org/apache/maven/apache-maven/3.9.6/apache-maven-3.9.6-bin.zip",
);

#[test]
fn follows_the_order_of_precedence() {
    let mut files = vec![
        ("jv.toml", "[java]\nversion = '21'"),
        (".java-version", "17\n"),
        ("user.toml", "[java]\nversion = '11'"),
    ];
    let everything = Folder::new(&files);
    let overrides = Overrides {
        java: Some("25".parse().unwrap()),
        ..Overrides::default()
    };
    let project = everything
        .load_with(overrides, &[("JV_JAVA", "22")])
        .unwrap();
    assert_eq!(java(&project), ("25".into(), Origin::CommandLine));
    let project = everything.load_with(Overrides::default(), &[("JV_JAVA", "22")]);
    let expected = ("22".into(), Origin::Variable("JV_JAVA"));
    assert_eq!(java(&project.unwrap()), expected);

    while !files.is_empty() {
        let folder = Folder::new(&files);
        let path = folder.0.path().join(files[0].0);
        assert_eq!(java(&folder.load()).1, Origin::File(path));
        files.remove(0);
    }
    assert!(Folder::new(&[]).load().java.is_none());
}

#[test]
fn the_closest_project_wins() {
    let folder = Folder::new(&[
        ("jv.toml", "[java]\nversion = '21'"),
        ("a/jv.toml", "[java]\nversion = '17'\nkind = 'jre'"),
    ]);
    let project = folder.load();
    assert_eq!(java(&project).0, "17");
    assert_eq!(project.java_kind, Tool::Jre(Vendor::Temurin));
    assert_eq!(project.root.as_deref(), Some(&*folder.0.path().join("a")));
}

#[test]
fn reads_wrappers_as_exact_versions() {
    let project = Folder::new(&[GRADLE_WRAPPER, MAVEN_WRAPPER]).load();
    assert_eq!(tool(&project, Tool::Maven).unwrap(), "3.9.6");
    assert_eq!(tool(&project, Tool::Gradle).unwrap(), "8.5");
    let gradle = &project.tool(Tool::Gradle).unwrap().req;
    assert!(gradle.matches(&"8.5".parse().unwrap(), &[]));
    assert!(!gradle.matches(&"8.5.1".parse().unwrap(), &[]));
    assert!(project.warnings.is_empty());
}

#[test]
fn warns_when_the_wrapper_disagrees() {
    let load = |version: &str| {
        let toml = format!("[tools]\ngradle = '{version}'");
        Folder::new(&[GRADLE_WRAPPER, ("jv.toml", &toml)]).load()
    };
    assert!(load("8").warnings.is_empty());
    let project = load("9");
    assert_eq!(tool(&project, Tool::Gradle).unwrap(), "9");
    assert!(
        project.warnings[0].contains("wrapper uses 8.5"),
        "{:?}",
        project.warnings
    );
}

#[test]
fn reads_files_of_other_version_managers() {
    for (text, expected) in [
        ("21", "21"),
        ("# comment\n\n21.0.2\n", "21.0.2"),
        ("temurin64-17.0.9", "17.0.9"),
        ("1.8", "8"),
    ] {
        let project = Folder::new(&[(".java-version", text)]).load();
        assert_eq!(java(&project).0, expected, "{text}");
    }
    let sdkman =
        "# Enable auto-env\njava=21.0.2-sapmchn\nmaven=3.9.6 # yes\ngradle=8.5\nkotlin=2.0";
    let project = Folder::new(&[(".sdkmanrc", sdkman)]).load();
    assert_eq!(java(&project).0, "21.0.2");
    assert_eq!(tool(&project, Tool::Maven).unwrap(), "3.9.6");
    assert_eq!(tool(&project, Tool::Gradle).unwrap(), "8.5");
    assert!(project.warnings[0].contains("`sapmchn`"));
}

#[test]
fn explains_mistakes_in_the_file() {
    for (text, expected) in [
        ("[java]\nversion = 21", "expected a string"),
        ("[java]\nversion = 'x'", "invalid Java version"),
        ("[java]\nversoin = '21'", "unknown field"),
        ("[java]\nkind = 'sdk'", "expected \"jdk\" or \"jre\""),
        ("[java]\nvendor = 'oracle'", "expected temurin, zulu"),
        ("[tools]\nmaven = 'lts'", "only available for Java"),
        ("[java", "jv.toml is not valid"),
    ] {
        let folder = Folder::new(&[("jv.toml", text)]);
        let error = folder.load_with(Overrides::default(), &[]).unwrap_err();
        assert!(error.contains(expected), "{text}\n{error}");
        assert!(error.contains("jv.toml"), "{error}");
    }
}

#[test]
fn reads_the_runtime_of_each_tool() {
    let project = Folder::new(&[(
        "jv.toml",
        "[java]\nversion = '8'\n[tools]\ngradle = '9'\n[tools.runtime]\ngradle = '21'",
    )])
    .load();
    assert_eq!(project.runtime(Tool::Gradle).unwrap().to_string(), "21");
    assert!(project.runtime(Tool::Maven).is_none());
}

#[test]
fn knows_which_java_runs_each_tool() {
    use Compatibility::{Supported, Unknown, Unsupported};
    for (tool, version, java, expected) in [
        (Tool::Gradle, "9.9.4", 8, Unsupported),
        (Tool::Gradle, "9.9.4", 17, Supported),
        (Tool::Gradle, "9.9.4", 27, Supported),
        (Tool::Gradle, "9.9.4", 28, Unknown),
        (Tool::Gradle, "8.14.9", 8, Supported),
        (Tool::Gradle, "8.14.9", 25, Unsupported),
        (Tool::Gradle, "8.5", 21, Supported),
        (Tool::Gradle, "8.4", 21, Unsupported),
        (Tool::Gradle, "7.0", 16, Supported),
        (Tool::Gradle, "7.6.6", 19, Supported),
        (Tool::Maven, "3.10.3", 8, Supported),
        (Tool::Maven, "4.0.0-alpha-12", 8, Supported),
        (Tool::Maven, "4.0.0-rc-7", 11, Unsupported),
        (Tool::Maven, "4.0.0", 17, Supported),
        (Tool::Groovy, "4.0.34", 8, Supported),
        (Tool::Groovy, "5.1.5", 8, Unsupported),
        (Tool::Groovy, "6.0.2", 11, Unsupported),
        (Tool::Groovy, "6.0.2", 30, Supported),
    ] {
        let parsed: ToolVersion = version.parse().unwrap();
        assert_eq!(
            java_support(tool, &parsed, java),
            expected,
            "{tool} {version} on {java}"
        );
    }
}

#[test]
fn takes_the_vendor_from_where_the_version_is() {
    let vendor = |files: &[(&str, &str)]| Folder::new(files).load().java_kind.vendor().unwrap();
    let zulu = ("jv.toml", "[java]\nversion = '21'\nvendor = 'zulu'");
    assert_eq!(vendor(&[zulu]), Vendor::Zulu);
    assert_eq!(
        vendor(&[zulu, (".sdkmanrc", "java=21.0.2-amzn")]),
        Vendor::Zulu
    );
    for (suffix, expected) in [
        ("tem", Vendor::Temurin),
        ("zulu", Vendor::Zulu),
        ("amzn", Vendor::Corretto),
        ("librca", Vendor::Liberica),
        ("graalce", Vendor::GraalVm),
    ] {
        let text = format!("java=21.0.2-{suffix}");
        let user = ("user.toml", "[java]\nvendor = 'liberica'");
        assert_eq!(vendor(&[(".sdkmanrc", &text), user]), expected);
    }
    assert_eq!(
        vendor(&[(".java-version", "corretto64-17.0.9")]),
        Vendor::Corretto
    );
    let user = ("user.toml", "[java]\nvendor = 'corretto'");
    assert_eq!(vendor(&[(".java-version", "17"), user]), Vendor::Corretto);
    assert_eq!(vendor(&[]), Vendor::Temurin);
}
