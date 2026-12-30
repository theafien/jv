//! Commands that work with the versions chosen for a folder.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use clap::Args;
use javenv_core::{
    Choice, Compatibility, Config, JavaVersion, Lock, Origin, Overrides, Project, Tool,
    ToolVersion, UserConfig, Vendor, Version, VersionReq, java_support, read_config,
};
use javenv_env::{AndroidSdk, Bin, Environment, Installed, Venv, find_program};
use javenv_fetch::adoptium::KNOWN_LTS;
use toml_edit::{DocumentMut, Item, Table, value};

use crate::{
    Session,
    catalog::{BuildTool, Catalog, Java, known_lts},
    lock,
    versions::{self, parse},
};

/// Versions for this command only.
#[derive(Args, Default)]
pub struct VersionOptions {
    /// Use this Java instead of the one of the project
    #[arg(long, value_name = "VERSION", value_parser = parse::<JavaVersion>)]
    java: Option<VersionReq<JavaVersion>>,
    /// Use this Maven instead of the one of the project
    #[arg(long, value_name = "VERSION", value_parser = parse::<ToolVersion>)]
    maven: Option<VersionReq<ToolVersion>>,
    /// Use this Gradle instead of the one of the project
    #[arg(long, value_name = "VERSION", value_parser = parse::<ToolVersion>)]
    gradle: Option<VersionReq<ToolVersion>>,
    /// Use this Groovy instead of the one of the project
    #[arg(long, value_name = "VERSION", value_parser = parse::<ToolVersion>)]
    groovy: Option<VersionReq<ToolVersion>>,
}

#[derive(Args)]
pub struct RunArgs {
    #[command(flatten)]
    versions: VersionOptions,
    /// The program and its arguments
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    command: Vec<OsString>,
    /// Print nothing but errors: other programs read the output of `java -version`.
    #[arg(skip)]
    is_shim: bool,
}

impl RunArgs {
    pub fn new(program: &str, arguments: Vec<OsString>) -> Self {
        let mut command = vec![program.into()];
        command.extend(arguments);
        Self {
            versions: VersionOptions::default(),
            command,
            is_shim: false,
        }
    }
}

#[derive(Args)]
pub struct UseArgs {
    /// Such as jdk@21, jre@21, maven@3.9, gradle@9 or groovy@6
    #[arg(required_unless_present = "vendor", value_name = "TOOL@VERSION")]
    tools: Vec<String>,
    /// Who builds the Java: temurin, zulu, corretto, liberica or graalvm
    #[arg(long)]
    vendor: Option<Vendor>,
    /// Choose versions for every folder that has none of its own
    #[arg(long)]
    global: bool,
}

const BUILD_TOOLS: [Tool; 3] = [Tool::Maven, Tool::Gradle, Tool::Groovy];

/// Finds the versions chosen for the current folder.
pub fn load(session: &Session, options: VersionOptions) -> Result<Project> {
    let overrides = Overrides {
        java: options.java,
        maven: options.maven,
        gradle: options.gradle,
        groovy: options.groovy,
    };
    let variable = |name: &str| env::var(name).ok();
    let project = Project::load(&current_dir()?, overrides, variable, &session.home.config())?;
    Ok(project)
}

/// Like [`load`], but with the exact versions of the lock, as it is now.
pub fn load_locked(session: &Session, options: VersionOptions) -> Result<Project> {
    let mut project = load(session, options)?;
    if let Some(root) = &project.root
        && let Some(lock) = Lock::read(&root.join(Lock::FILE))?
    {
        project.apply(&lock);
    }
    Ok(project)
}

fn current_dir() -> Result<PathBuf> {
    env::current_dir().context("could not find the current folder")
}

/// The tool that has a program, such as Maven for `mvn`.
fn owner(program: &OsStr) -> Option<Tool> {
    // Paths, such as `./gradlew`, are used as they are.
    let name = program.to_str()?.to_ascii_lowercase();
    let name = [".exe", ".cmd", ".bat"]
        .iter()
        .find_map(|extension| name.strip_suffix(extension))
        .unwrap_or(&name);
    match name {
        "mvn" | "mvndebug" | "mvnyjp" => Some(Tool::Maven),
        "gradle" => Some(Tool::Gradle),
        "groovy" | "groovyc" | "groovysh" | "groovyconsole" | "groovydoc" | "grape"
        | "startgroovy" | "java2groovy" => Some(Tool::Groovy),
        _ => None,
    }
}

