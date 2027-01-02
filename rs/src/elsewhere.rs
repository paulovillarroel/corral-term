//! The files an agent's request writes outside its project (crate::eval): a team keeps its
//! data and results in a shared folder, and the project only names it (`PATH_FIGURES <-
//! "/mnt/c/…/figures"`). crate::files lists the project's folder, so what went there left
//! no trace: on a real log, 14 requests saved figures and tables in such a folder, and
//! none of their lines named a file.
//!
//! Where to look comes from the session, not from a setting: the paths its variables hold
//! (vars.json's `path`) and the ones the request's own code writes out. A folder is looked
//! at with the folders in it, unless it holds another of these folders or the project (the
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
//! longer than BUDGET stops there, without waiting for a drive that doesn't answer: the
//! places left are counted (`outside_unread`), and the session doesn't look at them again
//! for a while (crate::files::remember_slow).
//!
//! What it doesn't see: a folder that the session didn't name before the request (the one
//! that first loads the project's paths and writes there at once), and a path kept only
//! inside a list or a function.
//!
//! A job (crate::jobs) starts with no variables: the places are the ones its consoles and
//! its code name, and, once it ended, the ones its own variables held. Those weren't
//! listed before it, so there a file counts by its time (`by_time`).

use crate::files::{self, Listing};
use crate::json::Value;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The longest one listing of every place may take, before and after a request that can
/// write. Larger than the project's (crate::files::BUDGET): it is only for those requests.
const BUDGET: Duration = Duration::from_millis(150);
/// The longest the hashes of what changed may take: a shared folder can read 27 MB a
/// second, and a file that isn't hashed in time keeps its size alone.
const HASH_BUDGET: Duration = Duration::from_millis(150);
/// The same two for a job, which nobody waits on for an answer in milliseconds.
pub(crate) const JOB_BUDGET: Duration = Duration::from_secs(2);
const JOB_HASH_BUDGET: Duration = Duration::from_secs(5);
/// How far behind the clock a file's time can be: a Windows drive's under WSL was 1.5 s.
const CLOCK_BEHIND: Duration = Duration::from_secs(2);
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
    let mut named = in_code(code, lang);
    named.extend(in_session(sdir));
    let places = choose(named, root, &files::slow_now(sdir, started), BUDGET);
    if places.is_empty() {
        return None;
    }
    let listing = list(sdir, started, &places, BUDGET);
    Some(Before { places, listing })
}

/// The places a piece of code writes out.
fn in_code(code: &str, lang: &str) -> Vec<Place> {
    crate::risk::whole_paths(code, lang).into_iter().map(|(path, deep)| Place { path, deep }).collect()
}

/// The places a session's variables hold.
fn in_session(sdir: &Path) -> Vec<Place> {
    let vars = crate::env::read_json(&sdir.join("vars.json"));
    vars.get("vars").arr().iter().filter_map(|v| named(v.get("path").str()?)).collect()
}

fn named(path: &str) -> Option<Place> {
    crate::risk::resolve_path(None, path).map(|path| Place { path, deep: true })
}

/// before(), for a job: the places its code writes out and the ones `sessions`, the
/// consoles' folders, name. `dir`: the jobs' own folder, where slow places are remembered.
pub(crate) fn before_job(dir: &Path, sessions: &[PathBuf], code: &str, lang: &str, root: &Path) -> Before {
    let mut named = in_code(code, lang);
    named.extend(sessions.iter().flat_map(|s| in_session(s)));
    let places = choose(named, root, &files::slow_now(dir, None), JOB_BUDGET);
    let listing = list(dir, None, &places, JOB_BUDGET);
    Before { places, listing }
}

