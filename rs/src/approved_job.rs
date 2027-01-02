//! `corral approve --job ID`: your decision that what a `corral run` made may go out, held
//! to the files of that run.
//!
//! `corral approve SCRIPT` asks for a verification first, a rerun from scratch in a copy of
//! the project. A script that reads a live database gives something else the next day, and
//! one that writes in a shared folder isn't rerun at all: on a real log, a month of analyses
//! had no approval. What such a run left is known all the same: the script by its SHA-256,
//! the files it wrote, what it asked databases (crate::queries), its checks and its packages
//! (crate::jobs). That is what is approved
//! here, and every place that shows it says it wasn't rerun.
//!
//! It holds the script, the project's code it loads, the files it wrote and the data named
//! with --data, each by its SHA-256: not the project's other files, which the run didn't
//! list. The script and what it wrote must still be what the run left.
//!
//! What no record can tell (the population, who was left out and why, the limits) is
//! declared with the request, by you or by the agent, and is shown as declared: never as
//! something Corral measured. What isn't declared is named too.
//!
//! A turn is reviewed at its end (crate::turn), after its agent asked for this: the review is
//! then added to the approval and its manifest, as one that came later, and you are told. On
//! a real project the manifest said "None" while that review had nine doubts.
//!
//! Each approval leaves a manifest, as JSON and as text, with all of it and where each part
//! comes from; --manifest puts a copy next to the report.

use crate::env;
use crate::files;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::path::{Path, PathBuf};

/// What is said about the analysis that no record has.
#[derive(Default, Debug)]
pub(crate) struct Declared {
    /// Each part that takes text, by its name in PARTS.
    said: Vec<(&'static str, String)>,
    pub(crate) data: Vec<String>,
}

/// The parts that are declared: the option, the manifest's key, and what it is.
const PARTS: [(&str, &str, &str, &str); 6] = [
    ("--question", "question", "Question", "Pregunta"),
    ("--population", "population", "Population", "Población"),
    ("--exclusion", "exclusions", "Left out, and why", "Exclusiones y su motivo"),
    ("--assumption", "assumptions", "Method and assumptions", "Método y supuestos"),
    ("--result", "results", "Main results", "Resultados principales"),
    ("--limit", "limits", "Limits, and what is pending", "Limitaciones y pendientes"),
];

impl Declared {
    /// Takes an option of its own with its text, the next of `rest`. False when it isn't one
    /// of its options, and then nothing is taken.
    pub(crate) fn said_by<'a>(&mut self, option: &str, rest: &mut impl Iterator<Item = &'a String>) -> Result<bool, String> {
        let Some((_, key, ..)) = PARTS.iter().find(|p| p.0 == option) else { return Ok(false) };
        let text = rest.next().map(|t| crate::audit::one_line(t).trim().to_string()).filter(|t| !t.is_empty())
            .ok_or_else(|| trf!("{option} needs its text", "a {option} le falta su texto"))?;
        self.said.push((key, text));
        Ok(true)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.said.is_empty() && self.data.is_empty()
    }

    fn json(&self) -> Value {
        let mut v = Value::obj();
        for (_, key, ..) in PARTS {
            let said: Vec<Value> = self.said.iter().filter(|(k, _)| *k == key).map(|(_, t)| t.as_str().into()).collect();
            if !said.is_empty() {
                v.set(key, Value::Arr(said));
            }
        }
        v
    }
}

/// The parts `declared` lacks, by name; the data too, when none was named nor seen.
fn missing(declared: &Value, data: bool) -> Vec<&'static str> {
    PARTS.iter().filter(|(_, key, ..)| declared.get(key).arr().is_empty()).map(|(_, _, en, es)| tr(en, es))
        .chain((!data).then(|| tr("Data it read", "Datos que leyó"))).collect()
}

/// A moment as the audit log writes it, which sorts in time order.
fn stamp(t: std::time::SystemTime) -> String {
    let (y, mo, d, h, mi, s) = env::local_at(t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

/// Whether a file changed after that moment, by its time.
fn changed_after(path: &Path, when: &str) -> bool {
    std::fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| stamp(t).as_str() > when)
}

/// A path of the log, whole: from `root`, under your home folder (~/), or as it is.
fn whole(root: &Path, path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => env::home().join(rest),
        None => root.join(path),
    }
}

/// The job called `id`, or starting with it, as one entry: what was asked and how it ended,
/// with its `root`. From the audit log, which has an agent's for audit_days; else from its
/// folder, which every job has for a day, yours included.
fn find(id: &str) -> Result<Value, String> {
    let is = |v: &Value| v.str().is_some_and(|i| !id.is_empty() && i.starts_with(id));
    let log = std::fs::read_to_string(crate::audit::file()).unwrap_or_default();
    let lines = log.lines().filter(|l| l.contains(id) && l.contains("\"job\"")).filter_map(|l| crate::json::parse(l).ok())
        .filter(|e| crate::audit::is_job(e) && is(e.get("request"))).collect();
    let mut found = crate::audit::joined(lines);
    for e in &mut found {
        let root = whole(Path::new("/"), e.get("project").str().unwrap_or(""));
        e.set("root", root.display().to_string().into());
    }
    for (jdir, _) in crate::jobs::all(&crate::jobs::dir()) {
        let request = env::read_json(&jdir.join("request.json"));
        if !is(request.get("id")) || found.iter().any(|e| e.get("request") == request.get("id")) {
            continue;
        }
        found.push(from_folder(&jdir, &request));
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(trf!("no job is called {id}: corral jobs lists those of the last day, and corral audit an agent's earlier ones",
                      "ningún trabajo se llama {id}: corral jobs muestra los del último día, y corral audit los anteriores de un agente")),
        _ => Err(trf!("say which: {}", "di cuál: {}", found.iter().filter_map(|e| e.get("request").str()).collect::<Vec<_>>().join(", "))),
    }
}

/// A job as its folder has it: one you started isn't in the audit log.
fn from_folder(jdir: &Path, request: &Value) -> Value {
    let state = env::read_json(&jdir.join("job.json"));
    let run = request.get("run").str().unwrap_or("");
    let mut e = obj(vec![
        ("request", request.get("id").clone()),
        ("lang", request.get("lang").clone()),
        ("code", request.get("command").clone()),
        ("root", request.get("root").clone()),
        ("status", state.get("state").clone()),
    ]);
    if let Some(t) = state.get("started").num() {
        e.set("time", stamp(std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(t)).into());
    }
    if request.get("inline") != &Value::Bool(true) {
        let script = Path::new(request.get("cwd").str().unwrap_or("")).join(run);
        // The copy that ran, not the script as it is now.
        let ran = jdir.join("run").join(script.file_name().unwrap_or_default());
        if let Some(sha) = files::sha256_file(&ran) {
            e.set("scripts", Value::Arr(vec![obj(vec![("path", script.display().to_string().into()), ("sha256", sha.into())])]));
        }
    }
    let end = env::read_json(&jdir.join("end.json"));
    crate::audit::add_end(&mut e, &end);
    if let Some(t) = state.get("ended").num() {
        e.set("ended", stamp(std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(t)).into());
    }
    e
}

/// The files named in the code of `file`, as written: what it loads (source(), a module, a .sql file), the reports it renders and, in
/// a report, those it includes. `lang` is the script's, for one whose name doesn't say it.
fn named_in(file: &Path, lang: Option<&str>, bases: &[PathBuf]) -> Vec<String> {
    let text = String::from_utf8_lossy(&std::fs::read(file).unwrap_or_default()).into_owned();
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mut out: Vec<String> = Vec::new();
    let blocks = match ext.as_str() {
        "py" => vec![("python".to_string(), text)],
        "qmd" | "rmd" | "ipynb" => {
            out.extend(text.split("{{< include ").skip(1).filter_map(|t| t.split(">}}").next()).map(|t| t.trim().trim_matches(['"', '\'']).to_string()));
            crate::quarto::runs(file, &text).into_iter().filter(|(engine, _)| matches!(engine.as_str(), "r" | "python")).collect()
        }
        "r" => vec![("r".to_string(), text)],
        "sql" => Vec::new(),
        _ => lang.map(|l| (l.to_string(), text)).into_iter().collect(),
    };
    for (lang, code) in blocks {
        let (files, modules) = crate::risk::code_files_named(&code, &lang);
        out.extend(files);
        // Most modules are installed packages: only one that is a file of the project counts.
        out.extend(modules.iter().flat_map(|m| { let p = m.replace('.', "/"); [format!("{p}.py"), format!("{p}/__init__.py")] })
            .filter(|p| bases.iter().any(|b| b.join(p).is_file())));
        for s in crate::risk::reports_named(&code, &lang) {
            // A name with a space in it, or a command with the name in it.
            if !there(&s, bases).is_empty() { out.push(s) } else {
                out.extend(s.split_whitespace().filter(|w| crate::risk::is_report(w)).map(|w| w.trim_matches(['"', '\'']).to_string()));
            }
        }
    }
    out
}