/// The installed versions to use.
struct Ready {
    java: Installed<JavaVersion>,
    tools: Vec<(Tool, Installed<ToolVersion>)>,
}

impl Ready {
    fn tool(&self, tool: Tool) -> Option<&Installed<ToolVersion>> {
        let (_, installed) = self.tools.iter().find(|(t, _)| *t == tool)?;
        Some(installed)
    }

    fn environment(&self, kind: Tool) -> Environment {
        let mut environment = Environment::default();
        environment.add(kind, self.java.path.clone());
        for (tool, installed) in &self.tools {
            environment.add(*tool, installed.path.clone());
        }
        environment
    }
}

/// The newest installed version that satisfies `req`, which is installed first
/// if there is none. Uses the network only in that case.
async fn ensure<C: Catalog>(
    session: &Session,
    lock: Option<&Lock>,
    tool: Tool,
    catalog: &C,
    req: &VersionReq<C::Version>,
) -> Result<Installed<C::Version>> {
    let locked = lock::find(session, lock, tool, catalog, req)?;
    let mut replace = false;
    if let Some(installed) = newest_installed(session, tool, req)? {
        // All projects share the installations, so what is there may not be what
        // this one has locked.
        let is_right = match &locked {
            Some((_, file)) => session.store.verify(tool, &installed, &file.checksum)?,
            None => true,
        };
        if is_right {
            return Ok(installed);
        }
        session.ui.status(&format!(
            "{tool} {} was installed by an older jv, which did not record its origin",
            installed.version
        ));
        replace = true;
    }
    match locked {
        Some((version, file)) => {
            versions::install_file(session, tool, &version, &file, replace).await?;
        }
        None => versions::install(session, tool, catalog, req).await?,
    }
    newest_installed(session, tool, req)?
        .with_context(|| format!("{tool} {req} is missing after being installed"))
}

fn newest_installed<V: Version>(
    session: &Session,
    tool: Tool,
    req: &VersionReq<V>,
) -> Result<Option<Installed<V>>> {
    let lts = known_lts(tool);
    let installed = session.store.installed::<V>(tool)?;
    // They come newest first.
    Ok(installed
        .into_iter()
        .find(|i| req.matches(&i.version, &lts)))
}

/// Makes the versions of `project` available, and also `needed` if the project
/// does not mention it.
async fn prepare(
    session: &Session,
    project: &Project,
    lock: Option<&Lock>,
    needed: Option<Tool>,
) -> Result<Ready> {
    let mut tools = Vec::new();
    for tool in BUILD_TOOLS {
        let any = "latest".parse()?;
        let req = match project.tool(tool) {
            Some(choice) => &choice.req,
            None if needed == Some(tool) => &any,
            None => continue,
        };
        tools.push((
            tool,
            ensure(session, lock, tool, &BuildTool(tool), req).await?,
        ));
    }
    let kind = project.java_kind;
    let java = match &project.java {
        Some(choice) => ensure(session, lock, kind, &Java(kind), &choice.req).await?,
        None => {
            // Nobody chose a Java, so take one that these tools support.
            let suits = |major| {
                tools.iter().all(|(tool, installed)| {
                    project.runtime(*tool).is_some()
                        || java_support(*tool, &installed.version, major)
                            == Compatibility::Supported
                })
            };
            let installed = session.store.installed::<JavaVersion>(kind)?;
            let suitable =
                |i: &Installed<JavaVersion>| !i.version.is_prerelease() && suits(i.version.major());
            if let Some(java) = installed.into_iter().find(suitable) {
                java
            } else {
                let major = KNOWN_LTS.into_iter().rev().find(|major| suits(*major));
                let req = major.map_or("lts".into(), |major| major.to_string());
                ensure(session, lock, kind, &Java(kind), &req.parse()?).await?
            }
        }
    };
    Ok(Ready { java, tools })
}

fn origin<V>(choice: Option<&Choice<V>>) -> &Origin {
    choice.map_or(&Origin::Default, |choice| &choice.origin)
}

