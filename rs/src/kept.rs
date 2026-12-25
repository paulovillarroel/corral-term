//! What a job leaves for the console: `corral run --keep NAME` saves the objects it names
//! as the job ends, and `corral_kept("NAME")` in the R or Python console brings one there.
//!
//! A job is a process of its own, and what it made goes with it. On a real log, a third of
//! the requests that took long were for an object a later one went on with: a query of
//! minutes, a model. Without this, such a job writes a file of its own somewhere, reads it
//! in the console and forgets it there, with data in it.
//!
//! r/verify.R and py/verify.py save them, in the format the checkpoints have (RDS, pickle),
//! in the job's folder, which only you can open: kept/1.rds, kept/2.rds… in the order they
//! were asked for, since two names can be one file name where case doesn't count. They go
//! when the last console of their language in the project is closed (let_go), and with the
//! job's folder after a day. A crash closes nothing: what was kept is there for the next.
//!
//! The consoles ask here which job's it is (`corral _kept`), so that R and Python answer
//! the same. It is always the last job that was asked for that name: one still running, or
//! one that couldn't keep it, is said, and never an older object in its place. What a job
//! made in a sensitive project doesn't enter a session that isn't marked sensitive, where
//! an agent would see its values.

use crate::env;
use crate::i18n::tr;
use crate::jobs;
use crate::json::{obj, Value};
use std::path::{Path, PathBuf};

/// The folder of a job's kept objects.
pub(crate) fn folder(jdir: &Path) -> PathBuf {
    jdir.join("kept")
}

fn console_of(lang: &str) -> &'static str {
    if lang == "python" { "Python" } else { "R" }
}

/// The names `--keep` was given, each once: it can be repeated, and take several with commas.
pub(crate) fn names(given: &[String], lang: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for n in given.iter().flat_map(|g| g.split(',')).map(str::trim) {
        let starts = |c: char| c.is_alphabetic() || c == '_' && lang == "python" || c == '.' && lang == "r";
        let goes_on = |c: char| c.is_alphanumeric() || c == '_' || c == '.' && lang == "r";
        if !(n.starts_with(starts) && n.chars().all(goes_on)) {
            return Err(trf!("--keep takes the name of an object the code leaves in {}, not {n:?}", "--keep lleva el nombre de un objeto que el código deja en {}, no {n:?}", console_of(lang)));
        }
        if !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    }
    Ok(out)
}

/// What was kept of what was `asked` for, and what wasn't and why, from what R or Python
/// noted (`outcome`), one entry for each name in the same order. With `stopped`, or with
/// nothing noted (it was killed), nothing was.
pub(crate) fn of(outcome: &Value, asked: &[String], lang: &str, stopped: bool) -> (Vec<Value>, Vec<Value>) {
    let (mut kept, mut not) = (Vec::new(), Vec::new());
    let ext = if lang == "python" { "pkl" } else { "rds" };
    let noted = outcome.get("kept").arr();
    for (i, name) in asked.iter().enumerate() {
        let why = match noted.get(i) {
            _ if stopped => "stopped",
            None => "killed",
            Some(o) => match o.get("why").str() {
                Some(why) => why,
                None => {
                    // The shape as `objects` has it, under the name that was asked for.
                    let mut named = o.clone();
                    named.set("name", name.as_str().into());
                    let mut item = crate::verify::objects(&obj(vec![("objects", Value::Arr(vec![named]))])).pop().unwrap_or_else(Value::obj);
                    item.set("name", name.as_str().into());
                    item.set("file", format!("{}.{ext}", i + 1).into());
                    if o.get("pointer") == &Value::Bool(true) {
                        item.set("pointer", true.into());
                    }
                    kept.push(item);
                    continue;
                }
            },
        };
        let mut item = obj(vec![("name", name.as_str().into()), ("why", why.into())]);
        if let Some(e) = noted.get(i).and_then(|o| o.get("error").str()).filter(|_| why == "error") {
            item.set("error", crate::audit::one_line(e).chars().take(300).collect::<String>().into());
        }
        not.push(item);
    }
    (kept, not)
}

/// An object in a few words: its class and its size.
fn shape(o: &Value) -> String {
    let class = o.get("class").str().unwrap_or("?");
    match (o.get("rows").num(), o.get("cols").num()) {
        (Some(r), Some(c)) => format!("{class}, {r} × {c}"),
        _ => class.to_string(),
    }
}

