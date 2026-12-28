//! Security profiles: named sets of the harness's own settings, for all your work or
//! for one project folder. They add no new mechanism: a profile is `agents` (who must
//! approve a request) and `agent_output` (what comes back), and `sensitive` also marks
//! every session that starts in its project, as corral_sensitive() does.
//!
//!   open       agents on,       output full        public or synthetic data
//!   balanced   agents balanced, output full        asks only for risky requests (crate::risk)
//!   standard   agents ask,      output full        every request asks (balanced is the default)
//!   sensitive  agents ask,      output structure   personal or clinical data
//!
//! The global profile writes `agents` and `agent_output`. A project's profile is kept
//! in Corral's settings (`projects`, by folder), never in the repository, and applies to
//! sessions that started or run in that folder or below it. The stricter one wins: a
//! project can only tighten. Loosening from an agent's pane waits for the user's
//! approval, as `corral config` does.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::path::{Path, PathBuf};

pub(crate) const PROFILES: [(&str, &str, &str); 4] = [
    ("open", "on", "full"),
    ("balanced", "balanced", "full"),
    ("standard", "ask", "full"),
    ("sensitive", "ask", "structure"),
];

fn access_rank(a: &str) -> u8 {
    match a { "off" => 0, "on" => 3, "balanced" => 2, _ => 1 }
}

/// The stricter of two output modes.
pub(crate) fn stricter_output(a: &'static str, b: &'static str) -> &'static str {
    if output_rank(b) < output_rank(a) { b } else { a }
}

fn output_rank(o: &str) -> u8 {
    match o { "structure" => 0, "review" => 1, _ => 2 }
}

fn profile_rank(name: &str) -> u8 {
    match name { "sensitive" => 0, "standard" => 1, "balanced" => 2, _ => 3 }
}

/// A profile's name in the user's language.
pub(crate) fn shown(name: &str) -> &'static str {
    match name {
        "open" => tr("open", "abierto"),
        "balanced" => tr("balanced", "equilibrado"),
        "standard" => tr("standard", "estándar"),
        "sensitive" => tr("sensitive", "sensible"),
        _ => tr("custom", "a medida"),
    }
}

/// The rules for one session, or for a folder where none has started yet.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Rules {
    pub access: &'static str,
    pub output: &'static str,
    pub sensitive: bool,
    /// The profile these rules match (`custom` for any other mix), and the project
    /// folder whose profile applies, if one does.
    pub profile: &'static str,
    pub project: Option<(String, String)>,
}

/// The profile a mix of settings is: one of PROFILES, or `custom`.
fn name_of(access: &str, output: &str, sensitive: bool) -> &'static str {
    if sensitive || (access == "ask" && output == "structure") {
        return "sensitive";
    }
    PROFILES.iter().find(|(_, a, o)| *a == access && *o == output).map(|(n, _, _)| *n).unwrap_or("custom")
}

/// Is `path` this folder or inside it? Whole components only: /data/x isn't in /data/xy.
fn within(path: &Path, folder: &Path) -> bool {
    path.starts_with(folder)
}

/// The strictest project profile among the folders `paths` are in.
fn project_for(cfg: &Value, paths: &[PathBuf]) -> Option<(String, String)> {
    let Value::Obj(projects) = cfg.get("projects") else { return None };
    projects.iter()
        .filter_map(|(dir, v)| v.str().map(|name| (dir.clone(), name.to_string())))
        .filter(|(_, name)| PROFILES.iter().any(|(n, _, _)| n == name))
        .filter(|(dir, _)| paths.iter().any(|p| within(p, Path::new(dir))))
        .min_by_key(|(dir, name)| (profile_rank(name), std::cmp::Reverse(dir.len())))
}

/// The settings, the project profile and the session's own mark, the stricter winning.
fn combine(cfg: &Value, paths: &[PathBuf], marked: bool) -> Rules {
    let global_access = crate::eval::access_setting(&cfg);
    let global_output = cfg.get("agent_output").str().unwrap_or("full");
    let project = project_for(cfg, paths);
    let (mut access, mut output, mut sensitive) = (global_access, global_output.to_string(), marked);
    if let Some((_, name)) = &project {
        let (_, a, o) = PROFILES.iter().find(|(n, _, _)| n == name).copied().unwrap_or(PROFILES[1]);
        if access_rank(a) < access_rank(access) {
            access = a;
        }
        if output_rank(o) < output_rank(&output) {
            output = o.to_string();
        }
        sensitive |= name == "sensitive";
    }
    let (access, output) = crate::eval::policy(access, Some(&output), sensitive);
    Rules { access, output, sensitive, profile: name_of(access, output, sensitive), project }
}

/// The folder a session's process is in right now, as the kernel has it (os::cwd).
/// A setwd() or os.chdir() shows here at once, before R or Python note it in meta.json
/// after the command: a request that follows straight away, or the one that moved, is
/// judged by where the session really is. None when the kernel doesn't say.
pub(crate) fn live_cwd(meta: &Value) -> Option<PathBuf> {
    crate::os::cwd(meta.get("pid").num()? as i64)
}

/// The rules for a session (its folder and meta.json). A session that started or runs in
/// a `sensitive` project gets the same mark corral_sensitive() leaves, and keeps it: the
/// rules don't loosen when it moves to another folder, and an agent can't unmark it.
pub(crate) fn session_rules(dir: &Path, meta: &Value) -> Rules {
    session_rules_seen(dir, meta, None)
}

/// As session_rules, counting a folder the session was seen in during a request too
/// (`corral eval` looks while it waits, for a console that ends before it can be read).
pub(crate) fn session_rules_seen(dir: &Path, meta: &Value, seen: Option<&Path>) -> Rules {
    let mut paths: Vec<PathBuf> = [meta.get("started_in").str(), meta.get("cwd").str()].into_iter().flatten().map(PathBuf::from).collect();
    paths.extend(live_cwd(meta));
    paths.extend(seen.map(Path::to_path_buf));
    let marker = dir.join("sensitive");
    let rules = combine(&env::config(), &paths, marker.exists());
    if rules.sensitive && !marker.exists() && dir.is_dir() {
        let _ = std::fs::write(&marker, "1\n");
    }
    rules
}

/// What you allowed for the rest of a console session from the approval popup, as grants
/// (crate::risk::grants): a kind of risk allowed as a whole ("files": overwriting files) or
/// one thing found ("secrets: $DB_PASSWORD", "dynamic: sys.source (functions/canal.R)"),
/// that stop asking in the balanced profile. They live in the session's folder, tied to
/// when that session started (its meta.json): a new session asks again, even one that
/// reuses an old folder's name (the same pane and a reused process id). `corral profile
/// --forget` asks again sooner. When all that a request asks about is named exactly, your
/// yes is for the project too, and the next session doesn't ask (crate::lasting).
///
/// A session's grants also serve what runs beside its console: a job (crate::jobs), a
/// command of the agent's shell (crate::gate), a document Quarto renders (crate::quarto).
/// Those can run in another folder, where the same name is another script or another
/// project's credentials, so each grant keeps the folder its name is read from.
#[derive(Clone, Debug, PartialEq)]
struct Allowed {
    grant: String,
    /// None when the name means the same anywhere (crate::risk::holds).
    place: Option<PathBuf>,
}

/// Where code runs, for what a session allows: the folder the popup names its scripts
/// from, and the one it runs in, whose project's credentials it reads.
#[derive(Clone, Debug)]
pub(crate) struct Runs {
    named_from: PathBuf,
    folder: PathBuf,
    /// Whether what you allowed for the project counts here (told).
    lasting: bool,
}

impl Runs {
    pub(crate) fn at(folder: &Path) -> Runs {
        Runs::named_from(folder, folder)
    }

    pub(crate) fn named_from(named_from: &Path, folder: &Path) -> Runs {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        Runs { named_from: real(named_from), folder: real(folder), lasting: true }
    }

