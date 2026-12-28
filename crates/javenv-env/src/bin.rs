use std::{
    env::consts::EXE_SUFFIX,
    fs, io,
    path::{Path, PathBuf},
};

use crate::{
    Error, Home,
    disk::{create_dir, remove_dir, rename},
    is_same,
};

/// The folder with `jv` itself, if it was installed there, and with its shims:
/// more names for `jv`, such as `java`, that run the program of that name with
/// the versions of the current folder.
pub struct Bin {
    home: Home,
}

/// The programs that get a shim.
const PROGRAMS: [&str; 22] = [
    "java",
    "javac",
    "javadoc",
    "javap",
    "jar",
    "jarsigner",
    "jcmd",
    "jdeps",
    "jfr",
    "jlink",
    "jmap",
    "jpackage",
    "jps",
    "jshell",
    "jstack",
    "keytool",
    "mvn",
    "mvnDebug",
    "gradle",
    "groovy",
    "groovyc",
    "groovysh",
];

impl Bin {
    pub fn new(home: Home) -> Self {
        Self { home }
    }

    pub fn path(&self) -> PathBuf {
        self.home.bin()
    }

    /// The program that `name`, from the first argument of a process, stands for.
    pub fn shim(name: &Path) -> Option<&'static str> {
        let name = name.file_name()?.to_str()?;
        let name = match name.len().checked_sub(4) {
            Some(end) if cfg!(windows) && name.is_char_boundary(end) => {
                let (stem, extension) = name.split_at(end);
                if extension.eq_ignore_ascii_case(".exe") {
                    stem
                } else {
                    name
                }
            }
            _ => name,
        };
        PROGRAMS.into_iter().find(|program| {
            if cfg!(windows) {
                program.eq_ignore_ascii_case(name)
            } else {
                *program == name
            }
        })
    }

    fn file(&self, program: &str) -> PathBuf {
        self.path().join(format!("{program}{EXE_SUFFIX}"))
    }

    /// Whether `jv` itself is in this folder.
    pub fn is_installed(&self) -> bool {
        self.file("jv").is_file()
    }

    pub fn has_shims(&self) -> bool {
        self.file(PROGRAMS[0]).is_file()
    }

    /// Whether the shims are the same program as `executable`.
    pub fn is_current(&self, executable: &Path) -> bool {
        let shim = self.file(PROGRAMS[0]);
        is_same(&shim, executable)
            || match (fs::read(shim), fs::read(executable)) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            }
    }

    /// Copies `executable` here as `jv`.
    pub fn install(&self, executable: &Path) -> Result<PathBuf, Error> {
        let dest = self.file("jv");
        if is_same(&dest, executable) {
            return Ok(dest);
        }
        let new = self.home.temporary().join(format!("jv-new{EXE_SUFFIX}"));
        create_dir(&self.home.temporary())?;
        create_dir(&self.path())?;
        // Also copies the permission to run it.
        fs::copy(executable, &new).map_err(Error::io(&new))?;
        self.set_aside(&dest)?;
        rename(&new, &dest).map_err(Error::io(&dest))?;
        if self.has_shims() {
            self.enable_shims(&dest)?;
        }
        Ok(dest)
    }

    /// Creates the shims, or replaces those of another version.
    pub fn enable_shims(&self, executable: &Path) -> Result<(), Error> {
        create_dir(&self.path())?;
        for program in PROGRAMS {
            let shim = self.file(program);
            self.set_aside(&shim)?;
            link(executable, &shim).map_err(Error::io(&shim))?;
        }
        Ok(())
    }

    pub fn disable_shims(&self) -> Result<(), Error> {
        for program in PROGRAMS {
            self.set_aside(&self.file(program))?;
        }
        Ok(())
    }

    /// Removes a file. Windows does not delete programs that are running, but it
    /// does move them, so those wait in the temporary folder.
    fn set_aside(&self, file: &Path) -> Result<(), Error> {
        match fs::remove_file(file) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) if !cfg!(windows) => return Err(Error::io(file)(error)),
            Err(_) => {}
        }
        let trash = self.home.temporary().join("old-programs");
        // Those that ended in the meantime can go now.
        let _ = remove_dir(&trash);
        create_dir(&trash)?;
        let free = (0..)
            .map(|n| trash.join(n.to_string()))
            .find(|path| !path.exists())
            .unwrap_or_else(|| trash.join("0"));
        rename(file, &free).map_err(Error::in_use(file))
    }
}

/// A second name takes no space, but needs the same volume.
#[cfg(windows)]
fn link(executable: &Path, shim: &Path) -> io::Result<()> {
    fs::hard_link(executable, shim).or_else(|_| fs::copy(executable, shim).map(drop))
}

#[cfg(unix)]
fn link(executable: &Path, shim: &Path) -> io::Result<()> {
    // Relative if possible, so that the folder can be moved.
    let target = match (executable.parent(), shim.parent()) {
        (Some(a), Some(b)) if is_same(a, b) => Path::new(executable.file_name().unwrap()),
        _ => executable,
    };
    std::os::unix::fs::symlink(target, shim)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_shims_by_name() {
        assert_eq!(Bin::shim(Path::new("java")), Some("java"));
        assert_eq!(Bin::shim(Path::new("/x/bin/mvn")), Some("mvn"));
        for name in ["jv", "java2", "", "x/jv", "javaé"] {
            assert_eq!(Bin::shim(Path::new(name)), None, "{name}");
        }
        let on_windows = |name: &str, program| {
            let found = Bin::shim(Path::new(name));
            assert_eq!(found, cfg!(windows).then_some(program), "{name}");
        };
        on_windows("java.exe", "java");
        on_windows("JAVA.EXE", "java");
        on_windows("mvndebug.exe", "mvnDebug");
    }

    #[test]
    fn creates_replaces_and_removes_shims() {
        let dir = tempfile::tempdir().unwrap();
        let bin = Bin::new(Home::new(dir.path().join("home")));
        let [first, second] = ["first", "second"].map(|name| {
            let path = dir.path().join(name);
            fs::write(&path, name).unwrap();
            path
        });
        let installed = bin.install(&first).unwrap();
        assert!(bin.is_installed() && !bin.has_shims());
        bin.enable_shims(&installed).unwrap();
        assert!(bin.has_shims() && bin.is_current(&first) && !bin.is_current(&second));

        // Updating also updates the shims.
        bin.install(&second).unwrap();
        assert!(bin.is_current(&second));
        assert_eq!(fs::read(bin.file("mvn")).unwrap(), b"second");

        bin.disable_shims().unwrap();
        assert!(bin.is_installed() && !bin.has_shims());
        assert_eq!(fs::read_dir(bin.path()).unwrap().count(), 1);
    }
}