/// changed(), for a job that started at `since`: in the places looked at before it, and in
/// `learned`, the ones its own variables held as it ended. In a folder that wasn't looked
/// at before, the files written since it started, by their own time, are taken for its.
pub(crate) fn changed_in_job(before: &Before, dir: &Path, root: &Path, learned: &[String], since: SystemTime) -> Changed {
    let mut all: Vec<Place> = learned.iter().filter_map(|p| named(p)).collect();
    all.extend(before.places.iter().cloned());
    let seen = |file: &Path| before.places.iter().any(|p| file == p.path || if p.deep { file.starts_with(&p.path) } else { file.parent() == Some(&p.path) });
    // Whether a place was looked at before as it is asked for now: one looked at without the
    // folders in it doesn't cover them.
    let covered = |p: &Place| before.places.iter().any(|b| if b.deep { p.path.starts_with(&b.path) } else { !p.deep && p.path == b.path });
    // The places from before are listed again as they were, and only the others are new: one
    // in a folder already looked at whole must not narrow that folder, or the rest of what
    // it holds would look removed.
    let new: Vec<Place> = choose(all, root, &files::slow_now(dir, None), JOB_BUDGET).into_iter()
        .filter(|p| !covered(p)).collect();
    let mut after = list(dir, None, &before.places, JOB_BUDGET);
    if !new.is_empty() {
        let found = list(dir, None, &new, JOB_BUDGET);
        after.files.extend(found.files);
        after.unread.extend(found.unread);
    }
    let since = since.checked_sub(CLOCK_BEHIND).unwrap_or(since);
    let from = since.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    // What was there before: as listed, and, where nothing was, what is older than the job.
    let mut then = Listing { files: before.listing.files.clone(), unread: before.listing.unread.clone() };
    let mut by_time = std::collections::BTreeSet::new();
    for (path, facts) in after.files.iter().filter(|(p, _)| !before.listing.files.contains_key(*p) && !seen(Path::new(p))) {
        if facts.1 < from {
            then.files.insert(path.clone(), *facts);
            continue;
        }
        by_time.insert(path.clone());
    }
    // One that was made before the job (or the drive doesn't say when, or not in time) was
    // changed by it.
    for (path, made) in in_parallel(by_time.iter().cloned().collect(), Instant::now() + JOB_BUDGET, |p: &String| std::fs::metadata(p).and_then(|m| m.created()).ok()) {
        if !made.flatten().is_some_and(|t| t >= since) {
            then.files.insert(path, (0, 0));
        }
    }
    let (mut items, more) = files::changes_until(Path::new("/"), &then, &after, Instant::now() + JOB_HASH_BUDGET);
    for item in items.iter_mut().filter(|i| i.get("path").str().is_some_and(|p| by_time.contains(p))) {
        item.set("by_time", true.into());
    }
    Changed { items, more, unread: files::unread(&before.listing, &after) }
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
/// links), and not R's temporary folder, Corral's own or a file of credentials. `waiting`:
/// the ones the session found too slow a while ago, which aren't looked up here either.
fn choose(named: Vec<Place>, root: &Path, waiting: &[String], budget: Duration) -> Vec<Place> {
    let mine = crate::env::state_dir();
    let mut named: Vec<Place> = named.into_iter()
        .filter(|p| p.path.components().count() > 1 && !p.path.starts_with(&mine) && !crate::risk::is_secret_path(&p.path.to_string_lossy()))
        .filter(|p| !p.path.components().any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().starts_with("Rtmp"))))
        .collect();
    named.dedup();
    named.truncate(MAX_PLACES);
    let slow = waiting.to_vec();
    let looked = in_parallel(named, Instant::now() + budget, move |p| {
        (!slow.contains(&shown(&p.path))).then(|| (real_path(&p.path), p.path.is_dir()))
    });
    let root = real_path(root);
    // Each with where it is, and whether it is a folder there now.
    let mut found: Vec<(Place, PathBuf, bool)> = Vec::new();
    for (place, looked) in looked {
        // Not known in time: as named.
        let (real, folder) = looked.flatten().unwrap_or_else(|| (place.path.clone(), false));
        if real.starts_with(&root) {
            continue;
        }
        match found.iter_mut().find(|(_, r, _)| *r == real) {
            Some((same, ..)) => same.deep |= place.deep,
            None => found.push((place, real, folder)),
        }
    }
    let folders: Vec<PathBuf> = found.iter().filter(|(.., folder)| *folder).map(|(_, r, _)| r.clone()).chain([root]).collect();
    for (place, real, _) in &mut found {
        place.deep &= !folders.iter().any(|other| other != real && other.starts_with(&*real));
    }
    // One in a folder that is looked at whole is seen there: not twice, by two names.
    let whole: Vec<PathBuf> = found.iter().filter(|(p, _, folder)| p.deep && *folder).map(|(_, r, _)| r.clone()).collect();
    found.into_iter().filter(|(_, real, _)| !whole.iter().any(|w| real != w && real.starts_with(w))).map(|(place, ..)| place).collect()
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().to_string()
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

/// `f` of each item, by THREADS threads of their own; None for the ones not done by `end`.
/// It never waits past it: a folder on a network drive that stopped answering can hold a
/// call for minutes, and that thread is left behind, with what it needs, to end on its own
/// or with the process. When all is done in time no thread is left, not even one ending:
/// `corral eval` makes its copy right after (crate::witness).
pub(crate) fn in_parallel<T, R, F>(items: Vec<T>, end: Instant, f: F) -> Vec<(T, Option<R>)>
where
    T: Clone + Send + Sync + 'static,
    R: Send + 'static,
    F: Fn(&T) -> R + Send + Sync + 'static,
{
    let mut out: Vec<Option<R>> = items.iter().map(|_| None).collect();
    let work = Arc::new((items.clone(), f, AtomicUsize::new(0)));
    let (done, results) = std::sync::mpsc::channel();
    let mut threads = Vec::new();
    for _ in 0..THREADS.min(items.len()) {
        let (work, done) = (work.clone(), done.clone());
        // One that can't be started leaves its items to the others.
        threads.extend(std::thread::Builder::new().spawn(move || {
            let (items, f, next) = &*work;
            while Instant::now() < end {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                if done.send((i, f(item))).is_err() {
                    break;
                }
            }
        }));
    }
    // Only the threads hold it now: the wait ends when the last one does.
    drop(done);
    loop {
        match results.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok((i, r)) => out[i] = Some(r),
            // Each has done its work and only has to end.
            Err(RecvTimeoutError::Disconnected) => {
                threads.into_iter().for_each(|t| drop(t.join()));
                break;
            }
            Err(RecvTimeoutError::Timeout) => break,
        }
    }
    items.into_iter().zip(out).collect()
}

