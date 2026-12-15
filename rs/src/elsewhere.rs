//! The files an agent's request writes outside its project (crate::eval): a team keeps its
//! data and results in a shared folder, and the project only names it (`PATH_FIGURES <-
//! "/mnt/c/…/figures"`). crate::files lists the project's folder, so what went there left
//! no trace: on a real log, 14 requests saved figures and tables in such a folder, and
//! none of their lines named a file.
//!
//! Where to look comes from the session, not from a setting: the paths its variables hold
//! (vars.json's `path`) and the ones the request's own code writes out. A folder is looked
//! at with the folders in it, unless it holds another of these places or the project (the
//! team's shared folder, above each project's): then only its own files, since what it
//! holds is looked at on its own, or is somebody else's.
//!
//! Only for a request whose code can write (may_write), so one that only reads pays
//! nothing. Each place is listed before and after the request, as the project is, and what
//! differs is what changed there meanwhile. Comparing, not trusting the time of a file: on
//! a Windows drive under WSL, files are dated by Windows' clock, which was 1.5 s behind
//! when measured.
//!
//! The listing is made by several threads at once, since there each file is a question to
//! Windows: 551 files took 1.2 s one by one and 95 ms with 16 threads. One that takes
//! longer than BUDGET stops there, the places left are counted (`outside_unread`), and the
//! session doesn't look at them again for a while (crate::files::remember_slow).
//!
//! What it doesn't see: a folder that the session didn't name before the request (the one
//! that first loads the project's paths and writes there at once), and a path kept only
//! inside a list or a function.

use crate::files::{self, Listing};
use crate::json::Value;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The longest one listing of every place may take, before and after a request that can
/// write. Larger than the project's (crate::files::BUDGET): it is only for those requests.
const BUDGET: Duration = Duration::from_millis(150);
/// The longest the hashes of what changed may take: a shared folder can read 27 MB a
/// second, and a file that isn't hashed in time keeps its size alone.
const HASH_BUDGET: Duration = Duration::from_millis(150);
const THREADS: usize = 16;
/// At most this many places for one request.
const MAX_PLACES: usize = 64;

/// A file or a folder outside the project, as the session or the code names it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    path: PathBuf,
    /// Whether the folders in it are looked at too.
    deep: bool,
}

/// The places as the request found them.
pub(crate) struct Before {
    places: Vec<Place>,
    listing: Listing,
}

/// What changed in them, as crate::files::changes gives it (each path whole), how many
/// more, and how many places or folders in them couldn't be read in time.
pub(crate) struct Changed {
    pub(crate) items: Vec<Value>,
    pub(crate) more: usize,
    pub(crate) unread: usize,
}

/// Whether what Corral found in a request's code can write, move or remove a file: the
/// calls that do, a command of the system's, and SQL that isn't a query (COPY … TO).
pub(crate) fn may_write(reasons: &[crate::risk::Reason]) -> bool {
    reasons.iter().any(|r| matches!(r.kind, "files" | "deletes" | "system" | "database"))
}

/// The places as the request finds them, for changed() once it ran. None when neither the
/// session nor the code names one. `sdir`: the session's folder; `root`: the project's.
pub(crate) fn before(sdir: &Path, started: Option<f64>, code: &str, lang: &str, root: &Path) -> Option<Before> {
    // The request's own first: past MAX_PLACES, the rest are left out.
    let mut named: Vec<Place> = crate::risk::whole_paths(code, lang).into_iter().map(|(path, deep)| Place { path, deep }).collect();
    let vars = crate::env::read_json(&sdir.join("vars.json"));
    named.extend(vars.get("vars").arr().iter()
        .filter_map(|v| crate::risk::resolve_path(None, v.get("path").str()?))
        .map(|path| Place { path, deep: true }));
    let places = choose(named, root);
    if places.is_empty() {
        return None;
    }
    let listing = list(sdir, started, &places, BUDGET);
    Some(Before { places, listing })
}

pub(crate) fn changed(before: &Before, sdir: &Path, started: Option<f64>) -> Changed {
    let after = list(sdir, started, &before.places, BUDGET);
    let (items, more) = files::changes_until(Path::new("/"), &before.listing, &after, Instant::now() + HASH_BUDGET);
    Changed { items, more, unread: files::unread(&before.listing, &after) }
}

/// Whether a file is in a folder for scratch work (the system's temporary folder, an
/// agent's own), where a file isn't a result.
pub(crate) fn is_scratch(path: &str) -> bool {
    let path = Path::new(path);
    path.starts_with(std::env::temp_dir()) || ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"].iter().any(|t| path.starts_with(t))
        || path.starts_with(crate::env::home().join(".claude"))
}