/// The files a name can be, one for each folder that has it. In a report, here() starts from
/// the project and a plain name from the report's folder: when both have it, both are held,
/// rather than the one that isn't loaded.
fn there(named: &str, bases: &[PathBuf]) -> Vec<PathBuf> {
    bases.iter().filter_map(|b| crate::risk::resolve_path(Some(b), named).and_then(|p| std::fs::canonicalize(p).ok()).filter(|p| p.is_file())).collect()
}

/// The code a script loads, the reports it renders, and what those load in turn: the files
/// there are, and what can't be held, each with why. All of it: a file left out without a
/// word could change and the approval would still hold.
fn code_loaded(script: &Path, lang: &str, root: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let (mut found, mut left): (Vec<PathBuf>, Vec<String>) = (Vec::new(), Vec::new());
    let mut leave = |why: String| if !left.contains(&why) { left.push(why) };
    // Each file with the folders its paths start from: the project's and, for a report and
    // what it loads, the report's, where it runs.
    let mut queue = vec![(script.to_path_buf(), vec![root.to_path_buf()])];
    let mut read = Vec::new();
    while let Some((file, bases)) = queue.pop() {
        if read.contains(&(file.clone(), bases.clone())) {
            continue;
        }
        read.push((file.clone(), bases.clone()));
        let named = named_in(&file, (file == script).then_some(lang), &bases);
        for n in named.iter().filter(|n| there(n, &bases).is_empty()) {
            leave(trf!("it names code that isn't there: {n}", "nombra código que no está: {n}"));
        }
        for real in named.iter().flat_map(|n| there(n, &bases)) {
            if real == script {
                continue;
            }
            let shown = crate::verify::shown_path(&real, root);
            // Its SHA-256 would go in the manifest, and a short secret can be guessed from one.
            if crate::review::secret_file(&shown) {
                leave(trf!("{shown} isn't held: its name says it has credentials", "{shown} no queda atado: su nombre dice que tiene credenciales"));
                continue;
            }
            if std::fs::File::open(&real).is_err() {
                leave(trf!("{shown} isn't held: it can't be read", "{shown} no queda atado: no se puede leer"));
                continue;
            }
            let own = real.parent().filter(|_| real.to_str().is_some_and(crate::risk::is_report));
            queue.push((real.clone(), own.map(|o| vec![o.to_path_buf(), root.to_path_buf()]).unwrap_or_else(|| bases.clone())));
            if !found.contains(&real) {
                found.push(real);
            }
        }
    }
    found.sort();
    (found, left)
}

/// A file the approval holds, or would.
struct Held {
    /// From the project, or its whole path outside it.
    path: String,
    sha256: String,
    size: u64,
    mtime: u128,
    /// For code it loads and data: whether it changed after the run started.
    changed: bool,
}

impl Held {
    fn of(root: &Path, path: &str, since: Option<&str>) -> Result<Held, String> {
        let file = root.join(path);
        let unread = || trf!("couldn't read {path}", "no pude leer {path}");
        let (size, mtime) = crate::verify::file_meta(&file).ok_or_else(unread)?;
        let sha256 = files::sha256_file(&file).ok_or_else(unread)?;
        Ok(Held { path: path.into(), sha256, size, mtime, changed: since.is_some_and(|s| changed_after(&file, s)) })
    }

    fn json(&self) -> Value {
        let mut v = obj(vec![("path", self.path.as_str().into()), ("sha256", self.sha256.as_str().into()), ("bytes", (self.size as f64).into())]);
        if self.changed {
            v.set("changed_after_it_ran", true.into());
        }
        v
    }
}

/// A run that can be approved, with what the approval would hold.
struct Run {
    job: Value,
    root: PathBuf,
    /// The script, from the project.
    rel: String,
    script: Held,
    loads: Vec<Held>,
    /// Code it loads that isn't held, and why.
    left_out: Vec<String>,
    wrote: Vec<Held>,
    data: Vec<Held>,
    /// The review of the turn it ran in, if there was one.
    review: Option<Value>,
}

impl Run {
    /// The job `id` with its files as they are, or why it can't be approved.
    fn of(id: &str, data: &[String]) -> Result<Run, String> {
        let job = find(id)?;
        let id = job.get("request").str().unwrap_or(id).to_string();
        let ended = |s: &str| trf!("the job {id} can't be approved: {s}", "el trabajo {id} no se puede aprobar: {s}");
        match job.get("status").str() {
            Some("ok") => {}
            Some("running" | "waiting") => return Err(ended(tr("it hasn't ended", "no ha terminado"))),
            _ => return Err(ended(tr("it didn't run to its end", "no corrió hasta el final"))),
        }
        // Its real path, as the files' are taken: one through a link would look outside it.
        let root = PathBuf::from(job.get("root").str().unwrap_or(""));
        let root = std::fs::canonicalize(&root).unwrap_or(root);
        let Some(ran) = job.get("scripts").arr().first().cloned() else {
            return Err(ended(tr("it ran code given to the command, not a script: save it in the project and run it",
                                "corrió código dado al comando, no un script: guárdalo en el proyecto y córrelo")));
        };
        let file = whole(&root, ran.get("path").str().unwrap_or(""));
        let rel = crate::verify::shown_path(&file, &root);
        let script = Held::of(&root, &rel, None)?;
        if ran.get("sha256").str() != Some(&script.sha256) {
            return Err(ended(&trf!("{rel} changed since it ran: run it again", "{rel} cambió desde que corrió: vuelve a correrlo")));
        }
        let since = job.get("time").str().unwrap_or("").to_string();
        let wrote = written(&job, &root).map_err(|e| ended(&e))?;
        if wrote.is_empty() {
            return Err(ended(tr("Corral saw no file it wrote, so there is nothing to hold", "Corral no vio que escribiera archivos, así que no hay nada que atar")));
        }
        let (loads, left_out) = code_loaded(&root.join(&rel), job.get("lang").str().unwrap_or("r"), &root);
        let loads = loads.iter().map(|p| Held::of(&root, &crate::verify::shown_path(p, &root), Some(&since))).collect::<Result<Vec<_>, _>>()?;
        let here = std::env::current_dir().unwrap_or_default();
        let named: Vec<PathBuf> = data.iter().map(|d| here.join(d)).collect();
        if let Some(d) = named.iter().find(|d| !d.is_file()) {
            return Err(trf!("--data names files, and {} isn't one", "--data nombra archivos, y {} no lo es", d.display()));
        }
        let bytes: u64 = named.iter().filter_map(|d| std::fs::metadata(d).ok()).map(|m| m.len()).sum();
        if bytes > 500_000_000 {
            eprintln!("{}", trf!("Reading {} of data to take each file's SHA-256…", "Leyendo {} de datos para sacar el SHA-256 de cada archivo…", crate::audit::size_text(bytes)));
        }
        let data = named.iter().map(|d| Held::of(&root, &crate::verify::shown_path(d, &root), Some(&since))).collect::<Result<Vec<_>, _>>()?;
        let review = review_of_its_turn(&root, &id, &since);
        Ok(Run { job, root, rel, script, loads, left_out, wrote, data, review })
    }

    /// Every file it holds, once.
    fn held(&self) -> Vec<&Held> {
        let mut out: Vec<&Held> = Vec::new();
        for h in std::iter::once(&self.script).chain(&self.loads).chain(&self.wrote).chain(&self.data) {
            if !out.iter().any(|o| o.path == h.path) {
                out.push(h);
            }
        }
        out
    }