/// Explains why `java` cannot run a tool, if that is so.
fn problem(
    project: &Project,
    tool: Tool,
    installed: &Installed<ToolVersion>,
    java: &JavaVersion,
) -> Option<(Compatibility, String)> {
    let version = &installed.version;
    let result = java_support(tool, version, java.major());
    let message = match result {
        Compatibility::Supported => return None,
        Compatibility::Unknown => {
            format!("Java {} may be too new for {tool} {version}", java.major())
        }
        Compatibility::Unsupported => {
            let lts = KNOWN_LTS
                .into_iter()
                .rev()
                .find(|major| java_support(tool, version, *major) == Compatibility::Supported);
            let advice = lts.map_or(String::new(), |major| {
                let id = tool.id();
                format!(
                    "; to keep it for the project and run {tool} with another, add this to {}:\
                     \n\n  [tools.runtime]\n  {id} = \"{major}\"",
                    Project::FILE
                )
            });
            let chosen = origin(project.java.as_ref());
            format!(
                "{tool} {version} does not run on Java {}, chosen by {chosen}{advice}",
                java.major()
            )
        }
    };
    Some((result, message))
}

/// Runs a program and ends this process with its exit code.
pub async fn run(session: &Session, args: RunArgs) -> Result<()> {
    let warn = |message: &str| {
        if !args.is_shim {
            session.ui.warn(message);
        }
    };
    let overridden = args.versions.java.is_some()
        || args.versions.maven.is_some()
        || args.versions.gradle.is_some()
        || args.versions.groovy.is_some();
    let mut project = load(session, args.versions)?;
    let lock = lock::update(session, &mut project, false).await?;
    let lock = lock.as_ref();
    for warning in &project.warnings {
        warn(warning);
    }
    let (program, arguments) = args.command.split_first().context("no program was given")?;
    let needed = owner(program);
    let ready = prepare(session, &project, lock, needed).await?;
    let mut environment = ready.environment(project.java_kind);

    // Editors rely on the links, so they must follow changes to the project.
    // Choices for a single command or terminal do not count.
    let is_lasting = |origin: &Origin| !matches!(origin, Origin::Variable(_));
    let lasting = !overridden
        && is_lasting(origin(project.java.as_ref()))
        && BUILD_TOOLS
            .iter()
            .all(|tool| is_lasting(origin(project.tool(*tool))));
    if lasting {
        let venv = Venv::new(&venv_dir(&project)?);
        if venv.exists() {
            let ready = prepare(session, &project, lock, None).await?;
            venv.update(&ready.environment(project.java_kind))?;
        }
    }

    let mut extra = Vec::new();
    if let Some(tool) = needed
        && let Some(installed) = ready.tool(tool)
    {
        let mut runner = ready.java.version.clone();
        if let Some(req) = project.runtime(tool) {
            let java = ensure(
                session,
                lock,
                project.runtime_kind(),
                &Java(project.runtime_kind()),
                req,
            )
            .await?;
            if java.path != ready.java.path {
                extra = toolchain(
                    session,
                    tool,
                    &installed.version,
                    &ready.java,
                    project.java_kind.vendor().unwrap_or_default(),
                )?;
                environment = Environment::default();
                environment.add(project.runtime_kind(), java.path);
                for (tool, installed) in &ready.tools {
                    environment.add(*tool, installed.path.clone());
                }
                runner = java.version;
            }
        }
        match problem(&project, tool, installed, &runner) {
            Some((Compatibility::Unsupported, message)) => bail!(message),
            Some((_, message)) => warn(&message),
            None => {}
        }
        if matches!(project.java_kind, Tool::Jre(_)) && tool != Tool::Groovy && extra.is_empty() {
            warn(&format!(
                "{tool} cannot compile with a JRE; use `jv use jdk@{}`",
                ready.java.version.major()
            ));
        }
    }

    let Some(path) = environment.find(program, &session.home.bin()) else {
        bail!("there is no program `{}`", program.display());
    };
    let mut command = environment.command(&path);
    if let Some(sdk) = android_home(session)? {
        command.env("ANDROID_HOME", sdk);
    }
    command.args(extra).args(arguments);
    session.ui.finish();
    execute(command, &path)
}

