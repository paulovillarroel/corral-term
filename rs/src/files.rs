//! The project's files before and after an agent's request (crate::eval): the ones that
//! appeared, changed or went away while it ran, with a SHA-256 of each one written, for
//! the audit log. It reads what the file system says, so it holds whatever library wrote
//! them, in R or Python, and on every system alike.
//!
//! Listing reads only names, sizes and modification times: 0.1 to 4.5 ms in the analysis
//! projects measured (42 to 2,237 files). A folder with more than MAX_FILES (a console
//! started in the home folder, say) isn't listed, and the log says so: a fact Corral
//! couldn't check is recorded as such, never as "nothing changed". A file of yours that
//! changed while the request ran (one you saved in the editor) shows too: it is what
//! changed in the folder meanwhile, not proof of what the code did.

use crate::json::{obj, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// More files than this in a project and it isn't listed.
pub(crate) const MAX_FILES: usize = 20_000;
/// Folders of tools, not of the analysis: their files change on their own, and some hold
/// thousands (renv's library, a virtual environment).
const SKIP: &[&str] = &[".git", "renv", ".venv", "venv", "node_modules", "__pycache__", ".Rproj.user", ".quarto",
                        ".ipynb_checkpoints", ".pytest_cache", ".mypy_cache", ".ruff_cache"];
/// A file written that is larger than this keeps its size, not a hash: hashing it would
/// keep the agent waiting (Corral's SHA-256 reads about 440 MB a second).
pub(crate) const HASH_MAX: u64 = 64 << 20;
/// Nor more than this in all, for one request.
const HASH_TOTAL: u64 = 256 << 20;
/// At most this many files in the log for one request.
const MAX_LISTED: usize = 50;

/// Each file under a folder, by its path from there: its size and modification time.
pub(crate) type Listing = BTreeMap<String, (u64, u128)>;

/// The files under `root` (not following links, skipping tools' folders), or why they
/// weren't listed.
pub(crate) fn list(root: &Path) -> Result<Listing, String> {
    let mut out = Listing::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            if dir == root {
                return Err("unreadable".into());
            }
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name();
            if kind.is_dir() {
                if !SKIP.iter().any(|s| name == *s) {
                    dirs.push(entry.path());
                }
            } else if kind.is_file() {
                let Ok(meta) = entry.metadata() else { continue };
                let time = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                let path = entry.path();
                let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().to_string();
                out.insert(rel, (meta.len(), time));
                if out.len() > MAX_FILES {
                    return Err("too many files".into());
                }
            }
        }
    }
    Ok(out)
}

/// What changed between two listings of `root`, for the audit log: each file new,
/// changed or removed, in path order, with its size and, when written and not too large,
/// its SHA-256; at most MAX_LISTED, and how many more.
pub(crate) fn changes(root: &Path, before: &Listing, after: &Listing) -> (Vec<Value>, usize) {
    let mut found: Vec<(&String, &'static str)> = Vec::new();
    for (path, now) in after {
        match before.get(path) {
            None => found.push((path, "new")),
            Some(then) if then != now => found.push((path, "changed")),
            _ => {}
        }
    }
    found.extend(before.keys().filter(|p| !after.contains_key(*p)).map(|p| (p, "removed")));
    found.sort();
    let more = found.len().saturating_sub(MAX_LISTED);
    let mut hashed = 0u64;
    let items = found.into_iter().take(MAX_LISTED).map(|(path, change)| {
        let mut item = obj(vec![("path", path.as_str().into()), ("change", change.into())]);
        if let Some(&(size, _)) = after.get(path) {
            item.set("size", (size as f64).into());
            if size <= HASH_MAX && hashed + size <= HASH_TOTAL {
                if let Some(h) = sha256_file(&root.join(path)) {
                    hashed += size;
                    item.set("sha256", h.into());
                }
            }
        }
        item
    }).collect();
    (items, more)
}

/// A file's SHA-256 in hex, read in pieces; None if it can't be read whole.
pub(crate) fn sha256_file(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = crate::sha256::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => h.update(&buf[..n]),
            Err(_) => return None,
        }
    }
    Some(h.finish().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("corral-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// New, changed and removed files are found by the listing alone, whatever wrote
    /// them; a tool's folder isn't looked into; a written file gets its SHA-256.
    #[test]
    fn written_changed_and_removed_files_are_found_with_their_hash() {
        let d = dir("changes");
        std::fs::create_dir_all(d.join("results")).unwrap();
        std::fs::create_dir_all(d.join("renv/library")).unwrap();
        std::fs::write(d.join("data.csv"), "a,b\n1,2\n").unwrap();
        std::fs::write(d.join("old.txt"), "x").unwrap();
        std::fs::write(d.join("results/t1.csv"), "1").unwrap();
        let before = list(&d).unwrap();
        assert!(!before.keys().any(|k| k.starts_with("renv")));
        std::fs::write(d.join("results/t1.csv"), "1,2,3").unwrap();
        std::fs::write(d.join("results/t2.csv"), "abc").unwrap();
        std::fs::write(d.join("renv/library/pkg"), "lib").unwrap();
        std::fs::remove_file(d.join("old.txt")).unwrap();
        let after = list(&d).unwrap();
        let (items, more) = changes(&d, &before, &after);
        assert_eq!(more, 0);
        let got: Vec<(&str, &str)> = items.iter().map(|i| (i.get("path").str().unwrap(), i.get("change").str().unwrap())).collect();
        assert_eq!(got, [("old.txt", "removed"), ("results/t1.csv", "changed"), ("results/t2.csv", "new")]);
        // sha256("abc")
        assert_eq!(items[2].get("sha256").str(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!(items[2].get("size").num(), Some(3.0));
        assert!(items[0].get("sha256").is_null() && items[0].get("size").is_null(), "a removed file has neither");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A folder with more files than MAX_FILES isn't listed: it says so instead.
    #[test]
    fn a_folder_too_large_to_list_says_so() {
        let d = dir("large");
        for i in 0..=MAX_FILES {
            std::fs::write(d.join(format!("{i}")), "").unwrap();
        }
        assert_eq!(list(&d), Err("too many files".to_string()));
        assert_eq!(list(&d.join("missing")), Err("unreadable".to_string()));
        let _ = std::fs::remove_dir_all(&d);
    }
}