    /// Whether each file is still the one that was read, by its size and time.
    fn unchanged(&self) -> Result<(), String> {
        match self.held().iter().find(|h| crate::verify::file_meta(&self.root.join(&h.path)) != Some((h.size, h.mtime))) {
            Some(h) => Err(trf!("{} changed meanwhile: ask again", "{} cambió mientras tanto: pídelo de nuevo", h.path)),
            None => Ok(()),
        }
    }

    /// What Corral can't vouch for in what the run left.
    fn gaps(&self) -> Vec<String> {
        let j = &self.job;
        let n = |k: &str| j.get(k).num().unwrap_or(0.0) as usize;
        let mut out = Vec::new();
        out.extend(self.left_out.iter().cloned());
        let more = n("files_more") + n("outside_more");
        if more > 0 {
            out.push(trf!("it wrote {more} more file(s) than the log lists: they aren't held", "escribió {more} archivo(s) más que los que anota el registro: no quedan atados"));
        }
        if !j.get("files_unmeasured").is_null() || n("outside_unread") > 0 {
            out.push(tr("some folders couldn't be listed when it ended: it may have written other files", "algunas carpetas no se pudieron listar al terminar: puede haber escrito otros archivos").into());
        }
        if !j.get("alongside").arr().is_empty() {
            out.push(tr("other code ran at the same time: a file may be from it", "otro código corrió al mismo tiempo: algún archivo puede ser suyo").into());
        }
        if j.get("random").str() == Some("unseeded") {
            out.push(tr("it drew random numbers with no seed set", "usó números aleatorios sin fijar una semilla").into());
        }
        let unseen = crate::queries::unseen(j);
        if !unseen.is_empty() {
            out.push(trf!("it loaded {}, whose queries Corral doesn't see: what it read with it isn't here", "cargó {}, cuyas consultas Corral no ve: lo que leyó con eso no está aquí", unseen.join(", ")));
        }
        if j.get("databases_unwatched") == &Value::Bool(true) {
            out.push(tr("its queries to databases couldn't be noted: what it read there isn't here", "no se pudieron anotar sus consultas a bases de datos: lo que leyó ahí no está aquí").into());
        }
        out
    }

    /// What you read before you decide. `declared` is the agent's word when `agent`.
    fn report(&self, declared: &Value, agent: bool) -> Vec<String> {
        let j = &self.job;
        let mut out = vec![trf!("{}: the run of {} ended well, in {}.", "{}: la corrida del {} terminó bien, en {}.",
                                self.rel, j.get("time").str().unwrap_or("?"), crate::jobs::lasted(j.get("seconds").num().unwrap_or(0.0)))];
        out.push(format!("  {}", j.get("code").str().unwrap_or("")));
        out.push(format!("! {}", tr("It wasn't rerun from scratch: you approve the files this run left, not that a rerun gives the same.",
                                    "No se rehízo desde cero: apruebas los archivos que dejó esta corrida, no que otra dé lo mismo.")));
        out.push(String::new());
        out.push(if agent { tr("What the agent declares (Corral can't check it):", "Lo que declara el agente (Corral no puede comprobarlo):") }
                 else { tr("What you declare:", "Lo que declaras:") }.into());
        for (_, key, en, es) in PARTS {
            for (i, t) in declared.get(key).arr().iter().filter_map(Value::str).enumerate() {
                out.push(if i == 0 { format!("  {}: {t}", tr(en, es)) } else { format!("    · {t}") });
            }
        }
        let list = |out: &mut Vec<String>, title: &str, files: &[Held]| {
            if !files.is_empty() {
                out.push(title.into());
                out.extend(files.iter().map(|h| format!("    {}{} ({}){}", if h.changed { "! " } else { "" }, h.path, crate::audit::size_text(h.size),
                    if h.changed { tr(": changed after it ran", ": cambió después de que corrió") } else { "" })));
            }
        };
        list(&mut out, &format!("  {}:", tr("Data it read", "Datos que leyó")), &self.data);
        let lacks = missing(declared, !self.data.is_empty() || crate::queries::any(j));
        if !lacks.is_empty() {
            out.push(format!("! {}: {}", tr("Not declared", "Sin declarar"), lacks.join(", ")));
        }
        out.push(String::new());
        out.push(tr("What Corral recorded:", "Lo que anotó Corral:").into());
        list(&mut out, &format!("  {}:", tr("Files it wrote", "Archivos que escribió")), &self.wrote);
        list(&mut out, &format!("  {}:", tr("Code it loads", "Código que carga")), &self.loads);
        let asked = crate::queries::lines(j);
        if !asked.is_empty() {
            out.push(format!("  {}:", tr(DATABASES[0], DATABASES[1])));
            out.extend(asked.into_iter().map(|l| format!("    {l}")));
        }
        let checks = checks(j);
        if checks.is_empty() {
            out.push(format!("! {}", tr("No check in its code (stopifnot, assert)", "Ninguna comprobación en su código (stopifnot, assert)")));
        }
        out.extend(checks.iter().map(|c| format!("  {} {}{}", if c.held { "✓" } else { "✗" }, c.label, if c.times > 1 { format!(" (×{})", c.times) } else { String::new() })));
        out.extend(self.gaps().into_iter().map(|g| format!("! {g}")));
        out.push(match &self.review {
            Some(r) => {
                let n = |k: &str| r.get(k).num().unwrap_or(0.0) as usize;
                trf!("  A second agent reviewed the turn it ran in: {}", "  Un segundo agente revisó el turno en que corrió: {}", crate::review::found(n("problems"), n("doubts")))
            }
            // A turn is reviewed at its end, and the agent asks before it: the review comes later.
            None if agent && crate::turn::on() && !crate::profile::local_only(Some(&self.root)) => format!("! {}", tr(
                "No second agent has reviewed it yet. If this turn is reviewed when the agent ends it, what it finds is added to your approval and you are told",
                "Ningún segundo agente lo ha revisado todavía. Si este turno se revisa cuando el agente lo termine, lo que encuentre se suma a tu aprobación y se te avisa")),
            None => format!("! {}", tr("No second agent has reviewed it", "Ningún segundo agente lo ha revisado")),
        });
        for c in self.review.iter().flat_map(concerns) {
            out.push(format!("    {} {}", if c.get("verdict").str() == Some("wrong") { "✗" } else { "?" }, c.get("decision").str().unwrap_or("")));
        }
        out
    }

