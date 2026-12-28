use std::path::{Path, PathBuf};

use crate::{Error, Home};

/// The user's own part of `PATH`, which new terminals receive.
///
/// It is only changed on Windows. Other systems have no single place for it, and
/// people arrange the files of their shells as they like.
pub struct UserPath {
    #[cfg_attr(not(windows), allow(dead_code))]
    backup: PathBuf,
}

impl UserPath {
    pub fn new(home: &Home) -> Self {
        Self {
            backup: home.bin().with_file_name("path-backup.txt"),
        }
    }
}

#[cfg(not(windows))]
impl UserPath {
    /// Returns `false`: the user has to do it.
    pub fn add(&self, _: &Path) -> Result<bool, Error> {
        Ok(false)
    }

    pub fn remove(&self, _: &Path) -> Result<bool, Error> {
        Ok(false)
    }

    /// `None`, as it cannot be known.
    pub fn contains(&self, _: &Path) -> Option<bool> {
        None
    }
}

#[cfg(windows)]
mod windows {
    use std::{env, fs, io};

    use windows_registry::{CURRENT_USER, Key, Type};

    use super::*;
    use crate::{disk::create_dir, is_same};

    const NAME: &str = "Path";

    fn checked<T>(result: windows_registry::Result<T>) -> Result<T, Error> {
        result.map_err(|error| Error::Io {
            path: "HKEY_CURRENT_USER\\Environment".into(),
            source: io::Error::from_raw_os_error(error.code().0),
        })
    }

    impl UserPath {
        fn key(&self) -> Result<Key, Error> {
            // Tests use another key, so that they never touch the real one.
            let name = env::var("JV_TEST_REGISTRY_KEY").unwrap_or_else(|_| "Environment".into());
            checked(CURRENT_USER.create(name))
        }

        /// The value as it is, with references such as `%USERPROFILE%`.
        fn read(&self) -> Result<(Key, String, Type), Error> {
            let key = self.key()?;
            // Only a list without the value means that there is none. After any error,
            // writing would replace a value that is there.
            let mut names = checked(key.values())?.map(|(name, _)| name);
            if !names.any(|name| name.eq_ignore_ascii_case(NAME)) {
                return Ok((key, String::new(), Type::ExpandString));
            }
            let value = checked(key.get_value(NAME))?;
            let kind = value.ty();
            let text = checked(String::try_from(value))?;
            Ok((key, text, kind))
        }

        /// Puts `dir` first. Returns whether that is so now.
        pub fn add(&self, dir: &Path) -> Result<bool, Error> {
            let (key, old, kind) = self.read()?;
            if entries(&old).any(|entry| is_entry(entry, dir)) {
                return Ok(true);
            }
            let dir = dir.display();
            let new = match old.as_str() {
                "" => dir.to_string(),
                old => format!("{dir};{old}"),
            };
            self.write(&key, &old, &new, kind)?;
            Ok(true)
        }

        /// Returns whether `dir` was there.
        pub fn remove(&self, dir: &Path) -> Result<bool, Error> {
            let (key, old, kind) = self.read()?;
            let kept: Vec<_> = entries(&old).filter(|e| !is_entry(e, dir)).collect();
            if kept.len() == entries(&old).count() {
                return Ok(false);
            }
            self.write(&key, &old, &kept.join(";"), kind)?;
            Ok(true)
        }

        pub fn contains(&self, dir: &Path) -> Option<bool> {
            let (_, text, _) = self.read().ok()?;
            Some(entries(&text).any(|entry| is_entry(entry, dir)))
        }

        fn write(&self, key: &Key, old: &str, new: &str, kind: Type) -> Result<(), Error> {
            create_dir(self.backup.parent().unwrap_or(&self.backup))?;
            fs::write(&self.backup, old).map_err(Error::io(&self.backup))?;
            // Keeping the kind matters: with the wrong one, references in other
            // entries would stop working.
            checked(match kind {
                Type::String => key.set_string(NAME, new),
                _ => key.set_expand_string(NAME, new),
            })?;
            announce();
            Ok(())
        }
    }

    fn entries(path: &str) -> impl Iterator<Item = &str> {
        path.split(';').filter(|entry| !entry.is_empty())
    }

    fn is_entry(entry: &str, dir: &Path) -> bool {
        let entry = entry.trim_matches('"').trim_end_matches('\\');
        dir.to_str()
            .is_some_and(|dir| dir.eq_ignore_ascii_case(entry))
            || is_same(Path::new(entry), dir)
    }

    /// Tells running programs, so that new terminals see the change.
    #[allow(unsafe_code)]
    fn announce() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
        };
        let area: Vec<u16> = "Environment\0".encode_utf16().collect();
        // SAFETY: `area` ends with a zero and outlives the call, which waits for
        // the receivers at most as long as given. The result is not needed.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                area.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                std::ptr::null_mut(),
            );
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn changes_only_its_own_entry() {
            let name = format!("Software\\jv-test-{}", std::process::id());
            // No other test of this crate reads this variable.
            #[allow(unsafe_code)]
            unsafe {
                env::set_var("JV_TEST_REGISTRY_KEY", &name);
            }
            let dir = tempfile::tempdir().unwrap();
            let home = Home::new(dir.path());
            let path = UserPath::new(&home);
            let bin = home.bin();
            let read = || path.read().unwrap();

            // Nothing there yet.
            assert_eq!(path.contains(&bin), Some(false));
            assert!(path.add(&bin).unwrap());
            assert_eq!(read().1, bin.to_str().unwrap());
            assert!(path.remove(&bin).unwrap());

            for (kind, old) in [
                (Type::ExpandString, "%USERPROFILE%\\tools;C:\\x y;;D:\\z"),
                (Type::String, "C:\\only"),
            ] {
                let key = path.key().unwrap();
                match kind {
                    Type::String => key.set_string(NAME, old).unwrap(),
                    _ => key.set_expand_string(NAME, old).unwrap(),
                }
                path.add(&bin).unwrap();
                path.add(&bin).unwrap();
                assert_eq!(path.contains(&bin), Some(true));
                let (_, text, now) = read();
                assert_eq!(text, format!("{};{old}", bin.display()));
                assert_eq!(now, kind);
                assert_eq!(fs::read_to_string(&path.backup).unwrap(), old);
                assert!(path.remove(&bin).unwrap());
                assert!(!path.remove(&bin).unwrap());
                let (_, text, now) = read();
                assert_eq!(text, old.replace(";;", ";"));
                assert_eq!(now, kind);
            }
            CURRENT_USER.remove_tree(&name).unwrap();
        }
    }
}