/// Why one isn't there. `restricted`: without R's or Python's own words, which can hold values.
fn why_not(o: &Value, restricted: bool) -> String {
    match o.get("why").str().unwrap_or("") {
        "missing" => tr("the code left no object with that name", "el código no dejó ningún objeto con ese nombre").into(),
        "connection" => tr("a connection can't leave the process that opened it", "una conexión no puede salir del proceso que la abrió").into(),
        "stopped" => tr("the job was stopped", "el trabajo fue detenido").into(),
        "killed" => tr("the job ended before it could save it", "el trabajo terminó antes de poder guardarlo").into(),
        _ => match o.get("error").str().filter(|_| !restricted) {
            Some(e) => trf!("it couldn't be saved: {}", "no se pudo guardar: {}", crate::term::visible(e, false).0),
            None => tr("it couldn't be saved", "no se pudo guardar").into(),
        },
    }
}

/// What `corral run` says of them as the job ends.
pub(crate) fn lines(job: &Value, restricted: bool) -> Vec<String> {
    let mut out = Vec::new();
    let kept = job.get("kept").arr();
    if let Some(first) = kept.first().and_then(|o| o.get("name").str()) {
        let each: Vec<String> = kept.iter().map(|o| format!("{} ({})", o.get("name").str().unwrap_or("?"), shape(o))).collect();
        let console = console_of(job.get("lang").str().unwrap_or("r"));
        out.push(trf!("[corral] kept: {}; corral_kept(\"{first}\") brings {first} to the {console} console",
                       "[corral] guardado: {}; corral_kept(\"{first}\") trae {first} a la consola de {console}", each.join(", ")));
        if job.get("status").str() == Some("error") {
            out.push(tr("[corral] the job ended in an error: what it kept is what there was by then", "[corral] el trabajo terminó con un error: lo guardado es lo que había hasta ese momento").into());
        }
        out.extend(kept.iter().filter_map(pointer_line).map(|l| format!("[corral] {l}")));
    }
    out.extend(job.get("not_kept").arr().iter()
        .map(|o| trf!("[corral] not kept: {}: {}", "[corral] no guardado: {}: {}", o.get("name").str().unwrap_or("?"), why_not(o, restricted))));
    out
}

/// A model that wraps C++ (lme4's) comes back whole; an Arrow table doesn't.
fn pointer_line(o: &Value) -> Option<String> {
    let name = o.get("name").str().filter(|_| o.get("pointer") == &Value::Bool(true))?;
    Some(trf!("{name} holds something that lived in the job's own memory (an external pointer): part of it may not work in the console",
              "{name} contiene algo que vivía en la memoria del trabajo (un puntero externo): puede que una parte no funcione en la consola"))
}

/// The names a list of kept objects has.
pub(crate) fn names_in(list: &Value) -> Vec<&str> {
    list.arr().iter().filter_map(|o| o.get("name").str().or(o.str())).collect()
}

/// What a job kept that is still there, to go after something else (` · kept fit, sales`);
/// empty for nothing.
pub(crate) fn after(jdir: &Path, job: &Value) -> String {
    let names = names_in(job.get("kept"));
    if names.is_empty() || !folder(jdir).is_dir() {
        return String::new();
    }
    let more = names.len().saturating_sub(2);
    let shown = crate::term::clip(&names[..names.len() - more].join(", "), 30);
    let more = if more > 0 { format!(" +{more}") } else { String::new() };
    trf!(" · kept {shown}{more}", " · guardó {shown}{more}")
}

/// The console's session closed on purpose: what jobs kept for its language in its
/// project goes, unless another console of that language is still open there. `closing`:
/// the sessions that end now, whose processes may still be there.
pub(crate) fn let_go(lang: &str, project: &Path, closing: &[&str]) {
    let others: Vec<PathBuf> = env::sessions().iter()
        .filter(|s| s.get("lang").str().unwrap_or("r") == lang && !s.get("id").str().is_some_and(|id| closing.contains(&id)))
        .filter_map(|s| s.get("started_in").str().or(s.get("cwd").str()).map(PathBuf::from)).collect();
    let_go_in(&jobs::dir(), lang, project, &others);
}