    /// The same, for code that is told something by a variable of its environment
    /// (`REGISTER=1 corral run weekly.R`) when `told`: the script is the same and what it
    /// does isn't, so only a yes of this session counts, and it is for this session.
    pub(crate) fn told(self, told: bool) -> Runs {
        Runs { lasting: self.lasting && !told, ..self }
    }

    /// The folder a grant's name is read from here. `started_in`: the console's.
    fn place(&self, grant: &str, started_in: Option<&Path>) -> Option<PathBuf> {
        match crate::risk::holds(grant) {
            crate::risk::Holds::Anywhere => None,
            crate::risk::Holds::InFolder => Some(self.named_from.clone()),
            crate::risk::Holds::InProject => Some(project(&self.folder, started_in)),
        }
    }
}

/// The project `folder` is in: the one marked as such (a repository, renv's files…), else
/// the folder the console started in when it holds it, else itself.
fn project(folder: &Path, started_in: Option<&Path>) -> PathBuf {
    let home = std::fs::canonicalize(env::home()).unwrap_or_else(|_| env::home());
    crate::verify::marked_folder(folder)
        .or_else(|| started_in.filter(|d| folder.starts_with(d) && **d != home && d.parent().is_some()).map(Path::to_path_buf))
        .unwrap_or_else(|| folder.to_path_buf())
}

/// The folder a session's console started in, and the one it was in last, as it noted them.
fn folders(meta: &Value) -> (Option<PathBuf>, Option<PathBuf>) {
    let of = |k: &str| meta.get(k).str().filter(|d| !d.is_empty()).map(PathBuf::from).map(|d| std::fs::canonicalize(&d).unwrap_or(d));
    let cwd = of("cwd");
    (of("started_in").or_else(|| cwd.clone()), cwd)
}

