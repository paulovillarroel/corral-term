//! Folders tests make under the system's temporary folder, removed when the test
//! ends, passed or failed: left behind, they fill /tmp run after run.

use std::path::{Path, PathBuf};

/// A folder a test made, removed when the test ends, passed or failed.
pub struct Gone(pub PathBuf);

impl Gone {
    /// `dir`, empty: whatever an earlier run left there goes first.
    pub fn empty(dir: PathBuf) -> Gone {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Gone(dir)
    }
}

impl Drop for Gone {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            if e.kind() != std::io::ErrorKind::NotFound {
                // A test that took a folder's permissions away failed before giving them back.
                writable(&self.0);
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }
}

/// `dir` and the folders in it (not through links) made the owner's to read and change.
fn writable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            writable(&e.path());
        }
    }
}

impl std::ops::Deref for Gone {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<Path> for Gone {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}
