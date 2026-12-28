use std::{
    collections::BTreeMap,
    env,
    io::{self, IsTerminal, Write},
};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use javenv_env::{AndroidSdk, InstalledPackage};
use javenv_fetch::android::{DEFAULT_URL, Index, License, Package, Revision};
use serde_json::json;

use crate::{Session, warn_if_stale};

const TERMS: &str = "https://developer.android.com/studio/terms";

#[derive(Subcommand)]
pub enum AndroidCommand {
    /// Install or update packages
    Install {
        /// An API level such as 36, which includes the build and platform tools,
        /// or package names such as "ndk;28.2.13676358" [default: newest API level]
        packages: Vec<String>,
        /// Allow preview packages
        #[arg(long)]
        pre: bool,
        /// Accept the licenses of the packages without asking
        #[arg(long)]
        accept_licenses: bool,
    },
    /// List available and installed packages
    List(ListArgs),
    /// Remove installed packages
    Uninstall {
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// Print the location of the SDK, for `ANDROID_HOME`
    Dir,
}

#[derive(Args)]
pub struct ListArgs {
    /// Only packages whose name starts with this, such as ndk
    filter: Option<String>,
    /// Only installed packages, without using the network
    #[arg(long)]
    installed: bool,
    /// Every package, instead of the newest of each kind
    #[arg(long)]
    all: bool,
    /// Include preview packages
    #[arg(long)]
    pre: bool,
    /// Print JSON
    #[arg(long)]
    json: bool,
}

pub async fn run(session: &Session, command: AndroidCommand) -> Result<()> {
    let sdk = AndroidSdk::new(session.home.clone());
    match command {
        AndroidCommand::Install {
            packages,
            pre,
            accept_licenses,
        } => install(session, &sdk, &packages, pre, accept_licenses).await,
        AndroidCommand::List(args) => list(session, &sdk, &args).await,
        AndroidCommand::Uninstall { packages } => uninstall(session, &sdk, &packages),
        AndroidCommand::Dir => {
            println!("{}", sdk.root().display());
            Ok(())
        }
    }
}

async fn index(session: &Session) -> Result<Index> {
    let url = env::var("JV_ANDROID_URL").unwrap_or_else(|_| DEFAULT_URL.to_owned());
    let index = Index::fetch(&session.client, &url, session.platform).await?;
    warn_if_stale(session);
    Ok(index)
}

fn is_api_level(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

async fn install(
    session: &Session,
    sdk: &AndroidSdk,
    names: &[String],
    pre: bool,
    accept: bool,
) -> Result<()> {
    let index = index(session).await?;
    let mut wanted = Vec::new();
    if names.is_empty() {
        wanted.extend(
            index
                .for_api(None)
                .context("the package index is incomplete")?,
        );
    }
    for name in names {
        if is_api_level(name) {
            let packages = index.for_api(Some(name));
            wanted.extend(packages.with_context(|| {
                format!("there is no Android API level {name}; see `jv android list platforms`")
            })?);
        } else {
            wanted.push(index.find(name, pre).with_context(|| {
                let hint = if index.find(name, true).is_some() {
                    "it is a preview: add --pre"
                } else {
                    "see `jv android list --all`"
                };
                format!(
                    "there is no package `{name}` for {}; {hint}",
                    session.platform
                )
            })?);
        }
    }
    let packages = index
        .with_dependencies(wanted, pre)
        .map_err(|id| anyhow::anyhow!("a package needs `{id}`, which is not available"))?;

    let installed = sdk.installed()?;
    let is_current = |package: &&Package| {
        installed
            .iter()
            .any(|i| i.id == package.id && i.revision >= package.revision)
    };
    let (current, missing): (Vec<_>, Vec<_>) = packages.into_iter().partition(is_current);
    for package in current {
        session
            .ui
            .status(&format!("Already installed: {}", package.id));
    }

    // Ask about every license first, so that nothing is left half done.
    let mut licenses = BTreeMap::new();
    for id in missing.iter().filter_map(|p| p.license.as_ref()) {
        let license = index.licenses.get(id);
        licenses.insert(
            id,
            license.with_context(|| format!("the text of `{id}` is missing"))?,
        );
    }
    for license in licenses
        .values()
        .filter(|license| !sdk.is_accepted(license))
    {
        if !accept {
            ask(license)?;
        }
        sdk.accept(license)?;
    }

    for package in missing {
        let (id, revision) = (&package.id, &package.revision);
        session
            .ui
            .status(&format!("Installing {id} (revision {revision})"));
        let license = package.license.as_ref().and_then(|id| licenses.get(id));
        let result = sdk
            .install(&session.client, package, license.copied(), &session.ui)
            .await;
        session.ui.finish();
        result?;
    }
    let root = sdk.root();
    session
        .ui
        .status(&format!("Android SDK ready at {}", root.display()));
    Ok(())
}

/// Shows the license and only returns if the user accepts it.
fn ask(license: &License) -> Result<()> {
    let id = &license.id;
    if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        bail!(
            "these packages require accepting the license `{id}`; run this in a terminal, \
             or read it at {TERMS} and add --accept-licenses"
        );
    }
    eprintln!("{}\n", license.text.trim());
    eprint!("Do you accept the license `{id}`? [y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        bail!("the license was not accepted, so nothing was installed");
    }
    Ok(())
}

fn uninstall(session: &Session, sdk: &AndroidSdk, names: &[String]) -> Result<()> {
    let installed = sdk.installed()?;
    // Check every name first, so that a typo does not stop halfway.
    let packages = names
        .iter()
        .map(|name| {
            installed
                .iter()
                .find(|package| package.id == *name)
                .with_context(|| {
                    format!("`{name}` is not installed; see `jv android list --installed`")
                })
        })
        .collect::<Result<Vec<_>>>()?;
    for package in packages {
        sdk.uninstall(package, &session.ui)?;
        session.ui.status(&format!("Removed {}", package.id));
    }
    Ok(())
}

struct Row<'a> {
    revision: Revision,
    installed: Option<&'a InstalledPackage>,
}

