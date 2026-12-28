//! `install`, `list` and `uninstall`, which work the same for every tool.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use clap::{Args, Subcommand};
use javenv_core::{ParseError, Tool, Version, VersionReq};
use javenv_env::Installed;
use javenv_fetch::{Artifact, adoptium::VENDOR};
use serde_json::json;

use crate::{
    Session,
    catalog::{Available, Catalog, Query, known_lts},
    project::{self, VersionOptions},
    warn_if_stale,
};

#[derive(Subcommand)]
pub enum VersionCommand<V: Version> {
    /// Install versions
    Install {
        /// For example 21, 3.9, ">=17,<22" or latest [default: the newest version,
        /// or the newest LTS for Java]
        #[arg(value_name = "VERSION", value_parser = parse::<V>)]
        versions: Vec<VersionReq<V>>,
    },
    /// List available and installed versions
    List(ListArgs<V>),
    /// Remove installed versions
    Uninstall {
        #[arg(value_name = "VERSION", required = true, value_parser = parse::<V>)]
        versions: Vec<VersionReq<V>>,
    },
}

#[derive(Args)]
pub struct ListArgs<V: Version> {
    /// Only versions that satisfy this requirement
    #[arg(value_parser = parse::<V>)]
    version: Option<VersionReq<V>>,
    /// Only installed versions, without using the network
    #[arg(long)]
    installed: bool,
    /// Every version instead of the newest of each line
    #[arg(long)]
    all: bool,
    /// Include pre-releases
    #[arg(long)]
    pre: bool,
    /// Print JSON
    #[arg(long)]
    json: bool,
}

pub fn parse<V: Version>(text: &str) -> Result<VersionReq<V>, ParseError> {
    text.parse()
}

pub async fn run<C: Catalog>(
    session: &Session,
    tool: Tool,
    catalog: C,
    command: VersionCommand<C::Version>,
) -> Result<()> {
    match command {
        VersionCommand::Install { mut versions } => {
            if versions.is_empty() {
                versions.push(C::DEFAULT.parse()?);
            }
            for version in &versions {
                install(session, tool, &catalog, version).await?;
            }
            Ok(())
        }
        VersionCommand::List(args) => list(session, tool, &catalog, &args).await,
        VersionCommand::Uninstall { versions } => {
            for version in &versions {
                uninstall(session, tool, version)?;
            }
            Ok(())
        }
    }
}

pub async fn install<C: Catalog>(
    session: &Session,
    tool: Tool,
    catalog: &C,
    req: &VersionReq<C::Version>,
) -> Result<()> {
    let Some((version, artifact)) = catalog.newest(session, req).await? else {
        return Err(not_found(session, tool, catalog, req).await?);
    };
    warn_if_stale(session);
    install_file(session, tool, &version, &artifact).await
}

/// Explains that no version satisfies `req`.
pub async fn not_found<C: Catalog>(
    session: &Session,
    tool: Tool,
    catalog: &C,
    req: &VersionReq<C::Version>,
) -> Result<anyhow::Error> {
    let place = if tool.is_java() {
        format!(" for {}", session.platform)
    } else {
        String::new()
    };
    let advice = match catalog.advice(session, req).await? {
        Some(advice) => format!(", {advice}"),
        None => format!("; see `jv {} list`", tool.id()),
    };
    Ok(anyhow!("there is no {tool} {req}{place}{advice}"))
}

pub async fn install_file(
    session: &Session,
    tool: Tool,
    version: &impl Version,
    artifact: &Artifact,
) -> Result<()> {
    session.ui.status(&format!("Installing {tool} {version}"));
    let result = session
        .store
        .install(&session.client, tool, version, artifact, &session.ui)
        .await;
    session.ui.finish();
    let outcome = result?;
    let verb = if outcome.already_installed {
        "Already installed:"
    } else {
        "Installed"
    };
    let path = outcome.path.display();
    session
        .ui
        .status(&format!("{verb} {tool} {version} at {path}"));
    Ok(())
}

