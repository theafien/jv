//! `install`, `list` and `uninstall`, which work the same for every tool.

use std::{collections::BTreeMap, path::PathBuf};

use anyhow::{Result, anyhow, bail};
use clap::{Args, Subcommand};
use javenv_core::{JavaVersion, ParseError, Tool, Vendor, Version, VersionReq};
use javenv_env::Installed;
use javenv_fetch::Artifact;
use serde_json::json;

use crate::{
    Session,
    catalog::{Available, Catalog, Java, Query, known_lts},
    project::{self, VersionOptions},
    warn_if_stale,
};

#[derive(Subcommand)]
pub enum VersionCommand<V: Version, O: Args> {
    /// Install versions
    Install {
        /// For example 21, 3.9, ">=17,<22" or latest [default: the newest version,
        /// or the newest LTS for Java]
        #[arg(value_name = "VERSION", value_parser = parse::<V>)]
        versions: Vec<VersionReq<V>>,
        #[command(flatten)]
        options: O,
    },
    /// List available and installed versions
    List {
        #[command(flatten)]
        list: ListArgs<V>,
        #[command(flatten)]
        options: O,
    },
    /// Remove installed versions
    Uninstall {
        #[arg(value_name = "VERSION", required = true, value_parser = parse::<V>)]
        versions: Vec<VersionReq<V>>,
        #[command(flatten)]
        options: O,
    },
}

/// For tools that are the same everywhere.
#[derive(Args)]
pub struct NoOptions {}

#[derive(Args)]
pub struct JavaOptions {
    /// Who builds the Java: temurin, zulu, corretto, liberica or graalvm
    /// [default: the vendor of the project, or temurin]
    #[arg(long)]
    vendor: Option<Vendor>,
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

/// Runs a command for JDKs or JREs. Without `--vendor`, commands about what is
/// installed consider all vendors.
pub async fn run_java(
    session: &Session,
    kind: Tool,
    command: VersionCommand<JavaVersion, JavaOptions>,
) -> Result<()> {
    let (options, any) = match &command {
        VersionCommand::Install { options, .. } => (options, false),
        VersionCommand::List { list, options } => (options, list.installed),
        VersionCommand::Uninstall { options, .. } => (options, true),
    };
    let vendors = match options.vendor {
        Some(vendor) => vec![vendor],
        None if any => Vendor::ALL.to_vec(),
        None => {
            let project = project::load(session, VersionOptions::default()).ok();
            let vendor = project.and_then(|project| project.java_kind.vendor());
            vec![vendor.unwrap_or_default()]
        }
    };
    let catalogs = vendors.into_iter().map(|vendor| {
        let tool = kind.with_vendor(vendor);
        (tool, Java(tool))
    });
    run(session, &catalogs.collect::<Vec<_>>(), command).await
}

pub async fn run<C: Catalog, O: Args>(
    session: &Session,
    catalogs: &[(Tool, C)],
    command: VersionCommand<C::Version, O>,
) -> Result<()> {
    match command {
        VersionCommand::Install { mut versions, .. } => {
            if versions.is_empty() {
                versions.push(C::DEFAULT.parse()?);
            }
            for version in &versions {
                for (tool, catalog) in catalogs {
                    install(session, *tool, catalog, version).await?;
                }
            }
            Ok(())
        }
        VersionCommand::List { list: args, .. } => {
            let mut rows = Vec::new();
            for (tool, catalog) in catalogs {
                rows.extend(list(session, *tool, catalog, &args).await?);
            }
            print(session, catalogs[0].0, &rows, args.json)
        }
        VersionCommand::Uninstall { versions, .. } => {
            let tools: Vec<_> = catalogs.iter().map(|(tool, _)| *tool).collect();
            for version in &versions {
                uninstall(session, &tools, version)?;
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
    install_file(session, tool, &version, &artifact, false).await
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
    replace: bool,
) -> Result<()> {
    session.ui.status(&format!("Installing {tool} {version}"));
    let result = session
        .store
        .install(
            &session.client,
            tool,
            version,
            artifact,
            replace,
            &session.ui,
        )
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

fn uninstall<V: Version>(session: &Session, tools: &[Tool], req: &VersionReq<V>) -> Result<()> {
    let mut matching = Vec::new();
    for tool in tools {
        let lts = known_lts(*tool);
        let installed = session.store.installed::<V>(*tool)?.into_iter();
        let installed = installed.filter(|i| req.matches(&i.version, &lts));
        matching.extend(installed.map(|i| (*tool, i)));
    }
    match matching.as_slice() {
        [] => bail!("no installed {} matches {req}", tools[0]),
        [(tool, installed)] => {
            session.store.uninstall(*tool, installed, &session.ui)?;
            let version = &installed.version;
            session.ui.status(&format!("Removed {tool} {version}"));
            Ok(())
        }
        [(first, _), ..] => {
            let names = matching.iter().map(|(tool, i)| match tool.vendor() {
                Some(vendor) if matching.iter().any(|(t, _)| t != first) => {
                    format!("{} --vendor {}", i.version, vendor.id())
                }
                _ => i.version.to_string(),
            });
            bail!(
                "{req} matches more than one installed {}; choose one of: {}",
                tools[0],
                names.collect::<Vec<_>>().join(", ")
            )
        }
    }
}

/// A version in the output of `list`.
struct Row {
    version: String,
    is_prerelease: bool,
    vendor: Option<Vendor>,
    is_lts: bool,
    path: Option<PathBuf>,
    /// Who chose it for this folder.
    in_use: Option<String>,
}

fn print(session: &Session, tool: Tool, rows: &[Row], json: bool) -> Result<()> {
    if json {
        let rows: Vec<_> = rows
            .iter()
            .map(|row| {
                let mut value = json!({
                    "version": row.version,
                    "prerelease": row.is_prerelease,
                    "installed": row.path.is_some(),
                    "path": row.path,
                    "in_use": row.in_use,
                });
                if let Some(vendor) = row.vendor {
                    value["vendor"] = json!(vendor.id());
                    value["lts"] = json!(row.is_lts);
                }
                value
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if rows.is_empty() {
        session.ui.status(&format!("No {tool} found"));
    }
    for row in rows {
        let path = row.path.as_ref();
        let mut place = path.map_or("-".into(), |path| path.display().to_string());
        if let Some(origin) = &row.in_use {
            place += &format!(" (in use, chosen by {origin})");
        }
        let version = &row.version;
        if let Some(vendor) = row.vendor {
            let label = if row.is_lts { "lts" } else { "" };
            println!("{version:<22} {:<8} {label:<4} {place}", vendor.id());
        } else {
            println!("{version:<22} {place}");
        }
    }
    Ok(())
}

async fn list<C: Catalog>(
    session: &Session,
    tool: Tool,
    catalog: &C,
    args: &ListArgs<C::Version>,
) -> Result<Vec<Row>> {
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

    let rows = rows.iter().rev().map(|(version, installed)| Row {
        version: version.to_string(),
        is_prerelease: version.is_prerelease(),
        vendor: tool.vendor(),
        is_lts: lts.contains(&version.major()),
        path: installed.map(|i| i.path.clone()),
        in_use: origin(version).map(str::to_owned),
    });
    Ok(rows.collect())
}
