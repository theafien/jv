use std::{
    fs, io,
    path::{Path, PathBuf},
};

use javenv_core::Tool;

use crate::{Environment, Error, disk::create_dir};

/// The `.jvenv` folder of a project: links to the chosen versions, and scripts
/// that activate them. Editors can point to it, because its paths never change.
pub struct Venv {
    root: PathBuf,
}

/// Also tells our folders from others. It keeps the folder out of Git without
/// changing the project's own file.
const MARKER: (&str, &str) = (".gitignore", "# Created by jv\n*\n");

const SCRIPTS: [(&str, &str); 4] = [
    ("activate", include_str!("activate/activate")),
    ("activate.ps1", include_str!("activate/activate.ps1")),
    ("activate.bat", include_str!("activate/activate.bat")),
    ("deactivate.bat", include_str!("activate/deactivate.bat")),
];

const LINKS: [&str; 4] = ["java", "maven", "gradle", "groovy"];

fn link_name(tool: Tool) -> &'static str {
    if tool.is_java() { "java" } else { tool.id() }
}

impl Venv {
    pub const NAME: &'static str = ".jvenv";

    /// The environment of the project in `dir`, which may not exist yet.
    pub fn new(dir: &Path) -> Self {
        Self {
            root: dir.join(Self::NAME),
        }
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    pub fn exists(&self) -> bool {
        fs::read_to_string(self.root.join(MARKER.0)).is_ok_and(|text| text == MARKER.1)
    }

    /// Creates the folder, or makes it match `environment`.
    pub fn update(&self, environment: &Environment) -> Result<(), Error> {
        if self.root.exists() && !self.exists() {
            let path = self.root.clone();
            return Err(Error::NotOurs { path });
        }
        let bin = self.root.join("bin");
        // Projects can come with this folder. Links in it would make us write to
        // wherever they lead.
        let scripts = SCRIPTS.iter().map(|(name, _)| bin.join(name));
        let written = [self.root.clone(), bin.clone(), self.root.join(MARKER.0)];
        for path in written.into_iter().chain(scripts) {
            if is_link(&path) {
                return Err(Error::Link { path });
            }
        }
        create_dir(&bin)?;
        write(&self.root.join(MARKER.0), MARKER.1)?;
        for (name, text) in SCRIPTS {
            // cmd does not reliably read scripts with Unix line breaks.
            if name.ends_with(".bat") {
                write(
                    &bin.join(name),
                    &text.replace("\r\n", "\n").replace('\n', "\r\n"),
                )?;
            } else {
                write(&bin.join(name), text)?;
            }
        }
        for name in LINKS {
            let link = self.root.join(name);
            let home = environment
                .homes()
                .iter()
                .find(|(t, _)| link_name(*t) == name);
            let home = home.map(|(_, home)| home.as_path());
            if home.is_some_and(|home| points_to(&link, home)) {
                continue;
            }
            remove_link(&link)?;
            if let Some(home) = home {
                create_link(home, &link).map_err(Error::io(&link))?;
            }
        }
        Ok(())
    }
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink())
}

/// Leaves files that are already right alone, as other processes may read them.
fn write(path: &Path, text: &str) -> Result<(), Error> {
    if fs::read_to_string(path).is_ok_and(|current| current == text) {
        return Ok(());
    }
    fs::write(path, text).map_err(Error::io(path))
}