    /// The approval, saved with its manifest and in the audit log.
    fn record(&self, declared: &Value, asked_by: &str, note: Option<&str>, to: Option<&Path>) -> Result<Value, String> {
        self.unchanged()?;
        let dir = crate::verify::verify_dir();
        let id = crate::verify::sortable_id();
        let at = |name: String| dir.join(name);
        let file = at(format!("approved-{id}.json"));
        let held = self.held();
        let column = |f: &dyn Fn(&Held) -> Value| Value::Arr(held.iter().map(|h| f(h)).collect());
        let list = |l: &[Held]| Value::Arr(l.iter().map(Held::json).collect());
        let j = &self.job;
        let mut a = obj(vec![
            ("approval", 1.0.into()),
            ("id", id.as_str().into()),
            ("time", stamp(std::time::SystemTime::now()).into()),
            ("script", self.rel.as_str().into()),
            ("root", self.root.display().to_string().into()),
            ("lang", j.get("lang").clone()),
            ("job", j.get("request").clone()),
            ("command", j.get("code").clone()),
            ("ran", j.get("time").clone()),
            ("seconds", j.get("seconds").clone()),
            ("script_sha256", self.script.sha256.as_str().into()),
            ("outputs", Value::Arr(self.wrote.iter().map(|h| h.path.as_str().into()).collect())),
            ("asked_by", asked_by.into()),
            ("approval_file", file.display().to_string().into()),
            ("files", obj(vec![
                ("path", column(&|h| h.path.as_str().into())),
                ("size", column(&|h| (h.size as f64).into())),
                ("mtime", column(&|h| h.mtime.to_string().into())),
                ("sha256", column(&|h| h.sha256.as_str().into())),
            ])),
            ("declared", declared.clone()),
            ("wrote", list(&self.wrote)),
            ("loads", list(&self.loads)),
            ("data", list(&self.data)),
            ("checks", Value::Arr(checks(j).iter().map(|c| obj(vec![("check", c.label.as_str().into()), ("ok", c.held.into()), ("times", (c.times as f64).into())])).collect())),
            ("gaps", Value::Arr(self.gaps().into_iter().map(Value::from).collect())),
            ("loaded", j.get("loaded").clone()),
        ]);
        for k in ["databases", "databases_more"] {
            if !j.get(k).is_null() {
                a.set(k, j.get(k).clone());
            }
        }
        if let Some((commit, same)) = committed(&self.root, &self.rel, &self.script.sha256) {
            a.set("git", obj(vec![("commit", commit.into()), ("script_as_committed", same.into())]));
        }
        if let Some(n) = note.map(str::trim).filter(|n| !n.is_empty()) {
            a.set("note", n.into());
        }
        if let Some(r) = &self.review {
            a.set("review", crate::approved::review_of(r));
            a.set("concerns", Value::Arr(concerns(r)));
        }
        if let Some(t) = to {
            a.set("manifest_copy", t.display().to_string().into());
        }
        a.set("manifest", at(format!("manifest-{id}.md")).display().to_string().into());
        env::make_private(&dir);
        save(&a)?;
        crate::approved::audit_line("approved", &a, note);
        // A review that ended while you decided: you hadn't seen it.
        if self.review.is_none() {
            if let Some(r) = review_of_its_turn(&self.root, j.get("request").str().unwrap_or(""), j.get("time").str().unwrap_or("")) {
                add_review(&mut a, &r)?;
            }
        }
        Ok(a)
    }
}

/// Writes an approval with its manifest, the approval last: one that is there has its manifest.
fn save(a: &Value) -> Result<(), String> {
    let m = manifest(a);
    let as_text = PathBuf::from(a.get("manifest").str().unwrap_or(""));
    let file = PathBuf::from(a.get("approval_file").str().unwrap_or(""));
    for (p, body) in [(as_text.with_extension("json"), m.to_json_pretty(2) + "\n"), (as_text, text(&m)), (file, a.to_json_pretty(2))] {
        env::write_private(&p, body.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// Adds to an approval a review that came after it, in its manifest too, and in the copy
/// next to the report while that is still the one Corral wrote.
fn add_review(a: &mut Value, review: &Value) -> Result<(), String> {
    let mut r = crate::approved::review_of(review);
    r.set("after_approval", true.into());
    a.set("review", r);
    a.set("concerns", Value::Arr(concerns(review)));
    let copy = a.get("manifest_copy").str().map(PathBuf::from);
    let kept = copy.as_ref().map(|c| Path::new(a.get("manifest").str().unwrap_or("")).with_extension(c.extension().unwrap_or_default()));
    let before = kept.as_ref().and_then(|k| std::fs::read(k).ok());
    save(a)?;
    if let (Some(copy), Some(kept), Some(before)) = (copy, kept, before) {
        if std::fs::read(&copy).is_ok_and(|there| there == before) {
            // The approval has the review by now: a copy that can't be written doesn't undo it.
            if let Err(e) = std::fs::read(&kept).and_then(|body| put(&copy, &body)) {
                eprintln!("corral: {}: {e}", copy.display());
            }
        }
    }
    Ok(())
}

/// A turn was reviewed: what you had already approved of its jobs gets the review. The
/// scripts of those approvals.
pub(crate) fn reviewed(review: &Value) -> Vec<String> {
    if !matches!(review.get("outcome").str(), Some("concerns" | "no concerns")) {
        return Vec::new();
    }
    let root = PathBuf::from(review.get("root").str().unwrap_or(""));
    let mut out = Vec::new();
    for a in std::fs::read_dir(crate::verify::verify_dir()).into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("approved-") && n.ends_with(".json"))) {
        let mut a = env::read_json(&a.path());
        let its = saw(review, a.get("job").str().unwrap_or(""), "") && a.get("root").str().is_some_and(|r| crate::jobs::near(&root, Path::new(r)));
        if !its || a.get("job").is_null() || !a.get("review").is_null() {
            continue;
        }
        let script = a.get("script").str().unwrap_or("").to_string();
        match add_review(&mut a, review) {
            Ok(()) if !out.contains(&script) => out.push(script),
            Ok(()) => {}
            Err(e) => eprintln!("corral: {e}"),
        }
    }
    out
}

/// The files the job wrote, still as it left them; Err names one that isn't.
fn written(job: &Value, root: &Path) -> Result<Vec<Held>, String> {
    let folder = job.get("folder").str().map(PathBuf::from).unwrap_or_else(|| root.to_path_buf());
    let ended = job.get("ended").str().or(job.get("time").str()).unwrap_or("").to_string();
    job.get("files").arr().iter().filter(|f| f.get("change").str() != Some("removed")).map(|f| {
        let file = folder.join(f.get("path").str().unwrap_or(""));
        let path = crate::verify::shown_path(&file, root);
        if !file.is_file() {
            return Err(trf!("{path}, which it wrote, isn't there any more", "{path}, que escribió, ya no está"));
        }
        let h = Held::of(root, &path, None)?;
        // One too large for the log to have its SHA-256 is known by its size and time.
        let same = match f.get("sha256").str() {
            Some(sha) => sha == h.sha256,
            None => f.get("size").num() == Some(h.size as f64) && (ended.is_empty() || !changed_after(&file, &ended)),
        };
        if same { Ok(h) } else { Err(trf!("{path} changed since it wrote it: run it again", "{path} cambió desde que lo escribió: vuelve a correrlo")) }
    }).collect()
}

/// A check the run recorded: the same one, run several times, once.
struct Check {
    label: String,
    held: bool,
    times: usize,
}

fn checks(job: &Value) -> Vec<Check> {
    let mut out: Vec<Check> = Vec::new();
    for c in job.get("checks").arr() {
        let (label, held) = (c.get("check").str().unwrap_or("").to_string(), c.get("ok") == &Value::Bool(true));
        match out.iter_mut().find(|o| o.label == label && o.held == held) {
            Some(o) => o.times += 1,
            None => out.push(Check { label, held, times: 1 }),
        }
    }
    out
}

/// Whether a turn's review is of the job `id`. One from before 0.5.4 doesn't name its jobs:
/// it goes by the time the job started (`ran`), which two of them can share.
fn saw(review: &Value, id: &str, ran: &str) -> bool {
    let has = |list: &Value, what: &str| !what.is_empty() && list.arr().iter().any(|v| v.str() == Some(what));
    if review.get("jobs").is_null() { has(review.get("blocks"), ran) } else { has(review.get("jobs"), id) }
}

/// The review of the turn that ran the job.
fn review_of_its_turn(root: &Path, id: &str, ran: &str) -> Option<Value> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(crate::verify::verify_dir()).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("turn-") && n.ends_with(".json"))).collect();
    all.sort();
    all.into_iter().rev().filter_map(|p| std::fs::read_to_string(p).ok()).filter(|t| t.contains(id) || t.contains(ran))
        .filter_map(|t| crate::json::parse(&t).ok())
        .find(|r| saw(r, id, ran) && r.get("root").str().is_some_and(|r| crate::jobs::near(Path::new(r), root))
            && matches!(r.get("outcome").str(), Some("concerns" | "no concerns")))
}

/// What a review called wrong or doubtful.
fn concerns(review: &Value) -> Vec<Value> {
    review.get("decisions").arr().iter().filter(|d| matches!(d.get("verdict").str(), Some("wrong" | "doubtful")))
        .map(|d| obj(vec![("decision", d.get("decision").clone()), ("verdict", d.get("verdict").clone()), ("why", d.get("why").clone())])).collect()
}

