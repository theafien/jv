mod android;
mod catalog;
mod lock;
mod project;
mod setup;
mod ui;
mod versions;

use std::{env, ffi::OsString, path::PathBuf, process::ExitCode, time::SystemTime};

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use javenv_core::{JavaVersion, Platform, Tool, ToolVersion, UserConfig, Vendor, read_config};
use javenv_env::{Bin, Home, Store};
use javenv_fetch::{Client, Settings, adoptium, android as fetch_android, gradle, maven, vendors};

use crate::{
    android::AndroidCommand,
    catalog::BuildTool,
    project::{RunArgs, UseArgs, VersionOptions},
    setup::{SelfCommand, ShimsCommand},
    ui::Ui,
    versions::{JavaOptions, NoOptions, VersionCommand},
};

/// Manage JDK, JRE, Maven, Gradle, Groovy and Android SDK versions per project.
#[derive(Parser)]
#[command(name = "jv", version, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,

    #[command(flatten)]
    global: Global,
}

#[derive(Args, Default)]
struct Global {
    /// Only print results and errors
    #[arg(short, long, global = true)]
    quiet: bool,
    /// Never use the network; also with JV_OFFLINE=1
    #[arg(long, global = true)]
    offline: bool,
    /// Fail if jv.lock is missing or out of date; also with JV_LOCKED=1
    #[arg(long, global = true)]
    locked: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Create jv.toml for the project in this folder
    Init,
    /// Choose versions for the project in this folder
    Use(UseArgs),
    /// Run a program with the versions of the project, installing them if needed
    Run(RunArgs),
    /// Run Maven; short for `jv run mvn`
    #[command(disable_help_flag = true)]
    Mvn(Passthrough),
    /// Run Gradle; short for `jv run gradle`
    #[command(disable_help_flag = true)]
    Gradlew(Passthrough),
    /// Record the exact versions of the project in jv.lock, for every platform
    Lock {
        /// Look for newer versions, instead of keeping those already locked
        #[arg(long)]
        upgrade: bool,
    },
    /// Install the versions in jv.lock and update .jvenv
    Sync,
    /// Create or update .jvenv, for editors and for activating in a terminal
    Venv,
    /// Show which program would run, and why
    Which {
        /// Such as java or mvn
        program: String,
        #[command(flatten)]
        versions: VersionOptions,
    },
    /// Install, list and remove JDKs
    #[command(subcommand)]
    Jdk(VersionCommand<JavaVersion, JavaOptions>),
    /// Install, list and remove JREs
    #[command(subcommand)]
    Jre(VersionCommand<JavaVersion, JavaOptions>),
    /// Install, list and remove Maven versions
    #[command(subcommand)]
    Maven(VersionCommand<ToolVersion, NoOptions>),
    /// Install, list and remove Gradle versions
    #[command(subcommand)]
    Gradle(VersionCommand<ToolVersion, NoOptions>),
    /// Install, list and remove Groovy versions
    #[command(subcommand)]
    Groovy(VersionCommand<ToolVersion, NoOptions>),
    /// Install, list and remove Android SDK packages
    #[command(subcommand)]
    Android(AndroidCommand),
    /// Switch versions automatically, without `jv run`
    #[command(subcommand)]
    Shims(ShimsCommand),
    /// Look for problems with this machine and this folder
    Doctor,
    /// Install or update jv itself
    #[command(subcommand, name = "self")]
    Jv(SelfCommand),
    /// Manage downloaded data
    #[command(subcommand)]
    Cache(CacheCommand),
}

#[derive(Args)]
struct Passthrough {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    arguments: Vec<OsString>,
}

#[derive(Subcommand)]
enum CacheCommand {
    /// Print the location of the cache
    Dir,
    /// Remove everything in the cache; installed versions are kept
    Clean,
    /// Remove only what interrupted commands left behind
    Prune,
}