fn let_go_in(dir: &Path, lang: &str, project: &Path, others: &[PathBuf]) {
    for (jdir, job) in jobs::all(dir) {
        let its = job.get("lang").str() == Some(lang) && job.get("root").str().map(Path::new)
            .is_some_and(|root| jobs::near(root, project) && !others.iter().any(|o| jobs::near(root, o)));
        // One that still runs keeps its objects later, for whoever comes back to them. One
        // that ended can be watched yet, while you look at its output.
        let ended = job.get("state").str() == Some("ended") || !jobs::watched(&jdir);
        if its && ended && folder(&jdir).is_dir() {
            let _ = std::fs::remove_dir_all(folder(&jdir));
        }
    }
}

/// What the console hears: the file to load, what to say of it, and what to warn of.
#[derive(Debug, PartialEq)]
struct Found {
    file: PathBuf,
    note: String,
    warnings: Vec<String>,
}

/// Who asks: a console of `lang`, in `project`, marked sensitive or not.
struct Console<'a> {
    lang: &'a str,
    project: &'a Path,
    sensitive: bool,
    /// Whether an agent there doesn't get what the console prints.
    restricted: bool,
}

impl Console<'_> {
    /// The project's jobs that were asked to keep something, the last one first: those of
    /// this very folder, or with none, of one above or inside it (a script's own folder).
    fn jobs(&self, dir: &Path, keep: impl Fn(&Value) -> bool) -> Vec<(PathBuf, Value)> {
        let mut found: Vec<(PathBuf, Value)> = jobs::all(dir).into_iter().rev().filter(|(_, j)| keep(j))
            .filter(|(_, j)| j.get("root").str().is_some_and(|r| jobs::near(Path::new(r), self.project))).collect();
        let here = |j: &Value| j.get("root").str().map(Path::new) == Some(self.project);
        if found.iter().any(|(_, j)| here(j)) {
            found.retain(|(_, j)| here(j));
        }
        found
    }

    fn find(&self, dir: &Path, name: &str, given: Option<&str>) -> Result<Found, String> {
        let asked = |j: &Value| names_in(j.get("keep")).contains(&name) && given.is_none_or(|g| j.get("id").str().is_some_and(|i| i.starts_with(g)));
        let mine = self.jobs(dir, |j| asked(j) && j.get("lang").str() == Some(self.lang));
        let Some((jdir, job)) = mine.first() else {
            if let Some((_, other)) = self.jobs(dir, asked).first() {
                let theirs = console_of(other.get("lang").str().unwrap_or("r"));
                return Err(trf!("{name} is in {theirs}, where a job kept it: ask for it in the {theirs} console, or have the job write a file both read (Parquet, CSV)",
                                "{name} está en {theirs}, donde lo guardó un trabajo: pídelo en la consola de {theirs}, o haz que el trabajo escriba un archivo que ambos lean (Parquet, CSV)"));
            }
            return Err(match given {
                Some(id) => trf!("no job of the last day that starts with {id} was asked to keep {name} in this project (corral jobs)", "ningún trabajo del último día que empiece con {id} recibió --keep {name} en este proyecto (corral jobs)"),
                None => trf!("no job of the last day was asked to keep {name} in this project: corral run --keep {name} SCRIPT does", "ningún trabajo del último día recibió --keep {name} en este proyecto: corral run --keep {name} SCRIPT lo hace"),
            });
        };
        let id = job.get("id").str().unwrap_or("");
        let what = crate::term::clip(&jobs::what_of(job), 60);
        let item = |j: &Value, list: &str| j.get(list).arr().iter().find(|o| o.get("name").str() == Some(name)).cloned();
        let file_in = |p: &Path, j: &Value| item(j, "kept").and_then(|o| o.get("file").str().map(|f| folder(p).join(f))).filter(|f| f.is_file());
        // Never another object in its place, but a way to ask for one.
        let or_before = |said: String| {
            let before = mine.iter().skip(1).find(|(p, j)| file_in(p, j).is_some()).and_then(|(_, j)| j.get("id").str());
            before.map_or(said.clone(), |b| trf!("{said}. An earlier job kept one: corral_kept(\"{name}\", job = \"{b}\")", "{said}. Un trabajo anterior guardó uno: corral_kept(\"{name}\", job = \"{b}\")"))
        };
        let state = jobs::state_of(jdir, job);
        if matches!(state, "running" | "waiting") {
            let took = jobs::seconds_of(job, state).map(jobs::lasted).unwrap_or_default();
            return Err(or_before(trf!("the job that keeps {name} hasn't ended ({id}, {what}: {}, {took})", "el trabajo que guarda {name} no ha terminado ({id}, {what}: {}, {took})", jobs::state_words(state))));
        }
        let Some(kept) = item(job, "kept") else {
            let why = match item(job, "not_kept") {
                // R's own words can hold a value: not from a job whose output is kept back.
                Some(o) => why_not(&o, self.restricted || job.get("sensitive") == &Value::Bool(true) || job.get("output").str() != Some("full")),
                None if state == "lost" => tr("whoever watched it ended before it did", "quien lo vigilaba terminó antes que él").into(),
                None => trf!("the job {}", "el trabajo: {}", jobs::state_words(state)),
            };
            return Err(or_before(trf!("the last job asked to keep {name} ({id}, {what}) didn't: {why}", "el último trabajo con --keep {name} ({id}, {what}) no lo guardó: {why}")));
        };
        let Some(file) = file_in(jdir, job) else {
            return Err(or_before(trf!("what {id} kept was deleted when the {} console closed: run it again ({what})", "lo que guardó {id} se borró al cerrar la consola de {}: vuelve a correrlo ({what})", console_of(self.lang))));
        };
        if job.get("sensitive") == &Value::Bool(true) && !self.sensitive {
            return Err(trf!("{name} comes from a job in a sensitive project, and this session isn't marked sensitive: agents would see its values. Run corral_sensitive() first, and ask for it again",
                            "{name} viene de un trabajo de un proyecto sensible, y esta sesión no está marcada como sensible: los agentes verían sus valores. Corre corral_sensitive() primero y vuelve a pedirlo"));
        }
        let mut warnings = Vec::new();
        if job.get("status").str() == Some("error") {
            warnings.push(trf!("the job that kept {name} ended in an error: it is what there was by then", "el trabajo que guardó {name} terminó con un error: es lo que había hasta ese momento"));
        }
        warnings.extend(pointer_line(&kept));
        Ok(Found { file, note: trf!("[corral] {name}: from job {id} ({what}), {} ago", "[corral] {name}: del trabajo {id} ({what}), hace {}", ago(job)), warnings })
    }

    /// Each name there is, from the last job that kept it, with its shape and the job.
    fn list(&self, dir: &Path) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for (jdir, job) in self.jobs(dir, |j| j.get("lang").str() == Some(self.lang) && !j.get("kept").arr().is_empty()) {
            for o in job.get("kept").arr().iter().filter(|_| folder(&jdir).is_dir()) {
                let name = o.get("name").str().unwrap_or("");
                if !out.iter().any(|(n, _)| n == name) {
                    let what = crate::term::clip(&jobs::what_of(&job), 50);
                    out.push((name.into(), trf!("{name} ({}): {what}, {} ago", "{name} ({}): {what}, hace {}", shape(o), ago(&job))));
                }
            }
        }
        out
    }
}