/// The project's last commit, and whether it has the script as it ran. None without git.
fn committed(root: &Path, rel: &str, sha256: &str) -> Option<(String, bool)> {
    let git = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(root).args(args).stderr(std::process::Stdio::null()).output().ok()
        .filter(|o| o.status.success()).map(|o| o.stdout);
    let commit = String::from_utf8(git(&["rev-parse", "HEAD"])?).ok()?.trim().to_string();
    let same = git(&["show", &format!("HEAD:./{rel}")]).is_some_and(|b| crate::sha256::sha256_hex(&b) == sha256);
    Some((commit, same))
}

/// A path, or a command with some, without your home folder nor the name of a Windows user,
/// whose folder WSL has as /mnt/c/Users/NAME/….
fn unnamed(text: &str, home: &str) -> String {
    let text = if home.len() > 1 { text.replace(&format!("{home}/"), "~/") } else { text.to_string() };
    let (mut out, mut rest) = (String::new(), text.as_str());
    while let Some(at) = rest.find("/Users/") {
        let (before, after) = rest.split_at(at + "/Users/".len());
        out += before;
        rest = after;
        if before.trim_end_matches("/Users/").rsplit_once("/mnt/").is_some_and(|(_, drive)| drive.len() == 1) {
            if let Some(end) = after.find('/') {
                out += "…";
                rest = &after[end..];
            }
        }
    }
    out + rest
}

/// The manifest of an approval: every part with where it comes from (`from`).
fn manifest(a: &Value) -> Value {
    let recorded = |v: Value| obj(vec![("from", "recorded by Corral".into()), ("value", v)]);
    let whose = if a.get("asked_by").str() == Some("agent") { "declared by the agent, approved by the user" } else { "declared by the user" };
    let home = env::home().display().to_string();
    let short = |v: &Value| {
        let root = Path::new(a.get("root").str().unwrap_or(""));
        Value::Arr(v.arr().iter().map(|f| {
            let mut f = f.clone();
            let path = f.get("path").str().unwrap_or("").to_string();
            // A manifest travels with the report: a path outside the project, without your home folder.
            if path.starts_with('/') {
                f.set("path", unnamed(&crate::audit::project_of(&root.join(path)), &home).into());
            }
            f
        }).collect())
    };
    let mut m = obj(vec![
        ("corral_manifest", 1.0.into()),
        ("corral", env!("CARGO_PKG_VERSION").into()),
        ("approved", a.get("time").clone()),
        ("project", Path::new(a.get("root").str().unwrap_or("")).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into()),
        ("rerun_from_scratch", false.into()),
    ]);
    for (_, key, ..) in PARTS {
        let said = a.get("declared").get(key);
        m.set(key, if said.arr().is_empty() { Value::Null } else { obj(vec![("from", whose.into()), ("value", said.clone())]) });
    }
    // Which files are its data is declared; what they are, measured when it was approved.
    let data = short(a.get("data"));
    m.set("data", if data.arr().is_empty() { Value::Null } else { obj(vec![("from", whose.into()), ("value", data)]) });
    let asked = Value::Arr(a.get("databases").arr().iter().map(|d| {
        let mut d = d.clone();
        // A database in a file, and the files DuckDB reads, have paths too.
        let named = |v: &Value| Value::from(unnamed(v.str().unwrap_or(""), &home));
        if !d.get("database").is_null() {
            d.set("database", named(d.get("database")));
        }
        d.set("queries", Value::Arr(d.get("queries").arr().iter().map(|q| {
            let mut q = q.clone();
            for k in ["reads", "changes"].into_iter().filter(|k| !q.get(k).is_null()).collect::<Vec<_>>() {
                q.set(k, Value::Arr(q.get(k).arr().iter().map(named).collect()));
            }
            if !q.get("sql").is_null() {
                q.set("sql", named(q.get("sql")));
            }
            q
        }).collect()));
        d
    }).collect());
    m.set("databases", if crate::queries::any(a) { recorded(asked) } else { Value::Null });
    if !a.get("databases_more").is_null() {
        m.set("databases_more", a.get("databases_more").clone());
    }
    let mut code = obj(vec![("script", a.get("script").clone()), ("sha256", a.get("script_sha256").clone()), ("command", unnamed(a.get("command").str().unwrap_or(""), &home).into()),
                            ("ran", a.get("ran").clone()), ("seconds", a.get("seconds").clone()), ("loads", short(a.get("loads")))]);
    if !a.get("git").is_null() {
        code.set("git", a.get("git").clone());
    }
    m.set("code", recorded(code));
    m.set("checks", recorded(a.get("checks").clone()));
    m.set("files", recorded(short(a.get("wrote"))));
    m.set("review", if a.get("review").is_null() { Value::Null } else {
        obj(vec![("from", "a second agent".into()), ("value", obj(vec![("problems", a.get("review").get("problems").clone()),
            ("doubts", a.get("review").get("doubts").clone()), ("concerns", a.get("concerns").clone()),
            ("after_approval", (a.get("review").get("after_approval") == &Value::Bool(true)).into())]))])
    });
    m.set("runtime", recorded(a.get("loaded").clone()));
    m.set("not_covered", recorded(a.get("gaps").clone()));
    if !a.get("note").is_null() {
        m.set("note", a.get("note").clone());
    }
    m
}

/// What a run asked databases, as the popup and the manifest call it.
const DATABASES: [&str; 2] = ["Databases it queried", "Bases de datos que consultó"];

/// The first line of a manifest's text, which tells one from another file (may_write).
const HEADING: [&str; 2] = ["# Analysis manifest: ", "# Manifiesto del análisis: "];