/// Runs a program for its shim. Folders where nothing chooses a version get what
/// would run without `jv`, if there is something.
pub async fn shim(session: &Session, program: &str, arguments: Vec<OsString>) -> Result<()> {
    let project = load(session, VersionOptions::default())?;
    let tool = owner(OsStr::new(program));
    let is_chosen = match tool {
        Some(tool) => project.tool(tool).is_some(),
        None => project.java.is_some(),
    };
    let bin = Bin::new(session.home.clone());
    if !is_chosen && let Some(path) = find_program(program, &bin.path()) {
        let environment = if project.java.is_some() {
            let mut project = project;
            let lock = lock::update(session, &mut project, false).await?;
            let ready = prepare(session, &project, lock.as_ref(), None).await?;
            ready.environment(project.java_kind)
        } else {
            Environment::default()
        };
        let mut command = environment.command(&path);
        command.args(arguments);
        return execute(command, &path);
    }
    let args = RunArgs {
        is_shim: true,
        ..RunArgs::new(program, arguments)
    };
    run(session, args).await
}

/// Arguments that tell a tool about the Java of the project, when another one
/// runs the tool.
fn toolchain(
    session: &Session,
    tool: Tool,
    version: &ToolVersion,
    java: &Installed<JavaVersion>,
    vendor: Vendor,
) -> Result<Vec<OsString>> {
    let home = java
        .path
        .to_str()
        .context("the path of Java is not valid text")?;
    match tool {
        Tool::Gradle => Ok(vec![
            format!("-Porg.gradle.java.installations.paths={home}").into(),
        ]),
        // The option for a global file exists since 3.3.1, and does not hide the
        // file that users may have.
        Tool::Maven if version.numbers() >= [3, 3, 1].as_slice() => {
            let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;");
            let text = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<toolchains>\n  <toolchain>\n    \
                 <type>jdk</type>\n    <provides>\n      <version>{}</version>\n      \
                 <vendor>{}</vendor>\n    </provides>\n    <configuration>\n      \
                 <jdkHome>{}</jdkHome>\n    </configuration>\n  </toolchain>\n</toolchains>\n",
                java.version.major(),
                vendor.id(),
                escape(home),
            );
            let dir = session.home.cache().join("toolchains");
            let path = dir.join(format!("{}-{}.xml", vendor.id(), java.version));
            fs::create_dir_all(&dir)
                .and_then(|()| fs::write(&path, text))
                .with_context(|| format!("could not write {}", path.display()))?;
            // Maven 4 renamed it.
            let option = if version.major() >= 4 {
                "--install-toolchains"
            } else {
                "--global-toolchains"
            };
            Ok(vec![option.into(), path.into()])
        }
        _ => Ok(Vec::new()),
    }
}

/// The SDK managed by `jv`, unless the user already has a working one.
fn android_home(session: &Session) -> Result<Option<PathBuf>> {
    if env::var_os("ANDROID_HOME").is_some_and(|path| Path::new(&path).is_dir()) {
        return Ok(None);
    }
    let sdk = AndroidSdk::new(session.home.clone());
    Ok((!sdk.installed()?.is_empty()).then(|| sdk.root()))
}

/// Replaces this process.
#[cfg(unix)]
fn execute(mut command: std::process::Command, path: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let error = command.exec();
    Err(error).with_context(|| format!("could not run {}", path.display()))
}

/// Windows cannot replace a process, so this one waits and stays out of the way.
#[cfg(windows)]
fn execute(mut command: std::process::Command, path: &Path) -> Result<()> {
    // The console also sends Ctrl+C to the program, which decides what to do.
    // Listening keeps it from ending this process.
    let _listener = tokio::signal::windows::ctrl_c();
    keep_own_handles();
    let status = command
        .status()
        .with_context(|| format!("could not run {}", path.display()))?;
    std::process::exit(status.code().unwrap_or(1))
}