fn ago(job: &Value) -> String {
    jobs::lasted(job.get("ended").num().map_or(0.0, |t| jobs::now() - t))
}

/// `corral _kept r|python SESSION [NAME [JOB]]`, which corral_kept() runs: a line for each
/// thing to do with it (`file`, `note`, `warn`, `name`, `error`), a tab and the text.
/// `corral _kept closed r|python SESSION FOLDER`, which a console runs as it closes.
pub fn run(args: &[String]) -> Result<(), String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let line = |k: &str, text: &str| println!("{k}\t{}", crate::audit::one_line(text));
    match words.as_slice() {
        ["closed", lang @ ("r" | "python"), session, project] => let_go(lang, Path::new(project), &[session]),
        [lang @ ("r" | "python"), session, rest @ ..] if rest.len() <= 2 && !session.contains('/') && !session.starts_with('.') => {
            let sdir = env::state_dir().join("sessions").join(session);
            let meta = env::read_json(&sdir.join("meta.json"));
            let here = std::env::current_dir().unwrap_or_default();
            let project = meta.get("started_in").str().or(meta.get("cwd").str()).map(PathBuf::from).unwrap_or(here);
            let project = std::fs::canonicalize(&project).unwrap_or(project);
            let rules = crate::profile::session_rules(&sdir, &meta);
            let console = Console { lang, project: &project, sensitive: rules.sensitive, restricted: rules.output != "full" };
            match rest.first() {
                Some(name) => match console.find(&jobs::dir(), name, rest.get(1).copied()) {
                    Ok(f) => {
                        line("note", &f.note);
                        f.warnings.iter().for_each(|w| line("warn", w));
                        println!("file\t{}", f.file.display());
                    }
                    Err(e) => line("error", &e),
                },
                None => {
                    let there = console.list(&jobs::dir());
                    if there.is_empty() {
                        line("note", tr("[corral] no job has kept anything for this console: corral run --keep NAME SCRIPT does", "[corral] ningún trabajo guardó algo para esta consola: corral run --keep NOMBRE SCRIPT lo hace"));
                    }
                    for (name, about) in &there {
                        line("name", name);
                        line("note", &format!("[corral] {about}"));
                    }
                }
            }
        }
        _ => return Err(tr("corral _kept is for the consoles: corral_kept(\"NAME\") in R or Python", "corral _kept es para las consolas: corral_kept(\"NOMBRE\") en R o Python").into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    fn list(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    /// A name goes to R or Python as it is, and into messages: only what can be one.
    #[test]
    fn only_an_objects_name_is_kept() {
        assert_eq!(names(&list(&["fit, sales", "fit", "año_2026"]), "python").unwrap(), ["fit", "sales", "año_2026"]);
        assert_eq!(names(&list(&[".old,by.region"]), "r").unwrap(), [".old", "by.region"]);
        assert!(names(&[], "r").unwrap().is_empty());
        for (wrong, lang) in [("a/b", "r"), ("../a", "r"), ("", "r"), ("a,", "r"), ("2x", "r"), ("_a", "r"), ("a.b", "python"), ("a b", "python"), ("a;b", "r"), ("$a", "r"), ("a\nb", "python")] {
            assert!(names(&list(&[wrong]), lang).is_err(), "{wrong:?} in {lang}");
        }
    }

    /// What R or Python noted, by its place in what was asked: the shape with no value, or
    /// why it isn't there. A job stopped, or killed before it noted anything, kept nothing.
    #[test]
    fn what_was_kept_and_what_was_not() {
        let asked = list(&["sales", "con", "gone", "big", "m"]);
        let outcome = crate::json::parse(r#"{"kept":[{"name":"sales","class":"data.frame","rows":3,"cols":2,"first":4711},{"why":"connection"},{"why":"missing"},
            {"why":"error","error":"disk full: 4711"},{"class":"lmerMod","length":1,"pointer":true}]}"#).unwrap();
        let (kept, not) = of(&outcome, &asked, "r", false);
        assert_eq!(names_in(&Value::Arr(kept.clone())), ["sales", "m"]);
        assert_eq!((kept[0].get("file").str(), kept[1].get("file").str()), (Some("1.rds"), Some("5.rds")));
        assert_eq!(names_in(&Value::Arr(not.clone())), ["con", "gone", "big"]);
        let job = |lang: &str, status: &str| obj(vec![("lang", lang.into()), ("status", status.into()), ("kept", Value::Arr(kept.clone())), ("not_kept", Value::Arr(not.clone()))]);
        let said = lines(&job("r", "ok"), false).join("\n");
        assert!(said.contains("sales (data.frame, 3 × 2), m (lmerMod); corral_kept(\"sales\")") && said.contains("disk full: 4711"), "{said}");
        assert_eq!(said.lines().count(), 5, "{said}");
        // With the output kept from the agent, no words of R's own. After an error, it is said.
        let said = lines(&job("r", "error"), true).join("\n");
        assert!(!said.contains("4711") && said.lines().count() == 6, "{said}");
        assert_eq!(of(&outcome, &asked, "python", false).0[0].get("file").str(), Some("1.pkl"));
        for (outcome, stopped, why) in [(&outcome, true, "stopped"), (&Value::Null, false, "killed")] {
            let (kept, not) = of(outcome, &asked, "r", stopped);
            assert!(kept.is_empty() && not.len() == 5 && not.iter().all(|o| o.get("why").str() == Some(why)));
        }
        assert!(lines(&obj(vec![("lang", "r".into())]), false).is_empty());
    }

    /// The jobs of a day: a folder each, with what it kept.
    struct Jobs(crate::testdir::Gone, Vec<std::fs::File>);

    impl Jobs {
        fn new(name: &str) -> Jobs {
            Jobs(crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-kept-{name}-{}", std::process::id()))), Vec::new())
        }

        fn dir(&self) -> &Path {
            &self.0 .0
        }

        fn add(&mut self, id: &str, asked: u32, root: &str, more: &str, files: &[&str]) {
            let d = self.dir().join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("job.json"), format!(r#"{{"id":"{id}","asked":{asked},"ended":{asked},"root":"{root}","command":"corral run fit.R",{more}}}"#)).unwrap();
            let f = std::fs::File::create(d.join("watched")).unwrap();
            if more.contains(r#""state":"running""#) || more.contains(r#""watched":true"#) {
                // SAFETY: flock on a file this test keeps open.
                assert_eq!(unsafe { crate::eval::flock(f.as_raw_fd(), crate::eval::LOCK_EX | crate::eval::LOCK_NB) }, 0);
                self.1.push(f);
            }
            if !files.is_empty() {
                std::fs::create_dir_all(folder(&d)).unwrap();
            }
            for f in files {
                std::fs::write(folder(&d).join(f), "x").unwrap();
            }
        }
    }

    const FIT: &str = r#""lang":"r","state":"ended","status":"ok","keep":["fit"],"kept":[{"name":"fit","class":"lm","file":"1.rds"}]"#;

    /// Always the last job asked for that name, in this project and this language: when
    /// that one can't give it, it is said, with the earlier one there is, and never given.
    #[test]
    fn a_name_is_the_last_jobs_that_was_asked_for_it() {
        let mut jobs = Jobs::new("find");
        jobs.add("1-other", 9, "/p/other", FIT, &["1.rds"]);
        jobs.add("1-a", 1, "/p/a", FIT, &["1.rds"]);
        jobs.add("2-b", 2, "/p/a", &FIT.replace(r#""ok""#, r#""error""#), &["1.rds"]);
        jobs.add("3-inside", 8, "/p/a/sub", FIT, &["1.rds"]);
        let console = |lang: &'static str, sensitive: bool| Console { lang, project: Path::new("/p/a"), sensitive, restricted: sensitive };
        let file = |r: &Result<Found, String>| r.as_ref().map(|f| f.file.strip_prefix(jobs.dir()).unwrap().display().to_string()).map_err(String::clone);
        let found = console("r", false).find(jobs.dir(), "fit", None);
        assert_eq!(file(&found).unwrap(), "2-b/kept/1.rds");
        assert_eq!(found.unwrap().warnings.len(), 1, "it ended in an error");
        assert_eq!(file(&console("r", false).find(jobs.dir(), "fit", Some("1-a"))).unwrap(), "1-a/kept/1.rds");
        // In a folder no job ran from, those above or inside it.
        let near = Console { lang: "r", project: Path::new("/p/a/sub/deep"), sensitive: false, restricted: false };
        assert_eq!(file(&near.find(jobs.dir(), "fit", None)).unwrap(), "3-inside/kept/1.rds");
        let theirs = console("python", false).find(jobs.dir(), "fit", None).unwrap_err();
        assert!(theirs.contains("Parquet") && theirs.contains(" R"), "{theirs}");
        assert!(console("r", false).find(jobs.dir(), "nothing", None).unwrap_err().contains("--keep nothing"));
        assert!(console("r", false).find(jobs.dir(), "fit", Some("9")).is_err());

        // One that runs, one stopped, one whose folder went: the earlier one is offered.
        let mut n = 10;
        for (more, files) in [(r#""lang":"r","state":"running","started":1,"keep":["fit"]"#, &[][..]),
                              (r#""lang":"r","state":"ended","status":"stopped","keep":["fit"],"not_kept":[{"name":"fit","why":"stopped"}]"#, &[]),
                              (r#""lang":"r","state":"ended","status":"not run","keep":["fit"]"#, &[]),
                              (FIT, &[])] {
            n += 1;
            jobs.add(&format!("{n}-late"), n, "/p/a", more, files);
            let said = console("r", false).find(jobs.dir(), "fit", None).unwrap_err();
            assert!(said.contains(&format!("{n}-late")) && said.contains(r#"corral_kept("fit", job = "2-b")"#), "{said}");
        }
    }

    /// Why a job couldn't save one is told without R's own words, which can hold a value,
    /// when the job's output, or the console's, is kept from agents.
    #[test]
    fn an_error_from_a_restricted_job_has_no_values() {
        let failed = r#""lang":"r","state":"ended","status":"ok","keep":["fit"],"not_kept":[{"name":"fit","why":"error","error":"bad level: 4711"}]"#;
        for (more, restricted, told) in [(r#""output":"full""#, false, true), (r#""output":"full""#, true, false), (r#""output":"structure""#, false, false),
                                         (r#""output":"review""#, false, false), (r#""output":"full","sensitive":true"#, false, false)] {
            let mut jobs = Jobs::new("error");
            jobs.add("1-a", 1, "/p/a", &format!("{failed},{more}"), &[]);
            let said = Console { lang: "r", project: Path::new("/p/a"), sensitive: false, restricted }.find(jobs.dir(), "fit", None).unwrap_err();
            assert_eq!(said.contains("4711"), told, "{more} {restricted}: {said}");
        }
    }

    /// What a job in a sensitive project made enters only a session with the same mark.
    #[test]
    fn a_sensitive_jobs_objects_stay_in_sensitive_sessions() {
        let mut jobs = Jobs::new("sensitive");
        jobs.add("1-a", 1, "/p/a", &format!(r#"{FIT},"sensitive":true"#), &["1.rds"]);
        let find = |sensitive| Console { lang: "r", project: Path::new("/p/a"), sensitive, restricted: sensitive }.find(jobs.dir(), "fit", None);
        assert!(find(false).unwrap_err().contains("corral_sensitive()"));
        assert!(find(true).is_ok());
    }

    /// Each name once, from the last job that kept it, while it is there.
    #[test]
    fn what_there_is_to_bring() {
        let mut jobs = Jobs::new("list");
        let two = r#""lang":"r","state":"ended","status":"ok","keep":["d","fit"],"kept":[{"name":"d","class":"tbl_df","rows":5,"cols":2,"file":"1.rds"},{"name":"fit","class":"glm","file":"2.rds"}]"#;
        jobs.add("1-a", 1, "/p/a", FIT, &["1.rds"]);
        jobs.add("2-b", 2, "/p/a", two, &["1.rds", "2.rds"]);
        jobs.add("3-c", 3, "/p/a", FIT, &[]);
        let there = Console { lang: "r", project: Path::new("/p/a"), sensitive: false, restricted: false }.list(jobs.dir());
        assert_eq!(there.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["d", "fit"]);
        assert!(there[0].1.starts_with("d (tbl_df, 5 × 2): fit.R") && there[1].1.starts_with("fit (glm)"), "{there:?}");
        let all = jobs::all(jobs.dir());
        assert!(after(&all[1].0, &all[1].1).ends_with(" d, fit") && after(&all[2].0, &all[2].1).is_empty());
    }

    /// Closing a console lets go what jobs kept for it: not another language's, nor another
    /// project's, nor what a console still open there can ask for, nor a job's that runs.
    #[test]
    fn closing_the_console_lets_go_of_it() {
        let mut jobs = Jobs::new("close");
        jobs.add("1-r", 1, "/p/a", FIT, &["1.rds"]);
        jobs.add("2-inside", 2, "/p/a/sub", FIT, &["1.rds"]);
        jobs.add("3-py", 3, "/p/a", &FIT.replace(r#""r""#, r#""python""#), &["1.pkl"]);
        jobs.add("4-other", 4, "/p/other", FIT, &["1.rds"]);
        jobs.add("5-runs", 5, "/p/a", r#""lang":"r","state":"running","keep":["fit"]"#, &["1.rds"]);
        // Ended, with its output still in front of you to share or keep.
        jobs.add("6-looked-at", 6, "/p/a", &format!(r#"{FIT},"watched":true"#), &["1.rds"]);
        let there = || jobs::all(jobs.dir()).iter().filter(|(p, _)| folder(p).is_dir()).map(|(p, _)| p.file_name().unwrap().to_string_lossy()[..1].to_string()).collect::<String>();
        let_go_in(jobs.dir(), "r", Path::new("/p/a"), &[PathBuf::from("/p/a")]);
        assert_eq!(there(), "123456", "another R console is open there");
        let_go_in(jobs.dir(), "r", Path::new("/p/a"), &[PathBuf::from("/p/other")]);
        assert_eq!(there(), "345");
    }
}