/// A manifest as text, to read next to a report.
fn text(m: &Value) -> String {
    // One line each, with nothing that Markdown would take as its own.
    let plain = |t: &str| crate::audit::one_line(t).replace('|', "\\|").replace('<', "\\<");
    let value = |k: &str| m.get(k).get("value");
    let code = value("code");
    let s = |v: &Value| plain(v.str().unwrap_or(""));
    let mut o = vec![format!("{}{}", tr(HEADING[0], HEADING[1]), s(code.get("script"))), String::new(),
        trf!("Approved {}. Project {}. Corral {}.", "Aprobado el {}. Proyecto {}. Corral {}.", s(m.get("approved")), s(m.get("project")), s(m.get("corral"))), String::new(),
        tr("**Not rerun from scratch.** The approval is of the files this run left.", "**No se rehízo desde cero.** La aprobación es de los archivos que dejó esta corrida.").into()];
    let title = |o: &mut Vec<String>, name: &str, from: &str| o.extend([String::new(), format!("## {name}"), String::new(), format!("*{from}*"), String::new()]);
    let nothing = tr("**Not declared.**", "**Sin declarar.**");
    let whose = |v: &Value| if v.get("from").str() == Some("declared by the user") { tr("Declared by the user", "Declarado por el usuario") }
        else { tr("Declared by the agent, approved by the user; Corral can't check it", "Declarado por el agente, aprobado por el usuario; Corral no puede comprobarlo") };
    let recorded = tr("Recorded by Corral", "Anotado por Corral");
    let files = |o: &mut Vec<String>, v: &Value| {
        o.extend([tr("| File | SHA-256 | Size |", "| Archivo | SHA-256 | Tamaño |").to_string(), "|---|---|---|".into()]);
        o.extend(v.arr().iter().map(|f| format!("| {}{} | `{}` | {} |", s(f.get("path")),
            if f.get("changed_after_it_ran").is_null() { "" } else { tr(" (**changed after it ran**)", " (**cambió después de que corrió**)") },
            s(f.get("sha256")), crate::audit::size_text(f.get("bytes").num().unwrap_or(0.0) as u64))));
    };
    for (_, key, en, es) in PARTS {
        let v = m.get(key);
        if v.is_null() {
            o.extend([String::new(), format!("## {}", tr(en, es)), String::new(), nothing.into()]);
        } else {
            title(&mut o, tr(en, es), whose(v));
            o.extend(v.get("value").arr().iter().map(|t| format!("- {}", s(t))));
        }
    }
    let data = tr("Data it read", "Datos que leyó");
    if m.get("data").is_null() {
        let none = if m.get("databases").is_null() { nothing } else { tr("No file was named as its data; what it asked databases is next.", "No se nombró ningún archivo como sus datos; lo que consultó en bases de datos va a continuación.") };
        o.extend([String::new(), format!("## {data}"), String::new(), none.into()]);
    } else {
        title(&mut o, data, whose(m.get("data")));
        files(&mut o, value("data"));
    }
    if !m.get("databases").is_null() {
        title(&mut o, tr(DATABASES[0], DATABASES[1]), recorded);
        o.extend([tr("| Database | Tables | Rows | When |", "| Base de datos | Tablas | Filas | Cuándo |").to_string(), "|---|---|---|---|".into()]);
        for d in value("databases").arr() {
            o.extend(d.get("queries").arr().iter().map(|q| {
                let when = [q.get("first"), q.get("last")].into_iter().filter(|w| !w.is_null()).map(s).collect::<Vec<_>>().join(" – ");
                format!("| {} | {} | {} | {when} |", plain(&crate::queries::place(d)), plain(&crate::queries::tables(q)), plain(&crate::queries::rows(q)))
            }));
        }
        let more = m.get("databases_more").num().unwrap_or(0.0) + value("databases").arr().iter().filter_map(|d| d.get("more").num()).sum::<f64>();
        o.push(String::new());
        if more > 0.0 {
            o.push(trf!("And {} more queries.", "Y {} consultas más.", more as u64));
        }
        o.push(tr("As it ran, through DBI in R or psycopg in Python: what another library or a process of its own asked isn't here. It says what was read and when, not whether the data is the same today.",
                  "Lo que se vio mientras corría, por DBI en R o psycopg en Python: lo que pidió otra librería u otro proceso no está aquí. Dice qué se leyó y cuándo, no si los datos siguen iguales hoy.").into());
    }
    title(&mut o, tr("Code", "Código"), recorded);
    o.push(format!("- `{}`", code.get("command").str().unwrap_or("").replace('`', "'").replace('\n', " ")));
    o.push(trf!("- Ran {}, in {}", "- Corrió el {}, en {}", s(code.get("ran")), crate::jobs::lasted(code.get("seconds").num().unwrap_or(0.0))));
    o.push(format!("- {}: `{}`", s(code.get("script")), s(code.get("sha256"))));
    let git = code.get("git");
    if let Some(c) = git.get("commit").str() {
        let c: String = c.chars().take(12).collect();
        o.push(if git.get("script_as_committed") == &Value::Bool(true) { trf!("- In git as it ran: commit `{c}`", "- En git tal como corrió: commit `{c}`") }
               else { trf!("- **Not in git as it ran**: the last commit, `{c}`, has it otherwise or not at all", "- **No está en git tal como corrió**: el último commit, `{c}`, lo tiene distinto o no lo tiene") });
    }
    if !code.get("loads").arr().is_empty() {
        o.push(String::new());
        files(&mut o, code.get("loads"));
    }
    title(&mut o, tr("Files it wrote", "Archivos que escribió"), recorded);
    files(&mut o, value("files"));
    title(&mut o, tr("Checks", "Comprobaciones"), recorded);
    if value("checks").arr().is_empty() {
        o.push(tr("**None in its code.**", "**Ninguna en su código.**").into());
    }
    o.extend(value("checks").arr().iter().map(|c| format!("- {} {}", if c.get("ok") == &Value::Bool(true) { "✓" } else { "✗" }, s(c.get("check")))));
    let review = tr("Independent review", "Revisión independiente");
    if m.get("review").is_null() {
        o.extend([String::new(), format!("## {review}"), String::new(), tr("**None when it was approved.**", "**Ninguna al momento de aprobarlo.**").into()]);
    } else {
        title(&mut o, review, if value("review").get("after_approval") == &Value::Bool(true) {
            tr("Said by a second agent, of the turn it ran in, after the user approved it", "Dicho por un segundo agente, sobre el turno en que corrió, después de que el usuario lo aprobó")
        } else { tr("Said by a second agent, of the turn it ran in", "Dicho por un segundo agente, sobre el turno en que corrió") });
        let n = |k: &str| value("review").get(k).num().unwrap_or(0.0) as usize;
        o.push(format!("{}.", crate::review::found(n("problems"), n("doubts"))));
        let list = value("review").get("concerns").arr();
        if !list.is_empty() {
            o.push(String::new());
        }
        o.extend(list.iter().map(|c| format!("- **{}**: {}", s(c.get("decision")), s(c.get("why")))));
    }
    if !value("not_covered").arr().is_empty() {
        title(&mut o, tr("What this doesn't cover", "Lo que esto no cubre"), recorded);
        o.extend(value("not_covered").arr().iter().map(|g| format!("- {}", s(g))));
    }
    if !value("runtime").arr().is_empty() {
        title(&mut o, tr("R or Python, and packages", "R o Python, y paquetes"), recorded);
        o.push(value("runtime").arr().iter().map(s).collect::<Vec<_>>().join(", "));
    }
    if let Some(n) = m.get("note").str() {
        o.extend([String::new(), format!("## {}", tr("Note", "Nota")), String::new(), plain(n)]);
    }
    o.join("\n") + "\n"
}

/// Whether that text is a manifest.
fn is_manifest(text: &str) -> bool {
    HEADING.iter().any(|h| text.starts_with(h)) || crate::json::parse(text).is_ok_and(|v| !v.get("corral_manifest").is_null())
}

/// Puts a manifest in `file`: a new one only if nothing came to be there since may_write
/// looked, and one that is there only after reading that it is a manifest from the same open
/// file that is written, not through a link.
fn put(file: &Path, body: &[u8]) -> std::io::Result<()> {
    use std::io::{Read, Seek, Write};
    use std::os::unix::fs::MetadataExt;
    let other = || std::io::Error::other(tr("another file is there now", "ahora hay otro archivo ahí"));
    match std::fs::File::options().write(true).create_new(true).open(file) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let there = std::fs::symlink_metadata(file)?;
            if !there.is_file() {
                return Err(other());
            }
            let mut f = std::fs::File::options().read(true).write(true).open(file)?;
            let opened = f.metadata()?;
            let mut text = String::new();
            if (opened.dev(), opened.ino()) != (there.dev(), there.ino()) || f.read_to_string(&mut text).is_err() || !is_manifest(&text) {
                return Err(other());
            }
            f.rewind()?;
            f.set_len(0)?;
            f.write_all(body)
        }
        opened => opened?.write_all(body),
    }
}

/// Whether a manifest may go in `file`: a .json or .md, in a folder that exists, that is new
/// or already one. An agent names it, so another file is never written over.
fn may_write(file: &Path) -> Result<(), String> {
    if !matches!(file.extension().and_then(|e| e.to_str()), Some("json" | "md")) {
        return Err(trf!("--manifest writes a .md or a .json, and {} is neither", "--manifest escribe un .md o un .json, y {} no lo es", file.display()));
    }
    if !file.parent().is_some_and(Path::is_dir) {
        return Err(trf!("{}: its folder doesn't exist", "{}: su carpeta no existe", file.display()));
    }
    if std::fs::symlink_metadata(file).is_err() {
        return Ok(());
    }
    let there = std::fs::read_to_string(file).unwrap_or_default();
    if is_manifest(&there) && !file.is_symlink() { Ok(()) } else {
        Err(trf!("{} is there and isn't a manifest: name another file", "{} ya existe y no es un manifiesto: nombra otro archivo", file.display()))
    }
}

