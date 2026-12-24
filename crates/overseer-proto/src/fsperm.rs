//! Owner-only files and folders, the same call on every platform.
//!
//! On Unix a private folder is mode 0700 and a private file mode 0600. On Windows these calls change nothing: the
//! folders Overseer keeps things in (under the user's profile) are already readable only by that user and the
//! administrators, and Windows has no mode bits to set. Nothing here weakens a permission on any platform.

use std::fs::OpenOptions;
use std::io;
use std::path::Path;

/// Make a folder readable and writable by its owner only.
pub fn private_dir(path: impl AsRef<Path>) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Make a file readable and writable by its owner only.
pub fn private_file(path: impl AsRef<Path>) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Ask for a new file to be created owner-only (mode 0600 on Unix). Chain it before `.open(..)`.
pub fn create_private(opts: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts
}

/// The permission bits of a file (`mode & 0o777`), for tests that assert a file is private. `None` where the platform has
/// none (Windows) or the file cannot be read.
pub fn mode_bits(path: impl AsRef<Path>) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_dir_and_file_are_owner_only_on_unix_and_harmless_elsewhere() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        private_dir(&sub).unwrap();
        let f = sub.join("f");
        std::fs::write(&f, b"x").unwrap();
        private_file(&f).unwrap();
        let g = sub.join("g");
        create_private(OpenOptions::new().create(true).write(true)).open(&g).unwrap();
        if cfg!(unix) {
            assert_eq!(mode_bits(&sub), Some(0o700));
            assert_eq!(mode_bits(&f), Some(0o600));
            assert_eq!(mode_bits(&g), Some(0o600));
        } else {
            assert_eq!(mode_bits(&f), None);
        }
    }
}
