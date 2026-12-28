use std::{
    fs::{self, File},
    io::{self, BufReader, Read, Seek},
    path::{Component, Path, PathBuf},
};

use flate2::read::GzDecoder;
use tar::EntryType;
use zip::ZipArchive;

use crate::Error;

/// Extracts a `.zip` or `.tar.gz` into `dest`, without its top-level folder.
///
/// `name` is the original file name, which tells the format. Nothing is ever
/// written outside `dest`.
pub fn extract(archive: &Path, name: &str, dest: &Path) -> Result<(), Error> {
    let file = BufReader::new(File::open(archive).map_err(Error::io(archive))?);
    fs::create_dir_all(dest).map_err(Error::io(dest))?;
    if name.ends_with(".zip") {
        extract_zip(file, dest)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        extract_tar(GzDecoder::new(file), dest)
    } else {
        Err(Error::Archive(name.to_owned()))
    }
}

fn extract_zip(file: impl Read + Seek, dest: &Path) -> Result<(), Error> {
    let bad = |error: zip::result::ZipError| Error::Archive(error.to_string());
    let mut archive = ZipArchive::new(file).map_err(bad)?;
    let mut links = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(bad)?;
        let name = entry.name().map_err(bad)?.to_string();
        let Some(relative) = inner_path(Path::new(&name))? else {
            continue;
        };
        let path = dest.join(&relative);
        if entry.is_symlink() {
            let mut target = String::new();
            entry
                .read_to_string(&mut target)
                .map_err(|e| Error::Archive(e.to_string()))?;
            links.push((relative, PathBuf::from(target), EntryType::Symlink));
        } else if entry.is_dir() {
            fs::create_dir_all(&path).map_err(Error::io(&path))?;
        } else {
            let mode = entry.unix_mode();
            write_file(&mut entry, &path, mode)?;
        }
    }
    create_links(dest, links)
}

fn extract_tar(reader: impl Read, dest: &Path) -> Result<(), Error> {
    let bad = |error: io::Error| Error::Archive(error.to_string());
    let mut links = Vec::new();
    for entry in tar::Archive::new(reader).entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        let name = entry.path().map_err(bad)?.into_owned();
        let kind = entry.header().entry_type();
        if kind == EntryType::XGlobalHeader {
            continue;
        }
        let Some(relative) = inner_path(&name)? else {
            continue;
        };
        let path = dest.join(&relative);
        match kind {
            EntryType::Directory => fs::create_dir_all(&path).map_err(Error::io(&path))?,
            EntryType::Regular | EntryType::Continuous => {
                let mode = entry.header().mode().ok();
                write_file(&mut entry, &path, mode)?;
            }
            EntryType::Link | EntryType::Symlink => {
                let target = entry.link_name().map_err(bad)?.unwrap_or_default();
                links.push((relative, target.into_owned(), kind));
            }
            _ => {
                let name = name.display();
                return Err(Error::Archive(format!("`{name}` is not a regular file")));
            }
        }
    }
    create_links(dest, links)
}

/// Links are created last, so that no file is ever written through one.
fn create_links(dest: &Path, links: Vec<(PathBuf, PathBuf, EntryType)>) -> Result<(), Error> {
    for (relative, target, kind) in links {
        create_link(dest, &relative, &target, kind)?;
    }
    Ok(())
}

/// The path without the archive's top-level folder, or `None` for that folder.
fn inner_path(path: &Path) -> Result<Option<PathBuf>, Error> {
    let unsafe_path = || Error::UnsafePath(path.display().to_string());
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            // On Windows, `a:b` would write to an alternate data stream.
            Component::Normal(part) if !cfg!(windows) || !part.to_string_lossy().contains(':') => {
                parts.push(part);
            }
            _ => return Err(unsafe_path()),
        }
    }
    Ok((parts.len() > 1).then(|| parts[1..].iter().collect()))
}

fn create_parent(path: &Path) -> Result<(), Error> {
    match path.parent() {
        Some(parent) => fs::create_dir_all(parent).map_err(Error::io(parent)),
        None => Ok(()),
    }
}

fn write_file(reader: &mut impl Read, path: &Path, mode: Option<u32>) -> Result<(), Error> {
    create_parent(path)?;
    let mut file = File::create(path).map_err(Error::io(path))?;
    io::copy(reader, &mut file).map_err(Error::io(path))?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        // The owner can always write, so that uninstalling works.
        let permissions = fs::Permissions::from_mode((mode & 0o755) | 0o600);
        file.set_permissions(permissions).map_err(Error::io(path))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}

