//! Commands about `jv` itself and the machine it runs on.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use javenv_core::{Lock, Platform, Tool, ToolVersion};
use javenv_env::{Bin, UserPath, find_program, is_same};
use javenv_fetch::jv;

use crate::{
    Session,
    project::{self, VersionOptions},
};

#[derive(Subcommand)]
pub enum ShimsCommand {
    /// Make java, mvn, gradle and others follow the folder you are in
    Enable,
    /// Undo that
    Disable,
}

#[derive(Subcommand)]
pub enum SelfCommand {
    /// Copy this program to the folder of jv and add that to PATH
    Install,
    /// Replace this program with the newest release
    Update,
}

fn current_exe() -> Result<PathBuf> {
    let path = env::current_exe().context("could not find this program")?;
    Ok(fs::canonicalize(&path).unwrap_or(path))
}

pub fn shims(session: &Session, command: &ShimsCommand) -> Result<()> {
    let bin = Bin::new(session.home.clone());
    let dir = bin.path();
    match command {
        ShimsCommand::Enable => {
            // Prefer the program next to the shims, which is the one that updates.
            let installed = dir.join(format!("jv{}", env::consts::EXE_SUFFIX));
            let program = if bin.is_installed() {
                installed
            } else {
                current_exe()?
            };
            bin.enable_shims(&program)?;
            session
                .ui
                .status(&format!("Created shims in {}", dir.display()));
            add_to_path(session, &dir)?;
            if let Some(other) = winner(&dir, "java") {
                session.ui.warn(&format!(
                    "{} still comes first in PATH; see `jv doctor`",
                    other.display()
                ));
            }
        }
        ShimsCommand::Disable => {
            bin.disable_shims()?;
            if !bin.is_installed() {
                UserPath::new(&session.home).remove(&dir)?;
            }
            session
                .ui
                .status(&format!("Removed the shims from {}", dir.display()));
        }
    }
    Ok(())
}

fn add_to_path(session: &Session, dir: &Path) -> Result<()> {
    if is_in_path(dir) {
        return Ok(());
    }
    if UserPath::new(&session.home).add(dir)? {
        session
            .ui
            .status("Added it to your PATH; open a new terminal to use it");
    } else {
        session.ui.status(&format!(
            "Add this line to the file of your shell, such as ~/.bashrc or ~/.zshrc:\n\n  \
             export PATH=\"{}:$PATH\"\n",
            dir.display()
        ));
    }
    Ok(())
}

fn is_in_path(dir: &Path) -> bool {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path).any(|entry| is_same(&entry, dir))
}

/// The program that is found before the shim in `dir`, if there is one.
fn winner(dir: &Path, program: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let position = |wanted: &Path| {
        let mut entries = env::split_paths(&path);
        entries.position(|entry| is_same(&entry, wanted))
    };
    let other = find_program(program, dir)?;
    let first = position(other.parent()?)?;
    position(dir)
        .is_some_and(|ours| first < ours)
        .then_some(other)
}

pub async fn jv(session: &Session, command: &SelfCommand) -> Result<()> {
    let bin = Bin::new(session.home.clone());
    match command {
        SelfCommand::Install => {
            let program = bin.install(&current_exe()?)?;
            session
                .ui
                .status(&format!("Installed {}", program.display()));
            add_to_path(session, &bin.path())
        }
        SelfCommand::Update => update(session, &bin).await,
    }
}