/// What every command needs.
struct Session {
    home: Home,
    platform: Platform,
    store: Store,
    client: Client,
    ui: Ui,
    /// Whether `jv.lock` must be there and must not change.
    locked: bool,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut arguments = env::args_os();
    let name = arguments.next().unwrap_or_default();
    let result = match Bin::shim(name.as_ref()) {
        Some(program) => shim(program, arguments.collect()).await,
        None => run(Cli::parse_from(with_separator(env::args_os()))).await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            for cause in error.chain().skip(1) {
                eprintln!("  caused by: {cause}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Makes everything after `mvn` or `gradlew` belong to that program, even options
/// that `jv` also has, such as `-q`.
fn with_separator(arguments: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let mut arguments: Vec<_> = arguments.collect();
    let command = arguments
        .iter()
        .skip(1)
        .position(|a| !a.to_string_lossy().starts_with('-'));
    if let Some(index) = command.map(|i| i + 1)
        && (arguments[index] == "mvn" || arguments[index] == "gradlew")
    {
        arguments.insert(index + 1, "--".into());
    }
    arguments
}

async fn shim(program: &str, arguments: Vec<OsString>) -> Result<()> {
    let session = session(&Global::default())?;
    project::shim(&session, program, arguments).await
}

fn session(global: &Global) -> Result<Session> {
    let home = Home::from_env().context("could not find your data folder; set JV_HOME")?;
    let platform = Platform::current()?;
    Ok(Session {
        store: Store::new(home.clone(), platform),
        client: Client::new(home.metadata(), settings(&home, global.offline)?),
        ui: Ui::new(global.quiet),
        locked: global.locked || is_set("JV_LOCKED"),
        home,
        platform,
    })
}

async fn run(cli: Cli) -> Result<()> {
    let session = &session(&cli.global)?;
    let vendor = Vendor::default();
    let build =
        async |tool, command| versions::run(session, &[(tool, BuildTool(tool))], command).await;
    match cli.command {
        Command::Init => project::init(session).await,
        Command::Use(args) => project::use_versions(session, &args),
        Command::Run(args) => project::run(session, args).await,
        Command::Mvn(args) => project::run(session, RunArgs::new("mvn", args.arguments)).await,
        Command::Gradlew(args) => {
            project::run(session, RunArgs::new("gradle", args.arguments)).await
        }
        Command::Lock { upgrade } => {
            let mut project = project::load(session, VersionOptions::default())?;
            lock::run(session, &mut project, upgrade).await
        }
        Command::Sync => project::venv(session, true).await,
        Command::Venv => project::venv(session, false).await,
        Command::Which { program, versions } => project::which(session, versions, &program),
        Command::Jdk(command) => versions::run_java(session, Tool::Jdk(vendor), command).await,
        Command::Jre(command) => versions::run_java(session, Tool::Jre(vendor), command).await,
        Command::Maven(command) => build(Tool::Maven, command).await,
        Command::Gradle(command) => build(Tool::Gradle, command).await,
        Command::Groovy(command) => build(Tool::Groovy, command).await,
        Command::Android(command) => android::run(session, command).await,
        Command::Shims(command) => setup::shims(session, &command),
        Command::Doctor => setup::doctor(session),
        Command::Jv(command) => setup::jv(session, &command).await,
        Command::Cache(command) => cache(session, &command),
    }
}

fn is_set(variable: &str) -> bool {
    env::var_os(variable).is_some_and(|value| !value.is_empty() && value != "0")
}

/// How to reach servers, from the user's configuration and from variables.
fn settings(home: &Home, offline: bool) -> Result<Settings> {
    let path = home.config();
    let config: UserConfig = read_config(&path)?.unwrap_or_default();
    let mirrors = config.mirrors;
    let mirrors = [
        ("JV_ADOPTIUM_URL", mirrors.adoptium, adoptium::URL),
        ("JV_GITHUB_URL", mirrors.github, adoptium::FILES_URL),
        ("JV_MAVEN_URL", mirrors.maven, maven::URL),
        ("JV_GRADLE_URL", mirrors.gradle, gradle::URL),
        ("JV_ANDROID_URL", mirrors.android, fetch_android::URL),
        ("JV_FOOJAY_URL", mirrors.foojay, vendors::FOOJAY_URL),
        ("JV_AZUL_URL", mirrors.azul, vendors::AZUL_URL),
        (
            "JV_CORRETTO_URL",
            mirrors.corretto.clone(),
            vendors::CORRETTO_URL,
        ),
        (
            "JV_CORRETTO_URL",
            mirrors.corretto,
            vendors::CORRETTO_INDEX_URL,
        ),
    ];
    let mirrors = mirrors
        .into_iter()
        .filter_map(|(variable, mirror, official)| {
            let mirror = env::var(variable).ok().or(mirror)?;
            Some((official.to_owned(), mirror))
        });
    let certificates = env::var_os("JV_CERTIFICATES")
        .map(PathBuf::from)
        .or_else(|| {
            let file = config.network.certificates?;
            // Relative to the file that mentions it.
            Some(path.with_file_name(file))
        });
    let certificates = certificates.map(|path| {
        std::fs::read(&path).with_context(|| format!("could not read {}", path.display()))
    });
    Ok(Settings {
        offline: offline || is_set("JV_OFFLINE"),
        mirrors: mirrors.collect(),
        proxy: config.network.proxy,
        certificates: certificates.transpose()?,
    })
}

fn cache(session: &Session, command: &CacheCommand) -> Result<()> {
    let everything = match command {
        CacheCommand::Dir => {
            println!("{}", session.home.cache().display());
            return Ok(());
        }
        CacheCommand::Clean => true,
        CacheCommand::Prune => false,
    };
    let freed = session.store.clear_cache(everything, &session.ui)?;
    let freed = indicatif::HumanBytes(freed);
    session.ui.status(&format!("Freed {freed}"));
    Ok(())
}

fn warn_if_stale(session: &Session) {
    if let Some(date) = session.client.stale_since() {
        let age = SystemTime::now().duration_since(date).unwrap_or_default();
        session.ui.warn(&format!(
            "could not reach the server; using the list of versions from {} ago",
            indicatif::HumanDuration(age)
        ));
    }
}