/// A file's size and time, as crate::files lists them.
fn facts(meta: &std::fs::Metadata) -> (u64, u128) {
    (meta.len(), meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()))
}

/// The files and folders in a folder, not following links. Not hidden ones, which hold
/// settings and caches that change on their own, nor the lock files Office leaves.
fn read_folder(dir: &Path, end: Instant) -> std::io::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let (mut inside, mut folders) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(dir)? {
        if Instant::now() >= end {
            return Err(ErrorKind::TimedOut.into());
        }
        let entry = entry?;
        let name = entry.file_name();
        let shown = name.to_string_lossy();
        if shown.starts_with('.') || shown.starts_with("~$") {
            continue;
        }
        match entry.file_type() {
            Ok(k) if k.is_dir() && !files::SKIP.iter().any(|s| name == *s) => folders.push(entry.path()),
            Ok(k) if k.is_file() => inside.push(entry.path()),
            // Not known what it is: the folder isn't read whole, unless it just went away.
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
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
    let waiting = files::slow_now(sdir, started);
    let mut out = Listing::default();
    let mut late = vec![false; places.len()];
    // Each with the place it is in, by its number.
    let mut folders: Vec<(usize, PathBuf)> = Vec::new();
    let mut found: Vec<(usize, PathBuf)> = Vec::new();
    let looked: Vec<(usize, PathBuf)> = places.iter().enumerate().map(|(i, p)| (i, p.path.clone())).filter(|(_, p)| !waiting.contains(&shown(p))).collect();
    out.unread.extend(places.iter().map(|p| shown(&p.path)).filter(|p| waiting.contains(p)));
    let gone = |e: &std::io::Error| matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
    for ((i, path), meta) in in_parallel(looked.clone(), end, |(_, p)| std::fs::metadata(p)) {
        match meta {
            None => late[i] = true,
            Some(Ok(m)) if m.is_dir() => folders.push((i, path)),
            Some(Ok(m)) if m.is_file() => {
                out.files.insert(shown(&path), facts(&m));
            }
            Some(Err(e)) if !gone(&e) => out.unread.push(shown(&path)),
            Some(_) => {}
        }
    }
    while !folders.is_empty() {
        let mut next = Vec::new();
        for ((i, dir), read) in in_parallel(folders, end, move |(_, d)| read_folder(d, end)) {
            match read {
                None => late[i] = true,
                Some(Err(e)) if e.kind() == ErrorKind::TimedOut => late[i] = true,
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
    for ((i, file), meta) in in_parallel(found, end, |(_, f)| std::fs::metadata(f)) {
        match meta {
            None => late[i] = true,
            Some(Ok(m)) => {
                out.files.insert(shown(&file), facts(&m));
            }
            Some(Err(e)) if !gone(&e) => out.unread.push(shown(&file)),
            Some(Err(_)) => {}
        }
    }
    for (i, path) in looked {
        if late[i] {
            out.unread.push(shown(&path));
            files::remember_slow(sdir, started, &path);
        } else {
            files::forget_slow(sdir, started, &path);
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

    /// A job's files: in a folder its console names, compared with what was there; in one only
    /// its own variables named, by the files' times, and said so. A folder in one that was
    /// looked at whole doesn't make the rest of that one look removed.
    #[test]
    fn a_job_s_folders_are_looked_at_before_it_and_once_it_ended() {
        let (_base, project, shared, jobs) = folders("job");
        let (known, learned, console) = (shared.join("known"), shared.join("learned"), jobs.join("console"));
        for d in [&known.join("maps"), &known.join("other"), &learned, &console] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(known.join("other/kept.csv"), "1").unwrap();
        std::fs::write(learned.join("old.csv"), "1").unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options().write(true).open(learned.join("old.csv")).unwrap().set_modified(long_ago).unwrap();
        vars(&console, &[&known]);
        let b = before_job(&jobs, std::slice::from_ref(&console), "source('config.R')", "r", &project);
        let since = SystemTime::now();
        std::fs::write(known.join("maps/a.png"), "a").unwrap();
        std::fs::write(learned.join("b.csv"), "b").unwrap();
        let named: Vec<String> = [&known.join("maps"), &learned, &project].iter().map(|p| p.display().to_string()).collect();
        let c = changed_in_job(&b, &jobs, &project, &named, since);
        let mut got = found(&c);
        got.sort();
        assert_eq!(got.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), [known.join("maps/a.png").to_str().unwrap(), learned.join("b.csv").to_str().unwrap()]);
        let by_time = |end: &str| c.items.iter().find(|i| i.get("path").str().unwrap().ends_with(end)).unwrap().get("by_time").clone();
        assert_eq!((by_time("a.png"), by_time("b.csv")), (Value::Null, Value::Bool(true)));
        // One made long before the job and written by it changed: the folder wasn't looked at then.
        std::fs::write(learned.join("old.csv"), "12").unwrap();
        let later = SystemTime::now() + Duration::from_secs(60);
        let old = found(&changed_in_job(&b, &jobs, &project, &named, since)).into_iter().find(|(p, _)| p.ends_with("old.csv"));
        assert!(old.is_some());
        assert!(changed_in_job(&b, &jobs, &project, &named[1..2], later).items.iter().all(|i| !i.get("path").str().unwrap().contains("learned")));
    }

    /// A folder looked at before the job for its own files alone (the code completes a name
    /// in it) is looked at whole when a variable of the job held it, or one inside it.
    #[test]
    fn a_folder_looked_at_for_its_own_files_doesn_t_cover_the_ones_in_it() {
        let (_base, project, shared, jobs) = folders("shallow");
        std::fs::create_dir_all(shared.join("maps/north")).unwrap();
        std::fs::write(shared.join("kept.csv"), "1").unwrap();
        let code = format!("write.csv(x, sprintf('{}/summary_%s.csv', region))", shared.display());
        let b = before_job(&jobs, &[], &code, "r", &project);
        assert_eq!(b.places, [Place { path: shared.clone(), deep: false }]);
        let since = SystemTime::now();
        std::fs::write(shared.join("summary_1.csv"), "1").unwrap();
        std::fs::write(shared.join("maps/north/a.csv"), "1").unwrap();
        for learned in [shared.clone(), shared.join("maps")] {
            let mut got: Vec<(String, Value)> = changed_in_job(&b, &jobs, &project, &[learned.display().to_string()], since).items.iter()
                .map(|i| (i.get("path").str().unwrap().to_string(), i.get("by_time").clone())).collect();
            got.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!(got, [(shared.join("maps/north/a.csv").display().to_string(), Value::Bool(true)),
                             (shared.join("summary_1.csv").display().to_string(), Value::Null)], "{}", learned.display());
        }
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
        let done = in_parallel(items.clone(), Instant::now() + Duration::from_secs(20), |i| i * 2);
        assert!(done.len() == 500 && done.iter().enumerate().all(|(i, d)| *d == (i, Some(i * 2))));
        assert!(in_parallel(items, Instant::now(), |i| *i).iter().all(|(_, d)| d.is_none()));
        assert!(in_parallel(Vec::<usize>::new(), Instant::now(), |i| *i).is_empty());
    }

    /// A call that a disk holds (a network drive that stopped answering) isn't waited for:
    /// the rest is done, and that one is missing.
    #[test]
    fn a_call_that_hangs_is_left_behind() {
        let start = Instant::now();
        let done = in_parallel(vec![0, 1, 2, 3], start + Duration::from_millis(300), |i| {
            if *i == 2 {
                std::thread::sleep(Duration::from_secs(20));
            }
            *i
        });
        assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
        assert_eq!(done, [(0, Some(0)), (1, Some(1)), (2, None), (3, Some(3))]);
    }

    /// A file the code names in a folder the session names doesn't keep Corral from the
    /// folders in it, and is listed once, through a link too.
    #[test]
    fn a_file_named_in_a_named_folder_is_seen_there() {
        let (base, project, shared, session) = folders("within");
        std::os::unix::fs::symlink(&shared, base.join("link")).unwrap();
        std::fs::create_dir_all(shared.join("maps")).unwrap();
        vars(&session, &[&shared, &shared.join("a.png")]);
        let code = format!("ggsave('{}', p)", base.join("link/b.png").display());
        let b = before(&session, None, &code, "r", &project).unwrap();
        assert_eq!(b.places, [Place { path: shared.clone(), deep: true }]);
        for f in ["a.png", "b.png", "maps/c.png"] {
            std::fs::write(shared.join(f), "1").unwrap();
        }
        let got: Vec<String> = found(&changed(&b, &session, None)).into_iter().map(|(p, _)| p).collect();
        assert_eq!(got, ["a.png", "b.png", "maps/c.png"].map(|f| shared.join(f).display().to_string()));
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