async fn list(session: &Session, sdk: &AndroidSdk, args: &ListArgs) -> Result<()> {
    let installed = sdk.installed()?;
    let wanted = |id: &str| {
        args.filter
            .as_ref()
            .is_none_or(|f| id.starts_with(f.as_str()))
    };
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    if !args.installed {
        let index = index(session).await?;
        let packages: Vec<_> = if args.all || args.filter.is_some() {
            let shown = |p: &&Package| (args.pre || p.stable) && (args.all || !p.obsolete);
            let packages = index.packages.iter().filter(shown);
            packages.filter(|p| wanted(&p.id)).collect()
        } else {
            index.newest_of_each_kind(args.pre)
        };
        for package in packages {
            if let Some(best) = index.find(&package.id, args.pre) {
                rows.insert(
                    package.id.clone(),
                    Row {
                        revision: best.revision.clone(),
                        installed: None,
                    },
                );
            }
        }
    }
    for package in installed.iter().filter(|package| wanted(&package.id)) {
        rows.entry(package.id.clone())
            .or_insert_with(|| Row {
                revision: package.revision.clone(),
                installed: None,
            })
            .installed = Some(package);
    }

    if args.json {
        let rows: Vec<_> = rows
            .iter()
            .map(|(id, row)| {
                json!({
                    "package": id,
                    "revision": row.revision.to_string(),
                    "installed": row.installed.map(|i| i.revision.to_string()),
                    "path": row.installed.map(|i| &i.path),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if rows.is_empty() {
        session.ui.status("No packages found");
    }
    for (id, row) in rows {
        let state = match row.installed {
            None => "-".to_owned(),
            Some(package) if package.revision < row.revision => {
                format!("installed {} (update available)", package.revision)
            }
            Some(_) => "installed".to_owned(),
        };
        println!("{id:<32} {:<14} {state}", row.revision.to_string());
    }
    Ok(())
}
