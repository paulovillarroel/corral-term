//! The project's files before and after an agent's request (crate::eval): the ones that
//! appeared, changed or went away while it ran, with a SHA-256 of each one written, for
//! the audit log. It reads what the file system says, so it holds whatever library wrote
//! them, in R or Python, and on every system alike.
//!
//! Listing reads only names, sizes and modification times: 0.1 to 4.5 ms in the analysis
//! projects measured (42 to 2,237 files). A folder with more than MAX_FILES (a console
//! started in the home folder, say) isn't listed, nor one that takes longer than BUDGET (a
//! Windows drive under WSL), and the log says so: a fact Corral couldn't check is recorded
//! as such, never as "nothing changed". A session doesn't walk a slow folder again for
//! SLOW_FOR, twice as long each time it is slow again, up to SLOW_MAX (list_in_session):
//! one walk of BUDGET a minute at most, and one every half hour for a folder that stays
//! slow. A file of yours that
//! changed while the request ran (one you saved in the editor) shows too: it is what
//! changed in the folder meanwhile, not proof of what the code did. A folder inside it that
//! can't be read is counted, and nothing under it reads as new or removed: a file there
//! that the listing can't see may still be there.

use crate::json::{obj, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// More files than this in a project and it isn't listed.
pub(crate) const MAX_FILES: usize = 20_000;
/// The longest one listing may take: past it, it stops ("slow") and the request's files
/// aren't measured. On Linux's own disk a listing takes 0.3 ms for 291 files, 3.1 ms for
/// 2,237 and 38 ms for 20,000 (site/docs/performance.html); on a Windows drive under WSL
/// (/mnt/c), about 0.85 ms a file, so a project of 2,000 files there added 3.4 s to each
/// request, listed before and after it.
pub(crate) const BUDGET: Duration = Duration::from_millis(50);
/// The session's record of folders too slow to list (list_in_session), in its folder.
const SLOW: &str = "slow-folders.json";
/// How long a session doesn't walk a folder it found too slow to list. Not for the rest of
/// the session: one walk can be slow (the disk's cache cold at the session's start, the
/// disk busy) in a folder that then lists in milliseconds, and every later request of the
/// session went unmeasured (2,241 files, found slow at the first request; 9 ms after).
pub(crate) const SLOW_FOR: Duration = Duration::from_secs(60);
/// The longest a session waits to walk a slow folder again: SLOW_FOR doubles each time
/// the folder is slow again (1, 2, 4, 8, 16 minutes, then this), and a walk that lists in
/// time starts it over. BUDGET is checked between files, so it can't cut one call the
/// disk holds (a network mount that hangs): the doubling makes a folder like that cost
/// such a wait less and less often, as it did once a session before SLOW_FOR.
pub(crate) const SLOW_MAX: Duration = Duration::from_secs(30 * 60);
/// Folders of tools, not of the analysis: their files change on their own, and some hold
/// thousands (renv's library, a virtual environment).
pub(crate) const SKIP: &[&str] = &[".git", "renv", ".venv", "venv", "node_modules", "__pycache__", ".Rproj.user", ".quarto",
                        ".ipynb_checkpoints", ".pytest_cache", ".mypy_cache", ".ruff_cache"];
/// The links under `root`, not followed, skipping tools' folders as list() does: each
/// one's path from `root` and where it points, as written. list() leaves them out; an
/// approval holds them (crate::approved), since a script reads through them.
pub(crate) fn links(root: &Path) -> Vec<(String, String)> {
    let (mut out, mut dirs, mut seen) = (Vec::new(), vec![root.to_path_buf()], 0usize);
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_FILES * 2 {
                return out;
            }
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_symlink() {
                let target = std::fs::read_link(&path).map(|t| t.display().to_string()).unwrap_or_default();
                out.push((path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned(), target));
            } else if kind.is_dir() && !SKIP.iter().any(|s| entry.file_name() == *s) {
                dirs.push(path);
            }
        }
    }
    out.sort();
    out
}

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
/// for good. `root` itself unreadable: "unreadable"; longer than `budget` (BUDGET): "slow".
pub(crate) fn list(root: &Path, budget: Duration) -> Result<Listing, String> {
    let end = Instant::now() + budget;
    let mut out = Listing::default();
    let mut dirs = vec![root.to_path_buf()];
    let rel = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_string_lossy().to_string();
    let mut seen = 0usize;
    while let Some(dir) = dirs.pop() {
        if Instant::now() >= end {
            return Err("slow".into());
        }
        // Whether an error leaves part of this folder unknown: not when what was being read
        // went away meanwhile (then it is gone, as the listing says).
        let failed = |e: std::io::Error| e.kind() != ErrorKind::NotFound;
        let mut unread = false;
        match std::fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries {
                    // Looking at the clock every 16 entries: each one can take a millisecond
                    // on a slow drive, and on a fast one the clock would cost more than they do.
                    seen += 1;
                    if seen % 16 == 0 && Instant::now() >= end {
                        return Err("slow".into());
                    }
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

/// list, remembered for a session: a folder that took longer than `budget` to list in it
/// isn't walked again in that session for a while ("slow" at once): SLOW_FOR, doubled
/// each time it is slow again, up to SLOW_MAX (slow_wait). After that it is walked again,
/// and measured if it lists in time, which starts the wait over. `dir`: the session's
/// folder; `started`: when it started, since a new session can take the same folder's name.
pub(crate) fn list_in_session(dir: &Path, started: Option<f64>, root: &Path, budget: Duration) -> Result<Listing, String> {
    if slow_folders(dir, started, now()).contains(&root.to_string_lossy().to_string()) {
        return Err("slow".into());
    }
    let start = Instant::now();
    let listed = list(root, budget);
    note_walk(dir, started, root, &listed, start.elapsed() > budget);
    listed
}

/// What a walk of `root` leaves in the session's record: cut short as slow, it counts
/// once more; in time, the folder is forgotten. A listing can be complete and late (list
/// looks at the clock between files, and the last call can take longer, `late`): it
/// leaves the record as it was. Forgetting would start the wait over after a walk that
/// wasn't in time; counting it would skip the listing after the request, and the request
/// would go unmeasured with a listing in hand from before it.
fn note_walk(dir: &Path, started: Option<f64>, root: &Path, listed: &Result<Listing, String>, late: bool) {
    match listed {
        Err(e) if e == "slow" => remember_slow(dir, started, root),
        Ok(_) if !late => forget_slow(dir, started, root),
        _ => {}
    }
}

/// Note in the session's folder `dir` that `root` was too slow to list, now.
pub(crate) fn remember_slow(dir: &Path, started: Option<f64>, root: &Path) {
    remember_slow_at(dir, started, root, now());
}

/// One folder found slow: its path, when, and how many times in a row.
struct Slow {
    path: String,
    at: f64,
    times: u32,
}

fn remember_slow_at(dir: &Path, started: Option<f64>, root: &Path, at: f64) {
    let path = root.to_string_lossy().to_string();
    let mut slow = slow_since(dir, started);
    let times = slow.iter().find(|s| s.path == path).map_or(1, |s| s.times.saturating_add(1));
    slow.retain(|s| s.path != path);
    slow.push(Slow { path, at, times });
    let _ = write_slow(dir, started, slow);
}

/// A folder that listed in time: its next slow walk waits SLOW_FOR again. Written only
/// when there was a record of it, so a folder never found slow costs no write.
pub(crate) fn forget_slow(dir: &Path, started: Option<f64>, root: &Path) {
    let path = root.to_string_lossy();
    let mut slow = slow_since(dir, started);
    if slow.iter().any(|s| s.path == path) {
        slow.retain(|s| s.path != path);
        // Not written (the disk full, say): the whole record goes, so an old count doesn't
        // make the next slow walk wait longer; other folders are walked again sooner.
        if write_slow(dir, started, slow).is_err() {
            let _ = std::fs::remove_file(dir.join(SLOW));
        }
    }
}

fn write_slow(dir: &Path, started: Option<f64>, slow: Vec<Slow>) -> std::io::Result<()> {
    let started = started.map(Value::from).unwrap_or(Value::Null);
    let folders = slow.into_iter()
        .map(|s| obj(vec![("path", s.path.into()), ("at", s.at.into()), ("times", f64::from(s.times).into())])).collect();
    let body = obj(vec![("started", started), ("folders", Value::Arr(folders))]).to_json();
    crate::env::write_private(&dir.join(SLOW), body.as_bytes())
}

/// How long a folder found slow `times` times in a row isn't walked, in seconds.
fn slow_wait(times: u32) -> f64 {
    let doubled = SLOW_FOR.as_secs_f64() * 2f64.powi(times.saturating_sub(1).min(16) as i32);
    doubled.min(SLOW_MAX.as_secs_f64())
}

/// The folders found too slow to list in the session that started at `started` whose
/// wait (slow_wait) isn't over at `now`.
fn slow_folders(dir: &Path, started: Option<f64>, now: f64) -> Vec<String> {
    slow_since(dir, started).into_iter().filter(|s| now - s.at < slow_wait(s.times)).map(|s| s.path).collect()
}

/// The folders the session isn't listing for now (slow_folders).
pub(crate) fn slow_now(dir: &Path, started: Option<f64>) -> Vec<String> {
    slow_folders(dir, started, now())
}

/// Each folder the session found too slow to list, with when (seconds since 1970) and how
/// many times in a row (1 in a record from before that was counted). A record from
/// before these times (names alone) counts as none: those are walked again.
fn slow_since(dir: &Path, started: Option<f64>) -> Vec<Slow> {
    let Ok(text) = std::fs::read_to_string(dir.join(SLOW)) else { return Vec::new() };
    let saved = crate::json::parse(&text).unwrap_or(Value::Null);
    if saved.get("started").num() != started {
        return Vec::new();
    }
    saved.get("folders").arr().iter().filter_map(|f| Some(Slow {
        path: f.get("path").str()?.to_string(),
        at: f.get("at").num()?,
        times: f.get("times").num().map_or(1, |t| t.max(1.0) as u32),
    })).collect()
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// How many folders couldn't be read in either listing.
pub(crate) fn unread(before: &Listing, after: &Listing) -> usize {
    before.unread.iter().chain(&after.unread).collect::<BTreeSet<_>>().len()
}

/// What changed between two listings of `root`, for the audit log: each file new,
/// changed or removed, in path order, with its size and, when written and not too large,
/// its SHA-256; at most MAX_LISTED, and how many more.
pub(crate) fn changes(root: &Path, before: &Listing, after: &Listing) -> (Vec<Value>, usize) {
    changes_up_to(root, before, after, MAX_LISTED, HASH_MAX, HASH_TOTAL)
}

/// changes(), with the hashes made until `end`: a file not read whole by then has none
/// (crate::elsewhere, where a disk can be slow to read).
pub(crate) fn changes_until(root: &Path, before: &Listing, after: &Listing, end: Instant) -> (Vec<Value>, usize) {
    changes_with(root, before, after, MAX_LISTED, (HASH_MAX, HASH_TOTAL), Some(end))
}

/// changes(), with its limits given: how many files listed, the largest one hashed and
/// how much in all. crate::verify hashes every file a run wrote, whatever its size.
pub(crate) fn changes_up_to(root: &Path, before: &Listing, after: &Listing, listed: usize, hash_max: u64, hash_total: u64) -> (Vec<Value>, usize) {
    changes_with(root, before, after, listed, (hash_max, hash_total), None)
}

fn changes_with(root: &Path, before: &Listing, after: &Listing, listed: usize, (hash_max, hash_total): (u64, u64), end: Option<Instant>) -> (Vec<Value>, usize) {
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
    let more = found.len().saturating_sub(listed);
    let mut hashed = 0u64;
    let items = found.into_iter().take(listed).map(|(path, change)| {
        let mut item = obj(vec![("path", path.as_str().into()), ("change", change.into())]);
        if let Some(&(size, _)) = after.files.get(path) {
            item.set("size", (size as f64).into());
            if size <= hash_max && hashed.saturating_add(size) <= hash_total {
                if let Some(h) = sha256_until(&root.join(path), end) {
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
    sha256_until(path, None)
}

/// sha256_file; None too when it isn't done by `end`.
fn sha256_until(path: &Path, end: Option<Instant>) -> Option<String> {
    let late = || end.is_some_and(|e| Instant::now() >= e);
    if late() {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = crate::sha256::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if late() {
            return None;
        }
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

    /// A folder for a test, empty, removed when the test ends.
    fn dir(name: &str) -> crate::testdir::Gone {
        crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-files-{name}-{}", std::process::id())))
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
        let before = list(&d, BUDGET).unwrap();
        assert!(!before.files.keys().any(|k| k.starts_with("renv")));
        std::fs::write(d.join("results/t1.csv"), "1,2,3").unwrap();
        std::fs::write(d.join("results/t2.csv"), "abc").unwrap();
        std::fs::write(d.join("renv/library/pkg"), "lib").unwrap();
        std::fs::remove_file(d.join("old.txt")).unwrap();
        let after = list(&d, BUDGET).unwrap();
        let (items, more) = changes(&d, &before, &after);
        assert_eq!(more, 0);
        let got: Vec<(&str, &str)> = items.iter().map(|i| (i.get("path").str().unwrap(), i.get("change").str().unwrap())).collect();
        assert_eq!(got, [("old.txt", "removed"), ("results/t1.csv", "changed"), ("results/t2.csv", "new")]);
        // sha256("abc")
        assert_eq!(items[2].get("sha256").str(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!(items[2].get("size").num(), Some(3.0));
        assert!(items[0].get("sha256").is_null() && items[0].get("size").is_null(), "a removed file has neither");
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
        let before = list(&d, BUDGET).unwrap();
        assert!(before.unread.is_empty() && before.files.contains_key("data/raw.csv"), "{before:?}");
        mode(&data, 0o000);
        if std::fs::read_dir(&data).is_ok() {
            // As root every folder can be read: nothing to check here.
            mode(&data, 0o755);
            return;
        }
        std::fs::write(d.join("out.csv"), "1").unwrap();
        let after = list(&d, BUDGET).unwrap();
        assert_eq!(after.unread, ["data"]);
        let found = |b: &Listing, a: &Listing| -> Vec<(String, String)> {
            changes(&d, b, a).0.iter().map(|i| (i.get("path").str().unwrap().into(), i.get("change").str().unwrap().into())).collect()
        };
        assert_eq!(found(&before, &after), [("out.csv".to_string(), "new".to_string())]);
        assert_eq!(unread(&before, &after), 1);
        // Readable again, with a file in it that the listing before couldn't see: not new.
        mode(&data, 0o755);
        std::fs::write(data.join("new.csv"), "2").unwrap();
        let again = list(&d, BUDGET).unwrap();
        assert!(again.unread.is_empty());
        assert!(found(&after, &again).is_empty(), "{:?}", found(&after, &again));
        // Its names can be read but not its files (no x): counted too.
        mode(&data, 0o444);
        let names = list(&d, BUDGET).unwrap();
        assert_eq!(names.unread, ["data"]);
        assert!(found(&again, &names).is_empty(), "{:?}", found(&again, &names));
        mode(&data, 0o755);
        for m in [0o000, 0o444] {
            mode(&d, m);
            assert_eq!(list(&d, BUDGET), Err("unreadable".to_string()), "{m:o}");
            mode(&d, 0o755);
        }
    }

    /// A listing that takes longer than its budget stops and says so. A session that found a
    /// folder slow doesn't walk it again for SLOW_FOR; another folder, or a new session, does.
    #[test]
    fn a_folder_too_slow_to_list_says_so_and_isnt_walked_again() {
        let d = dir("slow");
        let session = dir("slow-session");
        let other = dir("slow-other");
        std::fs::write(d.join("a.csv"), "1").unwrap();
        assert_eq!(list(&d, Duration::ZERO), Err("slow".to_string()));
        assert!(list(&d, BUDGET).is_ok());
        let started = Some(1796788727.21152);
        assert_eq!(list_in_session(&session, started, &d, Duration::ZERO), Err("slow".to_string()));
        // Remembered, without a walk: gone, the folder would read as unreadable if it were walked.
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(list_in_session(&session, started, &d, BUDGET), Err("slow".to_string()));
        assert!(list_in_session(&session, started, &other, BUDGET).is_ok());
        assert_eq!(list_in_session(&session, Some(1.0), &d, BUDGET), Err("unreadable".to_string()), "another session walks it");
        // Another folder found slow is added; the first one stays.
        remember_slow(&session, started, &other);
        assert_eq!(slow_folders(&session, started, now()), [d.to_string_lossy(), other.to_string_lossy()]);
    }

    /// Slow again and again, a folder waits twice as long each time, up to SLOW_MAX; a walk
    /// that lists in time starts the wait over at SLOW_FOR.
    #[test]
    fn a_folder_slow_again_waits_twice_as_long() {
        let d = dir("slow-again");
        let session = dir("slow-again-session");
        std::fs::write(d.join("a.csv"), "1").unwrap();
        let started = Some(1796788727.21152);
        let (t, minute) = (1796863840.0, SLOW_FOR.as_secs_f64());
        let waits = |at: f64, times: u32| (slow_folders(&session, started, at + slow_wait(times) - 1.0).len(),
                                            slow_folders(&session, started, at + slow_wait(times) + 1.0).len());
        remember_slow_at(&session, started, &d, t);
        assert_eq!((slow_wait(1), waits(t, 1)), (minute, (1, 0)));
        remember_slow_at(&session, started, &d, t + minute + 1.0);
        assert_eq!((slow_wait(2), waits(t + minute + 1.0, 2)), (2.0 * minute, (1, 0)));
        assert_eq!(slow_since(&session, started)[0].times, 2);
        assert_eq!([slow_wait(3), slow_wait(5), slow_wait(6), slow_wait(40)], [4.0 * minute, 16.0 * minute, SLOW_MAX.as_secs_f64(), SLOW_MAX.as_secs_f64()]);
        // In time once (a third slow walk's wait over): forgotten, and the next slow walk
        // waits a minute again.
        remember_slow_at(&session, started, &d, now() - slow_wait(3) - 1.0);
        assert!(list_in_session(&session, started, &d, BUDGET).is_ok());
        assert!(slow_since(&session, started).is_empty());
        assert_eq!(list_in_session(&session, started, &d, Duration::ZERO), Err("slow".to_string()));
        assert_eq!(slow_since(&session, started)[0].times, 1);
        // Complete but late (the last call past the budget): the record stays as it was,
        // neither forgotten nor counted again, and none is started.
        let late = list(&d, BUDGET);
        let record = std::fs::read_to_string(session.join(SLOW)).unwrap();
        note_walk(&session, started, &d, &late, true);
        assert!(late.is_ok());
        assert_eq!(std::fs::read_to_string(session.join(SLOW)).unwrap(), record);
        note_walk(&session, started, &d, &late, false);
        assert!(slow_since(&session, started).is_empty());
        note_walk(&session, started, &d, &late, true);
        assert!(slow_since(&session, started).is_empty());
        // A record without a count, from before it was kept, counts as once.
        std::fs::write(session.join(SLOW), format!(r#"{{"started":1796788727.21152,"folders":[{{"path":"{}","at":{t}}}]}}"#, d.display())).unwrap();
        assert_eq!(slow_since(&session, started)[0].times, 1);
    }

    /// A folder found slow once (the disk's cache cold, the disk busy) is walked again after
    /// SLOW_FOR, and measured when it lists in time; slow again, it waits SLOW_FOR again.
    /// A record from before these times, names alone, holds nothing back.
    #[test]
    fn a_folder_found_slow_is_walked_again_after_a_while() {
        let d = dir("slow-once");
        let session = dir("slow-once-session");
        std::fs::write(d.join("a.csv"), "1").unwrap();
        let started = Some(1796788727.21152);
        let t = 1796863840.0;
        remember_slow_at(&session, started, &d, t);
        let wait = SLOW_FOR.as_secs_f64();
        assert_eq!(slow_folders(&session, started, t + wait - 1.0), [d.to_string_lossy()]);
        assert!(slow_folders(&session, started, t + wait + 1.0).is_empty());
        // Past SLOW_FOR, list_in_session walks it again: here it lists in time.
        let _ = std::fs::remove_file(session.join(SLOW));
        remember_slow_at(&session, started, &d, now() - wait - 1.0);
        assert!(list_in_session(&session, started, &d, BUDGET).is_ok());
        // Slow again, it is noted again from now, once.
        assert_eq!(list_in_session(&session, started, &d, Duration::ZERO), Err("slow".to_string()));
        assert_eq!(slow_since(&session, started).len(), 1);
        assert_eq!(list_in_session(&session, started, &d, BUDGET), Err("slow".to_string()));
        let _ = std::fs::remove_file(session.join(SLOW));
        // The old record: names alone.
        std::fs::write(session.join(SLOW), format!(r#"{{"started":1796788727.21152,"folders":["{}"]}}"#, d.display())).unwrap();
        assert!(list_in_session(&session, started, &d, BUDGET).is_ok());
    }

    /// A folder with more files than MAX_FILES isn't listed: it says so instead.
    #[test]
    fn a_folder_too_large_to_list_says_so() {
        let d = dir("large");
        for i in 0..=MAX_FILES {
            std::fs::write(d.join(format!("{i}")), "").unwrap();
        }
        // With time to spare: a slow disk would stop it first.
        assert_eq!(list(&d, Duration::from_secs(60)), Err("too many files".to_string()));
        assert_eq!(list(&d.join("missing"), BUDGET), Err("unreadable".to_string()));
    }
}