fn uninstall<V: Version>(session: &Session, tool: Tool, req: &VersionReq<V>) -> Result<()> {
    let mut matching = session.store.installed::<V>(tool)?;
    let lts = known_lts(tool);
    matching.retain(|i| req.matches(&i.version, &lts));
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

async fn list<C: Catalog>(
    session: &Session,
    tool: Tool,
    catalog: &C,
    args: &ListArgs<C::Version>,
) -> Result<()> {
    let installed = session.store.installed::<C::Version>(tool)?;
    let req = args.version.as_ref();
    let pre = args.pre || req.is_some_and(VersionReq::is_prerelease);
    let available = if args.installed {
        Available {
            versions: Vec::new(),
            lts: known_lts(tool),
        }
    } else {
        let query = Query {
            req,
            all: args.all || req.is_some(),
            pre,
        };
        let available = catalog.available(session, &query).await?;
        warn_if_stale(session);
        available
    };
    let lts = available.lts;

    // With `--pre`, a requirement such as `28` also shows its pre-releases.
    let wanted = |version: &C::Version| {
        req.is_none_or(|req| {
            req.matches(version, &lts) || (args.pre && req.matches_ignoring_prerelease(version))
        })
    };
    let mut rows: BTreeMap<C::Version, Option<&Installed<C::Version>>> = available
        .versions
        .into_iter()
        .filter(|version| (pre || !version.is_prerelease()) && wanted(version))
        .map(|version| (version, None))
        .collect();
    if !args.all && req.is_none() {
        let mut newest = BTreeMap::new();
        for version in rows.into_keys() {
            let mut line = version.numbers().to_vec();
            line.resize(catalog.line_length(), 0);
            // Later versions replace earlier ones.
            newest.insert((line, version.is_prerelease()), version);
        }
        rows = newest
            .into_values()
            .map(|version| (version, None))
            .collect();
    }
    for item in installed.iter().filter(|item| wanted(&item.version)) {
        rows.insert(item.version.clone(), Some(item));
    }

    // A broken project file should not prevent looking at versions.
    let project = project::load_locked(session, VersionOptions::default());
    let project = project
        .inspect_err(|error| session.ui.warn(&error.to_string()))
        .ok();
    let choice = project.as_ref().and_then(|p| catalog.choice(p));
    let in_use = choice.and_then(|choice| {
        let version = installed
            .iter()
            .map(|i| &i.version)
            .find(|version| choice.req.matches(version, &lts))?;
        Some((version, choice.origin.to_string()))
    });
    let origin = |version: &C::Version| {
        let (_, origin) = in_use.as_ref().filter(|(used, _)| *used == version)?;
        Some(origin.as_str())
    };

    if args.json {
        let rows: Vec<_> = rows
            .iter()
            .rev()
            .map(|(version, installed)| {
                let mut row = json!({
                    "version": version.to_string(),
                    "prerelease": version.is_prerelease(),
                    "installed": installed.is_some(),
                    "path": installed.map(|i| &i.path),
                    "in_use": origin(version),
                });
                if tool.is_java() {
                    row["vendor"] = json!(VENDOR);
                    row["lts"] = json!(lts.contains(&version.major()));
                }
                row
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if rows.is_empty() {
        session.ui.status(&format!("No {tool} found"));
    }
    for (version, installed) in rows.iter().rev() {
        let mut place = installed.map_or("-".into(), |i| i.path.display().to_string());
        if let Some(origin) = origin(version) {
            place += &format!(" (in use, chosen by {origin})");
        }
        let version_text = version.to_string();
        if tool.is_java() {
            let is_lts = lts.contains(&version.major());
            let label = if is_lts { "lts" } else { "" };
            println!("{version_text:<22} {label:<4} {place}");
        } else {
            println!("{version_text:<22} {place}");
        }
    }
    Ok(())
}
