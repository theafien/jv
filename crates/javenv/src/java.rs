use std::{collections::BTreeMap, env, time::SystemTime};

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use indicatif::HumanDuration;
use javenv_core::{JavaVersion, Tool, Version, VersionReq};
use javenv_env::Installed;
use javenv_fetch::adoptium::{Adoptium, DEFAULT_URL, KNOWN_LTS, Release, VENDOR};
use serde_json::json;

use crate::Session;

type Req = VersionReq<JavaVersion>;

#[derive(Subcommand)]
pub enum JavaCommand {
    /// Install versions
    Install {
        /// For example 21, 21.0.13, ">=17,<22", lts or 28-ea
        #[arg(default_value = "lts")]
        versions: Vec<Req>,
    },
    /// List available and installed versions
    List(ListArgs),
    /// Remove installed versions
    Uninstall {
        #[arg(required = true)]
        versions: Vec<Req>,
    },
}

#[derive(Args)]
pub struct ListArgs {
    /// Only versions that satisfy this requirement
    version: Option<Req>,
    /// Only installed versions, without using the network
    #[arg(long)]
    installed: bool,
    /// Every version instead of the newest of each line
    #[arg(long)]
    all: bool,
    /// Include early access builds
    #[arg(long)]
    pre: bool,
    /// Print JSON
    #[arg(long)]
    json: bool,
}

pub async fn run(session: &Session, tool: Tool, command: JavaCommand) -> Result<()> {
    match command {
        JavaCommand::Install { versions } => {
            for version in &versions {
                install(session, tool, version).await?;
            }
            Ok(())
        }
        JavaCommand::List(args) => list(session, tool, &args).await,
        JavaCommand::Uninstall { versions } => {
            for version in &versions {
                uninstall(session, tool, version)?;
            }
            Ok(())
        }
    }
}

/// Mirrors will be configurable later; for now this exists for the tests.
fn adoptium(session: &Session) -> Adoptium<'_> {
    let url = env::var("JV_ADOPTIUM_URL").unwrap_or_else(|_| DEFAULT_URL.to_owned());
    Adoptium::new(&session.client, &url)
}

async fn install(session: &Session, tool: Tool, req: &Req) -> Result<()> {
    let Some(release) = newest(session, tool, req).await? else {
        let platform = session.platform;
        if tool == Tool::Jre && newest(session, Tool::Jdk, req).await?.is_some() {
            bail!(
                "there is no JRE {req} for {platform}, but there is a JDK: \
                 run `jv jdk install \"{req}\"`"
            );
        }
        bail!(
            "there is no {tool} {req} for {platform}; see `jv {} list`",
            tool.id()
        );
    };
    warn_if_stale(session);
    let version = &release.version;
    session.ui.status(&format!("Installing {tool} {version}"));
    let result = session
        .store
        .install(&session.client, tool, &release, &session.ui)
        .await;
    session.ui.finish();
    let outcome = result?;
    let verb = if outcome.already_installed {
        "Already installed:"
    } else {
        "Installed"
    };
    let path = outcome.java_home.display();
    session
        .ui
        .status(&format!("{verb} {tool} {version} at {path}"));
    Ok(())
}

/// Asks about one line at a time, newest first, until one has a match.
async fn newest(session: &Session, tool: Tool, req: &Req) -> Result<Option<Release>> {
    let adoptium = adoptium(session);
    let lines = adoptium.lines().await?;
    let pre = req.is_prerelease();
    for major in lines.majors(pre) {
        if !req.accepts_major(major, &lines.lts) {
            continue;
        }
        let found = adoptium
            .releases(&[major], tool, session.platform, pre)
            .await?
            .into_iter()
            .filter(|release| req.matches(&release.version, &lines.lts))
            .max_by(|a, b| a.version.cmp(&b.version));
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

fn uninstall(session: &Session, tool: Tool, req: &Req) -> Result<()> {
    let mut matching = session.store.installed(tool)?;
    matching.retain(|i| req.matches(&i.version, &KNOWN_LTS));
    match matching.as_slice() {
        [] => bail!("no installed {tool} matches {req}"),
        [installed] => {
            session.store.uninstall(tool, installed, &session.ui)?;
            let version = &installed.version;
            session.ui.status(&format!("Removed {tool} {version}"));
            Ok(())
        }
        several => {
            let versions: Vec<_> = several.iter().map(|i| i.version.to_string()).collect();
            bail!(
                "{req} matches more than one installed {tool}; choose one of: {}",
                versions.join(", ")
            )
        }
    }
}

async fn list(session: &Session, tool: Tool, args: &ListArgs) -> Result<()> {
    let installed = session.store.installed(tool)?;
    let pre = args.pre || args.version.as_ref().is_some_and(Req::is_prerelease);
    let mut lts = KNOWN_LTS.to_vec();
    let mut available = Vec::new();
    if !args.installed {
        let adoptium = adoptium(session);
        let lines = adoptium.lines().await?;
        let mut majors = lines.majors(pre);
        if let Some(req) = &args.version {
            majors.retain(|major| req.accepts_major(*major, &lines.lts));
        }
        available = adoptium
            .releases(&majors, tool, session.platform, pre)
            .await?;
        lts = lines.lts;
        warn_if_stale(session);
    }

    // With `--pre`, a requirement such as `28` also shows early access builds.
    let wanted = |version: &JavaVersion| match &args.version {
        None => true,
        Some(req) => {
            req.matches(version, &lts)
                || (args.pre && version.is_prerelease() && req.accepts_major(version.major(), &lts))
        }
    };
    let mut rows: BTreeMap<JavaVersion, Option<&Installed>> = available
        .into_iter()
        .map(|release| release.version)
        .filter(|version| pre || !version.is_prerelease())
        .filter(wanted)
        .map(|version| (version, None))
        .collect();
    if !args.all && args.version.is_none() {
        let mut newest = BTreeMap::new();
        for version in rows.into_keys() {
            newest.insert((version.major(), version.is_prerelease()), version);
        }
        rows = newest
            .into_values()
            .map(|version| (version, None))
            .collect();
    }
    for item in installed.iter().filter(|item| wanted(&item.version)) {
        rows.insert(item.version.clone(), Some(item));
    }

    let rows = rows.iter().rev();
    if args.json {
        let rows: Vec<_> = rows
            .map(|(version, installed)| {
                json!({
                    "version": version.to_string(),
                    "vendor": VENDOR,
                    "lts": lts.contains(&version.major()),
                    "prerelease": version.is_prerelease(),
                    "installed": installed.is_some(),
                    "path": installed.map(|i| &i.java_home),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if rows.len() == 0 {
        session.ui.status(&format!("No {tool} found"));
    }
    for (version, installed) in rows {
        let is_lts = lts.contains(&version.major());
        let place = installed.map_or("-".into(), |i| i.java_home.display().to_string());
        let label = if is_lts { "lts" } else { "" };
        println!("{:<22} {label:<4} {place}", version.to_string());
    }
    Ok(())
}

fn warn_if_stale(session: &Session) {
    if let Some(date) = session.client.stale_since() {
        let age = SystemTime::now().duration_since(date).unwrap_or_default();
        session.ui.warn(&format!(
            "could not reach the server; using the list of versions from {} ago",
            HumanDuration(age)
        ));
    }
}