/// The places to look at: outside the project, each once where it really is (through
/// links), and not R's temporary folder, Corral's own or a file of credentials.
fn choose(named: Vec<Place>, root: &Path) -> Vec<Place> {
    let mine = crate::env::state_dir();
    let mut named: Vec<Place> = named.into_iter()
        .filter(|p| p.path.components().count() > 1 && !p.path.starts_with(&mine) && !crate::risk::is_secret_path(&p.path.to_string_lossy()))
        .filter(|p| !p.path.components().any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().starts_with("Rtmp"))))
        .collect();
    named.dedup();
    named.truncate(MAX_PLACES);
    let end = Instant::now() + BUDGET;
    let real = in_parallel(&named, end, |p| real_path(&p.path));
    let root = real_path(root);
    let mut found: Vec<(Place, PathBuf)> = Vec::new();
    for (place, real) in named.into_iter().zip(real) {
        // Not known in time where it is: as named.
        let real = real.unwrap_or_else(|| place.path.clone());
        if real.starts_with(&root) {
            continue;
        }
        match found.iter_mut().find(|(_, r)| *r == real) {
            Some((same, _)) => same.deep |= place.deep,
            None => found.push((place, real)),
        }
    }
    let all: Vec<PathBuf> = found.iter().map(|(_, r)| r.clone()).chain([root]).collect();
    found.into_iter().map(|(mut place, real)| {
        place.deep &= !all.iter().any(|other| *other != real && other.starts_with(&real));
        place
    }).collect()
}

/// Where a path really is, through links; one that isn't there yet, from the folder above
/// it that is.
fn real_path(path: &Path) -> PathBuf {
    for above in path.ancestors() {
        if let Ok(real) = std::fs::canonicalize(above) {
            return path.strip_prefix(above).map_or_else(|_| path.to_path_buf(), |rest| if rest.as_os_str().is_empty() { real.clone() } else { real.join(rest) });
        }
    }
    path.to_path_buf()
}

/// `f` of each item, by THREADS threads; None for the ones not begun by `end`.
fn in_parallel<T: Sync, R: Send>(items: &[T], end: Instant, f: impl Fn(&T) -> R + Sync) -> Vec<Option<R>> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        while Instant::now() < end {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(i) else { break };
            done.push((i, f(item)));
        }
        done
    };
    let mut out: Vec<Option<R>> = items.iter().map(|_| None).collect();
    let mut keep = |done: Vec<(usize, R)>| done.into_iter().for_each(|(i, r)| out[i] = Some(r));
    std::thread::scope(|s| {
        // This thread works too: one that can't be started leaves the rest to do.
        let others: Vec<_> = (1..THREADS.min(items.len())).filter_map(|_| std::thread::Builder::new().spawn_scoped(s, work).ok()).collect();
        keep(work());
        for t in others {
            keep(t.join().unwrap_or_default());
        }
    });
    out
}

/// A file's size and time, as crate::files lists them.
fn facts(meta: &std::fs::Metadata) -> (u64, u128) {
    (meta.len(), meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()))
}

/// The files and folders in a folder, not following links. Not hidden ones, which hold
/// settings and caches that change on their own, nor the lock files Office leaves.
fn read_folder(dir: &Path) -> std::io::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let (mut inside, mut folders) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let shown = name.to_string_lossy();
        if shown.starts_with('.') || shown.starts_with("~$") {
            continue;
        }
        match entry.file_type() {
            Ok(k) if k.is_dir() && !files::SKIP.iter().any(|s| name == *s) => folders.push(entry.path()),
            Ok(k) if k.is_file() => inside.push(entry.path()),
            _ => {}
        }
    }
    Ok((inside, folders))
}