/// Keeps the input and output of this process from being inherited.
///
/// Programs get copies of them, made for that purpose. With the originals as well,
/// which programs do not know about, whatever they leave running in the background
/// would keep the output open. In `jv gradlew build | more`, `more` would wait for
/// the Gradle daemon to end.
#[cfg(windows)]
#[allow(unsafe_code)]
fn keep_own_handles() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

    let handles = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for handle in handles {
        // SAFETY: only changes a flag of a handle that this process owns, and does
        // nothing if there is none. Failing leaves things as they were.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Prints which program would run, without installing anything.
pub fn which(session: &Session, options: VersionOptions, program: &str) -> Result<()> {
    let project = load_locked(session, options)?;
    let mut environment = Environment::default();
    let kind = project.java_kind;
    let any_java = "latest".parse()?;
    let java_req = project
        .java
        .as_ref()
        .map_or(&any_java, |choice| &choice.req);
    let java = newest_installed(session, kind, java_req)?;
    if let Some(java) = &java {
        environment.add(kind, java.path.clone());
    }
    let tool = owner(OsStr::new(program));
    let Some(tool) = tool else {
        if let Some(java) = &java {
            if let Some(path) = environment.find_own(program) {
                println!("{}", path.display());
                let origin = origin(project.java.as_ref());
                let version = &java.version;
                session
                    .ui
                    .status(&format!("{kind} {version}, chosen by {origin}"));
                return Ok(());
            }
            bail!(
                "`{program}` is not part of {kind} {}, Maven, Gradle or Groovy",
                java.version
            );
        }
        bail!("{kind} {java_req} is not installed; `jv run` installs it when needed");
    };
    let choice = project.tool(tool);
    let any = "latest".parse()?;
    let req = choice.map_or(&any, |choice| &choice.req);
    let Some(installed) = newest_installed(session, tool, req)? else {
        bail!("{tool} {req} is not installed; `jv run` installs it when needed");
    };
    let mut environment = Environment::default();
    environment.add(tool, installed.path.clone());
    let path = environment.find_own(program);
    let path = path.with_context(|| format!("{tool} {} has no `{program}`", installed.version))?;
    println!("{}", path.display());
    let (version, origin) = (&installed.version, origin(choice));
    session
        .ui
        .status(&format!("{tool} {version}, chosen by {origin}"));
    Ok(())
}

/// Where `.jvenv` goes: next to `jv.toml`, or in the current folder.
fn venv_dir(project: &Project) -> Result<PathBuf> {
    match &project.root {
        Some(root) => Ok(root.clone()),
        None => current_dir(),
    }
}

/// `jv venv`, or `jv sync` if `create_lock` is set.
pub async fn venv(session: &Session, create_lock: bool) -> Result<()> {
    let mut project = load(session, VersionOptions::default())?;
    let lock = lock::update(session, &mut project, create_lock).await?;
    let lock = lock.as_ref();
    for warning in &project.warnings {
        session.ui.warn(warning);
    }
    let ready = prepare(session, &project, lock, None).await?;
    for (tool, installed) in &ready.tools {
        if let Some(req) = project.runtime(*tool) {
            ensure(
                session,
                lock,
                project.runtime_kind(),
                &Java(project.runtime_kind()),
                req,
            )
            .await?;
        }
        // Activating uses one Java for everything, whatever the runtime says.
        if let Some((_, message)) = problem(&project, *tool, installed, &ready.java.version) {
            session.ui.warn(&message);
        }
    }
    let venv = Venv::new(&venv_dir(&project)?);
    venv.update(&ready.environment(project.java_kind))?;
    let path = venv.path();
    session
        .ui
        .status(&format!("Environment ready at {}", path.display()));
    let bin = Path::new(Venv::NAME).join("bin");
    let hint = if cfg!(windows) {
        bin.join("activate.ps1").display().to_string()
    } else {
        format!("source {}", bin.join("activate").display())
    };
    session.ui.status(&format!("Activate it with: {hint}"));
    Ok(())
}

/// Creates `jv.toml` from what is already in the folder.
pub async fn init(session: &Session) -> Result<()> {
    let dir = current_dir()?;
    let path = dir.join(Project::FILE);
    if path.exists() {
        bail!("{} already exists; change it with `jv use`", path.display());
    }
    let project = load(session, VersionOptions::default())?;
    let has = |names: &[&str]| names.iter().any(|name| dir.join(name).is_file());
    let gradle = [
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
    ];
    let mut tools = Vec::new();
    for (tool, present) in [
        (Tool::Maven, has(&["pom.xml"])),
        (Tool::Gradle, has(&gradle)),
    ] {
        if !present {
            continue;
        }
        // Keep a version chosen by a file of the project, such as a wrapper.
        let (text, version) = match project.tool(tool) {
            Some(choice) if is_inside(&choice.origin, &dir) => {
                let text = choice.req.to_string();
                let version = text.parse::<ToolVersion>().ok();
                (text, version)
            }
            _ => {
                let (text, version) = line(session, &BuildTool(tool)).await?;
                (text, Some(version))
            }
        };
        tools.push((tool, text, version));
    }
    let java = match &project.java {
        Some(choice) if is_inside(&choice.origin, &dir) => choice.req.to_string(),
        _ => {
            let suits = |major: &u32| {
                tools.iter().all(|(tool, _, version)| {
                    version.as_ref().is_none_or(|version| {
                        java_support(*tool, version, *major) != Compatibility::Unsupported
                    })
                })
            };
            let found = KNOWN_LTS.into_iter().rev().find(suits);
            found.map_or("lts".into(), |major| major.to_string())
        }
    };

    let mut document = DocumentMut::new();
    set(&mut document, "java", "version", &java);
    for (tool, version, _) in &tools {
        set(&mut document, "tools", tool.id(), version);
    }
    save(&path, &document)?;
    session.ui.status(&format!("Created {}", path.display()));
    print!("{document}");
    Ok(())
}

fn is_inside(origin: &Origin, dir: &Path) -> bool {
    matches!(origin, Origin::File(path) if path.starts_with(dir))
}

/// The newest release, and its line, such as `3.10` for Maven.
async fn line<C: Catalog>(session: &Session, catalog: &C) -> Result<(String, C::Version)> {
    let newest = catalog.newest(session, &C::DEFAULT.parse()?).await?;
    let (version, _) = newest.context("the list of versions is empty")?;
    let mut numbers = version.numbers().to_vec();
    numbers.resize(catalog.line_length(), 0);
    let numbers: Vec<_> = numbers.iter().map(u32::to_string).collect();
    Ok((numbers.join("."), version))
}

/// Writes versions to `jv.toml`, keeping everything else in it.
pub fn use_versions(session: &Session, args: &UseArgs) -> Result<()> {
    let path = if args.global {
        session.home.config()
    } else {
        let dir = current_dir()?;
        let existing = dir.ancestors().map(|dir| dir.join(Project::FILE));
        let mut existing = existing.filter(|path| path.is_file());
        existing.next().unwrap_or_else(|| dir.join(Project::FILE))
    };
    // Do not build on a file with mistakes.
    if args.global {
        read_config::<UserConfig>(&path)?;
    } else {
        read_config::<Config>(&path)?;
    }
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", path.display()));
        }
    };
    let mut document: DocumentMut = text
        .parse()
        .with_context(|| format!("{} is not valid", path.display()))?;
    for text in &args.tools {
        let Some((name, version)) = text.split_once('@') else {
            bail!("`{text}` needs a version, such as `{text}@21`");
        };
        match name {
            "jdk" | "java" | "jre" => {
                let req: VersionReq<JavaVersion> = version.parse()?;
                set(&mut document, "java", "version", &req.to_string());
                let has_kind = document["java"].get("kind").is_some();
                if name == "jre" || (name == "jdk" && has_kind) {
                    set(&mut document, "java", "kind", name);
                }
            }
            "maven" | "gradle" | "groovy" => {
                let req: VersionReq<ToolVersion> = version.parse()?;
                set(&mut document, "tools", name, &req.to_string());
            }
            _ => bail!("unknown tool `{name}`; use jdk, jre, maven, gradle or groovy"),
        }
    }
    if let Some(vendor) = args.vendor {
        set(&mut document, "java", "vendor", vendor.id());
    }
    save(&path, &document)?;
    session.ui.status(&format!("Updated {}", path.display()));
    Ok(())
}

/// Sets a value, keeping the comment after the previous one.
fn set(document: &mut DocumentMut, table: &str, key: &str, text: &str) {
    let table = document
        .entry(table)
        .or_insert_with(|| Item::Table(Table::new()));
    let mut new = value(text);
    if let (Some(old), Some(new)) = (table.get(key).and_then(Item::as_value), new.as_value_mut()) {
        *new.decor_mut() = old.decor().clone();
    }
    table[key] = new;
}

fn save(path: &Path, document: &DocumentMut) -> Result<()> {
    let write = || {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, document.to_string())
    };
    write().with_context(|| format!("could not write {}", path.display()))
}