fn create_link(dest: &Path, link: &Path, target: &Path, kind: EntryType) -> Result<(), Error> {
    let unsafe_link = || Error::UnsafePath(format!("{} -> {}", link.display(), target.display()));
    let path = dest.join(link);
    create_parent(&path)?;

    // The folder must be a real one, not reached through an earlier link.
    let parent = link.parent().unwrap_or(Path::new(""));
    let root = fs::canonicalize(dest).map_err(Error::io(dest))?;
    let real_parent = fs::canonicalize(dest.join(parent)).map_err(Error::io(&path))?;
    if real_parent != root.join(parent) {
        return Err(unsafe_link());
    }
    if kind == EntryType::Link {
        let source = dest.join(inner_path(target)?.ok_or_else(unsafe_link)?);
        let real_source = fs::canonicalize(&source).map_err(Error::io(&source))?;
        if !real_source.starts_with(&root) {
            return Err(unsafe_link());
        }
        return fs::hard_link(&real_source, &path).map_err(Error::io(&path));
    }
    let mut depth = parent.components().count();
    for component in target.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(_) => depth += 1,
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return Err(unsafe_link()),
        }
    }
    symlink(target, &path).map_err(Error::io(&path))
}

#[cfg(unix)]
fn symlink(target: &Path, path: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

/// Creating links needs special rights on Windows, where JDKs come as zip files
/// without any.
#[cfg(not(unix))]
fn symlink(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};
    use tempfile::TempDir;
    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;

    enum Item<'a> {
        File(&'a str),
        Link(&'a str, &'a str),
    }

    fn tar(items: &[Item]) -> (TempDir, Result<(), Error>) {
        let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for item in items {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o755);
            let name = match item {
                Item::File(name) => {
                    header.set_size(4);
                    name
                }
                Item::Link(name, target) => {
                    header.set_entry_type(EntryType::Symlink);
                    header.set_size(0);
                    header.set_link_name(target).unwrap();
                    name
                }
            };
            // Written directly because the builder refuses unsafe names.
            header.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_cksum();
            let data: &[u8] = if matches!(item, Item::File(_)) {
                b"data"
            } else {
                b""
            };
            builder.append(&header, data).unwrap();
        }
        run("a.tar.gz", &builder.into_inner().unwrap().finish().unwrap())
    }

    fn zip(names: &[&str]) -> (TempDir, Result<(), Error>) {
        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        for name in names {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"data").unwrap();
        }
        run("a.zip", writer.finish().unwrap().get_ref())
    }

    fn run(name: &str, bytes: &[u8]) -> (TempDir, Result<(), Error>) {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("archive");
        fs::write(&archive, bytes).unwrap();
        let result = extract(&archive, name, &dir.path().join("out"));
        (dir, result)
    }

    #[test]
    fn removes_the_top_level_folder() {
        for (dir, result) in [
            tar(&[
                Item::File("jdk-21/bin/java"),
                Item::File("./jdk-21/release"),
            ]),
            zip(&["jdk-21/bin/java", "jdk-21/release"]),
        ] {
            result.unwrap();
            assert_eq!(fs::read(dir.path().join("out/bin/java")).unwrap(), b"data");
            assert!(dir.path().join("out/release").is_file());
        }
    }

    #[test]
    fn rejects_paths_outside_the_destination() {
        let mut names = vec!["jdk/../../evil", "../evil", "/evil", "jdk/a/../../../evil"];
        if cfg!(windows) {
            names.extend(["jdk\\..\\..\\evil", "C:\\evil", "jdk/file:stream"]);
        }
        for name in names {
            for (dir, result) in [tar(&[Item::File(name)]), zip(&[name])] {
                assert!(
                    matches!(result, Err(Error::UnsafePath(_))),
                    "{name}: {result:?}"
                );
                assert!(!dir.path().join("evil").exists(), "{name}");
            }
        }
    }

    #[test]
    fn rejects_links_outside_the_destination() {
        for target in ["../../evil", "/etc/passwd", "a/../../../evil"] {
            let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
            let options = SimpleFileOptions::default();
            writer.add_symlink("jdk/lib/link", target, options).unwrap();
            let zip = run("a.zip", writer.finish().unwrap().get_ref());
            for (_dir, result) in [tar(&[Item::Link("jdk/lib/link", target)]), zip] {
                assert!(
                    matches!(result, Err(Error::UnsafePath(_))),
                    "{target}: {result:?}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn keeps_links_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, result) = tar(&[
            Item::Link("jdk/legal/b/LICENSE", "../a/LICENSE"),
            Item::File("jdk/legal/a/LICENSE"),
            Item::File("jdk/bin/java"),
        ]);
        result.unwrap();
        let out = dir.path().join("out");
        assert_eq!(fs::read(out.join("legal/b/LICENSE")).unwrap(), b"data");
        let mode = fs::metadata(out.join("bin/java"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_links_created_through_other_links() {
        let (_dir, result) = tar(&[
            Item::File("jdk/x/y/file"),
            Item::Link("jdk/x/y/up", "../.."),
            Item::Link("jdk/x/y/up/escape", "../../evil"),
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn rejects_damaged_and_unknown_archives() {
        for name in ["a.zip", "a.tar.gz", "a.msi"] {
            assert!(
                matches!(run(name, b"nonsense").1, Err(Error::Archive(_))),
                "{name}"
            );
        }
    }
}