/// `corral approve --job ID`.
pub(crate) fn run(id: &str, declared: &Declared, note: Option<&str>, to: Option<&Path>) -> Result<(), String> {
    let agent = crate::jobs::by_agent();
    let to = to.map(std::path::absolute).transpose().map_err(|e| e.to_string())?;
    if let Some(t) = &to {
        may_write(t)?;
    }
    let run = Run::of(id, &declared.data)?;
    let said = declared.json();
    let mut report = run.report(&said, agent);
    if let Some(t) = &to {
        report.extend([String::new(), trf!("Its manifest goes in {}", "Su manifiesto queda en {}", t.display())]);
    }
    if agent {
        let about = obj(vec![("root", run.root.display().to_string().into()), ("script", run.rel.as_str().into()), ("job", run.job.get("request").clone())]);
        crate::approved::ask(&run.rel, report, run.job.get("lang").str().unwrap_or("r"), false, &about)?;
    } else {
        println!("{}\n", report.join("\n"));
    }
    let a = run.record(&said, if agent { "agent" } else { "you" }, note, to.as_deref())?;
    let mark = if agent { "[corral] " } else { "" };
    println!("{mark}{}", trf!("{}: this run's results are approved to go out, held to {} file(s) as they are now; corral approve --status says whether it still holds.",
        "{}: los resultados de esta corrida quedan aprobados para salir, atados a {} archivo(s) tal como están ahora; corral approve --status dice si sigue valiendo.", run.rel, run.held().len()));
    let kept = PathBuf::from(a.get("manifest").str().unwrap_or(""));
    match to {
        None => println!("{mark}{}", trf!("Its manifest: {} (and .json)", "Su manifiesto: {} (y .json)", kept.display())),
        Some(t) => {
            let from = kept.with_extension(t.extension().unwrap_or_default());
            std::fs::read(&from).and_then(|body| put(&t, &body)).map_err(|e| trf!("it is approved, but its manifest couldn't be written in {}: {e}; it is in {}",
                "quedó aprobado, pero su manifiesto no se pudo escribir en {}: {e}; está en {}", t.display(), from.display()))?;
            println!("{mark}{}", trf!("Its manifest: {}", "Su manifiesto: {}", t.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(args: &[&str]) -> Declared {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let (mut d, mut rest) = (Declared::default(), args.iter());
        while let Some(a) = rest.next() {
            assert!(d.said_by(a, &mut rest).unwrap(), "{a}");
        }
        d
    }

    /// A project with a script that ran and wrote a file, and the job as the log has it.
    fn ran(name: &str) -> (crate::testdir::Gone, PathBuf, Value) {
        let d = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-approved-job-{name}-{}", std::process::id())));
        std::fs::write(d.join("out.csv"), "abc").unwrap();
        let sha = crate::sha256::sha256_hex(b"abc");
        let job = crate::json::parse(&format!(r#"{{"request":"1-a","time":"2026-12-26 10:00:00","ended":"2026-12-26 10:00:09","status":"ok",
            "files":[{{"path":"out.csv","change":"new","size":3,"sha256":"{sha}"}},{{"path":"old.csv","change":"removed"}}],
            "checks":[{{"check":"one row each","ok":true}},{{"check":"one row each","ok":true}},{{"check":"no gaps","ok":false}}]}}"#)).unwrap();
        // macOS's temporary folder is a link.
        let root = std::fs::canonicalize(&*d).unwrap();
        (d, root, job)
    }

    /// Only what the run left can be approved: a file changed or gone since says so, and one
    /// the run removed isn't held.
    #[test]
    fn what_it_wrote_must_be_as_it_left_it() {
        let (_gone, d, job) = ran("wrote");
        let held = written(&job, &d).unwrap();
        assert_eq!(held.iter().map(|h| h.path.as_str()).collect::<Vec<_>>(), ["out.csv"]);
        std::fs::write(d.join("out.csv"), "abd").unwrap();
        assert!(written(&job, &d).is_err_and(|e| e.contains("out.csv")), "the same size, other content");
        std::fs::remove_file(d.join("out.csv")).unwrap();
        assert!(written(&job, &d).is_err_and(|e| e.contains("out.csv")));
    }

    /// One the log has no SHA-256 of (too large) goes by its size, and by not having changed
    /// since the run ended.
    #[test]
    fn a_file_without_its_hash_goes_by_size_and_time() {
        let (_gone, d, mut job) = ran("unhashed");
        let file = |size: f64| Value::Arr(vec![obj(vec![("path", "out.csv".into()), ("change", "new".into()), ("size", size.into())])]);
        job.set("files", file(3.0));
        assert!(written(&job, &d).is_err(), "written after the run ended");
        job.set("ended", "2999-01-01 00:00:00".into());
        assert!(written(&job, &d).is_ok());
        job.set("files", file(4.0));
        assert!(written(&job, &d).is_err());
    }

    /// All the code a script loads, however much and through other files; what can't be held is
    /// named: gone, or with credentials.
    #[test]
    fn code_it_loads_is_all_held_or_named() {
        let (_gone, d, _) = ran("loads");
        std::fs::create_dir_all(d.join("lib")).unwrap();
        let mut script = String::from("library(stats)\nsource('lib/gone.R')\nsource('credentials.R')\n");
        for i in 0..40 {
            std::fs::write(d.join(format!("lib/f{i}.R")), "x <- 1\n").unwrap();
            script += &format!("source('lib/f{i}.R')\n");
        }
        std::fs::write(d.join("lib/f0.R"), "source('lib/deep.R')\n").unwrap();
        std::fs::write(d.join("lib/deep.R"), "source('lib/f0.R')\n").unwrap();
        std::fs::write(d.join("credentials.R"), "p <- 'x'\n").unwrap();
        std::fs::write(d.join("a.R"), script).unwrap();
        let (found, left) = code_loaded(&d.join("a.R"), "r", &d);
        assert_eq!(found.len(), 41, "{found:?}");
        assert!(found.contains(&d.join("lib/deep.R")));
        assert!(left.len() == 2 && left.iter().any(|l| l.contains("lib/gone.R")) && left.iter().any(|l| l.contains("credentials.R")), "{left:?}");
        std::fs::write(d.join("helper.py"), "y = 1\n").unwrap();
        std::fs::write(d.join("b.py"), "import json, helper\nimport pandas as pd\n").unwrap();
        assert_eq!(code_loaded(&d.join("b.py"), "python", &d), (vec![d.join("helper.py")], vec![]));
        // One whose name doesn't say its language, run with --lang.
        std::fs::copy(d.join("b.py"), d.join("fit")).unwrap();
        assert_eq!(code_loaded(&d.join("fit"), "python", &d), (vec![d.join("helper.py")], vec![]));
    }

    /// A report a script renders is held with what it loads and includes, by the report's own
    /// folder or the project's; the text of a command is searched for its name, and a pattern
    /// isn't one. On a real project the approval held the HTML and said nothing of its source.
    #[test]
    fn a_report_it_renders_is_held_or_named() {
        let (_gone, d, _) = ran("renders");
        std::fs::create_dir_all(d.join("reports")).unwrap();
        std::fs::write(d.join("a.R"), "quarto::quarto_render('reports/r.qmd')\nsystem('quarto render reports/two.Rmd')\nlist.files(pattern = '\\\\.qmd$')\nquarto::quarto_render('gone.qmd')\n").unwrap();
        std::fs::write(d.join("reports/r.qmd"), "---\ntitle: a.R\n---\n{{< include _part.qmd >}}\n\n```{r}\nsource(here::here('paths.R'))\nsource('beside.R')\n```\nIt says source('prose.R').\n").unwrap();
        for f in ["reports/_part.qmd", "reports/two.Rmd", "reports/nested.R", "nested.R", "paths.R"] {
            std::fs::write(d.join(f), "\n").unwrap();
        }
        // What a report loads runs in the report's folder too; a name in both is held in both.
        std::fs::write(d.join("reports/beside.R"), "source('nested.R')\n").unwrap();
        let (found, left) = code_loaded(&d.join("a.R"), "r", &d);
        let mut names: Vec<String> = found.iter().map(|p| crate::verify::shown_path(p, &d)).collect();
        names.sort();
        assert_eq!(names, ["nested.R", "paths.R", "reports/_part.qmd", "reports/beside.R", "reports/nested.R", "reports/r.qmd", "reports/two.Rmd"]);
        assert!(left.len() == 1 && left[0].contains("gone.qmd"), "{left:?}");
    }

    /// Two jobs can start in the same second: a review is of those it names.
    #[test]
    fn a_review_is_of_the_jobs_it_names() {
        let r = |t: &str| crate::json::parse(t).unwrap();
        let named = r(r#"{"blocks":["2026-12-27 00:30:26"],"jobs":["003026-aaaaaa"]}"#);
        assert!(saw(&named, "003026-aaaaaa", "2026-12-27 00:30:26") && !saw(&named, "003026-bbbbbb", "2026-12-27 00:30:26"));
        let older = r(r#"{"blocks":["2026-12-27 00:30:26"]}"#);
        assert!(saw(&older, "003026-aaaaaa", "2026-12-27 00:30:26") && !saw(&older, "003026-aaaaaa", ""));
    }

    /// A manifest travels with a report: its paths, and those of its command, name nobody.
    #[test]
    fn no_users_name_goes_with_it() {
        let u = |t: &str| unnamed(t, "/home/ana");
        assert_eq!(u("corral run a.R /home/ana/in.csv '/mnt/c/Users/Ana P/One Drive/x.csv' /mnt/d/Users/ana/y"),
                   "corral run a.R ~/in.csv '/mnt/c/Users/…/One Drive/x.csv' /mnt/d/Users/…/y");
        assert_eq!(u("/srv/Users/shared/t.csv"), "/srv/Users/shared/t.csv");
        assert_eq!(unnamed("/data/x", "/"), "/data/x");
    }

    #[test]
    fn the_same_check_is_said_once() {
        let (_gone, _, job) = ran("checks");
        let c: Vec<(String, bool, usize)> = checks(&job).into_iter().map(|c| (c.label, c.held, c.times)).collect();
        assert_eq!(c, [("one row each".to_string(), true, 2), ("no gaps".to_string(), false, 1)]);
    }

    /// An option's text is one line, and what isn't one of them is left for whoever reads next.
    #[test]
    fn what_is_declared_and_what_isnt() {
        let d = declared(&["--exclusion", "under 18:\nthe law", "--exclusion", "no date", "--limit", "one year"]);
        let v = d.json();
        assert_eq!(v.get("exclusions").arr().iter().filter_map(Value::str).collect::<Vec<_>>(), ["under 18: the law", "no date"]);
        let lacks = missing(&v, false);
        assert_eq!(lacks.len(), 5, "{lacks:?}");
        assert!(lacks.contains(&tr("Population", "Población")) && !lacks.contains(&tr("Limits, and what is pending", "Limitaciones y pendientes")));
        assert_eq!(missing(&v, true).len(), 4);
        let rest = ["x".to_string()];
        let mut rest = rest.iter();
        assert!(!Declared::default().said_by("--else", &mut rest).unwrap() && rest.next().is_some());
        assert!(Declared::default().said_by("--limit", &mut [].iter()).is_err());
        assert!(Declared::default().said_by("--limit", &mut ["  ".to_string()].iter()).is_err());
    }

    /// Each part says where it comes from: what an agent declares is never Corral's word, and
    /// what nobody declared shows as missing.
    #[test]
    fn a_manifest_says_where_each_part_comes_from() {
        let mut a = crate::json::parse(r#"{"time":"t","script":"a.R","root":"/p/study","script_sha256":"s","command":"corral run a.R","asked_by":"agent","ran":"r","seconds":2,
            "declared":{"population":["adults | <b>all</b>"]},"data":[],"loads":[],"wrote":[{"path":"/mnt/c/Users/ana/Shared/t.csv","sha256":"h","bytes":3}],
            "checks":[{"check":"one row each","ok":true}],"gaps":[],"loaded":["R 4.6.1"]}"#).unwrap();
        let m = manifest(&a);
        assert_eq!(m.get("population").get("from").str(), Some("declared by the agent, approved by the user"));
        assert_eq!(m.get("checks").get("from").str(), Some("recorded by Corral"));
        assert!(m.get("limits").is_null() && m.get("data").is_null() && m.get("review").is_null());
        assert_eq!(m.get("rerun_from_scratch"), &Value::Bool(false));
        assert!(!m.to_json().contains("ana"), "a user's name: {}", m.to_json());
        let t = text(&m);
        assert!(HEADING.iter().any(|h| t.starts_with(h)) && t.contains("adults \\| \\<b>all") && t.contains("/mnt/c/Users/…/Shared/t.csv"), "{t}");
        assert!(t.contains(tr("**Not declared.**", "**Sin declarar.**")) && t.contains(tr("Corral can't check it", "Corral no puede comprobarlo")), "{t}");
        assert!(t.contains(tr("None when it was approved", "Ninguna al momento de aprobarlo")), "{t}");
        a.set("review", crate::json::parse(r#"{"problems":0,"doubts":1,"after_approval":true}"#).unwrap());
        a.set("concerns", crate::json::parse(r#"[{"decision":"the filter","verdict":"doubtful","why":"no reason given"}]"#).unwrap());
        let t = text(&manifest(&a));
        assert!(t.contains(tr("after the user approved it", "después de que el usuario lo aprobó")) && t.contains("- **the filter**: no reason given"), "{t}");
        assert!(manifest(&a).get("databases").is_null() && !t.contains(tr(DATABASES[0], DATABASES[1])), "{t}");
        a.set("databases", crate::json::parse(r#"[{"driver":"RPostgres","host":"db.example.org","port":"5432","database":"clinic","queries":[
            {"reads":["visits"],"times":2,"rows":2500,"first":"2026-12-26 10:00:01","last":"2026-12-26 10:00:02","sql":"SELECT * FROM visits WHERE id = ?"}]},
            {"driver":"duckdb","database":"/mnt/c/Users/ana/Shared/x.duckdb","queries":[{"reads":["/mnt/c/Users/ana/in.csv"],"times":1,"rows":3,"first":"2026-12-26 10:00:03","sql":"FROM \"/mnt/c/Users/ana/in.csv\""}]}]"#).unwrap());
        let m = manifest(&a);
        assert_eq!(m.get("databases").get("from").str(), Some("recorded by Corral"));
        assert!(!m.to_json().contains("ana"), "a user's name: {}", m.to_json());
        let t = text(&m);
        assert!(t.contains(&format!("| {} | visits | {} | 2026-12-26 10:00:01 – 2026-12-26 10:00:02 |", tr("clinic on db.example.org:5432", "clinic en db.example.org:5432"),
            tr("2,500 rows, 2 queries", "2.500 filas, 2 consultas"))), "{t}");
        assert!(t.contains(tr("not whether the data is the same today", "no si los datos siguen iguales hoy")) && t.contains(tr("No file was named as its data", "No se nombró ningún archivo como sus datos")), "{t}");
        a.set("asked_by", "you".into());
        assert_eq!(manifest(&a).get("population").get("from").str(), Some("declared by the user"));
    }

    /// An agent names where the manifest goes: never over a file that isn't one.
    #[test]
    fn a_manifest_never_goes_over_another_file() {
        let d = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-manifest-{}", std::process::id())));
        let at = |n: &str| d.join(n);
        assert!(may_write(&at("new.md")).is_ok() && may_write(&at("new.json")).is_ok());
        assert!(may_write(&at("new.csv")).is_err() && may_write(&at("no/new.md")).is_err());
        std::fs::write(at("notes.md"), "# Notes\n").unwrap();
        std::fs::write(at("package.json"), "{}").unwrap();
        assert!(may_write(&at("notes.md")).is_err() && may_write(&at("package.json")).is_err());
        std::fs::write(at("m.md"), format!("{}a.R\n", HEADING[1])).unwrap();
        std::fs::write(at("m.json"), r#"{"corral_manifest":1}"#).unwrap();
        assert!(may_write(&at("m.md")).is_ok() && may_write(&at("m.json")).is_ok());
        std::os::unix::fs::symlink(at("m.md"), at("link.md")).unwrap();
        // What came to be there after that look isn't written over either.
        assert!(put(&at("notes.md"), b"x").is_err() && put(&at("link.md"), b"x").is_err());
        assert_eq!(std::fs::read_to_string(at("notes.md")).unwrap(), "# Notes\n");
        assert!(put(&at("m.md"), b"x").is_ok() && put(&at("fresh.md"), b"y").is_ok());
        assert_eq!((std::fs::read(at("m.md")).unwrap(), std::fs::read(at("fresh.md")).unwrap()), (b"x".to_vec(), b"y".to_vec()));
        std::fs::write(at("m.md"), format!("{}a.R\n", HEADING[1])).unwrap();
        assert!(may_write(&at("link.md")).is_err());
        std::os::unix::fs::symlink(at("gone"), at("dangling.md")).unwrap();
        assert!(may_write(&at("dangling.md")).is_err());
    }
}