/// Everything a session allows, each once. A grant from before they kept their place, whose
/// name needs one, counts for none: it asks once more.
fn allowed(dir: &Path, meta: &Value) -> Vec<Allowed> {
    let file = env::read_json(&dir.join("allowed.json"));
    let started = meta.get("started");
    if matches!(started, Value::Null) || file.get("started") != started {
        return Vec::new();
    }
    let mut out: Vec<Allowed> = Vec::new();
    for k in file.get("kinds").arr() {
        let a = match k.str() {
            Some(g) => Allowed { grant: g.into(), place: None },
            None => Allowed { grant: k.get("grant").str().unwrap_or("").into(), place: k.get("in").str().map(PathBuf::from) },
        };
        let placed = a.place.is_some() || crate::risk::holds(&a.grant) == crate::risk::Holds::Anywhere;
        // A delete says which one by its mark: without it, it allows nothing.
        let told = !a.grant.starts_with("deletes: ") || crate::risk::unmarked(&a.grant) != a.grant;
        if placed && told && crate::risk::grant_words(&a.grant).is_some() && !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// The project whose lasting grants count for a session's code that runs at `runs`, and
/// that a yes there can be for. None where nothing marks one off from everything else (your
/// home folder, `/`), and where the rules, the session's or the folder's, aren't the
/// balanced profile's: one that asks for every request, or a sensitive project, keeps none.
fn lasting_project(cfg: &Value, dir: &Path, meta: &Value, runs: &Runs) -> Option<PathBuf> {
    if !runs.lasting {
        return None;
    }
    let project = project(&runs.folder, folders(meta).0.as_deref());
    let home = std::fs::canonicalize(env::home()).unwrap_or_else(|_| env::home());
    if project == home || project.parent().is_none() {
        return None;
    }
    let mut paths: Vec<PathBuf> = [meta.get("started_in").str(), meta.get("cwd").str()].into_iter().flatten().map(PathBuf::from).collect();
    paths.extend(live_cwd(meta));
    paths.extend([runs.folder.clone(), project.clone()]);
    (combine(cfg, &paths, dir.join("sensitive").exists()).access == "balanced").then_some(project)
}

/// What you allowed of code that runs at `runs`, in the session or for its project, as grants.
/// Only for a request that has something to ask: it reads the scripts you allowed.
pub(crate) fn session_allows_at(dir: &Path, runs: &Runs) -> Vec<String> {
    let meta = env::read_json(&dir.join("meta.json"));
    allows_at(&env::config(), dir, &meta, runs)
}

fn allows_at(cfg: &Value, dir: &Path, meta: &Value, runs: &Runs) -> Vec<String> {
    let (started_in, _) = folders(meta);
    let here = |grant: &str, place: &Option<PathBuf>| place.is_none() || *place == runs.place(grant, started_in.as_deref());
    let mut out: Vec<String> = allowed(dir, meta).into_iter().filter(|a| here(&a.grant, &a.place)).map(|a| a.grant).collect();
    if let Some(project) = lasting_project(cfg, dir, meta, runs) {
        let more = crate::lasting::holding_of(&project, |l| here(&l.grant, &l.place) && !out.contains(&l.grant));
        out.extend(more.into_iter().map(|l| l.grant));
    }
    out
}

/// What you allowed for the project the console in session `dir` works in, as grants.
pub(crate) fn project_allows(dir: &Path) -> Vec<String> {
    let meta = env::read_json(&dir.join("meta.json"));
    let Some(at) = live_cwd(&meta).or_else(|| folders(&meta).1).or_else(|| folders(&meta).0) else { return Vec::new() };
    lasting_project(&env::config(), dir, &meta, &Runs::at(&at)).map(|p| lasting_names(&p)).unwrap_or_default()
}

/// What holds for `project`, as grants: one named from another folder of it with that folder.
fn lasting_names(project: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in crate::lasting::holding(project) {
        let name = match l.place.as_ref().filter(|p| *p != project) {
            Some(p) => format!("{} [{}]", l.grant, short_end(p)),
            None => l.grant,
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// All the console in session `dir` doesn't ask about: allowed in it, or for its project.
pub(crate) fn all_allowed(dir: &Path) -> Vec<String> {
    let mut out = session_allows(dir);
    out.extend(project_allows(dir).into_iter().filter(|g| !out.contains(g)).collect::<Vec<_>>());
    out
}

/// Everything the session allows, to show it: as grants, those that hold in another folder
/// than the console's with it after ("secrets: $DB_PASSWORD [~/other]").
pub(crate) fn session_allows(dir: &Path) -> Vec<String> {
    let meta = env::read_json(&dir.join("meta.json"));
    let mut out: Vec<String> = Vec::new();
    for name in allowed(dir, &meta).iter().map(|a| named(a, &meta)) {
        // The same delete can be allowed twice, as its script was and as it is.
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

fn named(a: &Allowed, meta: &Value) -> String {
    let (started_in, cwd) = folders(meta);
    let consoles = |p: &PathBuf| [&started_in, &cwd].into_iter().flatten().any(|d| d == p || project(d, started_in.as_deref()) == *p);
    match a.place.as_ref().filter(|p| !consoles(p)) {
        Some(p) => format!("{} [{}]", crate::risk::unmarked(&a.grant), short_end(p)),
        None => crate::risk::unmarked(&a.grant).to_string(),
    }
}

/// A folder in few letters: with `~`, and a long one by its last two names.
fn short_end(folder: &Path) -> String {
    let whole = short(folder);
    let names: Vec<_> = folder.components().rev().take(2).map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if whole.chars().count() <= 40 || names.len() < 2 { whole } else { format!("…/{}/{}", names[1], names[0]) }
}

/// What the popup can allow for the rest of a session (with a plain yes when it is named
/// exactly, crate::risk::yes_keeps; else with its `a`): nothing when empty.
pub(crate) struct Offer {
    dir: PathBuf,
    meta: Value,
    kept: Vec<Allowed>,
    /// The same for its project, when all of it can last: else the popup would say "in this
    /// project" of something that asks again in the next session.
    lasting: Vec<(PathBuf, crate::lasting::Lasting)>,
}

impl Offer {
    /// Nothing: what asks can't be allowed, or there is no session to keep it.
    pub(crate) fn nothing() -> Offer {
        Offer { dir: PathBuf::new(), meta: Value::Null, kept: Vec::new(), lasting: Vec::new() }
    }

    /// For the session in `dir`.
    pub(crate) fn to(dir: &Path) -> Offer {
        Offer { dir: dir.to_path_buf(), meta: env::read_json(&dir.join("meta.json")), kept: Vec::new(), lasting: Vec::new() }
    }

    /// All that `asking` asks about, run at `runs`; nothing when some of it can't be allowed.
    pub(crate) fn of<'a>(dir: &Path, asking: impl IntoIterator<Item = (&'a crate::risk::Reason, &'a Runs)>) -> Offer {
        Offer::with(&env::config(), dir, asking)
    }

    fn with<'a>(cfg: &Value, dir: &Path, asking: impl IntoIterator<Item = (&'a crate::risk::Reason, &'a Runs)>) -> Offer {
        let mut offer = Offer::to(dir);
        let (started_in, _) = folders(&offer.meta);
        let mut all_last = crate::lasting::file().is_some();
        for (reason, runs) in asking {
            let Some(grants) = crate::risk::grants(reason) else { return Offer::to(dir) };
            let project = lasting_project(cfg, dir, &offer.meta, runs);
            for grant in grants {
                let a = Allowed { place: runs.place(&grant, started_in.as_deref()), grant };
                if offer.kept.contains(&a) {
                    continue;
                }
                match project.clone().zip(crate::lasting::Lasting::of(&a.grant, a.place.as_deref())) {
                    Some(l) => offer.lasting.push(l),
                    None => all_last = false,
                }
                offer.kept.push(a);
            }
        }
        if !all_last {
            offer.lasting.clear();
        }
        offer
    }

    /// Whether a yes is for the project, past this session.
    pub(crate) fn lasts(&self) -> bool {
        !self.lasting.is_empty()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    pub(crate) fn yes_keeps(&self) -> bool {
        crate::risk::yes_keeps(&self.kept.iter().map(|a| a.grant.clone()).collect::<Vec<_>>())
    }

    /// As session_allows gives them, for the popup and the audit log.
    pub(crate) fn named(&self) -> Vec<String> {
        self.kept.iter().map(|a| named(a, &self.meta)).collect()
    }

    /// Add it to what the session allows; the error when it can't be saved. `started_at`:
    /// when the session the request was for started, so a grant answered after a new session
    /// took the folder's name isn't given to that one. Then for its project, when it lasts:
    /// whether that was saved. When it wasn't, you hear that it holds for this session only.
    pub(crate) fn allow(&self, started_at: Option<f64>) -> std::io::Result<bool> {
        let meta = env::read_json(&self.dir.join("meta.json"));
        let mut all = allowed(&self.dir, &meta);
        for a in self.kept.iter().filter(|a| crate::risk::grant_words(&a.grant).is_some()) {
            if !all.contains(a) {
                all.push(a.clone());
            }
        }
        let started = meta.get("started").clone();
        // Without it the grant could never be matched to this session: don't pretend it was saved.
        if started.is_null() {
            return Err(std::io::Error::other("the session doesn't say when it started"));
        }
        // Not the session the request was for: a new one took the folder's name meanwhile.
        if started_at.is_some_and(|t| started.num() != Some(t)) {
            return Err(std::io::Error::other("the console restarted while you answered"));
        }
        let kinds = all.iter().map(|a| match &a.place {
            Some(p) => obj(vec![("grant", a.grant.as_str().into()), ("in", p.display().to_string().into())]),
            None => a.grant.as_str().into(),
        }).collect();
        let body = obj(vec![("kinds", Value::Arr(kinds)), ("started", started)]).to_json();
        env::write_private(&self.dir.join("allowed.json"), body.as_bytes())?;
        if !self.lasts() {
            return Ok(false);
        }
        Ok(match crate::lasting::keep(&self.lasting) {
            Ok(()) => true,
            Err(e) => {
                env::notify(tr("Allowed for this session only", "Autorizado solo en esta sesión"),
                            &trf!("I couldn't save it for the project ({e}): the next session asks again.",
                                  "No pude guardarlo para el proyecto ({e}): la próxima sesión vuelve a preguntar."));
                false
            }
        })
    }
}

/// What a session allows, in words: "overwriting files, sys.source (functions/canal.R)".
pub(crate) fn allows_words(grants: &[String]) -> String {
    grants.iter().filter_map(|g| crate::risk::grant_words(g)).collect::<Vec<_>>().join(", ")
}

/// `corral profile --forget`: the console in view asks again for everything you allowed in
/// it and for its project; with a folder, or with no console here, for that project alone.
fn forget(folder: Option<&String>) -> Result<(), String> {
    let console = console_here().filter(|_| folder.is_none());
    let dir = console.as_ref().map(|s| PathBuf::from(s.get("dir").str().unwrap_or("")));
    let mut projects: Vec<PathBuf> = Vec::new();
    match (&console, &dir) {
        (Some(meta), Some(dir)) => {
            let (started_in, cwd) = folders(meta);
            // Those of the copies and other projects it allowed something in, too.
            let elsewhere = allowed(dir, meta).into_iter().filter_map(|a| a.place);
            for at in live_cwd(meta).into_iter().chain(cwd).chain(started_in.clone()).chain(elsewhere) {
                let p = project(&at, started_in.as_deref());
                if !projects.contains(&p) {
                    projects.push(p);
                }
            }
        }
        _ => {
            let at = project_folder(folder)?;
            projects.push(project(&std::fs::canonicalize(&at).unwrap_or(at), None));
        }
    }
    let mut had = dir.as_deref().map(session_allows).unwrap_or_default();
    for g in projects.iter().flat_map(|p| lasting_names(p)) {
        if !had.contains(&g) {
            had.push(g);
        }
    }
    // Gone already is fine; one that stays would keep allowing, so that is an error.
    let gone = dir.map(|d| std::fs::remove_file(d.join("allowed.json"))).unwrap_or(Ok(()));
    let gone = gone.or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
        .and_then(|_| projects.iter().try_for_each(|p| crate::lasting::forget(p)));
    if let Err(e) = gone {
        return Err(trf!("couldn't forget all of what you allowed ({e}); some of it may still run without asking: {}",
                        "no pude olvidar todo lo que permitiste ({e}); algo de esto puede seguir corriendo sin preguntar: {}", allows_words(&had)));
    }
    if had.is_empty() {
        env::notify(tr("Nothing to forget", "Nada que olvidar"),
                    tr("Nothing is allowed here without asking, in the session or for the project.", "Aquí no hay nada permitido sin preguntar, ni en la sesión ni para el proyecto."));
    } else {
        env::notify(tr("Asks again", "Vuelve a preguntar"),
                    &trf!("Corral asks again about {}.", "Corral vuelve a preguntar por {}.", allows_words(&had)));
    }
    Ok(())
}

/// The rules for a session that would start in `folder` now.
pub(crate) fn folder_rules(folder: &Path) -> Rules {
    combine(&env::config(), &[folder.to_path_buf()], false)
}

/// The rules for a script run with `root` as its project folder: the stricter of the
/// root's and the script's own, so a root above a sensitive project doesn't loosen them.
pub(crate) fn script_rules(script: &Path, root: &Path) -> Rules {
    let script = std::fs::canonicalize(script).unwrap_or_else(|_| script.to_path_buf());
    combine(&env::config(), &[root.to_path_buf(), script], false)
}

/// The stricter of two sets of rules, for what runs under both: a job (crate::jobs) goes by
/// its folder's and by its consoles'.
pub(crate) fn stricter(a: Rules, b: Rules) -> Rules {
    let sensitive = a.sensitive || b.sensitive;
    let access = if access_rank(b.access) < access_rank(a.access) { b.access } else { a.access };
    let (access, output) = crate::eval::policy(access, Some(stricter_output(a.output, b.output)), sensitive);
    let project = if profile_rank(b.profile) < profile_rank(a.profile) { b.project.or(a.project) } else { a.project.or(b.project) };
    Rules { access, output, sensitive, profile: name_of(access, output, sensitive), project }
}

/// Whether `now` allows less than the access and output something was let run with.
pub(crate) fn tightened(access: &str, output: &str, sensitive: bool, now: &Rules) -> bool {
    access_rank(now.access) < access_rank(access) || output_rank(now.output) < output_rank(output) || (now.sensitive && !sensitive)
}

/// The folder `corral profile --project` means: the one given, else the folder the
/// console in view started in, else the current one.
/// The folder the console in view started in, as its session wrote it. None without a console.
fn console_folder() -> Option<PathBuf> {
    let s = crate::console::pick_session()?;
    Some(PathBuf::from(s.get("started_in").str().or(s.get("cwd").str())?))
}

/// The console the palette speaks of: the one in view, and only in this workspace (with
/// none here, pick_session falls back to another workspace's, which isn't this one).
pub(crate) fn console_here() -> Option<Value> {
    let s = crate::console::pick_session()?;
    match env::current_workspace().filter(|_| env::in_herdr()) {
        Some(ws) if s.get("workspace_id").str() != Some(ws.as_str()) => None,
        _ => Some(s),
    }
}

/// A mix of the two settings, and the profile it makes (`custom` for another).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Mix {
    pub access: &'static str,
    pub output: &'static str,
    pub profile: &'static str,
}

/// What is in effect, for the palette: the global settings, the rules the console in
/// view runs by (its project's profile, its own sensitive mark and the folders it is in
/// can tighten them), and its project, if there is a console here.
pub(crate) struct InEffect {
    pub global: Mix,
    pub console: Mix,
    pub project: Option<Project>,
}

/// The console's project: the folder it started in (what `--project` acts on), the
/// profile set for that very folder, the one that applies there (maybe from a folder
/// above), and the profile the folder would have without its own.
pub(crate) struct Project {
    pub dir: PathBuf,
    pub own: Option<String>,
    pub applies: Option<String>,
    pub without_own: Mix,
}

pub(crate) fn in_effect() -> InEffect {
    let cfg = env::config();
    let (access, output) = crate::eval::policy(crate::eval::access_setting(&cfg), cfg.get("agent_output").str(), false);
    let global = Mix { access, output, profile: name_of(access, output, false) };
    let session = console_here();
    let console = session.as_ref().map(|s| {
        let r = session_rules(Path::new(s.get("dir").str().unwrap_or("")), s);
        // Named by what it does: a sensitive mark with agents off still doesn't ask.
        Mix { access: r.access, output: r.output, profile: name_of(r.access, r.output, false) }
    }).unwrap_or(global);
    let project = session.as_ref()
        .and_then(|s| s.get("started_in").str().or(s.get("cwd").str()).map(PathBuf::from))
        .and_then(|d| std::fs::canonicalize(d).ok()).filter(|d| d.is_dir())
        .map(|dir| {
            let key = dir.display().to_string();
            let own = cfg.get("projects").get(&key).str().map(String::from);
            let applies = project_for(&cfg, std::slice::from_ref(&dir)).map(|(_, name)| name);
            let mut rest = cfg.clone();
            if let Value::Obj(p) = cfg.get("projects") {
                rest.set("projects", Value::Obj(p.iter().filter(|(k, _)| *k != key).cloned().collect()));
            }
            let r = combine(&rest, std::slice::from_ref(&dir), false);
            Project { dir, own, applies, without_own: Mix { access: r.access, output: r.output, profile: name_of(r.access, r.output, false) } }
        });
    InEffect { global, console, project }
}

/// Whether Corral and herdr keep to the machine: with the sensitive profile for all your
/// work, or, for what happens in `folder`, that folder's project. Corral then opens no
/// connection of its own: no daily version check, no install count, and uv doesn't fetch
/// what the Python console or its editor lacks. herdr's two checks of herdr.dev follow the
/// global profile only (sync_herdr): herdr is one for all your projects. What you install
/// or update on purpose still downloads.
pub(crate) fn local_only(folder: Option<&Path>) -> bool {
    let cfg = env::config();
    if combine(&cfg, &[], false).profile == "sensitive" {
        return true;
    }
    folder.is_some_and(|f| {
        // Projects are kept by their real path: `.` or a link resolves first.
        let f = std::fs::canonicalize(f).unwrap_or_else(|_| f.to_path_buf());
        let r = combine(&cfg, &[f], false);
        r.sensitive || r.profile == "sensitive"
    })
}

/// What Corral adds to herdr's config marks its own lines, so going back removes them and
/// leaves yours: a key it added, or `# corral: was VALUE` on one of yours it changed.
const HERDR_MARK: &str = "# corral: sensitive profile";
const HERDR_WAS: &str = "# corral: was ";

/// The bare name in a TOML key or table name, `"name"` and `'name'` included.
fn toml_name(text: &str) -> &str {
    let t = text.trim();
    t.strip_prefix('"').and_then(|x| x.strip_suffix('"'))
        .or_else(|| t.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
        .unwrap_or(t)
}

/// herdr's config.toml with its two checks of herdr.dev (new versions, agent-detection
/// updates) off, or, with `off` false, back as it was before Corral turned them off. A
/// check you turned off yourself stays off either way. `[update]` and its keys are found
/// written in any of TOML's ways (`["update"]`, `"version_check"`).
pub(crate) fn herdr_checks(text: &str, off: bool) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    if !off {
        lines = lines.into_iter().filter(|l| !l.contains(HERDR_MARK)).map(|l| match l.split_once(HERDR_WAS) {
            Some((code, was)) => format!("{} = {}", code.split('=').next().unwrap_or("").trim(), was.trim()),
            None => l,
        }).collect();
    } else {
        let code = |l: &str| l.split('#').next().unwrap_or("").trim().to_string();
        let header = |l: &str| {
            let c = code(l);
            c.starts_with('[') && !c.starts_with("[[") && c.ends_with(']') && toml_name(&c[1..c.len() - 1]) == "update"
        };
        let h = match lines.iter().position(|l| header(l)) {
            Some(h) => h,
            None => {
                lines.push(format!("[update]  {HERDR_MARK}"));
                lines.len() - 1
            }
        };
        for key in ["version_check", "manifest_check"] {
            let end = lines[h + 1..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |i| h + 1 + i);
            let at = (h + 1..end).find(|&i| code(&lines[i]).split_once('=').is_some_and(|(k, _)| toml_name(k) == key));
            match at {
                Some(i) => {
                    let value = code(&lines[i]).split_once('=').map(|(_, v)| v.trim().to_string()).unwrap_or_default();
                    if value != "false" {
                        let written = code(&lines[i]).split_once('=').map(|(k, _)| k.trim().to_string()).unwrap_or_else(|| key.into());
                        lines[i] = format!("{written} = false  {HERDR_WAS}{value}");
                    }
                }
                None => lines.insert(h + 1, format!("{key} = false  {HERDR_MARK}")),
            }
        }
    }
    let mut out = lines.join("\n");
    if !out.is_empty() && (text.ends_with('\n') || off) {
        out.push('\n');
    }
    out
}

/// herdr's two checks of herdr.dev, off with the sensitive profile for all your work and
/// back as they were without it. Run once Corral's settings are saved, and by the
/// installer. The file is replaced only once herdr accepts the new one, in one step, and
/// herdr reloads it (theme::write_herdr); one it can't read is left alone. Says so when
/// it couldn't.
pub(crate) fn sync_herdr(cfg: &Value) {
    let off = combine(cfg, &[], false).profile == "sensitive";
    let path = crate::theme::herdr_config();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return,
    };
    let new = herdr_checks(&text, off);
    if new == text || path.parent().is_none_or(|d| !d.is_dir()) {
        return;
    }
    if let Err(e) = crate::theme::write_herdr(&new) {
        crate::problem::show(tr("herdr's checks of herdr.dev", "Las consultas de herdr a herdr.dev"),
                             &trf!("couldn't change them in {}: {e}", "no pude cambiarlas en {}: {e}", path.display()));
    }
}

/// A mix of settings in words, for a custom profile: "ask, you review results".
pub(crate) fn mix_in_words(access: &str, output: &str) -> String {
    let a = match access {
        "on" => tr("run without asking", "ejecutan sin preguntar"),
        "balanced" => tr("ask only for risky requests", "preguntan solo por lo riesgoso"),
        "off" => tr("can't run code", "no ejecutan código"),
        _ => tr("ask", "preguntan"),
    };
    let o = match output {
        "review" => tr("you review results", "revisas los resultados"),
        "structure" => tr("results without values", "resultados sin valores"),
        _ => tr("full results", "resultados completos"),
    };
    format!("{a}, {o}")
}

fn project_folder(given: Option<&String>) -> Result<PathBuf, String> {
    let dir = match given {
        Some(d) => PathBuf::from(d),
        // A console's folder that is gone is an error below, not a reason to act on another.
        None => match console_folder() {
            Some(d) => d,
            None => std::env::current_dir().map_err(|e| e.to_string())?,
        },
    };
    let dir = std::fs::canonicalize(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !dir.is_dir() {
        return Err(trf!("{} is not a folder", "{} no es una carpeta", dir.display()));
    }
    Ok(dir)
}

fn usage() -> &'static str {
    tr("usage: corral profile [open|balanced|standard|sensitive] [--project [FOLDER]] | corral profile --project --clear [FOLDER] | --forget [FOLDER] | --json",
       "uso: corral profile [open|balanced|standard|sensitive] [--project [CARPETA]] | corral profile --project --clear [CARPETA] | --forget [CARPETA] | --json")
}

/// What a profile means, for the notice and the approval popup.
pub(crate) fn meaning(name: &str) -> &'static str {
    match name {
        "open" => tr("Agents run code without asking and see full results. For public or synthetic data.", "Los agentes ejecutan código sin preguntar y ven los resultados completos. Para datos públicos o sintéticos."),
        "balanced" => tr("Agents do the work without asking; a request waits for your approval when it deletes files or changes one that was there before the session, runs system commands, reaches the network, installs or removes packages, reads credentials, sends data out, runs code Corral can't read, ends the session or clears all its objects, or is SQL that changes or deletes existing data, writes a file, attaches a database or installs or loads an extension. Corral finds these by the names of the calls in the code and, for an overwrite, by the path written in it: a call it doesn't know, or an overwrite whose path is in a variable, runs without asking, and standard asks for every request. They see full results.",
                         "Los agentes hacen el trabajo sin preguntar; una petición espera tu aprobación cuando borra archivos o cambia uno que ya estaba antes de la sesión, ejecuta comandos del sistema, se conecta a la red, instala o quita paquetes, lee credenciales, saca datos, ejecuta código que Corral no puede leer, termina la sesión o borra todos sus objetos, o es SQL que cambia o borra datos existentes, escribe un archivo, adjunta una base de datos o instala o carga una extensión. Corral las encuentra por el nombre de las llamadas en el código y, en una sobrescritura, por la ruta escrita en ella: una llamada que no conoce, o una sobrescritura cuya ruta está en una variable, se ejecuta sin preguntar, y el perfil estándar pregunta por cada petición. Ven los resultados completos."),
        "sensitive" => tr("Each request waits for your approval, results come back without values, every session is sensitive, and neither Corral nor herdr connects to the internet of its own accord.",
                          "Cada petición espera tu aprobación, los resultados vuelven sin valores, cada sesión es sensible, y ni Corral ni herdr se conectan a internet por su cuenta."),
        _ => tr("Each request waits for your approval; agents see full results.", "Cada petición espera tu aprobación; los agentes ven los resultados completos."),
    }
}

/// `corral profile …`
pub fn cmd_profile(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    if let Some(bad) = args.iter().find(|a| a.starts_with("--") && !["--project", "--clear", "--json", "--forget"].contains(&a.as_str())) {
        return Err(trf!("unknown option {bad}\n{}", "opción desconocida {bad}\n{}", usage()));
    }
    let project = args.iter().any(|a| a == "--project");
    let clear = args.iter().any(|a| a == "--clear");
    let json = args.iter().any(|a| a == "--json");
    if args.iter().any(|a| a == "--forget") {
        let rest: Vec<&String> = args.iter().filter(|a| *a != "--forget").collect();
        return match rest.as_slice() {
            [] => forget(None),
            [folder] if !folder.starts_with("--") => forget(Some(folder)),
            _ => Err(usage().into()),
        };
    }
    let rest: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let name = rest.first().map(|s| s.as_str()).filter(|n| PROFILES.iter().any(|(p, _, _)| p == n));
    // With --project, what follows the profile (or stands alone) is the folder.
    let folder = if name.is_some() { rest.get(1).copied() } else { rest.first().copied() };
    if !project && rest.len() > usize::from(name.is_some()) {
        return Err(trf!("unknown profile {}\n{}", "perfil desconocido {}\n{}", rest[usize::from(name.is_some())], usage()));
    }
    match (name, project, clear) {
        (Some(name), false, false) => set_global(name),
        (Some(name), true, false) => set_project(&project_folder(folder)?, Some(name)),
        (None, true, true) => set_project(&project_folder(folder)?, None),
        (None, _, false) => show(json, folder),
        _ => Err(usage().into()),
    }
}

/// The global profile: `agents` and `agent_output`, with the check `corral config` makes,
/// so loosening either from an agent's pane waits for the user's approval; one notice.
fn set_global(name: &str) -> Result<(), String> {
    let (_, access, output) = PROFILES.iter().find(|(n, _, _)| *n == name).copied().unwrap_or(PROFILES[1]);
    // Both settings against what is saved, asking again for any loosening not approved yet.
    crate::theme::apply_confirmed(&[("agents", access), ("agent_output", output)])?;
    env::notify(&trf!("Profile: {}", "Perfil: {}", shown(name)), &with_gaps(name, meaning(name)));
    Ok(())
}

/// What the profile means, and for `sensitive`, the agents in this workspace whose own
/// shell runs without asking you, each with what makes it ask: their commands could read
/// the data whose values the profile keeps from them (crate::permissions::sensitive_gap).
fn with_gaps(name: &str, meaning: &str) -> String {
    let panes = match crate::herdr::panes(env::current_workspace().as_deref()) {
        Ok(p) if name == "sensitive" => p,
        _ => return meaning.to_string(),
    };
    let gaps: Vec<String> = crate::context::agent_panes(&panes).iter().filter_map(|p| {
        let agent = p.get("agent").str()?;
        let gap = crate::permissions::sensitive_gap(agent, crate::permissions::Shell::from_name(p.get("shell").str()?))?;
        let from = crate::permissions::from_words(p.get("from").str().unwrap_or(""));
        Some(trf!("{} ({}) runs its shell commands without asking you ({from}); {gap}.",
                  "{} ({}) ejecuta sus comandos de shell sin preguntarte ({from}); {gap}.",
                  env::agent_name(agent), p.get("pane").str().unwrap_or("")))
    }).collect();
    std::iter::once(meaning.to_string()).chain(gaps).collect::<Vec<_>>().join(" ")
}

/// A project's profile (None removes it). Tighter never asks; looser, or removing a
/// stricter one, from an agent's pane waits for the user's approval.
fn set_project(folder: &Path, name: Option<&str>) -> Result<(), String> {
    let key = folder.display().to_string();
    // Against the folder's rule as it is when saved: if it changed while the user answered,
    // a loosening from the new rule asks again.
    let mut approved: Vec<Option<String>> = Vec::new();
    let mut cfg = loop {
        let cfg = env::config();
        let before = cfg.get("projects").get(&key).str().map(String::from);
        let looser = match (before.as_deref(), name) {
            (Some(b), Some(n)) => profile_rank(n) > profile_rank(b),
            (Some(b), None) => b != "open",
            (None, _) => false,
        };
        if !looser || crate::theme::by_the_user() || approved.contains(&before) {
            break cfg;
        }
        let from = before.as_deref().map(shown).unwrap_or("");
        let to = name.map(shown).unwrap_or(tr("none", "ninguno"));
        crate::eval::confirm_setting(&trf!("profile of {key}", "perfil de {key}"), from, to, name.map(meaning).unwrap_or(""))?;
        approved.push(before);
    };
    let mut projects = match cfg.get("projects") {
        Value::Obj(p) => p.clone(),
        _ => Vec::new(),
    };
    projects.retain(|(k, _)| k != &key);
    if let Some(n) = name {
        projects.push((key.clone(), n.into()));
    }
    cfg.set("projects", Value::Obj(projects));
    crate::theme::write_config(&cfg);
    match name {
        Some(n) => env::notify(&trf!("Profile for {}: {}", "Perfil para {}: {}", short(folder), shown(n)), &with_gaps(n, meaning(n))),
        None => env::notify(&trf!("{}: no profile of its own", "{}: sin perfil propio", short(folder)),
                            tr("The global profile applies there.", "Ahí se aplica el perfil global.")),
    }
    Ok(())
}

pub(crate) fn short(folder: &Path) -> String {
    folder.display().to_string().replace(&env::home().to_string_lossy().to_string(), "~")
}

/// `corral profile`: the global profile, this folder's, and the rules that result.
fn show(json: bool, folder: Option<&String>) -> Result<(), String> {
    let cfg = env::config();
    let here = project_folder(folder)?;
    let global = combine(&cfg, &[], false);
    let rules = folder_rules(&here);
    let projects: Vec<Value> = match cfg.get("projects") {
        Value::Obj(p) => p.iter().map(|(k, v)| obj(vec![("folder", k.as_str().into()), ("profile", v.clone())])).collect(),
        _ => Vec::new(),
    };
    // What the console in view allows for the rest of its session (the popup's `a`).
    // Only in effect while the console runs by balanced: under ask every request asks anyway.
    let allows = console_here().filter(|_| folder.is_none())
        .filter(|s| session_rules(Path::new(s.get("dir").str().unwrap_or("")), s).access == "balanced")
        .map(|s| session_allows(Path::new(s.get("dir").str().unwrap_or("")))).unwrap_or_default();
    // And what any session of this project does.
    let lasting = if rules.access != "balanced" { Vec::new() } else {
        lasting_names(&project(&std::fs::canonicalize(&here).unwrap_or_else(|_| here.clone()), None))
    };
    if json {
        println!("{}", obj(vec![
            ("global", global.profile.into()),
            ("folder", here.display().to_string().into()),
            ("project", rules.project.as_ref().map(|(d, n)| obj(vec![("folder", d.as_str().into()), ("profile", n.as_str().into())])).unwrap_or(Value::Null)),
            ("profile", rules.profile.into()), ("access", rules.access.into()), ("output", rules.output.into()), ("sensitive", rules.sensitive.into()),
            ("projects", Value::Arr(projects)),
            ("session_allows", Value::Arr(allows.iter().map(|k| Value::from(k.as_str())).collect())),
            ("project_allows", Value::Arr(lasting.iter().map(|k| Value::from(k.as_str())).collect())),
        ]).to_json());
        return Ok(());
    }
    println!("{}", trf!("Global profile: {}", "Perfil global: {}", shown(global.profile)));
    match &rules.project {
        Some((dir, name)) => println!("{}", trf!("This project ({}): {}", "Este proyecto ({}): {}", short(Path::new(dir)), shown(name))),
        None => println!("{}", trf!("This project ({}): no profile of its own", "Este proyecto ({}): sin perfil propio", short(&here))),
    }
    println!("{}", trf!("Here: {} · {}", "Aquí: {} · {}", shown(rules.profile), meaning(rules.profile)));
    if !lasting.is_empty() {
        println!("{}", trf!("You allowed for this project, without asking: {} (corral profile --forget asks again)",
                            "Permitiste para este proyecto, sin preguntar: {} (corral profile --forget vuelve a preguntar)", allows_words(&lasting)));
    }
    let allows: Vec<String> = allows.into_iter().filter(|g| !lasting.contains(g)).collect();
    if !allows.is_empty() {
        println!("{}", trf!("This session also allows, without asking: {} (corral profile --forget asks again)",
                            "Esta sesión además permite, sin preguntar: {} (corral profile --forget vuelve a preguntar)", allows_words(&allows)));
    }
    if !projects.is_empty() {
        println!("\n{}", tr("Projects with a profile:", "Proyectos con perfil:"));
        for p in &projects {
            println!("  {}  {}", short(Path::new(p.get("folder").str().unwrap_or(""))), shown(p.get("profile").str().unwrap_or("")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two sets of rules make the stricter of each: who may run, what comes back, and the
    /// sensitive mark, which always asks.
    #[test]
    fn the_stricter_of_two_rules_holds() {
        let rules = |access: &'static str, output: &'static str, sensitive: bool| Rules { access, output, sensitive, profile: name_of(access, output, sensitive), project: None };
        let of = |a: Rules, b: Rules| { let r = stricter(a, b); (r.access, r.output, r.sensitive) };
        assert_eq!(of(rules("on", "structure", false), rules("balanced", "full", false)), ("balanced", "structure", false));
        assert_eq!(of(rules("off", "full", false), rules("on", "full", false)), ("off", "full", false));
        assert_eq!(of(rules("on", "full", false), rules("ask", "structure", true)), ("ask", "structure", true));
        assert_eq!(of(rules("ask", "structure", true), rules("on", "full", false)), ("ask", "structure", true));
        // What was let run before the rules changed: less access, less output, sensitive now.
        let now = rules("balanced", "full", false);
        assert!(!tightened("balanced", "full", false, &now) && !tightened("ask", "review", false, &now) && tightened("on", "full", false, &now));
        assert!(tightened("balanced", "full", false, &rules("balanced", "structure", false)) && tightened("ask", "structure", false, &rules("ask", "structure", true)));
        assert!(tightened("ask", "structure", true, &rules("off", "structure", true)) && !tightened("ask", "structure", true, &rules("on", "full", false)));
    }

    /// What a request that asks about `what` offers to allow, run at `folder`.
    fn offer(dir: &Path, what: &[(&'static str, &str)], folder: &Path) -> Offer {
        let asking: Vec<crate::risk::Reason> = what.iter().map(|(kind, w)| crate::risk::Reason { kind, words: "", text: String::new(), asks: true, what: vec![w.to_string()], mark: None }).collect();
        let runs = Runs::at(folder);
        Offer::of(dir, asking.iter().map(|r| (r, &runs)))
    }

    /// A grant is for the session that made it: a new session in a folder of the same name
    /// (the same pane, a reused process id) asks again.
    #[test]
    fn a_grant_belongs_to_the_session_that_made_it() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-grant-{}", std::process::id())));
        std::fs::write(dir.join("meta.json"), r#"{"id":"w1-p5-42","started":1000.5}"#).unwrap();
        assert!(session_allows(&dir).is_empty());
        let here = Path::new("/work/clinic");
        let asked = offer(&dir, &[("files", "saveRDS → a.rds"), ("dynamic", "sys.source (functions/canal.R)"), ("files", "saveRDS → b.rds")], here);
        asked.allow(Some(1000.5)).unwrap();
        assert_eq!(session_allows_at(&dir, &Runs::at(here)), ["files", "dynamic: sys.source (functions/canal.R)"]);
        assert_eq!(allows_words(&session_allows_at(&dir, &Runs::at(here))), format!("{}, sys.source (functions/canal.R)", tr("overwriting files", "sobrescribir archivos")));
        // Nothing is offered when part of it can't be allowed, nor taken from a file edited by hand.
        assert!(offer(&dir, &[("files", "saveRDS → a.rds"), ("deletes", "unlink")], here).is_empty());
        // A grant answered for a session that has since been replaced isn't saved.
        assert!(asked.allow(Some(999.0)).is_err());
        std::fs::write(dir.join("meta.json"), r#"{"id":"w1-p5-42","started":2000.25}"#).unwrap();
        assert!(session_allows(&dir).is_empty(), "a new session inherited the grant");
        // A grant from before it was tied to its session counts for none, and neither does one
        // that can't be given, or that doesn't say where its name is from.
        std::fs::write(dir.join("allowed.json"), r#"{"kinds":["files"]}"#).unwrap();
        assert!(session_allows(&dir).is_empty());
        std::fs::write(dir.join("allowed.json"), r#"{"kinds":["files","network","deletes: unlink",{"grant":"deletes: unlink (etl.R)","in":"/work/clinic"},"dynamic: source (run.R)","secrets: .env"],"started":2000.25}"#).unwrap();
        assert_eq!(session_allows(&dir), ["files"]);
    }

    /// A delete is kept with its mark, for the session alone: the script allowed, changed and
    /// allowed again is shown once, and both hold.
    #[test]
    fn a_delete_is_allowed_while_it_is_the_same() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-grant-delete-{}", std::process::id())));
        std::fs::write(dir.join("meta.json"), r#"{"id":"w1-p5-42","started":1000.5,"started_in":"/work/clinic"}"#).unwrap();
        let runs = Runs::at(Path::new("/work/clinic"));
        let found = |mark: &str| crate::risk::Reason { kind: "deletes", words: "", text: String::new(), asks: true, what: vec!["unlink (etl.R)".into()], mark: Some(mark.repeat(64)) };
        let asks = |mark: &str| crate::risk::still_asks(&found(mark), &session_allows_at(&dir, &runs), &[]).0.is_some();
        assert!(asks("a"));
        for mark in ["a", "b"] {
            let r = found(mark);
            let offer = Offer::of(&dir, [(&r, &runs)]);
            assert!(offer.yes_keeps() && !offer.lasts());
            assert_eq!(offer.named(), ["deletes: unlink (etl.R)"]);
            assert!(!offer.allow(Some(1000.5)).unwrap());
        }
        assert!(!asks("a") && !asks("b") && asks("c"));
        assert_eq!(session_allows(&dir), ["deletes: unlink (etl.R)"]);
        // In another folder it is another script.
        let there = session_allows_at(&dir, &Runs::at(Path::new("/work/copy")));
        assert!(there.is_empty(), "{there:?}");
    }

    /// A name is read from a folder: a job in a copy of the project runs another script of
    /// the same name, with another .env. What was allowed there holds there, and here, here.
    #[test]
    fn a_grant_holds_where_its_name_is_the_same_thing() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-grant-at-{}", std::process::id())));
        let top = std::fs::canonicalize(&*dir).unwrap();
        for d in ["session", "clinic/.git", "clinic/reports", "copy/.git", "loose/sub"] {
            std::fs::create_dir_all(top.join(d)).unwrap();
        }
        let (session, clinic, copy) = (top.join("session"), top.join("clinic"), top.join("copy"));
        let meta = |started_in: &Path| std::fs::write(session.join("meta.json"), obj(vec![("started", 7.0.into()), ("started_in", started_in.display().to_string().into())]).to_json()).unwrap();
        meta(&clinic);
        let var = format!("$DB_{}", "PASSWORD");
        let at = |folder: &Path| session_allows_at(&session, &Runs::at(folder));
        let (variable, file) = (format!("secrets: {var}"), "secrets: .env (any script)");
        offer(&session, &[("secrets", &format!("{var} (load.R)")), ("secrets", ".env (load.R)"), ("dynamic", "source (load.R)"),
                          ("network", "https://example.org/a.csv"), ("dynamic", "eval (/srv/shared/x.R)")], &clinic).allow(None).unwrap();
        assert_eq!(at(&clinic), [variable.as_str(), file, "dynamic: source (load.R)", "network: https://example.org/a.csv", "dynamic: eval (/srv/shared/x.R)"]);
        // In another folder of the project: its credentials too, not a script of that name.
        assert_eq!(at(&clinic.join("reports")), [variable.as_str(), file, "network: https://example.org/a.csv", "dynamic: eval (/srv/shared/x.R)"]);
        // In a copy of it, only what means the same anywhere, until it is allowed there.
        assert_eq!(at(&copy), ["network: https://example.org/a.csv", "dynamic: eval (/srv/shared/x.R)"]);
        // A command is of its folder: `make` there is another one.
        let other = top.join("loose");
        offer(&session, &[("system", "make")], &other).allow(None).unwrap();
        assert!(at(&other).contains(&"system: make".to_string()) && !at(&copy).contains(&"system: make".to_string()) && !at(&clinic).contains(&"system: make".to_string()));
        offer(&session, &[("secrets", &var)], &copy).allow(None).unwrap();
        assert!(at(&copy).contains(&variable) && !at(&copy).contains(&file.to_string()));
        // Shown: the console's own as they are, the others with their folder.
        let shown = session_allows(&session);
        assert_eq!(shown.len(), 7, "{shown:?}");
        assert_eq!(shown[0], variable);
        assert!(shown[6].starts_with(&format!("{variable} [")) && shown[6].ends_with("/copy]"), "{shown:?}");
        assert!(allows_words(&shown).contains(tr(".env from any script", ".env desde cualquier script")), "{}", allows_words(&shown));
        // A folder nothing marks as a project is its own, unless the console started above it.
        assert_eq!(project(&top.join("loose/sub"), Some(&top.join("loose"))), top.join("loose"));
        assert_eq!(project(&top.join("loose/sub"), Some(&clinic)), top.join("loose/sub"));
        assert_eq!(project(&clinic.join("reports"), Some(&top)), clinic);
    }

    /// A yes to what is named exactly is for the project: the next session doesn't ask, in
    /// that project only, and only while the rules there are the balanced profile's.
    #[test]
    fn an_exact_yes_is_for_the_project() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-grant-lasts-{}", std::process::id())));
        let top = std::fs::canonicalize(&*dir).unwrap();
        crate::lasting::FILE.with(|f| *f.borrow_mut() = Some(top.join("allowed-projects.json")));
        for d in ["one", "two", "clinic/.git", "clinic/reports", "copy/.git"] {
            std::fs::create_dir_all(top.join(d)).unwrap();
        }
        let (clinic, copy) = (top.join("clinic"), top.join("copy"));
        for d in [&clinic, &copy] {
            std::fs::write(d.join("load.R"), "source(f)\n").unwrap();
        }
        let session = |name: &str, started: f64| {
            let d = top.join(name);
            std::fs::write(d.join("meta.json"), obj(vec![("started", started.into()), ("started_in", clinic.display().to_string().into())]).to_json()).unwrap();
            d
        };
        let (one, two) = (session("one", 1.0), session("two", 2.0));
        let balanced = cfg(r#"{"agents":"balanced"}"#);
        let at = |rules: &Value, dir: &Path, runs: &Runs| allows_at(rules, dir, &env::read_json(&dir.join("meta.json")), runs);
        let offered = |rules: &Value, dir: &Path, what: &[(&'static str, &str)], runs: &Runs| {
            let asking: Vec<crate::risk::Reason> = what.iter().map(|(kind, w)| crate::risk::Reason { kind, words: "", text: String::new(), asks: true, what: vec![w.to_string()], mark: None }).collect();
            Offer::with(rules, dir, asking.iter().map(|r| (r, runs)))
        };
        let var = format!("$DB_{}", "PASSWORD");
        let (variable, here) = (format!("secrets: {var}"), Runs::at(&clinic));
        let exact = [("secrets", format!("{var} (load.R)")), ("dynamic", "source (load.R)".to_string())];
        let exact: Vec<(&'static str, &str)> = exact.iter().map(|(k, w)| (*k, w.as_str())).collect();
        let o = offered(&balanced, &one, &exact, &here);
        assert!(o.lasts() && o.yes_keeps());
        assert!(o.allow(Some(1.0)).unwrap());
        // The next session: the same there, the credential in a folder of the project too, and
        // nothing in a copy of it.
        assert_eq!(at(&balanced, &two, &here), [variable.as_str(), "dynamic: source (load.R)"]);
        assert_eq!(at(&balanced, &two, &Runs::at(&clinic.join("reports"))), [variable.as_str()]);
        assert!(at(&balanced, &two, &Runs::at(&copy)).is_empty());
        // A script that changed asks again, in the session that allowed it not.
        std::fs::write(clinic.join("load.R"), "source(g)\n").unwrap();
        assert_eq!(at(&balanced, &two, &here), [variable.as_str()]);
        assert_eq!(at(&balanced, &one, &here).len(), 2);
        // Told something by a variable, the same script does something else: it asks once in
        // each session, and that yes is the session's.
        assert!(at(&balanced, &two, &here.clone().told(true)).is_empty());
        assert!(!offered(&balanced, &two, &exact, &here.clone().told(true)).lasts());
        // Where every request asks, and in a sensitive project or session, none counts or is kept.
        let clinical = cfg(&format!(r#"{{"agents":"balanced","projects":{{"{}":"sensitive"}}}}"#, clinic.display()));
        for rules in [&cfg(r#"{"agents":"ask"}"#), &clinical] {
            assert!(at(rules, &two, &here).is_empty() && !offered(rules, &two, &exact, &here).lasts());
        }
        std::fs::write(two.join("sensitive"), "1\n").unwrap();
        assert!(at(&balanced, &two, &here).is_empty() && !offered(&balanced, &two, &exact, &here).lasts());
        std::fs::remove_file(two.join("sensitive")).unwrap();
        // One that covers more than its name, or can't last, makes the whole yes the session's.
        for wide in [("files", "saveRDS → a.rds"), ("dynamic", "source (connect())"), ("secrets", ".env"), ("dynamic", "source (gone.R)")] {
            let o = offered(&balanced, &two, &[exact[0], wide], &here);
            assert!(!o.is_empty() && !o.lasts(), "{wide:?}");
        }
        assert!(offered(&balanced, &two, &[exact[0], ("deletes", "unlink (load.R)")], &here).is_empty());
        // Your home folder is no project.
        assert!(!offered(&balanced, &two, &[("network", "https://example.org/a.csv")], &Runs::at(&env::home())).lasts());
        crate::lasting::FILE.with(|f| *f.borrow_mut() = None);
    }

    #[test]
    fn the_sensitive_profile_turns_herdrs_checks_off_and_back() {
        // No config of herdr's yet: Corral's own section, gone again afterwards.
        let off = herdr_checks("", true);
        assert!(off.contains("[update]") && off.contains("version_check = false") && off.contains("manifest_check = false"), "{off}");
        assert_eq!(herdr_checks(&off, false), "");
        // Other sections and keys of yours stay as they are.
        let mine = "[keys]\nprefix = \"ctrl+b\"\n\n[update]\nchannel = \"stable\"\n\n[ui]\ntheme = \"dark\"\n";
        let off = herdr_checks(mine, true);
        assert!(off.contains("[update]\nmanifest_check = false") && off.contains("version_check = false"), "{off}");
        assert_eq!(off.matches("[update]").count(), 1, "{off}");
        assert_eq!(herdr_checks(&off, false), mine);
        assert_eq!(herdr_checks(&off, true), off, "twice changes nothing");
        // A check you turned on is turned off, and back on after.
        let on = "[update]\nversion_check = true\n";
        let off = herdr_checks(on, true);
        assert!(off.contains("version_check = false  # corral: was true"), "{off}");
        assert_eq!(herdr_checks(&off, false), on);
        // One you turned off yourself stays off, with or without the profile.
        let yours = "[update]\nmanifest_check = false\n";
        let off = herdr_checks(yours, true);
        assert!(off.contains("manifest_check = false\n") && !off.contains("manifest_check = false  #"), "{off}");
        assert_eq!(herdr_checks(&off, false), yours);
        // Keys and tables written with quotes are the same ones.
        let quoted = "[\"update\"]\n\"version_check\" = true\n";
        let off = herdr_checks(quoted, true);
        assert_eq!(off.matches("version_check").count(), 1, "{off}");
        assert!(off.contains("\"version_check\" = false  # corral: was true") && off.contains("manifest_check = false"), "{off}");
        assert_eq!(herdr_checks(&off, false), quoted);
        // herdr's own commented example lines are left alone.
        let example = "[update]\n# version_check = true\n";
        assert!(herdr_checks(example, true).contains("# version_check = true\nmanifest_check") || herdr_checks(example, true).contains("version_check = false  # corral: sensitive profile"));
    }

    /// The palette names a console's profile by its settings, as name_of does without the
    /// mark: a sensitive session with agents off doesn't ask, so it isn't the sensitive
    /// profile, while asking with results without values is.
    #[test]
    fn a_profile_is_named_by_what_it_does() {
        assert_eq!(name_of("off", "structure", false), "custom");
        assert_eq!(name_of("ask", "structure", false), "sensitive");
        assert_eq!(name_of("ask", "full", false), "standard");
        assert_eq!(name_of("on", "full", false), "open");
    }

    fn cfg(json: &str) -> Value {
        crate::json::parse(json).unwrap()
    }

    #[test]
    fn the_stricter_wins() {
        let c = cfg(r#"{"agents":"on","agent_output":"full","projects":{"/data/clinic":"sensitive","/data/open":"open"}}"#);
        let r = combine(&c, &[PathBuf::from("/data/clinic/study")], false);
        assert_eq!((r.access, r.output, r.sensitive, r.profile), ("ask", "structure", true, "sensitive"));
        assert_eq!(r.project.as_ref().map(|(d, _)| d.as_str()), Some("/data/clinic"));
        // A project can't loosen: open under a standard global is still standard.
        let s = cfg(r#"{"agents":"ask","projects":{"/data/open":"open"}}"#);
        assert_eq!(combine(&s, &[PathBuf::from("/data/open")], false).profile, "standard");
        // Elsewhere, the global settings.
        assert_eq!(combine(&c, &[PathBuf::from("/home/me")], false).profile, "open");
        // The session's own mark is sensitive whatever the settings say.
        assert_eq!(combine(&c, &[PathBuf::from("/home/me")], true).profile, "sensitive");
        // Review is kept, and is not one of the three.
        let r = combine(&cfg(r#"{"agents":"ask","agent_output":"review"}"#), &[], false);
        assert_eq!((r.output, r.profile), ("review", "custom"));
    }

    #[test]
    fn folders_match_whole_names_and_nested_ones_stay_strict() {
        let c = cfg(r#"{"projects":{"/data/x":"sensitive","/data":"open"}}"#);
        assert_eq!(project_for(&c, &[PathBuf::from("/data/xy")]).map(|(d, _)| d), Some("/data".to_string()));
        assert_eq!(project_for(&c, &[PathBuf::from("/data/x/y")]).map(|(_, n)| n), Some("sensitive".to_string()));
        // Where it started counts as much as where it runs now.
        assert_eq!(project_for(&c, &[PathBuf::from("/data/x"), PathBuf::from("/tmp")]).map(|(_, n)| n), Some("sensitive".to_string()));
    }
}
