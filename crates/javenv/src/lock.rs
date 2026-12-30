//! Keeps `jv.lock` in agreement with the project.

use std::{collections::BTreeMap, fs, path::Path};

use anyhow::{Context, Result, bail};
use javenv_core::{Lock, LockedFile, LockedTool, Platform, Project, Request, Tool, VersionReq};
use javenv_fetch::Artifact;

use crate::{
    Session,
    catalog::{BuildTool, Catalog, Java},
    versions::not_found,
    warn_if_stale,
};

/// Makes `project` use the exact versions in its lock, after updating the lock if
/// the project has changed. Returns `None` for projects without one, unless
/// `create` is set.
pub async fn update(
    session: &Session,
    project: &mut Project,
    create: bool,
) -> Result<Option<Lock>> {
    let Some(root) = &project.root else {
        if create || session.locked {
            bail!(
                "there is no {} here; create one with `jv init`",
                Project::FILE
            );
        }
        return Ok(None);
    };
    let path = root.join(Lock::FILE);
    let current = Lock::read(&path)?;
    let requests = project.lockable();
    let lock = match current {
        Some(lock) if lock.covers(&requests) => lock,
        Some(_) if session.locked => bail!(
            "{} does not match the project; update it with `jv lock`",
            path.display()
        ),
        None if session.locked => {
            bail!("{} is missing; create it with `jv lock`", path.display())
        }
        None if !create => return Ok(None),
        current => {
            let lock = resolve(session, &requests, current.as_ref()).await?;
            save(session, &path, &lock)?;
            lock
        }
    };
    project.apply(&lock);
    Ok(Some(lock))
}

/// `jv lock`: also looks for newer versions if `upgrade` is set.
pub async fn run(session: &Session, project: &mut Project, upgrade: bool) -> Result<()> {
    if upgrade
        && !session.locked
        && let Some(root) = &project.root
    {
        let lock = resolve(session, &project.lockable(), None).await?;
        save(session, &root.join(Lock::FILE), &lock)?;
    }
    let java = project.java.as_ref();
    if !java.is_some_and(|choice| project.is_shared(&choice.origin)) {
        session.ui.warn(
            "the project does not choose a Java, so it is not locked; \
             choose one with `jv use jdk@21`",
        );
    }
    let lock = update(session, project, true).await?;
    for tool in lock.iter().flat_map(|lock| &lock.tools) {
        let (name, request) = (&tool.name, &tool.request);
        let vendor = tool
            .vendor
            .as_ref()
            .map_or(String::new(), |v| format!(" ({v})"));
        println!(
            "{:<22} {}{vendor}",
            format!("{name}@{request}"),
            tool.version
        );
    }
    Ok(())
}

/// Finds the files for `requests`, keeping what is still valid in `current`.
async fn resolve(session: &Session, requests: &[Request], current: Option<&Lock>) -> Result<Lock> {
    let mut tools = Vec::new();
    for request in requests {
        if let Some(entry) = current.and_then(|lock| lock.find(request)) {
            tools.push(entry.clone());
            continue;
        }
        tools.push(match request {
            Request::Java(tool, req) => entry(session, *tool, &Java(*tool), req).await?,
            Request::Tool(tool, req) => entry(session, *tool, &BuildTool(*tool), req).await?,
        });
    }
    warn_if_stale(session);
    Ok(Lock::new(tools))
}

async fn entry<C: Catalog>(
    session: &Session,
    tool: Tool,
    catalog: &C,
    req: &VersionReq<C::Version>,
) -> Result<LockedTool> {
    session.ui.status(&format!("Locking {tool} {req}"));
    let Some((version, files)) = catalog.files(session, req).await? else {
        return Err(not_found(session, tool, catalog, req).await?);
    };
    if let Some((_, file)) = files
        .iter()
        .find(|(p, f)| !catalog.is_official(p, &version, &f.url))
    {
        bail!(
            "{tool} {version} is published at an unexpected address: {}",
            file.url
        );
    }
    let missing: Vec<_> = Platform::all()
        .map(|platform| platform.to_string())
        .filter(|name| !files.contains_key(LockedTool::ANY) && !files.contains_key(name))
        .collect();
    if !missing.is_empty() {
        session.ui.status(&format!(
            "{tool} {version} does not exist for {}",
            missing.join(", ")
        ));
    }
    let file = |artifact: Artifact| LockedFile {
        url: artifact.url,
        checksum: artifact.checksum.to_string(),
    };
    Ok(LockedTool {
        name: tool.id().to_owned(),
        vendor: LockedTool::vendor_of(tool).map(str::to_owned),
        request: req.to_string(),
        version: version.to_string(),
        files: files
            .into_iter()
            .map(|(platform, artifact)| (platform, file(artifact)))
            .collect::<BTreeMap<_, _>>(),
    })
}

fn save(session: &Session, path: &Path, lock: &Lock) -> Result<()> {
    if !lock.differs_from(path) {
        return Ok(());
    }
    let temporary = path.with_extension(format!("lock.{}.tmp", std::process::id()));
    fs::write(&temporary, lock.to_string())
        .and_then(|()| fs::rename(&temporary, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&temporary);
        })
        .with_context(|| format!("could not write {}", path.display()))?;
    session.ui.status(&format!("Updated {}", path.display()));
    Ok(())
}

/// The locked file for `req`, if that names a version in the lock.
///
/// Locks come with projects, and installations are shared between projects. So
/// that nobody can pass off another file as this version, its address must be the
/// one where the version is published.
pub fn find<C: Catalog>(
    session: &Session,
    lock: Option<&Lock>,
    tool: Tool,
    catalog: &C,
    req: &VersionReq<C::Version>,
) -> Result<Option<(C::Version, Artifact)>> {
    if !req.is_exact() {
        return Ok(None);
    }
    let entries = lock.iter().flat_map(|lock| &lock.tools);
    let mut entries = entries
        .filter(|entry| entry.is_for(tool))
        .filter_map(|entry| {
            let version: C::Version = entry.version.parse().ok()?;
            req.matches(&version, &[]).then_some((entry, version))
        });
    let Some((entry, version)) = entries.next() else {
        return Ok(None);
    };
    let Some((platform, file)) = entry.file(session.platform) else {
        bail!(
            "{} has no {tool} {version} for {}; look for a newer version with `jv lock --upgrade`",
            Lock::FILE,
            session.platform
        );
    };
    let invalid = |reason| format!("{} is not valid: {reason} for {tool} {version}", Lock::FILE);
    if !catalog.is_official(platform, &version, &file.url) {
        bail!("{}: {}", invalid("unexpected address"), file.url);
    }
    let checksum = file.checksum.parse().ok();
    let checksum = checksum.with_context(|| invalid("wrong checksum format"))?;
    let file_name = file.url.rsplit('/').next().unwrap_or_default().to_owned();
    let artifact = Artifact {
        url: file.url.clone(),
        file_name,
        checksum,
    };
    Ok(Some((version, artifact)))
}
