mod android;
mod java;
mod ui;

use std::{process::ExitCode, time::SystemTime};

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use javenv_core::{Platform, Tool};
use javenv_env::{Home, Store};
use javenv_fetch::Client;

use crate::{android::AndroidCommand, java::JavaCommand, ui::Ui};

/// Manage JDK, JRE, Maven, Gradle and Android SDK versions per project.
#[derive(Parser)]
#[command(name = "jv", version, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,

    #[command(flatten)]
    global: Global,
}

#[derive(Args)]
struct Global {
    /// Only print results and errors
    #[arg(short, long, global = true)]
    quiet: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Install, list and remove JDKs
    #[command(subcommand)]
    Jdk(JavaCommand),
    /// Install, list and remove JREs
    #[command(subcommand)]
    Jre(JavaCommand),
    /// Install, list and remove Android SDK packages
    #[command(subcommand)]
    Android(AndroidCommand),
    /// Manage downloaded data
    #[command(subcommand)]
    Cache(CacheCommand),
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
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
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

async fn run(cli: Cli) -> Result<()> {
    let home = Home::from_env().context("could not find your data folder; set JV_HOME")?;
    let platform = Platform::current()?;
    let session = Session {
        store: Store::new(home.clone(), platform),
        client: Client::new(home.metadata())?,
        ui: Ui::new(cli.global.quiet),
        home,
        platform,
    };
    match cli.command {
        Command::Jdk(command) => java::run(&session, Tool::Jdk, command).await,
        Command::Jre(command) => java::run(&session, Tool::Jre, command).await,
        Command::Android(command) => android::run(&session, command).await,
        Command::Cache(command) => cache(&session, &command),
    }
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
