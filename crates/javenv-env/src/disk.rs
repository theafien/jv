use std::{
    fs::{self, File, TryLockError},
    io,
    path::Path,
    thread,
    time::Duration,
};

use crate::{Error, Home, Reporter};

#[derive(Clone, Copy)]
pub enum LockKind {
    Shared,
    Exclusive,
}

/// Waits until no other `jv` holds the lock `key`. Dropping the file releases it.
pub fn lock(
    home: &Home,
    key: &str,
    kind: LockKind,
    reporter: &dyn Reporter,
) -> Result<File, Error> {
    let dir = home.locks();
    create_dir(&dir)?;
    let path = dir.join(format!("{key}.lock"));
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(Error::io(&path))?;
    let attempt = match kind {
        LockKind::Shared => file.try_lock_shared(),
        LockKind::Exclusive => file.try_lock(),
    };
    match attempt {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => {
            reporter.waiting();
            match kind {
                LockKind::Shared => file.lock_shared(),
                LockKind::Exclusive => file.lock(),
            }
        }
        Err(TryLockError::Error(error)) => Err(error),
    }
    .map_err(Error::io(&path))?;
    Ok(file)
}

pub fn create_dir(path: &Path) -> Result<(), Error> {
    fs::create_dir_all(path).map_err(Error::io(path))
}

pub fn remove_dir(path: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::io(path)(error)),
        _ => Ok(()),
    }
}

/// Antivirus programs on Windows briefly hold files that were just written.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut delay = Duration::from_millis(50);
    loop {
        match fs::rename(from, to) {
            Err(error)
                if cfg!(windows)
                    && error.kind() == io::ErrorKind::PermissionDenied
                    && delay < Duration::from_secs(2) =>
            {
                thread::sleep(delay);
                delay *= 2;
            }
            result => return result,
        }
    }
}

pub fn size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(metadata) if metadata.is_dir() => size(&entry.path()),
            Ok(metadata) => metadata.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Removes an installation completely, or not at all if it is in use.
pub fn remove_installed(dir: &Path, trash: &Path) -> Result<(), Error> {
    if let Some(parent) = trash.parent() {
        create_dir(parent)?;
    }
    remove_dir(trash)?;
    // Moving fails as a whole when a file is open; deleting would not.
    rename(dir, trash).map_err(Error::in_use(dir))?;
    remove_dir(trash)
}
