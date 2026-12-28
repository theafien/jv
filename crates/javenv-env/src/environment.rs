use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
};

use javenv_core::Tool;

/// The installations that a program can use.
#[derive(Debug, Default)]
pub struct Environment {
    /// In the order in which programs are looked for.
    homes: Vec<(Tool, PathBuf)>,
}

/// The variable that tells programs where a tool is.
pub(crate) fn variable(tool: Tool) -> &'static str {
    match tool {
        Tool::Jdk(_) | Tool::Jre(_) => "JAVA_HOME",
        Tool::Maven => "MAVEN_HOME",
        Tool::Gradle => "GRADLE_HOME",
        Tool::Groovy => "GROOVY_HOME",
    }
}

impl Environment {
    pub fn add(&mut self, tool: Tool, home: PathBuf) {
        self.homes.push((tool, home));
    }

    pub fn homes(&self) -> &[(Tool, PathBuf)] {
        &self.homes
    }

    fn folders(&self) -> impl Iterator<Item = PathBuf> {
        self.homes.iter().map(|(_, home)| home.join("bin"))
    }

    /// Finds a program of these installations, without looking elsewhere.
    pub fn find_own(&self, program: &str) -> Option<PathBuf> {
        self.folders()
            .find_map(|dir| executable(&dir.join(program)))
    }

    /// Finds a program like a shell with this environment would, except in `skip`:
    /// programs of `jv` that would only lead back here.
    pub fn find(&self, program: &OsStr, skip: &Path) -> Option<PathBuf> {
        let path = Path::new(program);
        if path.components().count() > 1 {
            return executable(&std::path::absolute(path).ok()?);
        }
        self.folders()
            .find_map(|dir| executable(&dir.join(program)))
            .or_else(|| find_program(program, skip))
    }

    /// A command that runs `program` in this environment. Only the new process
    /// is affected.
    pub fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        if self.homes.is_empty() {
            return command;
        }
        let inherited = env::var_os("PATH").unwrap_or_default();
        let folders = self.folders().chain(env::split_paths(&inherited));
        // Fails only if a folder has the separator in its name, and then the
        // inherited value is better than nothing.
        let path: OsString = env::join_paths(folders).unwrap_or(inherited);
        command.env("PATH", path);
        // The scripts of these tools would prefer them to our choice.
        command.env_remove("JAVACMD").env_remove("M2_HOME");
        for (tool, home) in &self.homes {
            command.env(variable(*tool), home);
        }
        command
    }
}

/// Finds a program in `PATH`, except in the folder `skip`.
pub fn find_program(program: impl AsRef<Path>, skip: &Path) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .filter(|dir| !is_same(dir, skip))
        .find_map(|dir| executable(&dir.join(program.as_ref())))
}

/// Whether two paths lead to the same place.
pub fn is_same(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// `path` if it can be run, after adding an extension on Windows.
#[cfg(windows)]
fn executable(path: &Path) -> Option<PathBuf> {
    const EXTENSIONS: [&str; 4] = ["exe", "cmd", "bat", "com"];
    let has_extension = path.extension().is_some_and(|given| {
        let known = |known: &&str| given.eq_ignore_ascii_case(known);
        EXTENSIONS.iter().any(known)
    });
    if has_extension && path.is_file() {
        return Some(path.to_owned());
    }
    // `mvn` is there too, but it is a script for other systems.
    EXTENSIONS.iter().find_map(|extension| {
        let mut name = path.as_os_str().to_owned();
        name.push(".");
        name.push(extension);
        Some(PathBuf::from(name)).filter(|path| path.is_file())
    })
}

#[cfg(not(windows))]
fn executable(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = path.metadata().ok()?;
    let runs = metadata.is_file() && metadata.permissions().mode() & 0o111 != 0;
    runs.then(|| path.to_owned())
}