async fn update(session: &Session, bin: &Bin) -> Result<()> {
    let current: ToolVersion = env!("CARGO_PKG_VERSION").parse()?;
    let program = current_exe()?;
    if !program
        .parent()
        .is_some_and(|dir| is_same(dir, &bin.path()))
    {
        bail!(
            "{} was not installed by `jv self install`; update it the way you installed it",
            program.display()
        );
    }
    let Some(release) = jv::latest(&session.client, session.platform).await? else {
        bail!("there is no release of jv for {}", session.platform);
    };
    if release.version <= current {
        session
            .ui
            .status(&format!("jv {current} is the newest version"));
        return Ok(());
    }
    let version = &release.version;
    session
        .ui
        .status(&format!("Updating jv from {current} to {version}"));
    let dir = session.home.temporary().join(format!("jv-{version}"));
    let downloads = session.home.downloads();
    fs::create_dir_all(&downloads)
        .with_context(|| format!("could not create {}", downloads.display()))?;
    let archive = downloads.join(format!("jv-{version}.part"));
    let result = async {
        let progress = |done, total| javenv_env::Reporter::downloading(&session.ui, done, total);
        session
            .client
            .download(&release.artifact, &archive, &progress)
            .await?;
        javenv_fetch::extract(&archive, &release.artifact.file_name, &dir)?;
        bin.install(&dir.join(format!("jv{}", env::consts::EXE_SUFFIX)))?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    session.ui.finish();
    let _ = fs::remove_file(&archive);
    let _ = fs::remove_dir_all(&dir);
    result?;
    session.ui.status(&format!("Updated jv to {version}"));
    Ok(())
}

/// Prints what is right and what is not, without changing anything.
pub fn doctor(session: &Session) -> Result<()> {
    let mut report = Report::default();
    check_programs(session, &mut report)?;
    check_variables(&mut report);
    check_project(session, &mut report);
    let count = report.problems;
    match count {
        0 => println!("\nNo problems found."),
        1 => println!("\nFound 1 problem."),
        _ => println!("\nFound {count} problems."),
    }
    Ok(())
}

#[derive(Default)]
struct Report {
    problems: usize,
}

impl Report {
    fn section(name: &str) {
        println!("\n{name}");
    }

    fn good(&self, text: &str) {
        println!("  ok       {text}");
    }

    fn note(&self, text: &str) {
        println!("  -        {text}");
    }

    fn problem(&mut self, text: &str, advice: &str) {
        self.problems += 1;
        println!("  problem  {text}");
        for line in advice.lines() {
            println!("           {line}");
        }
    }
}

fn check_programs(session: &Session, report: &mut Report) -> Result<()> {
    let bin = Bin::new(session.home.clone());
    let dir = bin.path();
    let program = current_exe()?;
    println!(
        "jv {} for {}",
        env!("CARGO_PKG_VERSION"),
        Platform::current()?
    );
    Report::section("Programs");
    report.good(&format!("jv is {}", display(&program)));
    if let Some(first) = find_program("jv", Path::new(""))
        && !is_same(&first, &program)
    {
        report.problem(
            &format!("typing `jv` runs another program: {}", display(&first)),
            "It comes first in PATH. It may be another version, or the jv language.",
        );
    }

    if !bin.has_shims() {
        report.note("shims are off, so `java` does not follow the folder; see `jv shims enable`");
        match find_program("java", Path::new("")) {
            Some(java) => report.note(&format!("typing `java` runs {}", display(&java))),
            None => report.note("there is no `java` in PATH"),
        }
        return Ok(());
    }
    if bin.is_current(&program) {
        report.good(&format!("shims are in {}", display(&dir)));
    } else {
        report.problem(
            "the shims are from another version of jv",
            "Replace them with `jv shims enable`.",
        );
    }
    let user_path = UserPath::new(&session.home);
    if !is_in_path(&dir) {
        let advice = if user_path.contains(&dir) == Some(true) {
            "It was added since this terminal was opened; open a new one."
        } else {
            "Add it with `jv shims enable`."
        };
        report.problem(&format!("{} is not in PATH", display(&dir)), advice);
        return Ok(());
    }
    for name in ["java", "mvn", "gradle", "groovy"] {
        let Some(other) = winner(&dir, name) else {
            report.good(&format!("`{name}` follows the folder"));
            continue;
        };
        let folder = other.parent().unwrap_or(&other).to_owned();
        let advice = if user_path.contains(&folder) == Some(false) {
            format!(
                "It is in the PATH of the system, which Windows puts before yours.\n\
                 To let jv choose, remove {} from it in the system settings,\n\
                 or use `jv run {name}`, which is not affected.",
                display(&folder)
            )
        } else {
            format!(
                "To let jv choose, put {} before {} in PATH,\n\
                 or use `jv run {name}`, which is not affected.",
                display(&dir),
                display(&folder)
            )
        };
        report.problem(&format!("`{name}` runs {}", display(&other)), &advice);
    }
    Ok(())
}

fn check_variables(report: &mut Report) {
    Report::section("Variables");
    let mut any = false;
    for (name, file) in [
        ("JAVA_HOME", "bin"),
        ("MAVEN_HOME", "bin"),
        ("M2_HOME", "bin"),
        ("GRADLE_HOME", "bin"),
        ("GROOVY_HOME", "bin"),
        ("ANDROID_HOME", ""),
    ] {
        let Some(value) = env::var_os(name).filter(|value| !value.is_empty()) else {
            continue;
        };
        any = true;
        let path = PathBuf::from(value);
        let text = format!("{name} is {}", path.display());
        if !path.join(file).is_dir() {
            report.problem(
                &text,
                "There is no such installation. Remove the variable, or correct it.",
            );
        } else if name == "M2_HOME" {
            report.note(&format!("{text}; only old versions of Maven use it"));
        } else {
            report.good(&text);
        }
    }
    if any {
        report.note("programs started by jv get their own values for these");
    } else {
        report.good("none is set that could interfere");
    }
    if let Some(home) = env::var_os("JV_HOME") {
        report.note(&format!("JV_HOME is {}", Path::new(&home).display()));
    }
    for name in ["JV_JAVA", "JV_MAVEN", "JV_GRADLE", "JV_GROOVY"] {
        if let Ok(value) = env::var(name) {
            report.note(&format!("{name}={value} goes before what projects choose"));
        }
    }
}

fn check_project(session: &Session, report: &mut Report) {
    Report::section("This folder");
    let project = match project::load(session, VersionOptions::default()) {
        Ok(project) => project,
        Err(error) => {
            let advice = "Correct the file; until then, jv cannot run anything here.";
            return report.problem(&format!("{error:#}"), advice);
        }
    };
    for warning in &project.warnings {
        report.problem(
            warning,
            "Change one of them, so that everyone uses the same.",
        );
    }
    let mut none = true;
    let mut show = |tool: Tool, version: String, origin: String| {
        none = false;
        report.good(&format!("{tool} {version}, chosen by {origin}"));
    };
    if let Some(java) = &project.java {
        let origin = java.origin.to_string();
        show(project.java_kind, java.req.to_string(), origin);
    }
    for tool in [Tool::Maven, Tool::Gradle, Tool::Groovy] {
        if let Some(choice) = project.tool(tool) {
            show(tool, choice.req.to_string(), choice.origin.to_string());
        }
    }
    if none {
        report.note("nothing chooses versions here; see `jv init` and `jv use`");
    }
    let Some(root) = &project.root else {
        return;
    };
    match Lock::read(&root.join(Lock::FILE)) {
        Ok(None) => report.note("there is no jv.lock; `jv lock` creates one"),
        Ok(Some(lock)) if lock.covers(&project.lockable()) => {
            report.good("jv.lock matches the project");
        }
        Ok(Some(_)) => report.problem(
            "jv.lock does not match the project",
            "Update it with `jv lock`.",
        ),
        Err(error) => report.problem(&error.to_string(), "Create it again with `jv lock`."),
    }
}

/// Without the prefix that Windows adds to resolved paths.
fn display(path: &Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}