fn points_to(link: &Path, target: &Path) -> bool {
    match (fs::canonicalize(link), fs::canonicalize(target)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Removes the link itself, never what it points to.
fn remove_link(link: &Path) -> Result<(), Error> {
    let result = match fs::symlink_metadata(link) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => Err(error),
        // Refuses folders with contents, if someone replaced the link by one.
        Ok(_) if cfg!(windows) => fs::remove_dir(link),
        Ok(metadata) if metadata.is_dir() => fs::remove_dir(link),
        Ok(_) => fs::remove_file(link),
    };
    result.map_err(Error::io(link))
}

/// Junctions, unlike symbolic links, need no special rights.
#[cfg(windows)]
fn create_link(target: &Path, link: &Path) -> io::Result<()> {
    junction::create(target, link)
}

#[cfg(unix)]
fn create_link(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(test)]
mod tests {
    use javenv_core::Vendor;

    use super::*;

    fn home(dir: &Path, name: &str) -> PathBuf {
        let home = dir.join(name);
        fs::create_dir_all(home.join("bin")).unwrap();
        fs::write(home.join("bin").join(name), name).unwrap();
        home
    }

    fn environment(homes: &[(Tool, &PathBuf)]) -> Environment {
        let mut environment = Environment::default();
        for (tool, home) in homes {
            environment.add(*tool, (*home).clone());
        }
        environment
    }

    #[test]
    fn links_follow_the_environment() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let [java, other, maven] = ["a", "b", "c"].map(|name| home(dir, name));
        let venv = Venv::new(dir);
        assert!(!venv.exists());
        let first = environment(&[(Tool::Jdk(Vendor::Temurin), &java), (Tool::Maven, &maven)]);
        venv.update(&first).unwrap();
        venv.update(&first).unwrap();
        assert!(venv.exists());
        assert!(venv.path().join("java/bin/a").is_file());
        assert!(venv.path().join("maven/bin/c").is_file());

        venv.update(&environment(&[(Tool::Jre(Vendor::Temurin), &other)]))
            .unwrap();
        assert!(venv.path().join("java/bin/b").is_file());
        assert!(!venv.path().join("maven").exists());
        // The installations themselves are never touched.
        assert!(java.join("bin/a").is_file() && maven.join("bin/c").is_file());

        // Also when the version was uninstalled and the link leads nowhere.
        fs::remove_dir_all(&other).unwrap();
        venv.update(&environment(&[(Tool::Jdk(Vendor::Temurin), &java)]))
            .unwrap();
        assert!(venv.path().join("java/bin/a").is_file());
    }

    #[test]
    fn refuses_folders_of_others() {
        let dir = tempfile::tempdir().unwrap();
        let venv = Venv::new(dir.path());
        fs::create_dir(venv.path()).unwrap();
        fs::write(venv.path().join("important"), "").unwrap();
        let result = venv.update(&Environment::default());
        assert!(matches!(result, Err(Error::NotOurs { .. })));
        assert_eq!(fs::read_dir(venv.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    fn link_file(target: &Path, link: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn link_file(target: &Path, link: &Path) -> io::Result<()> {
        std::os::windows::fs::symlink_file(target, link)
    }

    /// Projects can come with a `.jvenv` that has our marker, and with links in it.
    #[test]
    fn never_writes_through_links() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        for name in ["", "bin"] {
            let project = dir.path().join(format!("project-{name}"));
            let _ = fs::remove_dir_all(&outside);
            fs::create_dir_all(&outside).unwrap();
            fs::write(outside.join(MARKER.0), MARKER.1).unwrap();
            let venv = Venv::new(&project);
            if name.is_empty() {
                fs::create_dir_all(&project).unwrap();
                create_link(&outside, venv.path()).unwrap();
            } else {
                fs::create_dir_all(venv.path()).unwrap();
                fs::write(venv.path().join(MARKER.0), MARKER.1).unwrap();
                create_link(&outside, &venv.path().join(name)).unwrap();
            }
            assert!(venv.update(&Environment::default()).is_err(), "{name:?}");
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 1, "{name:?}");
        }
        for name in ["bin/activate", "bin/deactivate.bat", ".gitignore"] {
            let project = dir.path().join(name.replace('/', "-"));
            let venv = Venv::new(&project);
            venv.update(&Environment::default()).unwrap();
            let precious = dir.path().join("precious");
            let text = if name == MARKER.0 {
                MARKER.1
            } else {
                "precious"
            };
            fs::write(&precious, text).unwrap();
            fs::remove_file(venv.path().join(name)).unwrap();
            if link_file(&precious, &venv.path().join(name)).is_err() {
                // Windows may not allow this kind of link.
                continue;
            }
            assert!(venv.update(&Environment::default()).is_err(), "{name}");
            assert_eq!(fs::read_to_string(&precious).unwrap(), text, "{name}");
        }
    }

    #[test]
    fn keeps_a_folder_that_replaced_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let java = home(dir.path(), "a");
        let venv = Venv::new(dir.path());
        venv.update(&Environment::default()).unwrap();
        fs::create_dir(venv.path().join("java")).unwrap();
        fs::write(venv.path().join("java/important"), "").unwrap();
        assert!(
            venv.update(&environment(&[(Tool::Jdk(Vendor::Temurin), &java)]))
                .is_err()
        );
        assert!(venv.path().join("java/important").is_file());
    }
}