/// Every file in the places, by its whole path. In `unread`, the places that weren't
/// listed whole: not read in `budget`, found slow a while ago in this session, or with a
/// folder that can't be read. A place that isn't there (yet) has no files.
fn list(sdir: &Path, started: Option<f64>, places: &[Place], budget: Duration) -> Listing {
    let end = Instant::now() + budget;
    let shown = |p: &Path| p.to_string_lossy().to_string();
    let waiting = files::slow_now(sdir, started);
    let mut out = Listing::default();
    let mut late = vec![false; places.len()];
    // Each with the place it is in, by its number.
    let mut folders: Vec<(usize, PathBuf)> = Vec::new();
    let mut found: Vec<(usize, PathBuf)> = Vec::new();
    let looked: Vec<(usize, &Place)> = places.iter().enumerate().filter(|(_, p)| !waiting.contains(&shown(&p.path))).collect();
    out.unread.extend(places.iter().map(|p| shown(&p.path)).filter(|p| waiting.contains(p)));
    let gone = |e: &std::io::Error| matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
    for ((i, place), meta) in looked.iter().zip(in_parallel(&looked, end, |(_, p)| std::fs::metadata(&p.path))) {
        match meta {
            None => late[*i] = true,
            Some(Ok(m)) if m.is_dir() => folders.push((*i, place.path.clone())),
            Some(Ok(m)) if m.is_file() => {
                out.files.insert(shown(&place.path), facts(&m));
            }
            Some(Err(e)) if !gone(&e) => out.unread.push(shown(&place.path)),
            Some(_) => {}
        }
    }
    while !folders.is_empty() {
        let read = in_parallel(&folders, end, |(_, d)| read_folder(d));
        let mut next = Vec::new();
        for ((i, dir), read) in folders.into_iter().zip(read) {
            match read {
                None => late[i] = true,
                Some(Ok((inside, under))) => {
                    found.extend(inside.into_iter().map(|f| (i, f)));
                    if places[i].deep {
                        next.extend(under.into_iter().map(|d| (i, d)));
                    }
                }
                Some(Err(e)) if !gone(&e) => out.unread.push(shown(&dir)),
                Some(Err(_)) => {}
            }
        }
        folders = next;
    }
    let metas = in_parallel(&found, end, |(_, f)| std::fs::metadata(f));
    for ((i, file), meta) in found.iter().zip(metas) {
        match meta {
            None => late[*i] = true,
            Some(Ok(m)) => {
                out.files.insert(shown(file), facts(&m));
            }
            Some(Err(e)) if !gone(&e) => out.unread.push(shown(file)),
            Some(Err(_)) => {}
        }
    }
    for (i, place) in looked {
        if late[i] {
            out.unread.push(shown(&place.path));
            files::remember_slow(sdir, started, &place.path);
        } else {
            files::forget_slow(sdir, started, &place.path);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project, a shared folder beside it and a session's folder, empty.
    fn folders(name: &str) -> (crate::testdir::Gone, PathBuf, PathBuf, PathBuf) {
        let base = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-elsewhere-{name}-{}", std::process::id())));
        let (project, shared, session) = (base.join("project"), base.join("shared"), base.join("session"));
        for d in [&project, &shared, &session] {
            std::fs::create_dir_all(d).unwrap();
        }
        (base, project, shared, session)
    }

    fn vars(session: &Path, paths: &[&Path]) {
        let all = paths.iter().map(|p| crate::json::obj(vec![("name", "p".into()), ("path", p.to_string_lossy().as_ref().into())])).collect();
        std::fs::write(session.join("vars.json"), crate::json::obj(vec![("vars", Value::Arr(all))]).to_json()).unwrap();
    }

    fn found(c: &Changed) -> Vec<(String, String)> {
        c.items.iter().map(|i| (i.get("path").str().unwrap().to_string(), i.get("change").str().unwrap().to_string())).collect()
    }

    /// A figure saved in a folder one of the session's variables names, one in a folder the
    /// request makes there, and a file it replaces: each by its whole path, with its hash.
    /// The team's folder above it is looked at too, but not another project's folder in it.
    #[test]
    fn what_a_request_writes_in_the_folders_the_session_names_is_found() {
        let (_base, project, shared, session) = folders("named");
        let (figures, other) = (shared.join("survey/figures"), shared.join("another-project"));
        std::fs::create_dir_all(&figures).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(figures.join("a.png"), "1").unwrap();
        vars(&session, &[&shared, &figures]);
        let b = before(&session, None, "ggsave(file.path(PATH_FIGURES, 'a.png'), p)", "r", &project).unwrap();
        std::fs::write(figures.join("a.png"), "123").unwrap();
        std::fs::create_dir_all(figures.join("by_region")).unwrap();
        std::fs::write(figures.join("by_region/n.png"), "abc").unwrap();
        std::fs::write(figures.join("~$t.xlsx"), "lock").unwrap();
        std::fs::write(figures.join(".DS_Store"), "x").unwrap();
        std::fs::write(shared.join("readme.txt"), "x").unwrap();
        std::fs::write(other.join("theirs.csv"), "x").unwrap();
        std::fs::write(project.join("inside.csv"), "x").unwrap();
        let c = changed(&b, &session, None);
        let p = |f: &Path| f.to_string_lossy().to_string();
        let expected = [(p(&shared.join("readme.txt")), "new".to_string()), (p(&figures.join("a.png")), "changed".into()),
                        (p(&figures.join("by_region/n.png")), "new".into())];
        let mut got = found(&c);
        got.sort();
        let mut expected = expected.to_vec();
        expected.sort();
        assert_eq!(got, expected);
        assert_eq!((c.more, c.unread), (0, 0));
        let n = c.items.iter().find(|i| i.get("path").str().unwrap().ends_with("n.png")).unwrap();
        assert_eq!(n.get("sha256").str(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        // Nothing else happened: nothing changed.
        let again = before(&session, None, "", "r", &project).unwrap();
        assert!(changed(&again, &session, None).items.is_empty());
    }

    /// The places are the ones outside the project: a path in it, through a link too, is
    /// listed with it; a file the code names is looked at alone, and a name it completes as
    /// it runs is looked for in its folder. Not R's temporary folder, nor credentials.
    #[test]
    fn only_places_outside_the_project_are_looked_at() {
        let (base, project, shared, session) = folders("places");
        std::os::unix::fs::symlink(&project, base.join("link")).unwrap();
        vars(&session, &[&project.join("data"), &base.join("link/out"), &base.join("RtmpX1/file1.csv"), &base.join(".ssh/config")]);
        assert!(before(&session, None, "write.csv(d, 'out.csv')", "r", &project).is_none());
        let s = shared.display();
        let code = format!("saveRDS(m, '{s}/m.rds')\nfor (i in 1:2) ggsave(sprintf('{s}/fits/p_%d.png', i))");
        std::fs::create_dir_all(shared.join("fits/old")).unwrap();
        let b = before(&session, None, &code, "r", &project).unwrap();
        assert_eq!(b.places, [Place { path: shared.join("m.rds"), deep: true }, Place { path: shared.join("fits"), deep: false }]);
        std::fs::write(shared.join("m.rds"), "m").unwrap();
        std::fs::write(shared.join("other.rds"), "x").unwrap();
        std::fs::write(shared.join("fits/p_1.png"), "p").unwrap();
        std::fs::write(shared.join("fits/old/p.png"), "p").unwrap();
        let mut got: Vec<String> = found(&changed(&b, &session, None)).into_iter().map(|(p, _)| p).collect();
        got.sort();
        assert_eq!(got, [shared.join("fits/p_1.png").display().to_string(), shared.join("m.rds").display().to_string()]);
    }

    /// A place not read in time is counted, and nothing in it reads as new or removed; the
    /// session leaves it alone for a while.
    #[test]
    fn a_place_too_slow_to_list_is_counted_and_left_for_a_while() {
        let (_base, _, shared, session) = folders("slow");
        std::fs::write(shared.join("a.csv"), "1").unwrap();
        let places = [Place { path: shared.clone(), deep: true }];
        let whole = list(&session, Some(1.0), &places, BUDGET);
        assert!(whole.unread.is_empty() && whole.files.len() == 1);
        let late = list(&session, Some(1.0), &places, Duration::ZERO);
        assert_eq!(late.unread, [shared.display().to_string()]);
        assert!(files::changes(Path::new("/"), &whole, &late).0.is_empty(), "not taken for removed");
        assert_eq!(list(&session, Some(1.0), &places, BUDGET).unread, [shared.display().to_string()], "not walked again yet");
        assert!(list(&session, Some(2.0), &places, BUDGET).unread.is_empty(), "another session does");
    }

    /// Every item is done once whatever the number of threads, and none after the time is up.
    #[test]
    fn work_in_parallel_is_whole_or_says_what_is_missing() {
        let items: Vec<usize> = (0..500).collect();
        let done = in_parallel(&items, Instant::now() + Duration::from_secs(20), |i| i * 2);
        assert!(done.iter().enumerate().all(|(i, d)| *d == Some(i * 2)));
        assert!(in_parallel(&items, Instant::now(), |i| *i).iter().all(Option::is_none));
        assert!(in_parallel(&[] as &[usize], Instant::now(), |i| *i).is_empty());
    }

    /// A request that only reads doesn't pay for the listing.
    #[test]
    fn only_a_request_that_can_write_is_followed_outside() {
        let place = crate::risk::Place::default();
        let writes = |code: &str, lang: &str| may_write(&crate::risk::reasons_in(code, lang, place));
        assert!(writes("ggsave(file.path(PATH_FIGURES, 'a.png'), p)", "r"));
        assert!(writes("openxlsx::write.xlsx(t, f)", "r"));
        assert!(writes("df.to_parquet(OUT / 'a.parquet')", "python"));
        assert!(writes("COPY t TO '/mnt/shared/t.parquet'", "sql"));
        assert!(!writes("d |> dplyr::count(sex)", "r"));
        assert!(!writes("df.describe()", "python"));
        assert!(!writes("SELECT count(*) FROM t", "sql"));
    }
}
