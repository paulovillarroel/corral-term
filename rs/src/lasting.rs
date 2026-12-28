//! What you allowed for a project, past the session where you said yes. A session's own
//! grants (crate::profile) end with it, so the same database password asked again in each
//! new one: on a real project, 8 of 11 questions in three sessions were about something
//! already allowed in an earlier session of the same project.
//!
//! Only what is named exactly lasts (crate::risk::lasts): an environment variable, a
//! credentials file a script reads, an address, or a call in a script. The last one lasts
//! while that script is the one you allowed, told by its SHA-256: changed, it asks again.
//! What can't be undone asks every time, as in a session. And only in the balanced profile:
//! a project that asks for everything, or a sensitive one, keeps nothing and uses nothing
//! (crate::profile decides that).
//!
//! They are kept in Corral's state folder, by the project's folder, never in the
//! repository, so a project you clone brings none. `corral profile` lists them, and
//! `corral profile --forget` asks again.

use crate::env;
use crate::json::{obj, Value};
use crate::risk::Lasts;
use std::io;
use std::path::{Path, PathBuf};

/// The largest script a grant is tied to, as the largest one Corral reads.
const SCRIPT_MOST: u64 = 1 << 20;

/// Something allowed for a project: the grant (crate::risk::grants), the folder its name is
/// read from (None when it means the same anywhere), and the SHA-256 of the script it is
/// named with, when it is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Lasting {
    pub grant: String,
    pub place: Option<PathBuf>,
    pub script: Option<String>,
}

impl Lasting {
    /// `grant`, as it is now, if it is one that can last. None for a script Corral can't
    /// read: it couldn't tell when it changed.
    pub(crate) fn of(grant: &str, place: Option<&Path>) -> Option<Lasting> {
        let script = match crate::risk::lasts(grant) {
            Lasts::No => return None,
            Lasts::ByName => None,
            Lasts::WithScript(name) => Some(fingerprint(&crate::risk::resolve_path(place, name)?)?),
        };
        Some(Lasting { grant: grant.to_string(), place: place.map(Path::to_path_buf), script })
    }

    /// Whether it still is what you allowed: its script, the same.
    fn holds(&self) -> bool {
        Lasting::of(&self.grant, self.place.as_deref()).as_ref() == Some(self)
    }

    fn same_name(&self, other: &Lasting) -> bool {
        self.grant == other.grant && self.place == other.place
    }

    fn json(&self) -> Value {
        let mut v = obj(vec![("grant", self.grant.as_str().into())]);
        if let Some(p) = &self.place {
            v.set("in", p.display().to_string().into());
        }
        if let Some(s) = &self.script {
            v.set("script", s.as_str().into());
        }
        v
    }

    fn from(v: &Value) -> Option<Lasting> {
        Some(Lasting {
            grant: v.get("grant").str()?.to_string(),
            place: v.get("in").str().map(PathBuf::from),
            script: v.get("script").str().map(String::from),
        })
    }
}

/// A script's SHA-256, or None when it isn't a file of at most SCRIPT_MOST bytes.
fn fingerprint(path: &Path) -> Option<String> {
    let small = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= SCRIPT_MOST);
    small.then(|| std::fs::read(path).ok()).flatten().map(|b| crate::sha256::sha256_hex(&b))
}

/// Where they are kept. A test has its own, or none: it never reads or writes yours.
#[cfg(not(test))]
pub(crate) fn file() -> Option<PathBuf> {
    Some(env::state_dir().join("allowed-projects.json"))
}

#[cfg(test)]
thread_local! {
    pub(crate) static FILE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn file() -> Option<PathBuf> {
    FILE.with(|f| f.borrow().clone())
}

/// Every project's, as the file has them: (folder, what you allowed there).
fn all(file: &Path) -> Vec<(String, Vec<Lasting>)> {
    match env::read_json(file).get("projects") {
        Value::Obj(p) => p.iter().map(|(k, v)| (k.clone(), v.arr().iter().filter_map(Lasting::from).collect())).collect(),
        _ => Vec::new(),
    }
}

fn save(file: &Path, projects: &[(String, Vec<Lasting>)]) -> io::Result<()> {
    let list = projects.iter().filter(|(_, l)| !l.is_empty())
        .map(|(k, l)| (k.clone(), Value::Arr(l.iter().map(Lasting::json).collect()))).collect();
    env::write_private(file, obj(vec![("projects", Value::Obj(list))]).to_json().as_bytes())
}

/// Change the file with no other Corral changing it meanwhile: two consoles can be answered
/// at the same time.
fn change(edit: impl FnOnce(&mut Vec<(String, Vec<Lasting>)>)) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let file = file().ok_or_else(|| io::Error::other("no state folder"))?;
    let lock = std::fs::File::create(file.with_extension("lock"))?;
    if !crate::audit::lock_fd(lock.as_raw_fd()) {
        return Err(io::Error::last_os_error());
    }
    let before = all(&file);
    let mut projects = before.clone();
    edit(&mut projects);
    if projects == before { Ok(()) } else { save(&file, &projects) }
}

/// What you allowed for `project` that still holds, in the order you did.
pub(crate) fn holding(project: &Path) -> Vec<Lasting> {
    holding_of(project, |_| true)
}

