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
//! changed in the folder meanwhile, not proof of what the code did. A folder inside it that
//! can't be read is counted, and nothing under it reads as new or removed: a file there
//! that the listing can't see may still be there.

use crate::json::{obj, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read};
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

/// The files under a folder, by their path from there, with their size and modification
/// time; and the folders under it that couldn't be read whole, by their path from there.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Listing {
    pub(crate) files: BTreeMap<String, (u64, u128)>,
    pub(crate) unread: Vec<String>,
}

/// The files under `root` (not following links, skipping tools' folders), or why they
/// weren't listed. A folder under it that can't be read, or whose files can't, is kept in
/// `unread` and the rest is listed: failing whole would leave such a project unmeasured
/// for good. `root` itself unreadable: "unreadable".
pub(crate) fn list(root: &Path) -> Result<Listing, String> {
    let mut out = Listing::default();
    let mut dirs = vec![root.to_path_buf()];
    let rel = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_string_lossy().to_string();
    while let Some(dir) = dirs.pop() {
        // Whether an error leaves part of this folder unknown: not when what was being read
        // went away meanwhile (then it is gone, as the listing says).
        let failed = |e: std::io::Error| e.kind() != ErrorKind::NotFound;
        let mut unread = false;
        match std::fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries {
                    let entry = match entry {
                        Ok(e) => e,
                        Err(e) => {
                            unread |= failed(e);
                            break;
                        }
                    };
                    let kind = match entry.file_type() {
                        Ok(k) => k,
                        Err(e) => {
                            unread |= failed(e);
                            continue;
                        }
                    };
                    let name = entry.file_name();
                    if kind.is_dir() {
                        if !SKIP.iter().any(|s| name == *s) {
                            dirs.push(entry.path());
                        }
                    } else if kind.is_file() {
                        let meta = match entry.metadata() {
                            Ok(m) => m,
                            Err(e) => {
                                unread |= failed(e);
                                continue;
                            }
                        };
                        let time = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                        out.files.insert(rel(&entry.path()), (meta.len(), time));
                        if out.files.len() > MAX_FILES {
                            return Err("too many files".into());
                        }
                    }
                }
            }
            Err(e) => unread = dir == root || failed(e),
        }
        if unread {
            if dir == root {
                return Err("unreadable".into());
            }
            out.unread.push(rel(&dir));
        }
    }
    Ok(out)
}

/// How many folders couldn't be read in either listing.
pub(crate) fn unread(before: &Listing, after: &Listing) -> usize {
    before.unread.iter().chain(&after.unread).collect::<BTreeSet<_>>().len()
}

/// What changed between two listings of `root`, for the audit log: each file new,
/// changed or removed, in path order, with its size and, when written and not too large,
/// its SHA-256; at most MAX_LISTED, and how many more.
pub(crate) fn changes(root: &Path, before: &Listing, after: &Listing) -> (Vec<Value>, usize) {
    // Under a folder that couldn't be read in either listing, a file missing from one of
    // them may still be there: nothing there is new or removed.
    let unread = |path: &str| before.unread.iter().chain(&after.unread).any(|u| Path::new(path).starts_with(u));
    let mut found: Vec<(&String, &'static str)> = Vec::new();
    for (path, now) in &after.files {
        match before.files.get(path) {
            None if !unread(path) => found.push((path, "new")),
            Some(then) if then != now => found.push((path, "changed")),
            _ => {}
        }
    }
    found.extend(before.files.keys().filter(|p| !after.files.contains_key(*p) && !unread(p)).map(|p| (p, "removed")));
    found.sort();
    let more = found.len().saturating_sub(MAX_LISTED);
    let mut hashed = 0u64;
    let items = found.into_iter().take(MAX_LISTED).map(|(path, change)| {
        let mut item = obj(vec![("path", path.as_str().into()), ("change", change.into())]);
        if let Some(&(size, _)) = after.files.get(path) {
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
        assert!(!before.files.keys().any(|k| k.starts_with("renv")));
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

    /// A folder that can't be read is counted, not taken for empty: its files don't read as
    /// removed when it stops being readable, nor as new when it can be read again, and the
    /// rest of the project is still listed. The project's folder itself unreadable isn't
    /// listed at all.
    #[test]
    fn an_unreadable_folder_is_counted_and_nothing_in_it_reads_as_removed() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("unread");
        std::fs::create_dir_all(d.join("data")).unwrap();
        std::fs::write(d.join("data/raw.csv"), "a\n1\n").unwrap();
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let data = d.join("data");
        let before = list(&d).unwrap();
        assert!(before.unread.is_empty() && before.files.contains_key("data/raw.csv"), "{before:?}");
        mode(&data, 0o000);
        if std::fs::read_dir(&data).is_ok() {
            // As root every folder can be read: nothing to check here.
            mode(&data, 0o755);
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        std::fs::write(d.join("out.csv"), "1").unwrap();
        let after = list(&d).unwrap();
        assert_eq!(after.unread, ["data"]);
        let found = |b: &Listing, a: &Listing| -> Vec<(String, String)> {
            changes(&d, b, a).0.iter().map(|i| (i.get("path").str().unwrap().into(), i.get("change").str().unwrap().into())).collect()
        };
        assert_eq!(found(&before, &after), [("out.csv".to_string(), "new".to_string())]);
        assert_eq!(unread(&before, &after), 1);
        // Readable again, with a file in it that the listing before couldn't see: not new.
        mode(&data, 0o755);
        std::fs::write(data.join("new.csv"), "2").unwrap();
        let again = list(&d).unwrap();
        assert!(again.unread.is_empty());
        assert!(found(&after, &again).is_empty(), "{:?}", found(&after, &again));
        // Its names can be read but not its files (no x): counted too.
        mode(&data, 0o444);
        let names = list(&d).unwrap();
        assert_eq!(names.unread, ["data"]);
        assert!(found(&again, &names).is_empty(), "{:?}", found(&again, &names));
        mode(&data, 0o755);
        for m in [0o000, 0o444] {
            mode(&d, m);
            assert_eq!(list(&d), Err("unreadable".to_string()), "{m:o}");
            mode(&d, 0o755);
        }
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
