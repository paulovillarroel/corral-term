//! Folders tests make under the system's temporary folder, removed when the test
//! ends, passed or failed: left behind, they fill /tmp run after run. And the scripts
//! they run from there.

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

/// A script at `path`, ready to run. A shell writes it, not this process: a program just
/// written here can't start ("text file busy") while a process another test is starting
/// still holds the file open.
pub fn script(path: &Path, text: &str) {
    let written = std::process::Command::new("sh").args(["-c", r#"printf %s "$2" > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path).arg(text).status().unwrap();
    assert!(written.success(), "{} wasn't written", path.display());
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