/// The same, of those `wanted`: only their scripts are read, to see if they changed.
pub(crate) fn holding_of(project: &Path, wanted: impl Fn(&Lasting) -> bool) -> Vec<Lasting> {
    let Some(file) = file() else { return Vec::new() };
    let key = project.display().to_string();
    all(&file).into_iter().find(|(k, _)| *k == key).map(|(_, l)| l).unwrap_or_default()
        .into_iter().filter(|l| wanted(l) && l.holds()).collect()
}

/// Keep `these`, each with its project. One allowed again takes the place of the one from
/// before (its script changed), and projects whose folder is gone go too.
pub(crate) fn keep(these: &[(PathBuf, Lasting)]) -> io::Result<()> {
    change(|projects| {
        projects.retain(|(k, _)| Path::new(k).is_dir());
        for (project, l) in these {
            let key = project.display().to_string();
            if !projects.iter().any(|(k, _)| *k == key) {
                projects.push((key.clone(), Vec::new()));
            }
            if let Some((_, list)) = projects.iter_mut().find(|(k, _)| *k == key) {
                match list.iter_mut().find(|x| x.same_name(l)) {
                    Some(x) => *x = l.clone(),
                    None => list.push(l.clone()),
                }
            }
        }
    })
}

/// Ask again for all you allowed for `project`.
pub(crate) fn forget(project: &Path) -> io::Result<()> {
    let key = project.display().to_string();
    match file() {
        Some(f) if f.exists() => change(|projects| projects.retain(|(k, _)| *k != key)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What lasts is told apart by its name and, for a call in a script, by the script as it
    /// was: changed, gone or unreadable, it asks again; put back as it was, it holds.
    #[test]
    fn a_call_in_a_script_lasts_while_the_script_is_the_same() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-lasting-{}", std::process::id())));
        FILE.with(|f| *f.borrow_mut() = Some(dir.join("allowed.json")));
        let project = dir.join("clinic");
        std::fs::create_dir_all(&project).unwrap();
        let script = project.join("load.R");
        std::fs::write(&script, "source(f)\n").unwrap();
        let call = Lasting::of("dynamic: source (load.R)", Some(&project)).unwrap();
        let variable = Lasting::of(&format!("secrets: $DB_{}", "PASSWORD"), Some(&project)).unwrap();
        assert!(call.script.is_some() && variable.script.is_none());
        // Without a script to read, there is nothing to tell a change by.
        assert_eq!(Lasting::of("dynamic: source (gone.R)", Some(&project)), None);
        assert_eq!(Lasting::of("dynamic: source (load.R)", None), None);
        keep(&[(project.clone(), call.clone()), (project.clone(), variable.clone())]).unwrap();
        assert_eq!(holding(&project), [call.clone(), variable.clone()]);
        assert!(holding(&dir).is_empty(), "another folder's");
        std::fs::write(&script, "source(g)\n").unwrap();
        assert_eq!(holding(&project), [variable.clone()]);
        std::fs::write(&script, "source(f)\n").unwrap();
        assert_eq!(holding(&project).len(), 2);
        // Allowed again after a change, the new one takes its place.
        std::fs::write(&script, "source(g)\n").unwrap();
        keep(&[(project.clone(), Lasting::of("dynamic: source (load.R)", Some(&project)).unwrap())]).unwrap();
        assert_eq!(holding(&project).len(), 2);
        assert_eq!(all(&dir.join("allowed.json"))[0].1.len(), 2);
        // A project that is gone goes with the next one kept; forgetting is one project's.
        let other = dir.join("other");
        std::fs::create_dir_all(&other).unwrap();
        keep(&[(other.clone(), variable.clone())]).unwrap();
        forget(&project).unwrap();
        assert!(holding(&project).is_empty() && holding(&other).len() == 1);
        std::fs::remove_dir_all(&other).unwrap();
        keep(&[(project.clone(), variable)]).unwrap();
        assert_eq!(all(&dir.join("allowed.json")).len(), 1);
        FILE.with(|f| *f.borrow_mut() = None);
    }

    /// A file edited by hand can't allow what a yes couldn't.
    #[test]
    fn a_file_edited_by_hand_allows_nothing_more() {
        let delete = format!("deletes: unlink (etl.R) #{}", "a".repeat(64));
        assert_eq!(Lasting::of(&delete, None), None);
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-lasting-hand-{}", std::process::id())));
        FILE.with(|f| *f.borrow_mut() = Some(dir.join("allowed.json")));
        let list = r#"[{"grant":"files"},{"grant":"deletes: unlink"},{"grant":"deletes: unlink (etl.R)"},{"grant":"secrets: .env"},{"grant":"database: UPDATE (etl.R)"},{"grant":"packages: install.packages"},{"in":"/x"},7]"#;
        std::fs::write(dir.join("allowed.json"), format!(r#"{{"projects":{{"{}":{list}}}}}"#, dir.display())).unwrap();
        assert!(holding(&dir).is_empty(), "{:?}", holding(&dir));
        FILE.with(|f| *f.borrow_mut() = None);
    }
}
