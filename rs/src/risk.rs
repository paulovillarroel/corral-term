//! What in an agent's request the balanced profile asks about (`agents balanced`): only
//! what is high risk, so the person directs the work without becoming its bottleneck.
//! It asks for code that deletes files, changes or moves a file that was there before
//! the session, runs system commands, reaches the network, installs or removes packages,
//! reads credentials, sends data out by the clipboard or email, runs code it builds from
//! text or a script Corral can't read, ends the session or clears all its objects, and
//! SQL that changes or deletes existing data, writes a file, attaches a database or
//! installs or loads an extension. Everyday steps it only notes, for the audit log:
//! writing new files, do.call and get, removing an object, dropping, imputing or
//! sampling data, fitting a model or running a statistical test, changing the working
//! folder, creating tables. A script run with
//! source() (or %run in Python) is read and judged by what it does, and so is a function
//! of the console's that the request uses (one you or an agent defined there, or loaded
//! from a file), by its code as the console has it, not by its name: of what is inside,
//! only what asks counts. Choices that only
//! context can judge (a filter that changes the population, recoding, a threshold
//! picked after seeing results) are the agent's to propose, by the skill's rules.
//!
//! It reads the code: comments and the contents of strings are set aside first, so a
//! word in a title or a comment doesn't count, and then the calls are matched by name.
//! That makes it a convenience, not a barrier, with a set scope: it covers what an agent
//! does in ordinary analysis work, its honest mistakes included (overwriting raw data,
//! deleting a folder, installing a package, running a script or a report that does one
//! of those), within its limits: a file or script named after setwd()/os.chdir() in the
//! same request isn't told apart (Place loses its folder). It doesn't try to catch code
//! written to get past it, such as a command
//! hidden in a string or a function name built as the code runs: for that, `standard`
//! asks for every request and `sensitive` also keeps values from the agent. A missed
//! case is worth fixing when an agent could plausibly write it in an ordinary analysis,
//! and new cases come from what real use shows (`corral audit --noted`), not from every
//! form code could take.

use crate::i18n::tr;
use std::path::{Path, PathBuf};

/// What the balanced profile found in a request: its kind (`files`, `network`…, what the
/// audit log and the session's allowances keep), the line the popup shows, naming what
/// was found ("deletes files: unlink"), and whether it asks for your approval (high risk)
/// or is only noted in the audit log (an everyday step: "writes files: ggsave").
#[derive(Clone, Debug, PartialEq)]
pub struct Reason {
    pub kind: &'static str,
    /// What the kind does, in words: the start of `text` ("deletes files").
    pub words: &'static str,
    pub text: String,
    pub asks: bool,
    /// What was found, each named as in `text` ("lm", "lm (analysis.R)").
    pub what: Vec<String>,
    /// For a script that deletes files: what tells this run from any other (crate::deletes),
    /// when that can be told. Without it its deletes can't be allowed.
    pub mark: Option<String>,
}

/// Where a request runs: the console's working folder (where a script run with source()
/// and a file named in the code are found), when its session started (a file older
/// than that was there before the session: changing it asks), and the console's own
/// functions, as (name, code) (session_functions). Without them, no script is read, no
/// file counts as there before, and a function the request calls is only a name.
#[derive(Clone, Copy, Debug, Default)]
pub struct Place<'a> {
    pub folder: Option<&'a Path>,
    pub since: Option<f64>,
    pub functions: Option<&'a [(String, String)]>,
}

/// What the balanced profile finds in a request, without knowing where it runs: the
/// tests' and the benchmark's way in. `lang` is the language of `code`: r, python or sql.
#[cfg(test)]
pub fn reasons(code: &str, lang: &str) -> Vec<Reason> {
    reasons_in(code, lang, Place::default())
}

/// What the balanced profile finds in a request run at `place`: one reason per kind of
/// risk and whether it asks, those that ask first. A request asks when one of them does.
pub fn reasons_in(code: &str, lang: &str, place: Place) -> Vec<Reason> {
    fresh();
    merged(judged(code, lang, place, 0))
}

/// What the balanced profile finds in a script file run as a whole (Rscript load.R,
/// python load.py), named `script`: judged as a script run with source() is, so a
/// function it only defines counts when something calls it (script_judged), and is named
/// with this script even when a script it loads is the one that calls it.
pub(crate) fn script_reasons(lang: &str, code: &str, place: Place, script: &str) -> Vec<Reason> {
    fresh();
    merged(script_judged(code, Some(script), lang, place, 0))
}

/// Each request, chunk or script judged starts with no function judged and none of a
/// script's defined.
fn fresh() {
    FUNCTIONS_SEEN.with(|s| s.borrow_mut().clear());
    SCRIPT_FUNCTIONS.with(|s| s.borrow_mut().clear());
}

/// What the balanced profile finds in one chunk of a document, as Quarto runs it when it
/// renders: R, Python and SQL judged like a request, a chunk that only draws (mermaid,
/// ojs…) left alone, and one of another engine (bash, Rcpp…) asking as a system
/// command. For the preview (crate::quarto), where the document runs outside the consoles.
pub(crate) fn chunk_reasons(engine: &str, code: &str, place: Place) -> Vec<Reason> {
    fresh();
    merged(chunk_found(engine, code, place, 0))
}

fn chunk_found(engine: &str, code: &str, place: Place, depth: usize) -> Vec<Found> {
    match engine {
        "r" | "python" | "sql" => judged(code, engine, place, depth),
        e if NOT_CODE.contains(&e) => Vec::new(),
        _ => vec![Found { kind: Kind::System, what: format!("{{{engine}}} chunk"), asks: true, from_script: false }],
    }
}

/// One reason per kind of risk and whether it asks, those that ask first.
fn merged(found: Vec<Found>) -> Vec<Reason> {
    let mut out: Vec<(Kind, bool, Vec<String>)> = Vec::new();
    for f in found {
        match out.iter_mut().find(|(k, a, _)| *k == f.kind && *a == f.asks) {
            Some((_, _, list)) if !list.contains(&f.what) => list.push(f.what),
            Some(_) => {}
            None => out.push((f.kind, f.asks, vec![f.what])),
        }
    }
    out.sort_by_key(|(k, a, _)| (!*a, *k as u8));
    out.into_iter().map(|(kind, asks, what)| Reason { kind: kind.id(), words: kind.words(), text: line(kind.words(), &what), asks, what, mark: None }).collect()
}

/// A reason's line: what its kind does, and each thing found as it shows (shown).
fn line(words: &str, what: &[String]) -> String {
    format!("{words}: {}", what.iter().map(|w| shown(w)).collect::<Vec<_>>().join(", "))
}

/// The longest a thing found shows in a reason's line and in what a session allows.
const SHOWN_MAX: usize = 80;

/// A thing found as it shows: whole up to SHOWN_MAX characters, then cut with "…". An
/// address or a command can be long; `what`, and a grant, keep it whole, so two that
/// start alike are told apart.
fn shown(what: &str) -> String {
    if what.chars().count() <= SHOWN_MAX {
        what.to_string()
    } else {
        format!("{}…", what.chars().take(SHOWN_MAX - 1).collect::<String>())
    }
}

/// The kinds you can allow as a whole for the rest of a session from the popup (its
/// `a`), and what the popup calls them: only changing files that were there before the
/// session, which an analysis that updates its own outputs repeats with files of every
/// name. Others are allowed thing by thing (allowable_by_item), and the rest ask every time.
pub fn allowable(kind: &str) -> Option<&'static str> {
    match kind {
        "files" => Some(tr("overwriting files", "sobrescribir archivos")),
        _ => None,
    }
}

/// Whether the popup's `a` can allow a thing found, one by one, as the popup names it:
/// the same call from the same script ("sys.source (functions/canal.R)"), the same
/// credentials file, command or address, stops asking for the rest of the session, and
/// anything new asks. An agent that runs the project's own helpers asks about them once,
/// not at every request. What can't be undone asks every time: installing or removing
/// packages (each one is code from someone else, so you see which before it comes in) and
/// ending the session, whose names don't say what they act on, so "the same" would be any
/// package; and, for the same reason, SQL that deletes or replaces data or installs or
/// loads an extension, which is named by its statement alone (DELETE, on any table), and
/// the R and Python calls that remove or replace a table. Deleting files does too, but for
/// a script's own (`corral run`) while the run is the same: its grant has a mark of its code
/// and all it is told (Reason::mark), which its name doesn't say.
fn allowable_by_item(kind: &str, what: &str) -> bool {
    match kind {
        // A chunk of another language (bash, Rcpp) is code Corral doesn't read: it could
        // delete files, so it asks each time.
        "system" => !what.starts_with('{'),
        "secrets" | "dynamic" | "network" | "exports" => true,
        "deletes" => what.strip_suffix(')').and_then(|w| w.rsplit_once(" (")).is_some_and(|(_, script)| !script.ends_with("()")),
        "database" => {
            // A statement found in a script is named with it: "DELETE (etl.R)".
            let statement = what.split(" (").next().unwrap_or(what);
            !SQL_ASKS_EVERY_TIME.contains(&statement)
        }
        _ => false,
    }
}

/// SQL statements the popup's `a` never allows (allowable_by_item).
const SQL_ASKS_EVERY_TIME: &[&str] = &["DELETE", "DROP", "TRUNCATE", "CREATE OR REPLACE TABLE", "INSERT OR REPLACE", "MERGE … DELETE", "INSTALL", "FORCE",
                                        "LOAD", "dbRemoveTable", "dbWriteTable(overwrite = TRUE)", ".to_sql(replace)",
                                        ".write_database(replace)"];

/// A reason with each thing found named with the script it was found in ("$DB_PASSWORD
/// (scripts/load.R)"), as those of a script run with source() are; one already named with
/// a script or a function keeps its name.
pub fn in_script(mut r: Reason, script: &str) -> Reason {
    for w in &mut r.what {
        if !(w.ends_with(')') && w.contains(" (")) {
            *w = format!("{w} ({script})");
        }
    }
    r.text = line(r.words, &r.what);
    r
}

/// A reason with only the things found that `keep` keeps, or None when none is left.
pub fn keeping(mut r: Reason, keep: impl Fn(&str) -> bool) -> Option<Reason> {
    r.what.retain(|w| keep(w));
    if r.what.is_empty() {
        return None;
    }
    r.text = line(r.words, &r.what);
    Some(r)
}

/// What the popup's `a` allows for a reason that asks, as the session keeps it: its kind,
/// when that is allowed as a whole ("files"), or each thing it found, with its kind
/// ("dynamic: sys.source (functions/canal.R)"). None when it can't be allowed.
pub fn grants(r: &Reason) -> Option<Vec<String>> {
    if allowable(r.kind).is_some() {
        Some(vec![r.kind.to_string()])
    } else if r.kind == "deletes" {
        let mark = r.mark.as_deref()?;
        r.what.iter().map(|w| allowable_by_item(r.kind, w).then(|| marked(&grant(r.kind, w), mark))).collect()
    } else if r.what.iter().all(|w| allowable_by_item(r.kind, w)) {
        Some(r.what.iter().map(|w| grant(r.kind, w)).collect())
    } else {
        None
    }
}

/// A grant to delete, with the mark of the run: "deletes: unlink (R/clean.R) #3f2a…".
/// Only the session's own list keeps it (allowed.json); the popup and the audit log show the
/// grant without it (unmarked).
fn marked(grant: &str, mark: &str) -> String {
    format!("{grant} #{mark}")
}

/// A grant without its mark, when it has one.
pub(crate) fn unmarked(grant: &str) -> &str {
    match grant.rsplit_once(" #") {
        Some((g, mark)) if g.starts_with("deletes: ") && mark.len() == 64 && mark.bytes().all(|b| b.is_ascii_hexdigit()) => g,
        _ => grant,
    }
}

/// A credential is allowed by what it is, not by the code that reads it: an environment
/// variable by its name, and a file, when a script or a function reads it, for any of them
/// (ANY_SCRIPT). On a real project, the same database password asked again for each
/// script that connected, 27 of 35 questions in two days. A request that names the file
/// itself (`readLines(".env")`) is another thing: it can print what the file holds.
fn grant(kind: &str, what: &str) -> String {
    match credential(what).filter(|_| kind == "secrets") {
        Some((variable, _)) if variable.starts_with('$') => format!("{kind}: {variable}"),
        Some((file, true)) => format!("{kind}: {file} ({ANY_SCRIPT})"),
        _ => format!("{kind}: {what}"),
    }
}

/// In a grant, where a script's name goes, for a credentials file that any may read.
const ANY_SCRIPT: &str = "any script";

/// The credential in a thing found of the kind `secrets`, an environment variable or a
/// file, and whether a script or a function reads it: "$DB_PASSWORD (functions/common.R)".
/// None for a call that doesn't say which one (Sys.getenv(), a keyring's).
fn credential(what: &str) -> Option<(&str, bool)> {
    let (name, named_in) = match what.strip_suffix(')').and_then(|w| w.rsplit_once(" (")) {
        Some((name, _)) => (name, true),
        None => (what, false),
    };
    (name.starts_with('$') || is_secret_path(name)).then_some((name, named_in))
}

/// The grants that let a thing found through: its own, and for a credentials file that a
/// script reads, also the one for the file wherever it is read.
fn let_through_by(kind: &str, what: &str) -> Vec<String> {
    let own = grant(kind, what);
    match credential(what).filter(|_| kind == "secrets") {
        Some((file, true)) if !file.starts_with('$') => vec![own, format!("{kind}: {file}")],
        _ => vec![own],
    }
}

/// Where a grant holds. Names are read from somewhere: a script's and a command's from the
/// folder the code runs in, and `.env` or `$DB_PASSWORD`, which a project loads from its `.env`, are each
/// project's own. In another folder the same name is another thing, and asks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Holds {
    Anywhere,
    InProject,
    InFolder,
}

pub(crate) fn holds(grant: &str) -> Holds {
    let absolute = |p: &str| p.starts_with(['/', '~']);
    let Some((kind, what)) = unmarked(grant).split_once(": ") else { return Holds::Anywhere };
    match what.strip_suffix(')').and_then(|w| w.rsplit_once(" (")) {
        Some((file, ANY_SCRIPT)) => if absolute(file) { Holds::Anywhere } else { Holds::InProject },
        // A function is the console's own, and an absolute path says which script it is.
        Some((_, code)) => if absolute(code) || code.ends_with("()") { Holds::Anywhere } else { Holds::InFolder },
        None if kind == "secrets" && !absolute(what) => Holds::InProject,
        // `make` or `git push` does another thing in another folder.
        None if kind == "system" => Holds::InFolder,
        None => Holds::Anywhere,
    }
}

/// Whether a plain yes on the popup also keeps these grants for the session: when each
/// names exactly what it allows: an environment variable or a credentials file, the call in
/// its script or function ("source (run.R)"), an address or a command given whole, or a
/// script's deletes while it doesn't change (they carry a mark). A name
/// that says only how ("Sys.getenv" of a name the code makes up, "source" typed in the
/// request, "UPDATE", overwriting files) would allow any variable, script, table or file,
/// more than a quick yes means: those take `a`.
pub fn yes_keeps(grants: &[String]) -> bool {
    !grants.is_empty() && grants.iter().all(|g| match g.split_once(": ") {
        Some(("deletes", _)) => unmarked(g) != g,
        Some(("secrets" | "dynamic" | "system" | "network" | "exports", what)) if what.ends_with(')') && what.contains(" (") => true,
        Some(("secrets", what)) => what.starts_with('$') || is_secret_path(what),
        Some(("network", what)) => is_url(what),
        // A command given whole: cat(x, file = "|gzip > a.gz").
        Some(("system", what)) => what.contains("(\"|"),
        _ => false,
    })
}

/// Whether what a grant allows can last past its session, for the project (crate::lasting).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Lasts<'a> {
    No,
    /// Its name says all of it: a variable, a credentials file scripts read, an address.
    ByName,
    /// A call in the script named, which says what it does only while the script is the same.
    WithScript(&'a str),
}

/// A yes for a project outlives what you saw on the popup, so it is only for what that said
/// exactly (yes_keeps), and of that, not a function of the console's, which another session
/// can define otherwise, nor a request that names a credentials file itself, which can
/// print all it holds. Nor a delete, which can't be undone: another day, you see it again.
pub(crate) fn lasts(grant: &str) -> Lasts<'_> {
    let Some((kind, what)) = grant.split_once(": ") else { return Lasts::No };
    if kind == "deletes" || !yes_keeps(&[grant.to_string()]) {
        return Lasts::No;
    }
    match what.strip_suffix(')').and_then(|w| w.rsplit_once(" (")) {
        _ if kind == "secrets" && what.starts_with('$') => Lasts::ByName,
        Some((_, ANY_SCRIPT)) => Lasts::ByName,
        Some((_, code)) if code.ends_with("()") => Lasts::No,
        Some((_, script)) => Lasts::WithScript(script),
        None if kind == "secrets" => Lasts::No,
        None => Lasts::ByName,
    }
}

/// What a grant allows, in words: "overwriting files", or the thing found ("sys.source
/// (functions/canal.R)"). None for one that can't be given (a file edited by hand, or
/// left by an older Corral), which then allows nothing.
pub fn grant_words(g: &str) -> Option<String> {
    if let Some(words) = allowable(g) {
        return Some(words.to_string());
    }
    let (kind, what) = unmarked(g).split_once(": ")?;
    if kind == "deletes" {
        // A copy of the project it holds in goes after: "… [~/other]" (crate::profile).
        let (name, place) = what.rfind(") [").map_or((what, ""), |i| what.split_at(i + 1));
        return allowable_by_item(kind, name).then(|| trf!("{}{place} while the script doesn't change", "{}{place} mientras el script no cambie", shown(name)));
    }
    (allowable_by_item(kind, what) && !what.trim().is_empty()).then(|| match what.split_once(&format!(" ({ANY_SCRIPT})")) {
        Some((file, place)) => trf!("{} from any script{place}", "{} desde cualquier script{place}", shown(file)),
        None => shown(what),
    })
}

/// What of a reason still asks, given what the session allows (`allows`, as grants):
/// None when all of it is allowed, or the reason with only what isn't, so the popup says
/// what is new. And the grants that applied, for the audit log.
/// `loaded`: those that also hold for a function the console loaded from the script they
/// name (grants_in_functions).
pub fn still_asks(r: &Reason, allows: &[String], loaded: &[(String, String)]) -> (Option<Reason>, Vec<String>) {
    let given = |g: &str| allows.iter().find(|a| *a == g).or_else(|| loaded.iter().find(|(f, _)| f == g).map(|(_, a)| a));
    if allowable(r.kind).is_some() && given(r.kind).is_some() {
        return (None, vec![r.kind.to_string()]);
    }
    let (mut applied, mut left): (Vec<String>, Vec<&String>) = (Vec::new(), Vec::new());
    for w in &r.what {
        let through = match (r.kind, &r.mark) {
            ("deletes", None) => Vec::new(),
            ("deletes", Some(m)) => vec![marked(&grant(r.kind, w), m)],
            _ => let_through_by(r.kind, w),
        };
        match through.iter().find_map(|g| given(g)).filter(|_| allowable_by_item(r.kind, w)).map(|g| unmarked(g).to_string()) {
            Some(g) if !applied.contains(&g) => applied.push(g),
            Some(_) => {}
            None => left.push(w),
        }
    }
    if left.is_empty() {
        return (None, applied);
    }
    let what: Vec<String> = left.into_iter().cloned().collect();
    (Some(Reason { text: line(r.words, &what), what, ..r.clone() }), applied)
}

/// What the session allows for a script (`a` on "sys.source (functions/common.R)"), for
/// the functions the console loaded from it too: each as a request that calls the function
/// names it ("dynamic: sys.source (load_rules())"), with the grant it comes from. The same
/// call from the same script stopped asking when the request loads the script, and asked
/// again when the next one called the function already there: on a real project, twice in
/// two minutes. Credentials don't need it: they are allowed by what they are (grant).
///
/// Only a function that is still what the script defines, compared as text with the script
/// as it is now: one you or the agent defined again in the console, or whose script changed
/// after it was loaded, asks. And only where the console can tell the text of a function
/// loaded from a file: R keeps it unless keep.source is off.
pub(crate) fn grants_in_functions(allows: &[String], session_dir: &Path, lang: &str, folder: Option<&Path>) -> Vec<(String, String)> {
    let python = lang == "python";
    let Some(folder) = folder.filter(|_| lang != "sql") else { return Vec::new() };
    // Each grant that names a script, as (what it allows, the script, the grant).
    let named: Vec<(&str, &str, &String)> = allows.iter().filter_map(|g| {
        let (what, script) = g.strip_suffix(')')?.rsplit_once(" (")?;
        (!script.ends_with("()") && script != ANY_SCRIPT).then_some((what, script, g))
    }).collect();
    if named.is_empty() {
        return Vec::new();
    }
    let console = crate::env::read_json(&session_dir.join("functions.json"));
    // R's console gives the code it judges as R prints it, and `source`, as the file has it.
    let field = if python { "code" } else { "source" };
    let loaded: std::collections::HashMap<&str, &str> = console.get("functions").arr().iter()
        .filter_map(|f| Some((f.get("name").str()?, f.get(field).str().filter(|s| !s.is_empty())?))).collect();
    if loaded.is_empty() {
        return Vec::new();
    }
    let mut scripts: Vec<&str> = Vec::new();
    for (_, script, _) in &named {
        if !scripts.contains(script) {
            scripts.push(script);
        }
    }
    let mut out = Vec::new();
    for script in scripts {
        let Some(text) = resolve_path(Some(folder), script).and_then(|p| script_text(folder, &p, python)) else { continue };
        let c: Vec<char> = text.chars().collect();
        for (name, _, body, end) in definition_spans(&text, python) {
            let here: String = c[body..end].iter().collect();
            if !loaded.get(name.as_str()).is_some_and(|there| same_function(there, &here, python)) {
                continue;
            }
            out.extend(named.iter().filter(|(_, s, _)| *s == script).map(|(what, _, g)| (format!("{what} ({name}())"), (*g).clone())));
        }
    }
    out
}

/// Whether the console's function (`there`) is the one its script defines (`here`): the
/// same text, but for comments in R, and for the imports and decorators Python's console
/// puts before it.
fn same_function(there: &str, here: &str, python: bool) -> bool {
    let (there, here) = (there.replace('\r', ""), here.replace('\r', ""));
    if python {
        let here = here.trim_end();
        return there.trim_end().strip_suffix(here).is_some_and(|before| before.is_empty() || before.ends_with('\n'));
    }
    let (a, b) = (read_code(&there, false), read_code(&here, false));
    a.text.trim_end() == b.text.trim_end() && a.strings == b.strings
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Files,
    Overwrites,
    Deletes,
    System,
    Network,
    Packages,
    Environment,
    Database,
    Secrets,
    Exports,
    Dynamic,
    Destroys,
    Bias,
    Model,
}

impl Kind {
    fn words(self) -> &'static str {
        match self {
            Kind::Files => tr("writes files", "escribe archivos"),
            Kind::Overwrites => tr("changes or moves files that were there before this session",
                                   "cambia o mueve archivos que ya estaban antes de esta sesión"),
            Kind::Deletes => tr("deletes files", "borra archivos"),
            Kind::System => tr("runs system commands", "ejecuta comandos del sistema"),
            Kind::Network => tr("reaches the network", "se conecta a la red"),
            Kind::Packages => tr("installs or removes packages", "instala o quita paquetes"),
            Kind::Environment => tr("changes the working folder or the environment", "cambia la carpeta de trabajo o el entorno"),
            Kind::Database => tr("changes data or files through SQL", "cambia datos o archivos con SQL"),
            Kind::Secrets => tr("reads credentials or secret files", "lee credenciales o archivos secretos"),
            Kind::Exports => tr("sends data out by the clipboard or email", "saca datos por el portapapeles o el correo"),
            Kind::Dynamic => tr("runs code it builds or hides", "ejecuta código que arma u oculta"),
            Kind::Destroys => tr("removes objects or ends the session", "borra objetos o termina la sesión"),
            Kind::Bias => tr("drops, invents or samples data, which can bias the analysis", "descarta, inventa o muestrea datos, lo que puede sesgar el análisis"),
            Kind::Model => tr("fits a model or runs a statistical test", "ajusta un modelo o hace una prueba estadística"),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Kind::Files | Kind::Overwrites => "files",
            Kind::Deletes => "deletes",
            Kind::System => "system",
            Kind::Network => "network",
            Kind::Packages => "packages",
            Kind::Environment => "environment",
            Kind::Database => "database",
            Kind::Secrets => "secrets",
            Kind::Exports => "exports",
            Kind::Dynamic => "dynamic",
            Kind::Destroys => "destroys",
            Kind::Bias => "bias",
            Kind::Model => "models",
        }
    }
}

type Findings = Vec<(Kind, String)>;

// ----------------------------------------------------------------------- what asks

/// One thing found, judged: whether it asks, and whether it came from a script the
/// request runs (its name is then already in `what`).
struct Found {
    kind: Kind,
    what: String,
    asks: bool,
    from_script: bool,
}

/// Calls that run a script from a file: the script is read and judged instead, when it
/// can be (scripts_run).
const RUNS_SCRIPT: &[&str] = &["source", "sys.source", "%run", "runpy.run_path"];
/// Calls that reach a function or object by name, everyday R and Python
/// (do.call(rbind, parts), get("sales")): noted, unless the name is one that asks.
const BY_NAME: &[&str] = &["do.call", "get", "get0", "mget", "match.fun", "dynGet", "getattr"];
/// SQL and database calls that are only noted: creating tables, inserting rows, loading
/// a file, settings, and the R and Python calls whose SQL is judged on its own. Any other
/// asks, an unknown statement included (FORCE INSTALL): those that change or delete
/// existing data, write a file, attach a database or install or load an extension.
const DATABASE_NOTED: &[&str] = &["CREATE", "INSERT", "COPY … FROM", "DETACH", "SET", "RESET", "PRAGMA", "USE", "CHECKPOINT", "BEGIN",
                                  "dbExecute", "dbSendStatement", "dbWriteTable", "dbAppendTable", "dbCreateTable", ".to_sql",
                                  ".write_database", "sqlite3.connect", "create_engine"];
/// Calls that write files but name no file of yours to check: an archive they unpack,
/// a document they knit, a permission or a link.
const NO_TARGET: &[&str] = &["zip", "unzip", "tar", "untar", "render", "knit", "Sys.chmod", "Sys.umask", "Sys.setFileTime", "file_chmod",
                             "file_touch", "link_create", "file.symlink", "file.link", "dir.create", "dir_create", "mkdir", "makedirs",
                             "touch", "symlink_to", "hardlink_to", "os.mkdir", "os.makedirs", "os.chmod", "os.chown", "os.symlink",
                             "os.link", "os.utime"];
/// Python's file-handle methods: they write to a file opened before (open() is checked).
const PY_HANDLE_WRITES: &[&str] = &["write", "writelines", "dump"];
/// How deep a script that runs another is followed, and the largest one read: past
/// either, the call asks as code Corral can't see.
const SCRIPT_DEPTH: usize = 3;
const SCRIPT_BYTES: u64 = 1 << 20;

/// Whether something found asks for approval, by its kind and what it is.
fn asks(kind: Kind, what: &str) -> bool {
    match kind {
        Kind::Files | Kind::Environment | Kind::Bias | Kind::Model => false,
        Kind::Database => !DATABASE_NOTED.contains(&what),
        Kind::Dynamic => !BY_NAME.contains(&what),
        // Removing an object is everyday (rm(tmp), del tmp); ending the session or
        // clearing all its objects asks: a checkpoint brings objects back after a crash,
        // not after this.
        Kind::Destroys => !(matches!(what, "rm" | "remove") || what.starts_with("del ")),
        _ => true,
    }
}

/// Everything found in `code`, judged, with the scripts it runs read in turn.
fn judged(code: &str, lang: &str, place: Place, depth: usize) -> Vec<Found> {
    let base = match lang {
        "sql" => sql_findings(code),
        "python" => python_findings(code),
        _ => r_findings(code),
    };
    if lang == "sql" {
        return base.into_iter().map(|(kind, what)| Found { asks: asks(kind, &what), kind, what, from_script: false }).collect();
    }
    let python = lang == "python";
    let read = read_code(code, python);
    let calls = Calls::new(&read, python);
    // After a change of working folder in the same request, a relative path no longer
    // means what it did where the console was: no script it names is read (it asks), and
    // no file it names is told from the session's (it is noted). Unless each change goes
    // to the folder it already is in (stays_in).
    let moves = base.iter().any(|(k, w)| *k == Kind::Environment && matches!(w.as_str(), "setwd" | "os.chdir" | "%cd"))
        && !stays_in(&calls, &read, python, place.folder);
    let place = if moves { Place { folder: None, ..place } } else { place };
    let scripts = scripts_judged(&calls, &read, lang, place, depth);
    let all_read = scripts.as_ref().is_some_and(|(_, all)| *all);
    let mut out: Vec<Found> = base.into_iter()
        .filter(|(kind, what)| !(all_read && *kind == Kind::Dynamic && RUNS_SCRIPT.contains(&what.as_str())))
        .map(|(kind, what)| Found { asks: asks(kind, &what), kind, what, from_script: false })
        .collect();
    out.extend(beyond_names(&calls, &read, python, place).into_iter().map(|(kind, what)| Found { kind, what, asks: true, from_script: false }));
    out.extend(models_and_tests(&calls, python).into_iter().map(|what| Found { kind: Kind::Model, what, asks: false, from_script: false }));
    out.extend(scripts.map(|(found, _)| found).unwrap_or_default());
    if !python {
        out.extend(documents_judged(&calls, &read, place, depth));
    }
    out.extend(functions_judged(&calls, &read, lang, place, depth));
    out
}

// ------------------------------------------------------------- the console's functions

/// How deep functions that call the console's other functions are followed.
const FUNCTION_DEPTH: usize = 6;

thread_local! {
    /// The functions judged for this request so far, each by its name and code (two
    /// scripts can each define their own `cleanup`), with how deep: each once, however
    /// often it is used, and not again inside itself; again only when reached less deep,
    /// with more of FUNCTION_DEPTH left to follow what it calls.
    static FUNCTIONS_SEEN: std::cell::RefCell<std::collections::HashMap<String, usize>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// What the console's functions a request uses do: each judged by its code as the console
/// has it (the session's functions.json, which the R and Python consoles write when one
/// changes), not by its name, so a project's helper that reads the .env and connects to a
/// database asks as the same code in the request would. Only what asks: the everyday
/// steps inside a function (writing a new file, fitting a model) aren't noted, for the
/// request didn't write them. A name the request defines as a function itself is judged
/// there from where it defines it on, not in the console; one it only mentions
/// (lapply(x, f)) or names in a string to a call that runs a function by its name
/// (do.call("f", args), match.fun("f")) counts as used.
///
/// A function a script the request runs defines (script_judged) is judged the same way when
/// it is used, over the console's of the same name, which the script defines again; and
/// all it does counts, noted or asking, named with the script, as its lines did when the
/// whole script counted.
fn functions_judged(calls: &Calls, read: &Read, lang: &str, place: Place, depth: usize) -> Vec<Found> {
    let fns = place.functions.unwrap_or(&[]);
    if fns.is_empty() && SCRIPT_FUNCTIONS.with(|s| s.borrow().is_empty()) {
        return Vec::new();
    }
    if lang == "sql" || depth >= FUNCTION_DEPTH {
        return Vec::new();
    }
    let python = lang == "python";
    // Each name once, by where the code defines it first: a script of thousands of
    // functions is read in one pass, not one per name.
    let defined: std::collections::HashMap<String, usize> = defined_here(&read.text, python).into_iter().collect();
    let mut seen = std::collections::HashSet::new();
    let mut used: Vec<String> = names_at(&read.text).into_iter()
        .filter(|(name, _, at)| !defined.get(name).is_some_and(|from| from <= at))
        .map(|(name, _, _)| name)
        .filter(|name| seen.insert(name.clone()))
        .collect();
    for call in &calls.list {
        let short = call.name.rsplit("::").next().unwrap_or(&call.name);
        if BY_NAME.contains(&short) {
            used.extend(call.args.iter().filter_map(|a| calls.literal(read, a)).map(String::from));
        }
    }
    let mut out = Vec::new();
    for name in used {
        let from_script = SCRIPT_FUNCTIONS.with(|s| s.borrow().get(&name).map(|f| (f.code.clone(), f.script.clone())));
        let (code, script) = match from_script {
            Some((code, script)) => (code, Some(script)),
            None => match fns.iter().find(|(n, _)| *n == name) {
                Some((_, code)) => (code.clone(), None),
                None => continue,
            },
        };
        let binding = format!("{name}\u{0}{code}");
        let first = FUNCTIONS_SEEN.with(|s| {
            let mut s = s.borrow_mut();
            match s.get_mut(&binding) {
                Some(at) if *at <= depth => false,
                Some(at) => {
                    *at = depth;
                    true
                }
                None => {
                    s.insert(binding.clone(), depth);
                    true
                }
            }
        });
        if !first {
            continue;
        }
        for mut f in judged(&code, lang, place, depth + 1) {
            match &script {
                // The script's name, or none for the script run as a whole, which its
                // caller names (gate).
                Some(script) => {
                    if let (false, Some(s)) = (f.from_script, script) {
                        f.what = format!("{} ({s})", f.what);
                        f.from_script = true;
                    }
                }
                None if !f.asks => continue,
                None => {
                    if !f.from_script {
                        f.what = format!("{} ({name}())", f.what);
                        f.from_script = true;
                    }
                }
            }
            out.push(f);
        }
    }
    out
}

// ------------------------------------------------------------ a script's own functions

/// A function a script the request runs defines at its top level: its name, its code
/// (from `function` to the end of its body; in Python the whole `def`) and the script, as
/// the request names it (None: the script run as a whole, as Rscript runs one).
#[derive(Clone)]
struct ScriptFunction {
    code: String,
    script: Option<String>,
}

thread_local! {
    /// The functions the scripts of this request defined so far, by name: one defined
    /// again replaces the one before, as when the script runs.
    static SCRIPT_FUNCTIONS: std::cell::RefCell<std::collections::HashMap<String, ScriptFunction>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// A script judged by what it runs: its top level, and each function it defines only
/// when something calls it, the script itself, the request that runs it or another
/// function that runs (functions_judged). A script of helpers loads them and runs none:
/// on a real project, reading a register asked five times as deleting files, for an
/// unlink() inside a backup function of a script it loaded and never called.
fn script_judged(text: &str, script: Option<&str>, lang: &str, place: Place, depth: usize) -> Vec<Found> {
    if lang == "sql" {
        return judged(text, lang, place, depth);
    }
    let (rest, defined) = definitions(text, lang == "python");
    SCRIPT_FUNCTIONS.with(|s| {
        let mut s = s.borrow_mut();
        for (name, code) in defined {
            s.insert(name, ScriptFunction { code, script: script.map(String::from) });
        }
    });
    judged(&rest, lang, place, depth)
}

/// The named functions a script defines at its top level, taken out of it: the script
/// without them, each replaced by spaces with its lines kept, and each as (name, code).
/// In R `name <- function(…) body` (or `=`, `<<-`, `\(…)`), its body a `{…}` block or one
/// expression; in Python `def name(…):` (or `async def`) and the lines indented under it.
/// A function defined inside a call, a block or a branch's braces, by assign() or in a
/// class stays in the script and counts as before.
///
/// A name the script defines more than once stays, every definition of it: which one a
/// call meets depends on where it is, so all of them count, as before. A Python def is
/// judged with the script's imports before it, which its names come from
/// (`from os import remove`).
fn definitions(code: &str, python: bool) -> (String, Vec<(String, String)>) {
    let spans = definition_spans(code, python);
    let c: Vec<char> = code.chars().collect();
    let imports: String = if python {
        code.lines().filter(|l| l.starts_with("import ") || l.starts_with("from ")).map(|l| format!("{l}\n")).collect()
    } else {
        String::new()
    };
    let mut rest = c.clone();
    let mut out = Vec::new();
    for (name, start, body, end) in spans {
        out.push((name, format!("{imports}{}", c[body..end].iter().collect::<String>())));
        for ch in &mut rest[start..end] {
            if *ch != '\n' {
                *ch = ' ';
            }
        }
    }
    (rest.into_iter().collect(), out)
}

/// The functions a script defines once at its top level, each as (name, where its
/// definition starts, where its code starts, where it ends), in chars.
fn definition_spans(code: &str, python: bool) -> Vec<(String, usize, usize, usize)> {
    let mut spans = if python { python_definitions(code) } else { r_definitions(code) };
    let mut times = std::collections::HashMap::<String, usize>::new();
    for s in &spans {
        *times.entry(s.0.clone()).or_default() += 1;
    }
    spans.retain(|s| times[&s.0] == 1);
    spans
}

/// Functions of a file that nothing a turn runs names: the lines they take, counted from
/// 1, and their names.
#[derive(Debug, PartialEq)]
pub(crate) struct Unused {
    pub first: usize,
    pub last: usize,
    pub names: Vec<String>,
}

/// R's generics called without being named: a method for one counts as used.
const CALLED_UNNAMED: &[&str] = &["print", "format", "toString", "Ops", "Math", "Summary"];
/// The fewest lines of unused functions worth leaving out.
const UNUSED_LINES: usize = 5;

/// In each of `files` (its text, and whether it is Python), the functions it defines that
/// `blocks` don't reach: not named in their code or strings, in what a file does outside
/// its functions, nor in a function reached that way. Read by name, so it errs on the side
/// of reached: a word in a string counts, and so does an S3 method of a generic that is
/// named; a name built as the code runs is the one it misses, and the caller names what it
/// leaves out. The comment right above a function goes with it. Not a function that shares
/// a line with other code, a decorated one, one whose signature calls something in Python
/// (`data=load()` runs as the file loads), or a few lines alone (UNUSED_LINES); what a
/// function that stays calls stays too.
pub(crate) fn unused_functions(blocks: &[(&str, bool)], files: &[(&str, bool)]) -> Vec<Vec<Unused>> {
    struct Function {
        file: usize,
        name: String,
        code: String,
        /// Its lines, from 0, when they are its own.
        lines: Option<(usize, usize)>,
        used: bool,
    }
    let mut functions: Vec<Function> = Vec::new();
    // Each name to reach a function by: its own, and for `summary.fit`, `summary`.
    let mut by_name: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
    let mut todo: Vec<String> = CALLED_UNNAMED.iter().map(|g| g.to_string()).collect();
    for (code, python) in blocks {
        todo.extend(words_of(code, *python));
    }
    for (file, (text, python)) in files.iter().enumerate() {
        let c: Vec<char> = text.chars().collect();
        let lines: Vec<&str> = text.split('\n').collect();
        let starts: Vec<usize> = lines.iter().scan(0, |at, l| {
            let s = *at;
            *at += l.chars().count() + 1;
            Some(s)
        }).collect();
        let line_of = |at: usize| starts.partition_point(|s| *s <= at) - 1;
        let comment = |n: usize| lines[n].trim_start().starts_with('#');
        let mut rest = c.clone();
        for (name, start, _, end) in definition_spans(text, *python) {
            for ch in &mut rest[start..end] {
                if *ch != '\n' {
                    *ch = ' ';
                }
            }
            let (mut from, last) = (line_of(start), line_of(end.saturating_sub(1).max(start)));
            let before: String = c[starts[from]..start].iter().collect();
            let after: String = c[end.min(c.len())..].iter().take_while(|ch| **ch != '\n').collect();
            // The line above that starts at the margin, past a decorator's own lines, blank
            // ones and comments.
            let decorated = *python && lines[..from].iter().rev()
                .find(|l| !l.trim().is_empty() && !l.starts_with([' ', '\t', '#', ')', ']', '}'])).is_some_and(|l| l.starts_with('@'));
            // The signature, to the line where its parentheses close.
            let mut open = PyState::default();
            let ends = (from..=last).find(|n| {
                open = python_line(lines[*n], open);
                open.brackets == 0
            }).unwrap_or(last);
            let calls = *python && lines[from..=ends].join("\n").matches('(').count() > 1;
            let own = before.trim().is_empty() && (end > 0 && c.get(end - 1) == Some(&'\n') || after.trim().is_empty() || after.trim_start().starts_with('#'));
            // The comment above, unless it opens the file: that one is about all of it.
            let above = (0..from).rev().take_while(|n| comment(*n)).last();
            if let Some(n) = above.filter(|n| *n > 0) {
                from = n;
            }
            let at = functions.len();
            by_name.entry(name.clone()).or_default().push(at);
            if !python {
                for (dot, _) in name.match_indices('.').filter(|(dot, _)| *dot > 0) {
                    by_name.entry(name[..dot].to_string()).or_default().push(at);
                }
            }
            let code: String = c[start..end].iter().collect();
            let stays = !own || decorated || calls;
            if stays {
                todo.extend(words_of(&code, *python));
            }
            functions.push(Function { file, name, code, lines: (!stays).then_some((from, last)), used: stays });
        }
        todo.extend(words_of(&rest.iter().collect::<String>(), *python));
    }
    while let Some(word) = todo.pop() {
        for at in by_name.remove(&word).unwrap_or_default() {
            if !functions[at].used {
                functions[at].used = true;
                todo.extend(words_of(&functions[at].code, files[functions[at].file].1));
            }
        }
    }
    files.iter().enumerate().map(|(file, (text, _))| {
        let lines: Vec<&str> = text.split('\n').collect();
        let mut out: Vec<Unused> = Vec::new();
        for f in functions.iter().filter(|f| f.file == file && !f.used) {
            let Some((from, last)) = f.lines else { continue };
            match out.last_mut() {
                // With only blank lines between them, two go as one.
                Some(u) if lines[u.last..from].iter().all(|l| l.trim().is_empty()) => {
                    u.last = last + 1;
                    u.names.push(f.name.clone());
                }
                _ => out.push(Unused { first: from + 1, last: last + 1, names: vec![f.name.clone()] }),
            }
        }
        out.retain(|u| u.last - u.first + 1 >= UNUSED_LINES);
        out
    }).collect()
}

/// The words of code that can name a function: those outside comments, strings included;
/// in Python, each part of a dotted name (`helpers.load`).
fn words_of(code: &str, python: bool) -> Vec<String> {
    let read = read_code(code, python);
    std::iter::once(&read.text).chain(&read.strings)
        .flat_map(|t| t.split(|ch: char| !(ch.is_alphanumeric() || ch == '_' || (ch == '.' && !python))))
        .filter(|w| !w.is_empty()).map(String::from).collect()
}

/// Where each char of R code is code (not a string, a comment or a `name` in backticks),
/// where it is a comment, and how deep in brackets it is.
fn r_layout(c: &[char]) -> (Vec<bool>, Vec<bool>, Vec<usize>) {
    let (mut code, mut comment, mut depth) = (vec![false; c.len()], vec![false; c.len()], vec![0usize; c.len()]);
    let (mut i, mut d) = (0, 0usize);
    while i < c.len() {
        depth[i] = d;
        let ident_before = i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '.' || c[i - 1] == '_');
        match c[i] {
            '#' => {
                while i < c.len() && c[i] != '\n' {
                    depth[i] = d;
                    comment[i] = true;
                    i += 1;
                }
                continue;
            }
            'r' | 'R' if !ident_before && matches!(c.get(i + 1), Some('"' | '\'')) => {
                // A raw string: r"(…)", r"[…]", r"{…}", with dashes or not.
                let quote = c[i + 1];
                let mut j = i + 2;
                let mut dashes = 0;
                while c.get(j) == Some(&'-') {
                    dashes += 1;
                    j += 1;
                }
                let close = match c.get(j) {
                    Some('(') => ')',
                    Some('[') => ']',
                    Some('{') => '}',
                    _ => {
                        code[i] = true;
                        i += 1;
                        continue;
                    }
                };
                j += 1;
                while j < c.len() && !(c[j] == close && (1..=dashes).all(|k| c.get(j + k) == Some(&'-')) && c.get(j + dashes + 1) == Some(&quote)) {
                    j += 1;
                }
                let end = (j + dashes + 2).min(c.len());
                depth[i..end].fill(d);
                i = end;
                continue;
            }
            q @ ('"' | '\'' | '`') => {
                depth[i] = d;
                i += 1;
                while i < c.len() && c[i] != q {
                    depth[i] = d;
                    i += if c[i] == '\\' { 2 } else { 1 };
                }
                if i < c.len() {
                    depth[i] = d;
                }
                i += 1;
                continue;
            }
            '(' | '[' | '{' => {
                code[i] = true;
                d += 1;
            }
            ')' | ']' | '}' => {
                code[i] = true;
                d = d.saturating_sub(1);
                depth[i] = d;
            }
            _ => code[i] = true,
        }
        i += 1;
    }
    (code, comment, depth)
}

/// R's top-level named functions, as (name, where its definition starts, where its code
/// starts, where it ends), in chars.
fn r_definitions(code: &str) -> Vec<(String, usize, usize, usize)> {
    let c: Vec<char> = code.chars().collect();
    let (is_code, comment, depth) = r_layout(&c);
    let ident = |ch: char| ch.is_alphanumeric() || ch == '.' || ch == '_';
    // Past spaces, new lines and comments, from i: where code (or a string) starts again.
    let skip = |mut i: usize| {
        while i < c.len() && (comment[i] || (is_code[i] && c[i].is_whitespace())) {
            i += 1;
        }
        i
    };
    // The bracket that closes the one at i.
    let closing = |i: usize| (i + 1..c.len()).find(|&j| is_code[j] && depth[j] == depth[i] && matches!(c[j], ')' | ']' | '}'));
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let starts = is_code[i] && depth[i] == 0 && (c[i].is_alphabetic() || c[i] == '.')
            && (i == 0 || !(ident(c[i - 1]) || matches!(c[i - 1], '$' | '@' | ':' | '`')));
        if !starts {
            i += 1;
            continue;
        }
        let start = i;
        let mut j = i;
        while j < c.len() && is_code[j] && ident(c[j]) {
            j += 1;
        }
        let name: String = c[start..j].iter().collect();
        i = j;
        while j < c.len() && matches!(c[j], ' ' | '\t') {
            j += 1;
        }
        let rest: String = c[j..c.len().min(j + 3)].iter().collect();
        let op = if rest.starts_with("<<-") { 3 } else if rest.starts_with("<-") { 2 } else if rest.starts_with('=') && !rest.starts_with("==") { 1 } else { 0 };
        if op == 0 || name.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let k = skip(j + op);
        let word: String = c[k..c.len().min(k + 8)].iter().collect();
        let args_from = if word == "function" && !c.get(k + 8).is_some_and(|&ch| ident(ch)) {
            skip(k + 8)
        } else if c.get(k) == Some(&'\\') {
            skip(k + 1)
        } else {
            continue;
        };
        if c.get(args_from) != Some(&'(') {
            continue;
        }
        let Some(args_end) = closing(args_from) else { break };
        let body = skip(args_end + 1);
        let end = if c.get(body) == Some(&'{') {
            match closing(body) {
                Some(e) => e + 1,
                None => break,
            }
        } else {
            // One expression: to the end of its line, or further while a line ends in an
            // operator or a bracket is open.
            let mut e = body;
            let mut last = ' ';
            while e < c.len() {
                if is_code[e] && depth[e] == 0 && (c[e] == ';' || (c[e] == '\n' && !"+-*/|&,=<>~%(".contains(last))) {
                    break;
                }
                // A string or a `name` is an operand, whatever it holds.
                if !comment[e] && !(is_code[e] && c[e].is_whitespace()) {
                    last = if is_code[e] { c[e] } else { 'x' };
                }
                e += 1;
            }
            e
        };
        out.push((name, start, k, end));
        i = end;
    }
    out
}

/// Where a line of Python leaves its reader: inside a triple-quoted string (which), and
/// how many brackets are open.
#[derive(Clone, Copy, Default)]
struct PyState {
    triple: Option<char>,
    brackets: usize,
}

/// A line of Python read from `state`: strings, triple-quoted or not, and comments, so a
/// `"""` in a comment or a one-line string opens nothing.
fn python_line(line: &str, mut state: PyState) -> PyState {
    let c: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < c.len() {
        if let Some(q) = state.triple {
            if c[i] == '\\' {
                i += 2;
                continue;
            }
            if c[i..].starts_with(&[q, q, q]) {
                state.triple = None;
                i += 3;
                continue;
            }
            i += 1;
            continue;
        }
        match c[i] {
            '#' => break,
            q @ ('"' | '\'') if c[i..].starts_with(&[q, q, q]) => {
                state.triple = Some(q);
                i += 3;
                continue;
            }
            q @ ('"' | '\'') => {
                i += 1;
                while i < c.len() && c[i] != q {
                    i += if c[i] == '\\' { 2 } else { 1 };
                }
            }
            '(' | '[' | '{' => state.brackets += 1,
            ')' | ']' | '}' => state.brackets = state.brackets.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    state
}

/// Python's top-level `def`s (and `async def`s), as r_definitions gives R's: the `def`
/// line and the lines under it that are indented, blank, comments or inside a
/// triple-quoted string.
fn python_definitions(code: &str) -> Vec<(String, usize, usize, usize)> {
    let lines: Vec<&str> = code.split_inclusive('\n').collect();
    let starts: Vec<usize> = lines.iter().scan(0, |at, l| {
        let s = *at;
        *at += l.chars().count();
        Some(s)
    }).collect();
    let total = code.chars().count();
    let mut out = Vec::new();
    let mut n = 0;
    while n < lines.len() {
        let line = lines[n];
        let head = line.strip_prefix("async ").map(str::trim_start).unwrap_or(line);
        let name: String = head.strip_prefix("def ").map(str::trim_start).unwrap_or("").chars().take_while(|ch| ch.is_alphanumeric() || *ch == '_').collect();
        if name.is_empty() || !head.starts_with("def ") {
            n += 1;
            continue;
        }
        // The header to the colon that ends it, through a signature over several lines.
        let mut state = python_line(line, PyState::default());
        let mut last = n;
        let mut m = n + 1;
        while state.brackets > 0 && m < lines.len() {
            state = python_line(lines[m], state);
            last = m;
            m += 1;
        }
        while m < lines.len() {
            let l = lines[m];
            let inside = state.triple.is_some();
            let blank = l.trim().is_empty() || l.trim_start().starts_with('#');
            if !inside && !blank && !l.starts_with([' ', '\t']) {
                break;
            }
            state = python_line(l, state);
            if !blank || inside {
                last = m;
            }
            m += 1;
        }
        let end = starts.get(last + 1).copied().unwrap_or(total);
        out.push((name, starts[n], starts[n], end));
        n = last + 1;
    }
    out
}

/// The names a request defines as functions itself, each with where it first does: in R
/// `name <- function(` (or `=`, `<<-`, `\(x)`), in Python `def name(` and `name = lambda`.
fn defined_here(text: &str, python: bool) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let c: Vec<char> = text.chars().collect();
    let found = names_at(text);
    for (i, (name, _, at)) in found.iter().enumerate() {
        let from = (at + name.chars().count()).min(c.len());
        let after: String = c[from..(from + 40).min(c.len())].iter().collect();
        let after = after.trim_start();
        let defines = if python {
            (i > 0 && found[i - 1].0 == "def" && after.starts_with('('))
                || after.strip_prefix('=').is_some_and(|r| !r.starts_with('=') && r.trim_start().starts_with("lambda"))
        } else {
            ["<<-", "<-", "="].iter().find_map(|op| after.strip_prefix(op)).is_some_and(|r| {
                let r = r.trim_start();
                !after.starts_with("==") && (r.starts_with("function") || r.starts_with("\\("))
            })
        };
        if defines && seen.insert(name.clone()) {
            out.push((name.clone(), *at));
        }
    }
    out
}

/// The console's functions, as (name, code), from its session folder's functions.json:
/// what Place.functions takes. Up to 4 MB of code in all, the rest left out.
pub(crate) fn session_functions(session_dir: &Path) -> Vec<(String, String)> {
    let all = crate::env::read_json(&session_dir.join("functions.json"));
    let mut total = 0;
    all.get("functions").arr().iter()
        .filter_map(|f| Some((f.get("name").str()?.to_string(), f.get("code").str()?.to_string())))
        .filter(|(n, c)| {
            total += c.len();
            !n.is_empty() && !c.is_empty() && total <= 4 << 20
        })
        .collect()
}

// ------------------------------------------------------------- models and tests

/// R calls that fit a model with no formula to tell them by: learners, clustering,
/// dimension reduction, time series, Bayesian samplers. And the usual regression fitters,
/// which take a formula, but not always one written in the call: lm(f, d) in a loop over
/// candidate formulas is how models get compared.
const R_MODELS: &[&str] = &["randomForest", "ranger", "xgboost", "xgb.train", "lgb.train", "lightgbm", "glmnet", "cv.glmnet", "svm",
                            "naiveBayes", "knn", "kmeans", "hclust", "pam", "clara", "dbscan", "hdbscan", "prcomp", "princomp",
                            "factanal", "umap", "Rtsne", "arima", "Arima", "auto.arima", "ets", "HoltWinters", "prophet", "fit",
                            "fit_resamples", "tune_grid", "last_fit", "stan", "ulam", "quap", "rdrobust", "rma",
                            "lm", "glm", "glm.nb", "lmer", "glmer", "glmmTMB", "lme", "gls", "coxph", "survreg", "gam", "bam",
                            "polr", "multinom", "clm", "betareg", "zeroinfl", "hurdle", "rlm", "rq", "nls", "brm", "stan_glm",
                            "lm_robust", "feols", "ivreg", "plm", "geeglm", "rpart"];
/// R calls that test a hypothesis or compare models, besides those named *.test,
/// *_test or *Test.
const R_TESTS: &[&str] = &["anova", "Anova", "aov", "TukeyHSD", "coeftest", "lrtest", "waldtest", "glht"];
/// R calls that take a two-sided formula without fitting a model: they draw, tabulate,
/// reshape, recode (case_when(x > 0 ~ "pos")), describe a model's terms, label a table's
/// columns (gtsummary's and gt's `age ~ "Age"`), or hold formulas for later.
const R_FORMULA_NOT_MODELS: &[&str] = &["aggregate", "boxplot", "plot", "stripchart", "dotchart", "xtabs", "ftable", "split", "unsplit",
                                        "model.frame", "model.matrix", "terms", "formula", "as.formula", "all.vars", "reformulate",
                                        "dcast", "acast", "recast", "summaryBy", "xyplot", "bwplot", "dotplot", "barchart",
                                        "stripplot", "densityplot", "histogram", "levelplot", "coplot", "interaction.plot",
                                        "spineplot", "cdplot", "mosaicplot", "assocplot", "sunflowerplot", "pairs", "lines",
                                        "points", "text", "geom_smooth", "stat_smooth", "facet_grid", "facet_wrap", "recipe",
                                        "list", "alist", "c", "case_when", "case_match", "summary", "tbl_summary", "tbl_svysummary",
                                        "tbl_cross", "tbl_continuous", "tbl_regression", "modify_header", "modify_footnote",
                                        "modify_spanning_header", "cols_label", "cols_width"];
/// Tests of a model's or a sample's assumptions: evidence for one, not one more test of
/// the question (R and Python).
const DIAGNOSTIC_TESTS: &[&str] = &["shapiro.test", "shapiro_test", "bartlett.test", "fligner.test", "var.test", "leveneTest",
                                    "levene_test", "ncvTest", "durbinWatsonTest", "outlierTest", "bptest", "dwtest", "bgtest",
                                    "gqtest", "resettest", "Box.test", "adf.test", "kpss.test", "pp.test", "jarque.bera.test",
                                    "ad.test", "lillie.test", "cvm.test", "sf.test", "shapiro", "levene", "bartlett", "fligner",
                                    "normaltest", "anderson", "jarque_bera", "het_breuschpagan", "het_white", "het_goldfeldquandt",
                                    "acorr_ljungbox", "acorr_breusch_godfrey", "adfuller", "kpss", "durbin_watson", "linear_rainbow",
                                    "linear_reset", "omni_normtest"];
/// Python functions that run a test or fit a model, by their last name.
const PY_TESTS: &[&str] = &["mannwhitneyu", "wilcoxon", "kruskal", "friedmanchisquare", "f_oneway", "alexandergovern",
                            "brunnermunzel", "chi2_contingency", "chisquare", "fisher_exact", "barnard_exact", "boschloo_exact",
                            "pearsonr", "spearmanr", "kendalltau", "pointbiserialr", "linregress", "mcnemar", "cochrans_q",
                            "anova_lm", "pairwise_tukeyhsd", "curve_fit", "welch_anova", "rm_anova", "mixed_anova", "ancova",
                            "pairwise_tests", "pairwise_ttests", "chi2_independence", "mwu", "kstest", "ks_2samp", "binomtest",
                            "ztest", "proportions_ztest", "proportions_chisquare", "cramervonmises_2samp", "cross_val_score",
                            "cross_validate", "cross_val_predict"];
/// Python functions whose last name is too common to count alone, by their full name.
const PY_TESTS_FULL: &[&str] = &["pingouin.anova", "pingouin.corr", "pingouin.friedman", "pymc.sample", "pymc3.sample", "xgboost.train",
                                 "lightgbm.train"];

/// The models a request fits and the statistical tests it runs, each named by its call
/// (lm, t.test, .fit), so the audit log can list them and count them: how many were run
/// for one question is part of judging the result. Only noted, never asked about: only
/// the person can judge whether a model suits the data. In R, a call counts when its name
/// is a known model or test (or ends in .test, _test or Test) or when one of its arguments
/// is a two-sided formula (y ~ x), which most model functions take; in Python, a .fit or
/// .fit_predict method, or a known test. Tests of assumptions (shapiro.test, levene) are
/// evidence for a model and don't count.
fn models_and_tests(calls: &Calls, python: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for call in &calls.list {
        let found = if python {
            let last = call.name.rsplit('.').next().unwrap_or(&call.name);
            if DIAGNOSTIC_TESTS.contains(&last) {
                None
            } else if call.name.contains('.') && matches!(last, "fit" | "fit_predict") {
                Some(format!(".{last}"))
            } else if PY_TESTS.contains(&last) || last.starts_with("ttest") || last.ends_with("_test") || PY_TESTS_FULL.contains(&call.name.as_str()) {
                Some(last.to_string())
            } else {
                None
            }
        } else {
            let short = call.name.rsplit(':').next().unwrap_or(&call.name);
            let test = short.ends_with(".test") || short.ends_with("_test") || short.ends_with("Test") || R_TESTS.contains(&short);
            let skip = DIAGNOSTIC_TESTS.contains(&short) || R_FORMULA_NOT_MODELS.contains(&short) || short.starts_with("power.");
            let formula = || call.args.iter().any(|a| two_sided(&calls.c, a));
            (!skip && (test || R_MODELS.contains(&short) || formula())).then(|| short.to_string())
        };
        if let Some(name) = found.filter(|n| !out.contains(n)) {
            out.push(name);
        }
    }
    out
}

/// Whether an argument is a two-sided formula (y ~ x, log(y) ~ ., Surv(t, d) ~ g): a ~ at
/// its own level with something before it. One-sided ones (~ x, facet_wrap(~ g)) aren't.
fn two_sided(c: &[char], a: &Arg) -> bool {
    let (mut depth, mut before) = (0i32, false);
    for &ch in &c[a.start..a.end] {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '~' if depth == 0 => return before,
            _ => {}
        }
        if !ch.is_whitespace() {
            before = true;
        }
    }
    false
}

/// R calls that run a document's code as they render it.
const RENDERS: &[&str] = &["render", "knit", "quarto_render"];
/// Chunk engines that draw instead of running code in a session.
const NOT_CODE: &[&str] = &["mermaid", "dot", "ojs", "md", "markdown", "css", "html", "verbatim", "embed"];

/// What a document rendered with rmarkdown::render(), knitr::knit() or
/// quarto::quarto_render() runs: its R, Python and SQL chunks (and R's inline code),
/// read and judged as a script's code, each thing found named with the document. A
/// chunk of another engine (bash, Rcpp…) asks as a system command; a document Corral
/// can't read asks as code it can't see.
fn documents_judged(calls: &Calls, read: &Read, place: Place, depth: usize) -> Vec<Found> {
    let mut out = Vec::new();
    for call in &calls.list {
        let short = call.name.rsplit("::").next().unwrap_or(&call.name);
        if !RENDERS.contains(&short) {
            continue;
        }
        let unseen = Found { kind: Kind::Dynamic, what: short.to_string(), asks: true, from_script: false };
        let input = call.args.iter().find(|a| a.name.as_deref() == Some("input")).or_else(|| call.args.iter().find(|a| a.name.is_none()));
        let paths = input.and_then(|a| paths_of(calls, read, a, false)).filter(|p| p.len() == 1 && depth < SCRIPT_DEPTH);
        let text = paths.as_ref().zip(place.folder).and_then(|(p, folder)| read_script(folder, &p[0], false));
        let (Some(paths), Some(text)) = (paths, text) else {
            out.push(unseen);
            continue;
        };
        let p = &paths[0];
        let chunks = document_code(&text);
        for ((engine, code), before) in chunks.iter().zip(imports_before(&chunks)) {
            for mut f in chunk_found(engine, &format!("{before}{code}"), place, depth + 1) {
                if !f.from_script {
                    f.what = format!("{} ({p})", f.what);
                    f.from_script = true;
                }
                out.push(f);
            }
        }
    }
    out
}

/// The code in an R Markdown or Quarto document: each chunk with its engine (```{r},
/// ```{python}, ```{bash}…), and the inline code of each language (`r x`, `{r} x`,
/// `{python} x`) as one more chunk of it.
pub(crate) fn document_code(text: &str) -> Vec<(String, String)> {
    let (mut out, mut inline) = (Vec::new(), Vec::new());
    let mut current: Option<(String, String)> = None;
    for line in text.lines() {
        let t = line.trim_start();
        if let Some((_, code)) = current.as_mut() {
            if t.starts_with("```") {
                out.extend(current.take());
            } else {
                code.push_str(line);
                code.push('\n');
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("```{") {
            let engine: String = rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            current = Some((engine.to_ascii_lowercase(), String::new()));
            continue;
        }
        inline_code(line, &mut inline);
    }
    out.extend(current);
    out.extend(inline);
    out
}

/// The inline code in a line of text, added to `found` by engine: knitr's `r x`, and
/// Quarto's `{r} x` and `{python} x` (any engine's name in braces, then a space or a tab),
/// which Jupyter also runs in a notebook's text cells.
pub(crate) fn inline_code(line: &str, found: &mut Vec<(String, String)>) {
    let mut rest = line;
    while let Some(at) = rest.find('`') {
        let after = &rest[at + 1..];
        let opened = after.strip_prefix("r ").map(|code| ("r".to_string(), code)).or_else(|| {
            let inner = after.strip_prefix('{')?;
            let engine: String = inner.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let code = inner[engine.len()..].strip_prefix('}')?.strip_prefix([' ', '\t'])?;
            (!engine.is_empty()).then(|| (engine.to_ascii_lowercase(), code))
        });
        let Some((engine, code)) = opened else {
            rest = after;
            continue;
        };
        let end = code.find('`').unwrap_or(code.len());
        let expression = format!("{}\n", &code[..end]);
        match found.iter_mut().find(|(e, _)| *e == engine) {
            Some((_, all)) => all.push_str(&expression),
            None => found.push((engine, expression)),
        }
        rest = &code[(end + 1).min(code.len())..];
    }
}

/// What each Python chunk of a document runs after: the imports of the Python chunks
/// before it, one to a line, since a document's Python chunks share one session
/// (`from os import remove` in one, `remove(path)` in a later one). Empty for the others.
/// Imports alone find nothing: python_imports blanks them.
pub(crate) fn imports_before(chunks: &[(String, String)]) -> Vec<String> {
    let mut so_far = String::new();
    chunks.iter().map(|(engine, code)| {
        if engine != "python" {
            return String::new();
        }
        let before = so_far.clone();
        for statement in statements(&read_code(code, true).text, true) {
            if is_import(&statement) {
                so_far.push_str(statement.trim());
                so_far.push('\n');
            }
        }
        before
    }).collect()
}

/// The calls in R or Python code, read once: each with its name as written and resolved
/// (Python's imports), where it starts, and its arguments.
struct Calls {
    c: Vec<char>,
    /// Where each string's "" starts: the n-th is Read.strings[n].
    holes: Vec<usize>,
    list: Vec<Call>,
}

struct Call {
    name: String,
    args: Vec<Arg>,
}

/// One argument: its name when given as name = value, and where its value is.
struct Arg {
    name: Option<String>,
    start: usize,
    end: usize,
}

impl Calls {
    fn new(read: &Read, python: bool) -> Calls {
        let c: Vec<char> = read.text.chars().collect();
        let mut holes = Vec::new();
        let mut i = 0;
        while i + 1 < c.len() {
            if c[i] == '"' && c[i + 1] == '"' {
                holes.push(i);
                i += 2;
            } else {
                i += 1;
            }
        }
        let (aliases, body) = if python { python_imports(&read.text) } else { (Imports(Default::default()), read.text.clone()) };
        let mut list = Vec::new();
        for (written, call, at) in names_at(&body) {
            if !call {
                continue;
            }
            let name = if python { resolve(&aliases, &written, at) } else { written.clone() };
            if let Some(args) = arguments(&c, at + written.chars().count()) {
                list.push(Call { name, args });
            }
        }
        Calls { c, holes, list }
    }

    /// The string an argument is, when it is one string literal.
    fn literal<'r>(&self, read: &'r Read, arg: &Arg) -> Option<&'r str> {
        (arg.end == arg.start + 2 && self.c[arg.start] == '"' && self.c[arg.start + 1] == '"')
            .then(|| self.holes.binary_search(&arg.start).ok()).flatten()
            .and_then(|i| read.strings.get(i)).map(String::as_str)
    }

    fn text(&self, arg: &Arg) -> String {
        self.c[arg.start..arg.end].iter().collect()
    }
}

/// The arguments of the call whose name ends at `from` (before spaces and its "(").
fn arguments(c: &[char], from: usize) -> Option<Vec<Arg>> {
    let mut i = from;
    while i < c.len() && (c[i] == ' ' || c[i] == '\t') {
        i += 1;
    }
    if c.get(i) != Some(&'(') {
        return None;
    }
    let (mut depth, mut start, mut parts) = (0i32, i + 1, Vec::new());
    let mut j = i;
    loop {
        match c.get(j)? {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    parts.push((start, j));
                    break;
                }
            }
            ',' if depth == 1 => {
                parts.push((start, j));
                start = j + 1;
            }
            _ => {}
        }
        j += 1;
    }
    let trim = |mut s: usize, mut e: usize| {
        while s < e && c[s].is_whitespace() {
            s += 1;
        }
        while e > s && c[e - 1].is_whitespace() {
            e -= 1;
        }
        (s, e)
    };
    let mut out = Vec::new();
    for (s, e) in parts {
        let (s, e) = trim(s, e);
        if s >= e {
            continue;
        }
        let mut k = s;
        while k < e && (c[k].is_alphanumeric() || c[k] == '_' || c[k] == '.') {
            k += 1;
        }
        let mut m = k;
        while m < e && c[m].is_whitespace() {
            m += 1;
        }
        if k > s && m < e && c[m] == '=' && c.get(m + 1) != Some(&'=') {
            let (vs, ve) = trim(m + 1, e);
            out.push(Arg { name: Some(c[s..k].iter().collect()), start: vs, end: ve });
        } else {
            out.push(Arg { name: None, start: s, end: e });
        }
    }
    Some(out)
}

/// What asks beyond the names the classifier matched: a write that changes or moves a
/// file that was there before the session, a function that asks reached by name
/// (do.call("system", …), getattr(os, "remove")), clearing all objects, and replacing
/// a database table.
fn beyond_names(calls: &Calls, read: &Read, python: bool, place: Place) -> Findings {
    let mut out = Findings::new();
    for call in &calls.list {
        let short = call.name.rsplit("::").next().unwrap_or(&call.name).to_string();
        let last = short.rsplit('.').next().unwrap_or(&short).to_string();
        let writes = if python {
            let method = call.name.contains('.') && PY_METHODS.iter().any(|(k, l)| *k == Kind::Files && l.contains(&last.as_str()));
            let function = known_function(&call.name).is_some_and(|(k, _)| k == Kind::Files);
            let opens = call.name == "open" && call.args.iter().any(|a| {
                let lead_ok = a.name.as_deref().is_none_or(|n| n == "mode");
                lead_ok && calls.literal(read, a).is_some_and(|m| !m.is_empty() && m.len() <= 3
                    && m.chars().all(|x| "rwabxt+".contains(x)) && m.chars().any(|x| "wax+".contains(x)))
            });
            method || function || call.name.starts_with("shutil.") || opens
        } else {
            R_CALLS.iter().any(|(k, l)| *k == Kind::Files && l.contains(&short.as_str()))
                || (short == "cat" && call.args.iter().any(|a| a.name.as_deref() == Some("file")))
        };
        let handle = python && PY_HANDLE_WRITES.contains(&last.as_str());
        if writes && !handle && !NO_TARGET.contains(&short.as_str()) && !NO_TARGET.contains(&last.as_str()) {
            // A copy reads its source and only writes the other: a backup of your data doesn't ask.
            let copies = matches!(short.as_str(), "file.copy" | "file_copy") || (python && last.starts_with("copy"));
            let source = call.args.iter().position(|a| matches!(a.name.as_deref(), Some("from" | "src")) || (short == "file_copy" && a.name.as_deref() == Some("path")))
                .or_else(|| call.args.iter().position(|a| a.name.is_none()));
            for (i, arg) in call.args.iter().enumerate() {
                if copies && Some(i) == source {
                    continue;
                }
                // The path as written, or (R) built with file.path() or here(), or taken by a
                // for loop from strings, as for the scripts source() runs.
                for p in paths_of(calls, read, arg, python).unwrap_or_default() {
                    if was_there_before(place, &p) {
                        out.push((Kind::Overwrites, format!("{short} → {p}")));
                    }
                }
            }
        }
        // R opens a file named "|cmd" as a pipe to a command: cat(x, file = "|sh").
        let opens = writes || matches!(short.as_str(), "file" | "gzfile" | "bzfile" | "xzfile");
        if !python && opens {
            for arg in &call.args {
                if let Some(p) = calls.literal(read, arg).filter(|p| p.trim_start().starts_with('|')) {
                    out.push((Kind::System, format!("{short}(\"{}\")", p.trim())));
                }
            }
        }
        // A function that asks, reached by its name.
        if BY_NAME.contains(&short.as_str()) {
            for arg in &call.args {
                let Some(name) = calls.literal(read, arg) else { continue };
                let kind = if python { python_attribute_kind(name) } else { R_CALLS.iter().find(|(_, l)| l.contains(&name)).map(|(k, _)| *k) };
                if let Some(kind) = kind.filter(|k| asks(*k, name)) {
                    out.push((kind, format!("{short}(\"{name}\")")));
                }
            }
        }
        if !python && matches!(short.as_str(), "rm" | "remove") {
            let all = call.args.iter().any(|a| a.name.as_deref() == Some("list") && calls.text(a).replace(' ', "").contains("ls("));
            if all {
                out.push((Kind::Destroys, format!("{short}(list = ls())")));
            }
        }
        if !python && short == "dbWriteTable"
            && call.args.iter().any(|a| a.name.as_deref() == Some("overwrite") && matches!(calls.text(a).as_str(), "TRUE" | "T")) {
            out.push((Kind::Database, "dbWriteTable(overwrite = TRUE)".into()));
        }
        if python && matches!(last.as_str(), "to_sql" | "write_database") {
            let replaces = call.args.iter().any(|a| matches!(a.name.as_deref(), Some("if_exists" | "if_table_exists"))
                && calls.literal(read, a) == Some("replace"));
            if replaces {
                out.push((Kind::Database, format!(".{last}(replace)")));
            }
        }
    }
    out
}

/// What a Python attribute reached by name does, for those that ask: getattr(os, "remove").
fn python_attribute_kind(name: &str) -> Option<Kind> {
    match name {
        "remove" | "unlink" | "rmdir" | "removedirs" | "rmtree" => Some(Kind::Deletes),
        "system" | "popen" | "run" | "call" | "check_call" | "check_output" | "Popen" | "getoutput" | "getstatusoutput"
        | "startfile" | "fork" => Some(Kind::System),
        "exec" | "eval" | "compile" | "__import__" => Some(Kind::Dynamic),
        _ if name.starts_with("exec") || name.starts_with("spawn") => Some(Kind::System),
        _ => None,
    }
}

/// A path written in the code, as the console reads it: from its working folder, or
/// your home folder for ~/. None for an address or without a folder to start from.
pub(crate) fn resolve_path(folder: Option<&Path>, p: &str) -> Option<PathBuf> {
    let p = p.trim();
    if p.is_empty() || is_url(p) {
        return None;
    }
    if let Some(rest) = p.strip_prefix("~/") {
        return Some(crate::env::home().join(rest));
    }
    let path = Path::new(p);
    if path.is_absolute() { Some(path.to_path_buf()) } else { folder.map(|f| f.join(path)) }
}

/// Whether every change of working folder in the code (R's setwd(), Python's os.chdir())
/// goes to `folder`, where the code already runs, so a relative path still means what it
/// did: a script that starts with `setwd("/home/ana/project")`, or with `PROJ <- "…"` and
/// `setwd(PROJ)`, run from that folder. On a real project, three scripts of its pipeline
/// started that way, and each asked as code Corral can't see for the scripts they load.
/// IPython's %cd, or a folder built as the code runs, counts as a move.
fn stays_in(calls: &Calls, read: &Read, python: bool, folder: Option<&Path>) -> bool {
    let Some(here) = folder.and_then(|f| std::fs::canonicalize(f).ok()) else { return false };
    if python && read.text.lines().any(|l| l.trim_start().starts_with("%cd")) {
        return false;
    }
    calls.list.iter()
        .filter(|c| if python { matches!(c.name.as_str(), "os.chdir" | "chdir") } else { c.name.rsplit("::").next() == Some("setwd") })
        .all(|c| {
            let Some(arg) = c.args.iter().find(|a| matches!(a.name.as_deref(), None | Some("dir" | "path"))) else { return false };
            let target = paths_of(calls, read, arg, python).filter(|p| p.len() == 1).map(|mut p| p.remove(0))
                .or_else(|| assigned_once(calls, read, &calls.text(arg), arg.start, python).map(String::from));
            target.and_then(|t| resolve_path(Some(&here), &t)).and_then(|t| std::fs::canonicalize(t).ok()).is_some_and(|t| t == here)
        })
}

/// The string a name is given, when the code gives it one string once, as a statement of
/// its own at the top (not under an if, a loop or a function), before `before`, and
/// writes it nowhere else: `PROJ <- "/home/ana/project"` (or `=`, in Python too). A
/// parameter of that name, a loop variable, `->`, `+=`, `PROJ[1] <-`, a second
/// assignment or `if (!exists("PROJ")) PROJ <- "."`: None, since the name may then hold
/// another folder when the code moves.
fn assigned_once<'r>(calls: &Calls, read: &'r Read, name: &str, before: usize, python: bool) -> Option<&'r str> {
    let name = name.trim();
    if name.is_empty() || !name.chars().all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.') || read.text.contains("assign(") {
        return None;
    }
    let c = &calls.c;
    let n = name.chars().count();
    let brackets = Brackets::of(c);
    let ident = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '.';
    let mut found = None;
    for i in 0..c.len().saturating_sub(n) {
        if c[i..i + n].iter().copied().ne(name.chars()) || (i > 0 && (ident(c[i - 1]) || matches!(c[i - 1], '$' | '@')))
            || c.get(i + n).is_some_and(|&ch| ident(ch)) {
            continue;
        }
        if written_otherwise(c, &brackets, i, n, python) {
            return None;
        }
        let mut j = i + n;
        while c.get(j).is_some_and(|&ch| ch == ' ' || ch == '\t') {
            j += 1;
        }
        let op = if c.get(j..j + 3) == Some(&['<', '<', '-']) { 3 } else if c.get(j..j + 2) == Some(&['<', '-']) { 2 }
                 else if c.get(j) == Some(&'=') && c.get(j + 1) != Some(&'=') { 1 } else { 0 };
        if op == 0 {
            continue;
        }
        if found.is_some() || op == 3 || i >= before || !starts_statement(c, &brackets, i, python) {
            return None;
        }
        let mut k = j + op;
        while c.get(k).is_some_and(|&ch| ch == ' ' || ch == '\t') {
            k += 1;
        }
        // One string, and the statement ends there.
        let after = c.get(k + 2..).unwrap_or(&[]).iter().find(|ch| **ch != ' ' && **ch != '\t');
        let one = c.get(k..k + 2) == Some(&['"', '"']) && after.is_none_or(|ch| matches!(ch, '\n' | ';'));
        if !one {
            return None;
        }
        found = calls.holes.binary_search(&k).ok().and_then(|x| read.strings.get(x)).map(String::as_str);
    }
    found
}

/// Whether a name at `i` (`n` long) is a statement of its own at the top: at the margin in
/// Python; in R outside brackets, first on its line or after `;`, and not the body of an
/// if, for, while, function, else or repeat on the line before, nor the rest of a line
/// that ends in an operator.
fn starts_statement(c: &[char], brackets: &Brackets, i: usize, python: bool) -> bool {
    if brackets.depth[i] != 0 {
        return false;
    }
    let mut j = i;
    while j > 0 && matches!(c[j - 1], ' ' | '\t') {
        j -= 1;
    }
    if python {
        return j == i && (j == 0 || (c[j - 1] == '\n' && !(j >= 2 && c[j - 2] == '\\')));
    }
    if j > 0 && c[j - 1] == ';' {
        return true;
    }
    if j > 0 && c[j - 1] != '\n' {
        return false;
    }
    let mut k = j;
    while k > 0 && c[k - 1].is_whitespace() {
        k -= 1;
    }
    let word_before = |end: usize| {
        let mut b = end;
        while b > 0 && (c[b - 1].is_alphanumeric() || c[b - 1] == '_' || c[b - 1] == '.') {
            b -= 1;
        }
        c[b..end].iter().collect::<String>()
    };
    match k.checked_sub(1).map(|x| c[x]) {
        None => true,
        Some(')') => {
            // The header of an if, for, while or function continues on the next line.
            let Some(&open) = brackets.opens.get(&(k - 1)) else { return false };
            let mut b = open;
            while b > 0 && matches!(c[b - 1], ' ' | '\t') {
                b -= 1;
            }
            b == 0 || (c[b - 1] != '\\' && !matches!(word_before(b).as_str(), "if" | "for" | "while" | "function"))
        }
        Some(ch) if ch.is_alphanumeric() || ch == '_' || ch == '.' => !matches!(word_before(k).as_str(), "else" | "repeat"),
        Some('"' | ']' | '}') => true,
        _ => false,
    }
}

/// The brackets of code, read once: how many are open at each place, the innermost one
/// open there, and where each one opens and closes. Each use of a name looks up its
/// bracket here, so a script of 1 MB that uses the name thousands of times inside one
/// block is read in one pass, not one per use.
struct Brackets {
    depth: Vec<usize>,
    inner: Vec<Option<usize>>,
    /// By where a bracket opens, where it closes.
    closes: std::collections::HashMap<usize, usize>,
    /// By where a bracket closes, where it opens.
    opens: std::collections::HashMap<usize, usize>,
}

impl Brackets {
    fn of(c: &[char]) -> Brackets {
        let (mut depth, mut inner) = (Vec::with_capacity(c.len()), Vec::with_capacity(c.len()));
        let (mut closes, mut opens, mut stack) = (std::collections::HashMap::new(), std::collections::HashMap::new(), Vec::new());
        for (i, ch) in c.iter().enumerate() {
            if matches!(ch, ')' | ']' | '}') {
                if let Some(o) = stack.pop() {
                    closes.insert(o, i);
                    opens.insert(i, o);
                }
            }
            depth.push(stack.len());
            inner.push(stack.last().copied());
            if matches!(ch, '(' | '[' | '{') {
                stack.push(i);
            }
        }
        Brackets { depth, inner, closes, opens }
    }
}

/// Whether a name at `i` (`n` long) is written in a way other than `name <- "…"`: a
/// parameter (R's function and \, Python's def and lambda), a loop variable, the target
/// of `with … as`, `->`, `+=` and the like, or a part of it (`PROJ[1] <-`, `PROJ$x <-`,
/// `names(PROJ) <-`).
fn written_otherwise(c: &[char], brackets: &Brackets, i: usize, n: usize, python: bool) -> bool {
    let ident = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '.';
    // The words before it on its line, each with what follows it up to the name: a loop's
    // or a lambda's header is short, so 200 characters back are enough, and a line of
    // 1 MB isn't read again for each use.
    let near = i.saturating_sub(200);
    let line = c[near..i].iter().rposition(|&ch| ch == '\n' || (!python && ch == ';')).map_or(near, |x| near + x + 1);
    let mut x = line;
    while x < i {
        if !ident(c[x]) {
            x += 1;
            continue;
        }
        let from = x;
        while x < i && ident(c[x]) {
            x += 1;
        }
        let (word, tail): (String, String) = (c[from..x].iter().collect(), c[x..i].iter().collect());
        let lone = match word.as_str() {
            "for" => tail.chars().all(|ch| ident(ch) || matches!(ch, ',' | ' ' | '\t' | '(')),
            "as" => python && tail.trim().is_empty(),
            "lambda" => python && !tail.contains(':'),
            _ => false,
        };
        if lone {
            return true;
        }
    }
    let mut j = i;
    while j > 0 && matches!(c[j - 1], ' ' | '\t') {
        j -= 1;
    }
    if j >= 2 && c[j - 2..j] == ['-', '>'] {
        return true;
    }
    let mut k = i + n;
    if c.get(k).is_some_and(|&ch| matches!(ch, '[' | '$' | '@')) {
        return true;
    }
    while c.get(k).is_some_and(|&ch| ch == ' ' || ch == '\t') {
        k += 1;
    }
    let ops = c[k..].iter().take_while(|&&ch| "+-*/%&|^@<>:".contains(ch)).count();
    if ops > 0 && c.get(k + ops) == Some(&'=') && c.get(k + ops + 1) != Some(&'=') && !(ops == 1 && c[k] == '<') {
        return true;
    }
    // Inside brackets: a parameter, or the argument of R's names(x) <- value.
    if let Some(open) = brackets.inner[i].filter(|&o| c[o] == '(') {
        let mut b = open;
        while b > 0 && matches!(c[b - 1], ' ' | '\t') {
            b -= 1;
        }
        let mut w = b;
        while w > 0 && (c[w - 1].is_alphanumeric() || c[w - 1] == '_' || c[w - 1] == '.') {
            w -= 1;
        }
        let word: String = c[w..b].iter().collect();
        let mut dw = w;
        while dw > 0 && matches!(c[dw - 1], ' ' | '\t') {
            dw -= 1;
        }
        let mut dw0 = dw;
        while dw0 > 0 && c[dw0 - 1].is_alphanumeric() {
            dw0 -= 1;
        }
        let def = python && c[dw0..dw].iter().collect::<String>() == "def";
        if word == "function" || (b > 0 && c[b - 1] == '\\') || def {
            return true;
        }
        if let Some(&close) = brackets.closes.get(&open) {
            let mut a = close + 1;
            while c.get(a).is_some_and(|&ch| ch == ' ' || ch == '\t') {
                a += 1;
            }
            if c.get(a..a + 2) == Some(&['<', '-']) || (c.get(a) == Some(&'=') && c.get(a + 1) != Some(&'=')) {
                return true;
            }
        }
    }
    false
}

/// Whether `p` is a file that was there before the session: made before its start (its
/// creation time, which writing over it in place keeps, so one approved overwrite or your
/// own save doesn't turn it into the session's). Any existing file counts when the start
/// isn't known, or where the system keeps no creation time: a last change can't tell.
fn was_there_before(place: Place, p: &str) -> bool {
    let Some(meta) = resolve_path(place.folder, p).and_then(|path| std::fs::metadata(path).ok()) else { return false };
    if !meta.is_file() {
        return false;
    }
    let created = meta.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64());
    made_before(created, place.since)
}

/// A file made at `created` (None: the system doesn't say) was there before a session
/// started at `since` (None: not known).
fn made_before(created: Option<f64>, since: Option<f64>) -> bool {
    match (created, since) {
        (Some(c), Some(s)) => c < s,
        _ => true,
    }
}

/// The scripts a request runs, read and judged as the request is, each thing found
/// named with its script ("ggsave (R/plots.R)"), and whether all of them were read. One
/// that can't be read keeps the call asking as code Corral can't see, and the others are
/// still judged: its path is built as the code runs (None: no script is known), it is
/// missing, outside the console's folder and not a script by its name, too big, or too
/// deep in scripts that run scripts.
fn scripts_judged(calls: &Calls, read: &Read, lang: &str, place: Place, depth: usize) -> Option<(Vec<Found>, bool)> {
    let folder = place.folder?;
    let paths = scripts_run(calls, read, lang == "python")?;
    if paths.is_empty() || depth >= SCRIPT_DEPTH {
        return None;
    }
    let (mut out, mut all) = (Vec::new(), true);
    for p in paths {
        let Some(text) = read_script(folder, &p, lang == "python") else {
            all = false;
            continue;
        };
        for mut f in script_judged(&text, Some(&p), lang, place, depth + 1) {
            if !f.from_script {
                f.what = format!("{} ({p})", f.what);
                f.from_script = true;
            }
            out.push(f);
        }
    }
    Some((out, all))
}

/// The scripts a request runs, as written: source("R/clean.R"), source(file.path("R",
/// "clean.R")), source(here::here("R/clean.R")), a source(p) inside for (p in c("a.R",
/// "b.R")); in Python, %run clean.py and runpy.run_path("clean.py"). None when one can't
/// be read from the code alone.
fn scripts_run(calls: &Calls, read: &Read, python: bool) -> Option<Vec<String>> {
    scripts_named(calls, read, python, true)
}

/// The scripts a request runs, as written. `strict`, for judging what they do: None when
/// one can't be read from the code alone, or reads the scripts it runs from its own folder
/// (chdir). Otherwise, for naming where its code came from: those that can be read.
fn scripts_named(calls: &Calls, read: &Read, python: bool, strict: bool) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for call in &calls.list {
        let short = call.name.rsplit("::").next().unwrap_or(&call.name);
        let runs = if python { call.name == "runpy.run_path" } else { matches!(short, "source" | "sys.source") };
        if !runs {
            continue;
        }
        // chdir = TRUE reads the scripts it runs from its own folder.
        if strict && call.args.iter().any(|a| a.name.as_deref() == Some("chdir")) {
            return None;
        }
        let file = call.args.iter().find(|a| matches!(a.name.as_deref(), Some("file" | "path_name")))
            .or_else(|| call.args.iter().find(|a| a.name.is_none()));
        match file.and_then(|f| paths_of(calls, read, f, python)) {
            Some(paths) => out.extend(paths),
            None if strict => return None,
            None => {}
        }
    }
    if python {
        // Each line with where it starts, in characters, for its own quoted name.
        let mut at = 0usize;
        for line in read.text.split('\n') {
            let start = at;
            at += line.chars().count() + 1;
            let Some(rest) = line.trim_start().strip_prefix("%run") else { continue };
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let words: Vec<&str> = rest.split_whitespace().collect();
            // -m runs a module by name, -d and -p run it under a debugger or profiler.
            let named = if words.iter().any(|w| matches!(*w, "-m" | "-d" | "-p")) {
                None
            } else {
                words.iter().find(|w| !w.starts_with('-')).and_then(|path| if *path == "\"\"" {
                    // A quoted name: the string at that place on this line.
                    let within = line.find("\"\"")?;
                    let index = calls.holes.binary_search(&(start + line[..within].chars().count())).ok()?;
                    read.strings.get(index).cloned()
                } else {
                    Some(path.to_string())
                })
            };
            match named {
                Some(p) => out.push(p),
                None if strict => return None,
                None => {}
            }
        }
    }
    Some(out)
}

/// The scripts a request's code runs from outside `folder` (the console's), by their full
/// paths as written (not through the links on the way): code no file of the project keeps,
/// so the project's scripts may not make what they write again. Only those named by a path
/// Corral can read; one built as the code runs can't be told. Read from the code: a script
/// in a branch that doesn't run counts too.
pub(crate) fn scripts_outside(code: &str, lang: &str, folder: &Path) -> Vec<String> {
    if lang == "sql" {
        return Vec::new();
    }
    let python = lang == "python";
    let read = read_code(code, python);
    let calls = Calls::new(&read, python);
    let paths = scripts_named(&calls, &read, python, false).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    // An f-string that puts values in names a script only as the code runs.
    for p in paths.into_iter().filter(|p| !read.formatted.contains(p)) {
        let Some(path) = resolve_path(Some(folder), &p).map(|p| lexical(&p)) else { continue };
        let shown = path.display().to_string();
        if is_outside(&path, folder) && !out.contains(&shown) {
            out.push(shown);
        }
    }
    out
}

/// The whole paths a request's code writes out ("/mnt/c/shared/out.csv", "~/shared"), for
/// crate::elsewhere to look there; with each, whether the folders in it count too. One that
/// the code completes as it runs (sprintf("/tmp/fit_%d.png", i), an f-string) is the
/// folder it is in, alone.
pub(crate) fn whole_paths(code: &str, lang: &str) -> Vec<(PathBuf, bool)> {
    let strings = if lang == "sql" { read_sql(code).1 } else { read_code(code, lang == "python").strings };
    strings.iter().map(|s| s.trim()).filter(|s| s.len() > 2 && s.len() < 1000 && !s.contains('\n'))
        .filter(|s| s.starts_with("~/") || s.starts_with('/') && !s.starts_with("//"))
        .filter_map(|s| match s.find(['%', '{', '*']) {
            Some(at) => Some((resolve_path(None, &s[..=s[..at].rfind('/')?])?, false)),
            None => Some((resolve_path(None, s)?, true)),
        }).collect()
}

/// The code files a block of R or Python names, as written, for the caller to find in its
/// folder: the scripts it runs (source(), sys.source(), runpy, %run) and its strings that
/// name an R, Python or SQL file (a query read from a .sql file); and the modules a block of
/// Python imports (`import a.b`, `from a.b import c`; not a relative import). Not a name an
/// f-string builds, which exists only as the code runs.
pub(crate) fn code_files_named(code: &str, lang: &str) -> (Vec<String>, Vec<String>) {
    if lang == "sql" {
        return (Vec::new(), Vec::new());
    }
    let python = lang == "python";
    let read = read_code(code, python);
    let calls = Calls::new(&read, python);
    let mut files = scripts_named(&calls, &read, python, false).unwrap_or_default();
    files.extend(read.strings.iter().filter(|s| is_code_file(s)).map(|s| s.trim().to_string()));
    let mut seen = std::collections::HashSet::new();
    files.retain(|p| !read.formatted.contains(p) && seen.insert(p.clone()));
    let modules = if python { imported_modules(&read.text) } else { Vec::new() };
    (files, modules)
}

/// The scripts a block of R or Python loads, as written, all of them: None when the code
/// doesn't say one's name.
pub(crate) fn every_script_loaded(code: &str, python: bool) -> Option<Vec<String>> {
    let read = read_code(code, python);
    scripts_run(&Calls::new(&read, python), &read, python)
}

/// The strings of a block of R or Python that name a report's source (a .qmd, an .Rmd, a
/// notebook), alone (`quarto_render("a.qmd")`) or in a command (`system("quarto render a.qmd")`).
pub(crate) fn reports_named(code: &str, lang: &str) -> Vec<String> {
    let read = read_code(code, lang == "python");
    read.strings.iter().filter(|s| s.len() < 500 && !read.formatted.contains(s) && s.split_whitespace().any(is_report)).map(|s| s.trim().to_string()).collect()
}

/// Whether a word names a report's source; a pattern (`\\.qmd$`, `*.qmd`) doesn't.
pub(crate) fn is_report(word: &str) -> bool {
    !is_url(word) && !word.contains(['\\', '*']) && Path::new(word.trim_matches(['"', '\'']))
        .extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "qmd" | "rmd" | "ipynb"))
}

/// Whether a string names an R, Python or SQL file.
/// Whether a file outside the project is read as code: a script by its name (.R, .py,
/// .sql) whose name doesn't say it holds credentials. An agent writes the scripts it runs
/// in its own scratch folder (/tmp/claude-…/scratchpad): on a real project, four requests
/// that ran one asked as code Corral can't see, and the review of the turn couldn't say
/// what the script computed.
pub(crate) fn readable_outside(real: &Path) -> bool {
    let shown = real.display().to_string();
    is_code_file(&shown) && !crate::review::secret_file(&shown)
}

fn is_code_file(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && s.len() < 500 && !s.contains('\n') && !is_url(s)
        && Path::new(s).extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "r" | "py" | "sql"))
}

/// The modules Python code (as read_code leaves it) imports by name, each once: `import a.b`
/// gives a.b; `from a import b` gives a and a.b, since b can be a module of package a. A
/// statement continued with `\\` or inside parentheses is read whole.
fn imported_modules(text: &str) -> Vec<String> {
    let mut statements: Vec<String> = Vec::new();
    let mut open = false;
    for line in text.replace("\\\n", " ").lines() {
        if open {
            if let Some(last) = statements.last_mut() {
                *last += " ";
                *last += line;
            }
        } else {
            statements.extend(line.split(';').map(str::to_string));
        }
        let last = statements.last().map(String::as_str).unwrap_or("");
        open = last.matches('(').count() > last.matches(')').count();
    }
    let mut out: Vec<String> = Vec::new();
    let mut add = |m: String| {
        if !m.is_empty() && !m.starts_with('.') && m.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') && !out.contains(&m) {
            out.push(m);
        }
    };
    let names = |list: &str| -> Vec<String> {
        list.replace(['(', ')'], " ").split(',').filter_map(|part| part.split_whitespace().next().map(str::to_string)).collect()
    };
    for statement in &statements {
        let words: Vec<&str> = statement.split_whitespace().collect();
        match words.as_slice() {
            ["from", module, "import", ..] => {
                add(module.to_string());
                let list = statement.split_once(" import ").map(|(_, l)| l).unwrap_or("");
                names(list).into_iter().filter(|n| n != "*").for_each(|n| add(format!("{module}.{n}")));
            }
            ["import", ..] => names(statement.trim_start().trim_start_matches("import")).into_iter().for_each(&mut add),
            _ => {}
        }
    }
    out
}

/// A path without its `.` and with each `..` taking the folder before it, as written: not
/// through the links on the way.
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Whether a file is outside a folder, where both really are (through links).
pub(crate) fn is_outside(file: &Path, folder: &Path) -> bool {
    let root = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    !std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf()).starts_with(root)
}

/// The paths an argument names: a string, file.path() or here() of strings, or (R) a
/// name a for loop takes from strings.
fn paths_of(calls: &Calls, read: &Read, arg: &Arg, python: bool) -> Option<Vec<String>> {
    if let Some(p) = calls.literal(read, arg) {
        return Some(vec![p.to_string()]);
    }
    if python {
        return None;
    }
    let text = calls.text(arg);
    let head = text.split('(').next().unwrap_or("").trim();
    if matches!(head, "file.path" | "here" | "here::here") {
        let inner = arguments(&calls.c, arg.start + head.chars().count())?;
        let parts: Option<Vec<&str>> = inner.iter().map(|a| a.name.is_none().then(|| calls.literal(read, a)).flatten()).collect();
        return Some(vec![parts?.join("/")]);
    }
    // A name: the strings of the one for loop that takes it, if nothing else assigns it.
    let name = text.trim();
    if name.is_empty() || !name.chars().all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.') {
        return None;
    }
    if read.text.contains(&format!("{name} <-")) || read.text.contains(&format!("{name}<-")) || read.text.contains("assign(") {
        return None;
    }
    let mut found = None;
    for l in calls.list.iter().filter(|c| c.name == "for") {
        let Some(head) = l.args.first() else { continue };
        let chars = &calls.c[head.start..head.end];
        let Some(at) = (0..chars.len().saturating_sub(3)).find(|&i| chars[i..i + 4] == [' ', 'i', 'n', ' ']) else { continue };
        if chars[..at].iter().collect::<String>().trim() != name {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let mut start = head.start + at + 4;
        while start < head.end && calls.c[start].is_whitespace() {
            start += 1;
        }
        let over = Arg { name: None, start, end: head.end };
        let strings = match calls.literal(read, &over) {
            Some(p) => vec![p.to_string()],
            None if calls.c.get(start) == Some(&'c') => {
                let inner = arguments(&calls.c, start + 1)?;
                inner.iter().map(|a| a.name.is_none().then(|| calls.literal(read, a)).flatten().map(String::from)).collect::<Option<Vec<_>>>()?
            }
            None => return None,
        };
        found = Some(strings);
    }
    found
}

thread_local! {
    /// The scripts read while judging, kept while with_scripts_read wants them.
    static SCRIPTS_READ: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
    /// The environment variables they name, kept while with_variables_named wants them.
    static VARIABLES_NAMED: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

/// What `judge` returns, and a mark for each script it read on the way: its name and a
/// sha256 of what it says (when it was last written and its size, for one Corral doesn't
/// read). What tells that a script changed when what the profile finds in it stays the
/// same: the preview's gate (crate::quarto) judges a chunk again then.
pub(crate) fn with_scripts_read<T>(judge: impl FnOnce() -> T) -> (T, Vec<String>) {
    SCRIPTS_READ.with(|s| *s.borrow_mut() = Some(Vec::new()));
    let out = judge();
    (out, SCRIPTS_READ.with(|s| s.borrow_mut().take()).unwrap_or_default())
}

/// A script's text, when it is a file inside `folder` (followed through links), or a
/// script outside it by its name (readable_outside), not too big; for Python a .py or
/// .ipy file.
fn read_script(folder: &Path, p: &str, python: bool) -> Option<String> {
    let path = resolve_path(Some(folder), p)?;
    let text = script_text(folder, &path, python);
    SCRIPTS_READ.with(|s| {
        if let Some(list) = s.borrow_mut().as_mut() {
            let mark = match &text {
                Some(t) => crate::sha256::sha256_hex(t.as_bytes()),
                None => std::fs::metadata(&path).map(|m| format!("{:?} {}", m.modified().ok(), m.len())).unwrap_or_default(),
            };
            list.push(format!("{p} {mark}"));
        }
    });
    VARIABLES_NAMED.with(|v| {
        if let (Some(list), Some(t)) = (v.borrow_mut().as_mut(), &text) {
            list.extend(variables_named(t, python));
        }
    });
    text
}

fn script_text(folder: &Path, path: &Path, python: bool) -> Option<String> {
    if python && !matches!(path.extension().and_then(|e| e.to_str()), Some("py" | "ipy")) {
        return None;
    }
    let real = std::fs::canonicalize(path).ok()?;
    if !real.starts_with(std::fs::canonicalize(folder).ok()?) && !readable_outside(&real) {
        return None;
    }
    let meta = std::fs::metadata(&real).ok()?;
    if !meta.is_file() || meta.len() > SCRIPT_BYTES {
        return None;
    }
    std::fs::read_to_string(&real).ok()
}

// ----------------------------------------------------------------------- reading code

/// Code with its comments taken out and each string's contents set aside: `text` keeps
/// the code's shape (a string becomes "" in place), `strings` the contents, in order, and
/// `formatted` the contents of Python's f-strings that put values in (`f"{year}.py"`),
/// which aren't what the code ends up with.
pub(crate) struct Read {
    pub(crate) text: String,
    pub(crate) strings: Vec<String>,
    formatted: Vec<String>,
}

/// R and Python: `#` comments; '…' and "…" strings with backslash escapes; Python's
/// triple quotes and r/b/f/u prefixes; R's raw strings r"(…)".
pub(crate) fn read_code(code: &str, python: bool) -> Read {
    let c: Vec<char> = code.chars().collect();
    let (mut text, mut strings, mut formatted) = (String::new(), Vec::new(), Vec::new());
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch == '#' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // R's raw string: r"(...)", R'[...]', with dashes allowed before the bracket.
        if !python && (ch == 'r' || ch == 'R') && i + 2 < c.len() && (c[i + 1] == '"' || c[i + 1] == '\'')
            && !prev_is_ident(&c, i) {
            let quote = c[i + 1];
            let mut j = i + 2;
            let mut dashes = 0;
            while j < c.len() && c[j] == '-' {
                dashes += 1;
                j += 1;
            }
            if j < c.len() && matches!(c[j], '(' | '[' | '{') {
                let close = match c[j] { '(' => ')', '[' => ']', _ => '}' };
                let end: String = std::iter::once(close).chain(std::iter::repeat('-').take(dashes)).chain(std::iter::once(quote)).collect();
                let rest: String = c[j + 1..].iter().collect();
                let (body, skip) = match rest.find(&end) {
                    Some(at) => (rest[..at].to_string(), rest[..at].chars().count() + end.chars().count()),
                    None => (rest.clone(), rest.chars().count()),
                };
                strings.push(body);
                text.push_str("\"\"");
                i = j + 1 + skip;
                continue;
            }
        }
        // Python's string prefixes, then the quote.
        let mut q = i;
        if python {
            while q < c.len() && q - i < 2 && matches!(c[q], 'r' | 'R' | 'b' | 'B' | 'f' | 'F' | 'u' | 'U') {
                q += 1;
            }
            if q > i && (q >= c.len() || !(c[q] == '"' || c[q] == '\'') || prev_is_ident(&c, i)) {
                q = i;
            }
        }
        if q < c.len() && (c[q] == '"' || c[q] == '\'') {
            let quote = c[q];
            let triple = python && q + 2 < c.len() && c[q + 1] == quote && c[q + 2] == quote;
            let raw = python && c[i..q].iter().any(|p| matches!(p, 'r' | 'R'));
            let mut j = q + if triple { 3 } else { 1 };
            let mut body = String::new();
            loop {
                if j >= c.len() {
                    break;
                }
                if c[j] == '\\' && !raw && j + 1 < c.len() {
                    body.push(c[j + 1]);
                    j += 2;
                    continue;
                }
                if triple {
                    if c[j] == quote && j + 2 < c.len() && c[j + 1] == quote && c[j + 2] == quote {
                        j += 3;
                        break;
                    }
                } else if c[j] == quote {
                    j += 1;
                    break;
                }
                body.push(c[j]);
                j += 1;
            }
            if python && c[i..q].iter().any(|p| matches!(p, 'f' | 'F')) && body.replace("{{", "").contains('{') {
                formatted.push(body.clone());
            }
            strings.push(body);
            text.push_str("\"\"");
            i = j;
            continue;
        }
        text.push(ch);
        i += 1;
    }
    Read { text, strings, formatted }
}

fn prev_is_ident(c: &[char], i: usize) -> bool {
    i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_' || c[i - 1] == '.')
}

/// A name and whether a call follows it: `write.csv(`, `readr::write_csv (`, `os.remove(`.
/// R names keep their dots and `pkg::`; Python's dotted names stay whole.
fn names(text: &str) -> Vec<(String, bool)> {
    names_at(text).into_iter().map(|(name, call, _)| (name, call)).collect()
}

/// As names(), with where each starts (its index among the text's characters).
pub(crate) fn names_at(text: &str) -> Vec<(String, bool, usize)> {
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let start_ok = c[i].is_alphabetic() || c[i] == '_' || (c[i] == '.' && i + 1 < c.len() && c[i + 1].is_alphabetic());
        if start_ok && !(i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_' || c[i - 1] == '$' || c[i - 1] == '@')) {
            let s = i;
            // R's pkg::name and pkg:::name keep their colons; a lone colon (Python's
            // `if x: os.chdir(p)`, a slice) ends the name.
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '.'
                || (c[i] == ':' && (c.get(i + 1) == Some(&':') || (i > 0 && c[i - 1] == ':')))) {
                i += 1;
            }
            let name: String = c[s..i].iter().collect::<String>().trim_end_matches(['.', ':']).to_string();
            let mut j = i;
            while j < c.len() && (c[j] == ' ' || c[j] == '\t') {
                j += 1;
            }
            out.push((name, j < c.len() && c[j] == '(', s));
            continue;
        }
        i += 1;
    }
    out
}

/// A string that is an address on the network: http, https, ftp, s3, gs, az, hf.
fn is_url(s: &str) -> bool {
    let s = s.trim_start().to_ascii_lowercase();
    ["http://", "https://", "ftp://", "ftps://", "s3://", "gs://", "gcs://", "az://", "abfs://", "hf://"].iter().any(|p| s.starts_with(p))
}

/// A name that says it holds a secret: password, token, secret, API key… The same
/// words Corral hides values by (secret_name in r/corral.R, SECRET_NAME in Python).
pub(crate) fn is_secret_name(s: &str) -> bool {
    let s = s.to_ascii_lowercase();
    // The same names as secret_name in r/corral.R and SECRET_NAME in py/corral_py.py.
    ["password", "passwd", "pwd", "token", "apikey", "api_key", "api-key", "api.key", "access_key", "access-key", "accesskey",
     "access.key", "private_key", "private-key", "privatekey", "private.key", "credential", "bearer"].iter().any(|w| s.contains(w))
        || s.match_indices("secret").any(|(at, w)| {
            // Not a secretary or a ministry: "Subsecretaría", "secretario", "secretariat". Yes
            // AWS's secretArn.
            let after = &s[at + w.len()..];
            !after.starts_with("ar") || after.starts_with("arn")
        })
}

/// The environment variables the code reads whose name says they hold a secret, each as
/// `$DB_PASSWORD`: what the popup names and the session allows (grant). `calls`: how the
/// language reads one, up to its argument. One whose name isn't written there
/// (`Sys.getenv(v)`, a pasted name) can be any of the secrets the code's strings mention:
/// it is `any`, which names none, so a quick yes doesn't keep it.
fn secret_variables(read: &Read, calls: &[&str], any: &str) -> Vec<String> {
    let (mut out, mut seen): (Vec<String>, std::collections::HashSet<String>) = Default::default();
    let mut mentions_one = None;
    for name in variables_read(read, calls) {
        let found = match name {
            Some(n) if !is_secret_name(n) => continue,
            Some(n) if is_variable(n) => format!("${n}"),
            Some(_) => any.to_string(),
            None if *mentions_one.get_or_insert_with(|| read.strings.iter().any(|s| is_secret_name(s))) => any.to_string(),
            None => continue,
        };
        if seen.insert(found.clone()) {
            out.push(found);
        }
    }
    out
}

/// How each language reads an environment variable, up to its argument.
const R_READS_VARIABLE: &[&str] = &["Sys.getenv("];
const PYTHON_READS_VARIABLE: &[&str] = &["os.getenv(", "os.environ.get(", "os.environ["];

fn is_variable(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The environment variables the code reads, in order: None for one whose name isn't
/// written there. Reading them all (`Sys.getenv()`) isn't one.
fn variables_read<'a>(read: &'a Read, calls: &[&str]) -> Vec<Option<&'a str>> {
    let mut arguments: Vec<usize> = calls.iter().flat_map(|call| read.text.match_indices(call).map(|(at, _)| at + call.len())).collect();
    arguments.sort_unstable();
    let mut out = Vec::new();
    // Each string is a "" in the text, in order: how many come before each argument.
    let (mut first, mut counted) = (0, 0);
    for from in arguments {
        first += read.text[counted..from].matches("\"\"").count();
        counted = from;
        // One string, or R's c("A", "B").
        let argument = read.text[from..].trim_start();
        let (list, several) = match argument.strip_prefix("c(") {
            Some(inside) => (inside.split(')').next().unwrap_or(""), true),
            None => (argument.split([',', ')', ']']).next().unwrap_or(""), false),
        };
        let names = list.matches("\"\"").count();
        let written = names > 0 && (several || names == 1) && list.chars().all(|c| matches!(c, '"' | ',') || c.is_whitespace());
        if written {
            out.extend(read.strings.iter().skip(first).take(names).map(|n| Some(n.as_str())));
        } else if !argument.starts_with(')') {
            out.push(None);
        }
    }
    out
}

/// The environment variables the code reads by a name written in it, each once.
fn variables_named(code: &str, python: bool) -> Vec<String> {
    let calls = if python { PYTHON_READS_VARIABLE } else { R_READS_VARIABLE };
    let mut out: Vec<String> = Vec::new();
    if calls.iter().any(|c| code.contains(c)) {
        let mut seen = std::collections::HashSet::new();
        for n in variables_read(&read_code(code, python), calls).into_iter().flatten().filter(|n| is_variable(n)) {
            if seen.insert(n.to_string()) {
                out.push(n.to_string());
            }
        }
    }
    out
}

/// What `judge` returns, and the environment variables that `code` and the scripts judged
/// on its way read by their names: what a run can be told by one (`REGISTER=1 corral run
/// weekly.R`) isn't in its code.
pub(crate) fn with_variables_named<T>(code: &str, lang: &str, judge: impl FnOnce() -> T) -> (T, Vec<String>) {
    VARIABLES_NAMED.with(|v| *v.borrow_mut() = Some(variables_named(code, lang == "python")));
    let out = judge();
    let mut seen = std::collections::HashSet::new();
    let mut names = VARIABLES_NAMED.with(|v| v.borrow_mut().take()).unwrap_or_default();
    names.retain(|n| seen.insert(n.clone()));
    (out, names)
}

/// A path to where credentials live: ~/.ssh, ~/.aws, .netrc, .Renviron, .env, .pgpass…
pub(crate) fn is_secret_path(s: &str) -> bool {
    let s = s.trim().to_ascii_lowercase();
    s.contains(".ssh/") || s.ends_with(".ssh") || s.contains("id_rsa") || s.contains("id_ed25519") || s.contains(".aws/")
        || s.ends_with(".aws") || s.ends_with(".netrc") || s.ends_with(".renviron") || s.ends_with(".pgpass")
        || s.ends_with(".git-credentials") || s.ends_with("/.env") || s == ".env" || s.ends_with("credentials.json")
}

/// What the strings in R or Python code say: an address on the network, or SQL that
/// changes data or files (in a string, only as SQL reads: "DELETE FROM", "CREATE TABLE",
/// not a title that starts with Update).
fn string_findings(strings: &[String], out: &mut Findings) {
    for s in strings {
        if is_secret_path(s) {
            out.push((Kind::Secrets, s.trim().to_string()));
        }
        if is_url(s) {
            out.push((Kind::Network, s.trim().to_string()));
        } else if let Some(word) = sql_change(s, true) {
            out.push((Kind::Database, word));
        }
    }
}

// ----------------------------------------------------------------------- R

/// R calls, by what they do. Names are matched without their package (readr::write_csv
/// is write_csv); the packages after them are matched whole.
const R_CALLS: &[(Kind, &[&str])] = &[
    (Kind::Files, &["write.csv", "write.csv2", "write.table", "write.xlsx", "write_xlsx", "writeLines", "writeBin", "writeChar", "write",
                    "saveRDS", "save", "save.image", "sink", "file.create", "file.rename", "file.copy", "file.append",
                    "file.symlink", "file.link", "dir.create", "Sys.chmod", "Sys.umask", "Sys.setFileTime", "fwrite",
                    "write_csv", "write_csv2", "write_tsv", "write_delim", "write_rds", "write_lines", "write_file", "write_excel_csv",
                    "write_parquet", "write_feather", "write_ipc_file", "write_ipc_stream", "write_dataset", "write_sav", "write_dta",
                    "write_sas", "write_xpt", "write_json", "write_ods", "saveWorkbook", "ggsave", "png", "pdf", "jpeg", "svg", "tiff",
                    "bmp", "cairo_pdf", "cairo_ps", "postscript", "svglite", "dev.copy", "dev.print", "saveWidget", "render", "knit",
                    "zip", "unzip", "untar", "tar", "file_move", "file_copy", "file_create", "dir_create",
                    "file_chmod", "link_create", "file_touch"]),
    (Kind::Deletes, &["file.remove", "unlink", "file_delete", "dir_delete"]),
    (Kind::System, &["system", "system2", "shell", "shell.exec", "pipe", ".Internal", ".Call", ".External", ".C", ".Fortran", "dyn.load"]),
    (Kind::Network, &["download.file", "url", "curl", "curl_download", "curl_fetch_memory", "socketConnection"]),
    (Kind::Packages, &["install.packages", "remove.packages", "update.packages", "install_github", "install_cran", "install_local",
                       "install_version", "pkg_install"]),
    (Kind::Environment, &["setwd", "Sys.setenv", "Sys.unsetenv", "Sys.setlocale"]),
    (Kind::Database, &["dbExecute", "dbSendStatement", "dbWriteTable", "dbRemoveTable", "dbAppendTable", "dbCreateTable"]),
    (Kind::Exports, &["writeClipboard", "write_clip", "send_email", "smtp_send", "send_message", "gm_send_message", "sendmail"]),
    // parse(), str2lang() and str2expression() only read code into an expression: what runs
    // one is eval() or source(), found on their own. An agent checks a script's syntax with
    // invisible(parse("a.R")) (9 of 61 of its own shell commands on a real log).
    (Kind::Dynamic, &["eval", "evalq", "eval.parent", "do.call", "get", "get0", "mget", "match.fun", "source", "sys.source", "dynGet"]),
    (Kind::Destroys, &["rm", "remove", "q", "quit", ".rs.restartR"]),
];

/// R calls that drop, invent or sample data: they count only in a statement that keeps
/// the result (an assignment), not in one that only looks (head(drop_na(d))).
const R_BIAS: &[&str] = &["na.omit", "drop_na", "complete.cases", "sample", "sample_n", "sample_frac", "slice_sample", "Winsorize",
                          "winsorize", "SMOTE", "upSample", "downSample", "ovun.sample", "impute", "kNN", "missForest",
                          "na_interpolation", "na.approx", "na.locf", "fill", "mice"];
const R_BIAS_PACKAGES: &[&str] = &["mice", "missForest", "imputeTS", "simputation", "ROSE", "themis"];
/// recipes' steps that impute, drop missing values or rebalance classes.
const R_BIAS_STEPS: &[&str] = &["step_impute", "step_naomit", "step_smote", "step_upsample", "step_downsample", "step_rose", "step_adasyn"];

/// Packages any call from which counts.
const R_PACKAGES: &[(Kind, &[&str])] = &[
    (Kind::System, &["processx", "callr", "sys"]),
    (Kind::Network, &["httr", "httr2", "curl", "RCurl"]),
    (Kind::Packages, &["pak", "remotes", "devtools", "renv", "BiocManager", "pacman"]),
    (Kind::Secrets, &["keyring"]),
    (Kind::Exports, &["clipr", "blastula", "gmailr", "sendmailR", "mailR", "emayili"]),
];

/// Names that count even without a call, passed to lapply, Map or do.call as a function:
/// sapply(files, unlink). Only names no one uses for a variable.
const R_AS_VALUES: &[&str] = &["file.remove", "file.rename", "file.copy", "unlink", "system", "system2", "file.create", "dir.create",
                               "writeLines", "saveRDS", "write.csv", "download.file", "install.packages"];

fn r_findings(code: &str) -> Findings {
    let read = read_code(code, false);
    let mut out = Findings::new();
    for (name, call) in names(&read.text) {
        let (pkg, func) = match name.rfind("::") {
            Some(at) => (Some(name[..at].trim_end_matches(':').to_string()), name[at + 2..].to_string()),
            None => (None, name.clone()),
        };
        if let Some(p) = &pkg {
            if let Some((kind, _)) = R_PACKAGES.iter().find(|(_, list)| list.contains(&p.as_str())) {
                out.push((*kind, name.clone()));
                continue;
            }
        }
        if call {
            if let Some((kind, _)) = R_CALLS.iter().find(|(_, list)| list.contains(&func.as_str())) {
                out.push((*kind, func.clone()));
            }
        } else if R_AS_VALUES.contains(&func.as_str()) {
            let kind = R_CALLS.iter().find(|(_, list)| list.contains(&func.as_str())).map(|(k, _)| *k).unwrap_or(Kind::Files);
            out.push((kind, func.clone()));
        }
    }
    // cat(..., file = ) writes a file; cat alone prints.
    if calls_with_argument(&read.text, "cat", "file") {
        out.push((Kind::Files, "cat(file = )".into()));
    }
    // Dropping, inventing or sampling data, in a statement that keeps the result.
    // SQL run from R and kept (sampled <- corral_sql("… USING SAMPLE 10%")): a sample too.
    // The query is the call's own first argument; the line before the call keeps it.
    let sampled = sampled_sql_calls(&read, &[("corral_sql", 0, "query"), ("dbGetQuery", 1, "statement")]);
    if !sampled.is_empty() {
        // Kept when the whole statement around the call assigns (it may start a line above).
        let mut offset = 0;
        for statement in statements(&read.text, false) {
            let at = read.text[offset..].find(statement.trim_start()).map_or(offset, |p| offset + p);
            let end = at + statement.trim_start().len();
            if sampled.iter().any(|&s| s >= at && s < end) && assigns(&statement, false) && !only_counts(&statement, false) {
                out.push((Kind::Bias, "SAMPLE".into()));
                break;
            }
            offset = end;
        }
    }
    for statement in statements(&read.text, false).iter().filter(|s| assigns(s, false) && !only_counts(s, false)) {
        for (name, call) in names(statement) {
            let (pkg, func) = match name.rfind("::") {
                Some(at) => (Some(name[..at].trim_end_matches(':')), &name[at + 2..]),
                None => (None, name.as_str()),
            };
            let by_package = pkg.is_some_and(|p| R_BIAS_PACKAGES.contains(&p));
            if by_package || (call && (R_BIAS.contains(&func) || R_BIAS_STEPS.iter().any(|p| func.starts_with(p)))) {
                out.push((Kind::Bias, func.to_string()));
            }
        }
    }
    // An environment variable whose name says it's a secret, or all of them at once.
    out.extend(secret_variables(&read, R_READS_VARIABLE, "Sys.getenv").into_iter().map(|v| (Kind::Secrets, v)));
    if read.text.contains("Sys.getenv()") {
        out.push((Kind::Secrets, "Sys.getenv()".into()));
    }
    string_findings(&read.strings, &mut out);
    out
}

/// Whether a call to `func` has the named argument `arg` (cat(x, file = "a.txt")).
fn calls_with_argument(text: &str, func: &str, arg: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    let f: Vec<char> = func.chars().collect();
    let mut i = 0;
    while i + f.len() < c.len() {
        let before_ok = i == 0 || !(c[i - 1].is_alphanumeric() || c[i - 1] == '_' || c[i - 1] == '.');
        if before_ok && c[i..i + f.len()] == f[..] {
            let mut j = i + f.len();
            while j < c.len() && (c[j] == ' ' || c[j] == '\t') {
                j += 1;
            }
            if j < c.len() && c[j] == '(' {
                // The call's arguments, to its closing parenthesis.
                let (mut depth, mut k) = (0, j);
                let mut args = String::new();
                while k < c.len() {
                    match c[k] {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    if depth == 1 && k > j {
                        args.push(c[k]);
                    }
                    k += 1;
                }
                let named = args.split(',').any(|a| {
                    let a = a.trim_start();
                    a.strip_prefix(arg).is_some_and(|rest| rest.trim_start().starts_with('=') && !rest.trim_start().starts_with("=="))
                });
                if named {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// Code split into statements: a newline or ; ends one, unless it is inside brackets or
/// the line ends in an operator that continues it (|>, %>%, +, ",", <-…; a backslash in
/// Python), so a pipeline over several lines stays one statement.
fn statements(text: &str, python: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for ch in text.chars() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if (ch == '\n' || ch == ';') && depth <= 0 {
            let t = current.trim_end();
            let continues = if python {
                t.ends_with('\\')
            } else {
                ["%>%", "|>", "+", "-", "*", "/", ",", "=", "<-", "&", "|", "~", "%"].iter().any(|op| t.ends_with(op))
            };
            if !continues {
                if !t.trim().is_empty() {
                    out.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
                continue;
            }
        }
        current.push(ch);
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

/// Calls that reduce data to a count or a summary: keeping their result keeps a number or
/// a description, not the rows (n <- nrow(na.omit(df)), len(df.dropna())).
/// Not print or glimpse, which give back their input, nor head or tail, which keep rows.
const R_INSPECT: &[&str] = &["nrow", "ncol", "NROW", "NCOL", "length", "dim", "sum", "mean", "median", "summary", "table", "str",
                             "any", "all", "identical", "all.equal", "nlevels", "n_distinct", "max", "min", "range",
                             "quantile", "sd", "var", "colSums", "colMeans", "rowSums", "rowMeans", "count", "tally", "skim"];
const PY_INSPECT: &[&str] = &["len", "sum", "print", "any", "all", "max", "min", "repr", "str"];
const PY_INSPECT_TAILS: &[&str] = &[".shape", ".size", ".sum()", ".mean()", ".count()", ".nunique()", ".describe()", ".value_counts()",
                                    ".info()", ".any()", ".all()"];

/// Whether what a statement keeps is only a count or a summary of the data: the outer call
/// of its right-hand side (or the last step of a pipe) is one that reduces it.
fn only_counts(statement: &str, python: bool) -> bool {
    if python && statement.chars().filter(|c| !c.is_whitespace()).collect::<String>().contains("inplace=True") {
        return false;
    }
    let s = statement.trim().trim_end_matches(';').trim();
    let rhs = if !python && s.contains("->") && !s.contains("<-") {
        s.split("->").next().unwrap_or("")
    } else if let Some(at) = s.find("<-").or_else(|| s.find(":=")) {
        &s[at + 2..]
    } else {
        // The first = outside any call: an assignment, as assigns() found it.
        let c: Vec<char> = s.chars().collect();
        let mut depth = 0i32;
        let mut cut = None;
        for i in 0..c.len() {
            match c[i] {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                '=' if depth <= 0 && c.get(i + 1) != Some(&'=') && (i == 0 || !matches!(c[i - 1], '=' | '!' | '<' | '>')) => {
                    cut = Some(c[..=i].iter().collect::<String>().len());
                    break;
                }
                _ => {}
            }
        }
        match cut {
            Some(at) => &s[at..],
            None => return false,
        }
    };
    let rhs = rhs.trim();
    // A tuple (saved = df.dropna(), df.sum()) keeps each part: not only a count.
    let mut depth = 0i32;
    for ch in rhs.chars() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => return false,
            _ => {}
        }
    }
    // The last step of a pipe, else the whole right-hand side.
    let last = rhs.rsplit("%>%").next().unwrap_or(rhs).rsplit("|>").next().unwrap_or(rhs).trim();
    if python && PY_INSPECT_TAILS.iter().any(|t| rhs.ends_with(t)) {
        return true;
    }
    if python && rhs.contains(".shape[") && rhs.ends_with(']') {
        return true;
    }
    // An outer call whose parentheses close at the end: f(…).
    let name: String = last.chars().take_while(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | ':')).collect();
    let after = last[name.len()..].trim_start();
    if name.is_empty() || !after.starts_with('(') || !after.ends_with(')') {
        return false;
    }
    let (mut depth, mut closes_at_end) = (0i32, false);
    for (i, ch) in after.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    closes_at_end = i == after.len() - 1;
                    break;
                }
            }
            _ => {}
        }
    }
    let func = name.rsplit("::").next().unwrap_or(&name);
    closes_at_end && if python { PY_INSPECT.contains(&func) } else { R_INSPECT.contains(&func) }
}

/// Whether a statement keeps what it computes: an assignment (<-, ->, =, :=, +=…, outside
/// any call's arguments, where = names an argument) or, in Python, inplace=True.
fn assigns(statement: &str, python: bool) -> bool {
    if python && statement.chars().filter(|c| !c.is_whitespace()).collect::<String>().contains("inplace=True") {
        return true;
    }
    if !python && (statement.contains("<-") || statement.contains("->") || statement.contains(":=")) {
        return true;
    }
    let c: Vec<char> = statement.chars().collect();
    let mut depth = 0i32;
    for i in 0..c.len() {
        match c[i] {
            '(' | '{' => depth += 1,
            ')' | '}' => depth -= 1,
            '=' if depth <= 0 => {
                let prev = if i > 0 { c[i - 1] } else { ' ' };
                let next = c.get(i + 1).copied().unwrap_or(' ');
                if next != '=' && !matches!(prev, '=' | '!' | '<' | '>') {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

// ----------------------------------------------------------------------- Python

/// Methods that write wherever they are called: df.to_csv(), fig.savefig(), path.unlink().
/// Not rename or replace or remove: pandas' rename, str.replace and list.remove are
/// everyday analysis.
const PY_METHODS: &[(Kind, &[&str])] = &[
    (Kind::Files, &["to_csv", "to_json", "to_parquet", "to_excel", "to_pickle", "to_feather", "to_hdf", "to_stata", "to_orc", "to_file",
                    "write_csv", "write_parquet", "write_ipc", "write_ipc_stream", "write_json", "write_ndjson", "write_excel",
                    "write_avro", "write_delta", "write_table", "write_dataset", "sink_parquet", "sink_csv", "sink_ipc", "sink_ndjson",
                    "savefig", "save", "savez", "savez_compressed", "savetxt", "tofile", "write_text", "write_bytes", "mkdir", "makedirs", "touch", "symlink_to", "hardlink_to", "dump", "write", "writelines"]),
    (Kind::Deletes, &["unlink", "rmdir"]),
    (Kind::Database, &["to_sql", "write_database"]),
    (Kind::Exports, &["to_clipboard"]),
];

/// Python's methods and functions that drop, invent or sample data: they count only in
/// a statement that keeps the result (an assignment, or inplace=True).
const PY_BIAS_METHODS: &[&str] = &["dropna", "fillna", "interpolate", "ffill", "bfill", "sample", "drop_nulls", "fill_null", "fill_nan",
                                   "fit_resample"];
const PY_BIAS_FUNCTIONS: &[&str] = &["SimpleImputer", "KNNImputer", "IterativeImputer", "SMOTE", "ADASYN", "RandomOverSampler",
                                     "RandomUnderSampler", "resample", "winsorize"];

/// Module functions, by their full dotted name.
const PY_FUNCTIONS: &[(Kind, &[&str])] = &[
    (Kind::Deletes, &["os.remove", "os.unlink", "os.rmdir", "os.removedirs", "shutil.rmtree"]),
    (Kind::Files, &["os.rename", "os.renames", "os.replace", "os.mkdir", "os.makedirs", "os.chmod", "os.chown", "os.symlink",
                    "os.link", "os.truncate", "os.utime"]),
    (Kind::System, &["os.system", "os.popen", "os.startfile", "os.fork", "os.posix_spawn", "os.posix_spawnp", "os.execl", "os.execle",
                     "os.execlp", "os.execlpe", "os.execv", "os.execve", "os.execvp", "os.execvpe", "os.spawnl", "os.spawnle",
                     "os.spawnlp", "os.spawnlpe", "os.spawnv", "os.spawnve", "os.spawnvp", "os.spawnvpe",
                     "asyncio.create_subprocess_exec", "asyncio.create_subprocess_shell",
                     "asyncio.subprocess.create_subprocess_exec", "asyncio.subprocess.create_subprocess_shell", "get_ipython"]),
    (Kind::Environment, &["os.chdir", "os.putenv", "os.unsetenv", "os.environ.update", "os.environ.pop", "os.environ.setdefault",
                          "os.environ.clear"]),
    (Kind::Database, &["sqlite3.connect", "create_engine"]),
    (Kind::Destroys, &["os.kill", "os._exit", "sys.exit", "exit", "quit"]),
    (Kind::Dynamic, &["exec", "eval", "compile", "__import__", "getattr"]),
];

/// Modules any call from which counts: subprocess.run, shutil.rmtree, requests.get.
const PY_MODULES: &[(Kind, &[&str])] = &[
    (Kind::Files, &["shutil"]),
    (Kind::System, &["subprocess", "sh", "plumbum", "pexpect", "pty"]),
    (Kind::Network, &["requests", "urllib", "httpx", "http", "socket", "aiohttp", "ftplib", "paramiko", "boto3", "botocore"]),
    (Kind::Exports, &["pyperclip", "smtplib", "yagmail"]),
    (Kind::Secrets, &["keyring"]),
    (Kind::Packages, &["pip"]),
    (Kind::Dynamic, &["importlib", "ctypes", "runpy"]),
];

/// IPython's magics that reach outside the session: %pip, %%bash, %cd, %%writefile…
const PY_MAGICS: &[(Kind, &[&str])] = &[
    (Kind::Packages, &["pip", "conda", "mamba", "uv"]),
    (Kind::System, &["sx", "system", "bash", "sh", "script"]),
    (Kind::Files, &["writefile", "save", "store"]),
    (Kind::Environment, &["cd", "env", "set_env"]),
    (Kind::Dynamic, &["run", "load_ext"]),
    (Kind::Destroys, &["reset"]),
];

/// Python's imports, as the names they give: `import os as o` makes o mean os, `from os
/// import remove` makes remove mean os.remove, and `from os import *` brings every os
/// function Corral knows by its bare name. Also the code with its import statements
/// blanked, so that importing a function isn't taken for calling it.
fn python_imports(text: &str) -> (Imports, String) {
    let mut aliases = Vec::new();
    let mut body = text.to_string();
    // Statements come in order: each import is looked for from where the last one ended,
    // and its place counted in characters from there, so a long request costs once.
    let (mut cursor, mut chars_before) = (0usize, 0usize);
    for statement in statements(text, true) {
        if !is_import(&statement) {
            continue;
        }
        // Where it is (in characters, as names_at counts), so a later import doesn't change
        // what an earlier call meant.
        let Some(found) = body[cursor..].find(statement.trim_start()) else { continue };
        let at_byte = cursor + found;
        // Committed with the cursor only once the import is read: one skipped keeps both.
        let at = chars_before + body[cursor..at_byte].chars().count();
        // An explicit line continuation joins the import's lines; any run of spaces, tabs
        // or newlines is one space (from os import\tremove is an import too).
        let joined: String = statement.replace("\\\n", " ").replace('\\', " ").split_whitespace().collect::<Vec<_>>().join(" ");
        let line = joined.trim();
        let (module, names) = if let Some(rest) = line.strip_prefix("import ") {
            (None, rest)
        } else if let Some(rest) = line.strip_prefix("from ") {
            match rest.split_once(" import ") {
                Some((m, n)) => (Some(m.trim()), n),
                None => continue,
            }
        } else {
            continue;
        };
        let names = names.trim().trim_start_matches('(').trim_end_matches(')');
        for item in names.split(',').map(str::trim).filter(|i| !i.is_empty()) {
            let item: String = item.split_whitespace().collect::<Vec<_>>().join(" ");
            let (name, alias) = match item.split_once(" as ") {
                Some((n, a)) => (n.trim(), Some(a.trim())),
                None => (item.as_str(), None),
            };
            match (module, name) {
                // A relative import (from . import x) is the project's own code.
                (Some(m), _) if m.starts_with('.') => {}
                // Each known function's first name after the module: remove, and environ for
                // os.environ.clear, which resolve() then reads as os.remove and os.environ.
                (Some(m), "*") => {
                    let prefix = format!("{m}.");
                    for (_, list) in PY_FUNCTIONS {
                        for full in list.iter().filter(|f| f.starts_with(&prefix)) {
                            let first = full[prefix.len()..].split('.').next().unwrap_or("");
                            let binding = (first.to_string(), format!("{m}.{first}"), at);
                            if !first.is_empty() && !aliases.contains(&binding) {
                                aliases.push(binding);
                            }
                        }
                    }
                }
                (Some(m), n) => aliases.push((alias.unwrap_or(n).to_string(), format!("{m}.{n}"), at)),
                // import a.b binds a (to the real module, even after an alias of that name);
                // import a.b as c binds c to a.b.
                (None, n) => match alias {
                    Some(a) => aliases.push((a.to_string(), n.to_string(), at)),
                    None => {
                        let top = n.split('.').next().unwrap_or(n);
                        aliases.push((top.to_string(), top.to_string(), at));
                    }
                },
            }
        }
        let blank: String = statement.trim_start().chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect();
        body.replace_range(at_byte..at_byte + statement.trim_start().len(), &blank);
        cursor = at_byte + blank.len();
        chars_before = at + blank.chars().count();
    }
    let mut by_name: std::collections::HashMap<String, Vec<(usize, String)>> = std::collections::HashMap::new();
    for (alias, full, at) in aliases {
        by_name.entry(alias).or_default().push((at, full));
    }
    (Imports(by_name), body)
}

/// Whether a Python statement imports: import or from, then a space or a line
/// continuation (import\ on its own line).
fn is_import(statement: &str) -> bool {
    let trimmed = statement.trim();
    let begins = |kw: &str| trimmed.strip_prefix(kw).is_some_and(|r| r.starts_with(|c: char| c.is_whitespace() || c == '\\'));
    begins("import") || begins("from")
}

/// The names imports give, each with where it was given and what it means, in order.
struct Imports(std::collections::HashMap<String, Vec<(usize, String)>>);

/// A name with its first part read through the imports made before it (`at`): o.remove
/// is os.remove after `import os as o`.
fn resolve(imports: &Imports, name: &str, at: usize) -> String {
    let (first, rest) = name.split_once('.').map_or((name, ""), |(f, r)| (f, r));
    // The last binding of that name made before `at`.
    let full = imports.0.get(first).and_then(|made| {
        let before = made.partition_point(|(where_, _)| *where_ < at);
        before.checked_sub(1).map(|i| &made[i].1)
    });
    match full {
        Some(full) if rest.is_empty() => full.clone(),
        Some(full) => format!("{full}.{rest}"),
        None => name.to_string(),
    }
}

/// The function PY_FUNCTIONS knows by this name, read through the imports: as it is
/// (os.remove, or a bare exec), or by the bare name the list keeps for a few imported
/// ones: builtins' (exec, eval, compile…) and sqlalchemy's create_engine. Not any last
/// part: re.compile is a regular expression, not code.
fn known_function(resolved: &str) -> Option<(Kind, String)> {
    let bare = resolved.strip_prefix("builtins.")
        .or_else(|| (resolved == "sqlalchemy.create_engine" || resolved == "sqlalchemy.engine.create_engine").then_some("create_engine"));
    for candidate in [Some(resolved), bare].into_iter().flatten() {
        if let Some((kind, _)) = PY_FUNCTIONS.iter().find(|(_, list)| list.contains(&candidate)) {
            return Some((*kind, candidate.to_string()));
        }
    }
    None
}

fn python_findings(code: &str) -> Findings {
    let read = read_code(code, true);
    let mut out = Findings::new();
    // Names as the imports make them (remove after `from os import remove` is os.remove),
    // and not in the import statements themselves.
    let (aliases, body) = python_imports(&read.text);
    for (written, call, at) in names_at(&body) {
        let name = resolve(&aliases, &written, at);
        let parts: Vec<&str> = name.split('.').collect();
        let last = *parts.last().unwrap_or(&"");
        // A known function, called or kept to call later (f = os.remove), as in R.
        if parts.len() > 1 || call {
            if let Some((kind, found)) = known_function(&name) {
                out.push((kind, found));
                continue;
            }
        }
        if call {
            if parts.len() > 1 {
                // df.to_csv() or df.to_json() with no destination returns the text: nothing is written.
                if (last == "to_csv" || last == "to_json") && !names_a_destination(&read.text, last) {
                    continue;
                }
                if let Some((kind, _)) = PY_METHODS.iter().find(|(_, list)| list.contains(&last)) {
                    out.push((*kind, format!(".{last}")));
                    continue;
                }
            }
            // os.exec* and os.spawn*: every variant.
            if parts.len() == 2 && parts[0] == "os" && (last.starts_with("exec") || last.starts_with("spawn")) {
                out.push((Kind::System, name.clone()));
                continue;
            }
        }
        if let Some((kind, _)) = PY_MODULES.iter().find(|(_, list)| list.contains(&parts[0])) {
            // urllib.parse only takes addresses apart and puts them together: unquote(), urlencode().
            if (parts.len() > 1 || call) && !parts.starts_with(&["urllib", "parse"]) {
                out.push((*kind, name.clone()));
            }
        }
    }
    // corral_sql() keeps its result in the session whether or not it's assigned: a sample there asks.
    if !sampled_sql_calls(&read, &[("corral_sql", 0, "query")]).is_empty() {
        out.push((Kind::Bias, "SAMPLE".into()));
    }
    // open(path, "w"): the mode is a short string of r, w, a, x, b, t and +.
    if opens_to_write(&read) {
        out.push((Kind::Files, "open(…, \"w\")".into()));
    }
    // os.environ["X"] = …
    if read.text.contains("os.environ[") && assigns_after(&read.text, "os.environ[") {
        out.push((Kind::Environment, "os.environ[…] =".into()));
    }
    for line in read.text.lines() {
        let l = line.trim_start();
        if let Some(rest) = l.strip_prefix('!') {
            let word = rest.split_whitespace().next().unwrap_or("");
            let kind = if matches!(word, "pip" | "pip3" | "uv" | "conda" | "mamba") { Kind::Packages } else { Kind::System };
            out.push((kind, format!("!{word}")));
        } else if let Some(rest) = l.strip_prefix('%') {
            let rest = rest.trim_start_matches('%');
            let word = rest.split_whitespace().next().unwrap_or("");
            if let Some((kind, _)) = PY_MAGICS.iter().find(|(_, list)| list.contains(&word)) {
                out.push((*kind, format!("%{word}")));
            }
        } else if let Some(rest) = l.strip_prefix("del ") {
            let what = rest.split([',', ';']).next().unwrap_or("").trim();
            out.push((Kind::Destroys, format!("del {what}")));
        }
    }
    if read.text.contains("globals().clear(") {
        out.push((Kind::Destroys, "globals().clear()".into()));
    }
    // Dropping, inventing or sampling data, in a statement that keeps the result.
    for statement in statements(&read.text, true).iter().filter(|s| assigns(s, true) && !only_counts(s, true)) {
        for (name, call) in names(statement) {
            let last = name.rsplit('.').next().unwrap_or(&name);
            if call && ((name.contains('.') && PY_BIAS_METHODS.contains(&last)) || PY_BIAS_FUNCTIONS.contains(&last)) {
                out.push((Kind::Bias, if name.contains('.') && PY_BIAS_METHODS.contains(&last) { format!(".{last}") } else { last.to_string() }));
            }
        }
    }
    // An environment variable whose name says it's a secret, or all of them at once.
    out.extend(secret_variables(&read, PYTHON_READS_VARIABLE, "os.environ").into_iter().map(|v| (Kind::Secrets, v)));
    let whole_env = names(&read.text).iter().any(|(n, call)| n == "os.environ" && !call)
        && read.text.match_indices("os.environ").any(|(i, _)| !read.text[i + "os.environ".len()..].starts_with(['[', '.']));
    if whole_env {
        out.push((Kind::Secrets, "os.environ".into()));
    }
    string_findings(&read.strings, &mut out);
    out
}

/// Whether some open( call has a write mode: one of the string literals among its
/// arguments is short and made of mode letters, with w, a, x or +.
fn opens_to_write(read: &Read) -> bool {
    let c: Vec<char> = read.text.chars().collect();
    let mut string_index = 0;
    let mut i = 0;
    while i < c.len() {
        if c[i] == '"' && i + 1 < c.len() && c[i + 1] == '"' {
            string_index += 1;
            i += 2;
            continue;
        }
        let at_open = c[i..].starts_with(&['o', 'p', 'e', 'n']) && !prev_is_ident(&c, i);
        if at_open {
            let mut j = i + 4;
            while j < c.len() && (c[j] == ' ' || c[j] == '\t') {
                j += 1;
            }
            if j < c.len() && c[j] == '(' {
                // Only the mode counts: the second argument, or mode=. The file's name
                // ('a', 'w.txt') is not a mode.
                let (mut depth, mut k, mut idx) = (0, j, string_index);
                let (mut arg, mut before) = (0usize, String::new());
                while k < c.len() {
                    match c[k] {
                        '(' | '[' | '{' => {
                            depth += 1;
                            if depth > 1 {
                                before.push(c[k]);
                            }
                        }
                        ')' | ']' | '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                            before.push(c[k]);
                        }
                        ',' if depth == 1 => {
                            arg += 1;
                            before.clear();
                        }
                        '"' if k + 1 < c.len() && c[k + 1] == '"' => {
                            let s = read.strings.get(idx).map(String::as_str).unwrap_or("");
                            let lead: String = before.chars().filter(|ch| !ch.is_whitespace()).collect();
                            let is_mode_arg = depth == 1 && ((arg == 1 && lead.is_empty()) || lead == "mode=");
                            let mode = !s.is_empty() && s.len() <= 3 && s.chars().all(|m| "rwabxt+".contains(m));
                            if is_mode_arg && mode && s.chars().any(|m| "wax+".contains(m)) {
                                return true;
                            }
                            idx += 1;
                            k += 2;
                            before.push_str("\"\"");
                            continue;
                        }
                        ch => before.push(ch),
                    }
                    k += 1;
                }
            }
        }
        i += 1;
    }
    false
}

/// Whether `at`[…] is followed by an assignment (= but not ==).
fn assigns_after(text: &str, at: &str) -> bool {
    text.match_indices(at).any(|(i, _)| {
        let rest = &text[i + at.len()..];
        let Some(close) = rest.find(']') else { return false };
        let after = rest[close + 1..].trim_start();
        after.starts_with('=') && !after.starts_with("==")
    })
}

/// Whether some .to_csv(…) or .to_json(…) call (`method`) names a destination: a first
/// argument given by position, or path_or_buf=. Without one, pandas returns the text.
fn names_a_destination(text: &str, method: &str) -> bool {
    text.match_indices(&format!(".{method}")).any(|(at, m)| {
        let rest = text[at + m.len()..].trim_start();
        let Some(args) = rest.strip_prefix('(') else { return false };
        let (mut depth, mut end) = (1i32, args.len());
        for (i, c) in args.char_indices() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let args = args[..end].trim();
        if args.is_empty() {
            return false;
        }
        let first = args.split(',').next().unwrap_or("").trim();
        let keyword = first.split_once('=').is_some_and(|(k, _)| k.trim().chars().all(|c| c.is_alphanumeric() || c == '_'));
        // None as the destination is the text too.
        let compact: String = args.chars().filter(|c| !c.is_whitespace()).collect();
        if keyword {
            compact.contains("path_or_buf=") && !compact.contains("path_or_buf=None")
        } else {
            first != "None"
        }
    })
}

// ----------------------------------------------------------------------- SQL

/// SQL statements that only read.
/// Not COMMIT, ROLLBACK, ABORT or END: with changes pending, they make them permanent or
/// throw them away, so they ask like any statement that changes data. BEGIN changes nothing.
const SQL_READS: &[&str] = &["SELECT", "WITH", "FROM", "SHOW", "DESCRIBE", "DESC", "SUMMARIZE", "EXPLAIN", "VALUES", "TABLE", "PIVOT",
                             "UNPIVOT", "BEGIN"];

/// Words that change data, files or settings when a statement starts with them, or
/// anywhere in a WITH or EXPLAIN.
const SQL_CHANGES: &[&str] = &["CREATE", "DROP", "DELETE", "UPDATE", "INSERT", "ALTER", "COPY", "ATTACH", "DETACH", "INSTALL", "LOAD",
                               "EXPORT", "IMPORT", "TRUNCATE", "MERGE"];

fn sql_findings(code: &str) -> Findings {
    let mut out = Findings::new();
    let (text, strings) = read_sql(code);
    for statement in text.split(';') {
        if let Some(word) = statement_change(statement, false) {
            out.push((Kind::Database, word));
        }
        if samples(statement) {
            out.push((Kind::Bias, "SAMPLE".into()));
        }
    }
    for s in &strings {
        if is_url(s) {
            out.push((Kind::Network, s.trim().to_string()));
        }
        // read_csv('~/.aws/credentials'), COPY t FROM '.env': reading credentials, as in R and Python.
        if is_secret_path(s) {
            out.push((Kind::Secrets, s.trim().to_string()));
        }
    }
    out
}

/// SQL with its comments out and its '…' strings set aside; "…" identifiers keep their
/// name.
fn read_sql(code: &str) -> (String, Vec<String>) {
    let c: Vec<char> = code.chars().collect();
    let (mut text, mut strings) = (String::new(), Vec::new());
    let mut i = 0;
    while i < c.len() {
        if c[i] == '-' && i + 1 < c.len() && c[i + 1] == '-' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c[i] == '/' && i + 1 < c.len() && c[i + 1] == '*' {
            i += 2;
            while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            text.push(' '); // SELECT/* note */1 is SELECT 1
            continue;
        }
        if c[i] == '\'' {
            let mut j = i + 1;
            let mut body = String::new();
            while j < c.len() {
                if c[j] == '\'' {
                    if j + 1 < c.len() && c[j + 1] == '\'' {
                        body.push('\'');
                        j += 2;
                        continue;
                    }
                    break;
                }
                body.push(c[j]);
                j += 1;
            }
            strings.push(body);
            text.push_str("''");
            i = j + 1;
            continue;
        }
        // A quoted identifier is a name, whatever it holds ("total; net"): a neutral word in
        // its place, so a ; or a keyword inside it never splits or changes the statement.
        if c[i] == '"' {
            let mut j = i + 1;
            while j < c.len() && c[j] != '"' {
                j += 1;
            }
            text.push_str("_quoted_");
            i = j + 1;
            continue;
        }
        text.push(c[i]);
        i += 1;
    }
    (text, strings)
}

/// Where in the code a call to one of `funcs` passes, as its first argument, SQL that takes
/// a sample: the call's offset in `read.text`. Strings there are blanked to "" in order,
/// so the call's query is the string its position counts to.
fn sampled_sql_calls(read: &Read, funcs: &[(&str, usize, &str)]) -> Vec<usize> {
    // Where each blanked string sits, once: its index is the string's.
    let placeholders: Vec<usize> = read.text.match_indices("\"\"").map(|(i, _)| i).collect();
    let query_at = |offset: usize| placeholders.binary_search(&offset).ok().and_then(|i| read.strings.get(i));
    let mut found = Vec::new();
    for &(func, position, named) in funcs {
        for (at, m) in read.text.match_indices(func) {
            if at > 0 && read.text[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                continue;
            }
            let rest = &read.text[at + m.len()..];
            let open = rest.len() - rest.trim_start().len();
            if !rest[open..].starts_with('(') {
                continue;
            }
            // The arguments at the call's top level: the query by its position or its name.
            let start = at + m.len() + open + 1;
            let (mut depth, mut arg, mut arg_start) = (0i32, 0usize, start);
            let mut query = None;
            for (i, ch) in read.text[start..].char_indices() {
                let i = start + i;
                match ch {
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' if depth > 0 => depth -= 1,
                    ',' | ')' if depth == 0 => {
                        let text = read.text[arg_start..i].trim();
                        let (name, value) = match text.split_once('=') {
                            Some((n, v)) if n.trim().chars().all(|c| c.is_alphanumeric() || c == '_') && !n.trim().is_empty() => (Some(n.trim()), v.trim()),
                            _ => (None, text),
                        };
                        let wanted = name.map_or(arg == position, |n| n == named);
                        // The value is the blanked string itself: its "" is the only one in the argument.
                        if wanted && value == "\"\"" {
                            query = read.text[arg_start..i].find("\"\"").and_then(|p| query_at(arg_start + p));
                        }
                        arg += 1;
                        arg_start = i + 1;
                        if ch == ')' {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if query.is_some_and(|q| samples(q)) {
                found.push(at);
            }
        }
    }
    found
}

/// Whether SQL takes a sample of the data: DuckDB's USING SAMPLE or TABLESAMPLE, as words.
fn samples(sql: &str) -> bool {
    let upper = read_sql(sql).0.to_ascii_uppercase();
    let words: Vec<&str> = upper.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    words.contains(&"TABLESAMPLE") || words.windows(2).any(|w| w == ["USING", "SAMPLE"])
}

/// The word that makes a SQL text change something, or None when it only reads.
/// `strict` is for a string inside R or Python code, which may be any text: it counts
/// only when it reads as SQL (DELETE FROM, CREATE TABLE, INSERT INTO, UPDATE x SET…).
fn sql_change(text: &str, strict: bool) -> Option<String> {
    let (stripped, _) = read_sql(text);
    stripped.split(';').find_map(|s| statement_change(s, strict))
}

fn statement_change(statement: &str, strict: bool) -> Option<String> {
    let words: Vec<String> = statement.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_uppercase()).collect();
    let first = words.first()?;
    let has = |w: &str| words.iter().any(|x| x == w);
    let next = |n: usize| words.get(n).map(String::as_str).unwrap_or("");
    const OBJECTS: &[&str] = &["TABLE", "VIEW", "SCHEMA", "INDEX", "SEQUENCE", "MACRO", "FUNCTION", "TYPE", "SECRET", "DATABASE", "OR",
                               "TEMP", "TEMPORARY", "UNIQUE", "PERSISTENT"];
    if strict {
        let reads_as_sql = match first.as_str() {
            "CREATE" | "DROP" | "ALTER" => OBJECTS.contains(&next(1)),
            "DELETE" => next(1) == "FROM",
            "INSERT" => matches!(next(1), "INTO" | "OR"),
            "UPDATE" => words.iter().take(5).any(|w| w == "SET"),
            "COPY" => has("TO") || has("FROM"),
            "ATTACH" | "DETACH" => words.len() >= 2,
            "INSTALL" | "LOAD" => (2..=4).contains(&words.len()),
            "FORCE" => next(1) == "INSTALL",
            "EXPORT" | "IMPORT" => next(1) == "DATABASE",
            "TRUNCATE" => next(1) == "TABLE" || words.len() == 2,
            "MERGE" => next(1) == "INTO",
            _ => false,
        };
        return reads_as_sql.then(|| copy_way(first, &words));
    }
    if SQL_CHANGES.contains(&first.as_str()) {
        return Some(copy_way(first, &words));
    }
    if matches!(first.as_str(), "WITH" | "EXPLAIN") {
        return words.iter().find(|w| SQL_CHANGES.contains(&w.as_str())).map(|w| copy_way(w, &words));
    }
    if SQL_READS.contains(&first.as_str()) {
        return None;
    }
    // Anything else (SET, PRAGMA, CALL, USE, CHECKPOINT…) changes a setting or the database.
    Some(first.clone())
}

/// The statement's word, told apart where it matters: COPY says which way it goes
/// (writing a file asks, loading one doesn't), and a CREATE or INSERT that replaces a
/// table or updates rows says so, since those ask like DROP and UPDATE.
fn copy_way(first: &str, words: &[String]) -> String {
    let has = |w: &str| words.iter().any(|x| x == w);
    // ON CONFLICT (id) DO UPDATE: a conflict target may come between.
    let updates_on_conflict = words.windows(2).any(|w| w == ["ON", "CONFLICT"]) && words.windows(2).any(|w| w == ["DO", "UPDATE"]);
    match first {
        "COPY" if has("TO") => "COPY … TO".into(),
        "COPY" => "COPY … FROM".into(),
        "CREATE" if words.windows(3).any(|w| w == ["CREATE", "OR", "REPLACE"]) && has("TABLE") => "CREATE OR REPLACE TABLE".into(),
        "INSERT" if words.windows(3).any(|w| w == ["INSERT", "OR", "REPLACE"]) => "INSERT OR REPLACE".into(),
        "INSERT" if updates_on_conflict => "INSERT … ON CONFLICT DO UPDATE".into(),
        // WHEN MATCHED THEN DELETE: it deletes rows, so it asks every time (SQL_ASKS_EVERY_TIME).
        "MERGE" if has("DELETE") => "MERGE … DELETE".into(),
        _ => first.to_string(),
    }
}

// ----------------------------------------------------------------------- looking only

/// Calls that only look at data, or load a package: what an agent runs to see what is
/// there, not to answer. A table or a summary of a whole column describes the data; with
/// a condition in it, it is an answer (the operators say so).
const R_LOOK: &[&str] = &["head", "tail", "str", "glimpse", "names", "colnames", "rownames", "dim", "nrow", "ncol", "NROW", "NCOL",
                          "length", "class", "typeof", "mode", "summary", "print", "View", "ls", "exists", "levels", "nlevels",
                          "unique", "table", "count", "skim", "describe", "sessionInfo", "search", "library", "require",
                          "requireNamespace", "suppressPackageStartupMessages", "getwd", "list.files", "dir", "file.exists",
                          "is.na", "anyNA", "c", "invisible", "cat", "options", "object.size"];
/// Functions that read data from a file, and what names one: `d <- read.csv(file.path(…))`.
const R_READ: &[&str] = &["read.csv", "read.csv2", "read.table", "read.delim", "read.delim2", "read_csv", "read_csv2", "read_tsv",
                          "read_delim", "fread", "readRDS", "read_rds", "read_parquet", "read_feather", "read_ipc_file",
                          "read_excel", "read_xlsx", "read_xls", "read_sav", "read_dta", "read_sas", "read_por", "read_json",
                          "fromJSON", "vroom", "open_dataset", "st_read", "file.path", "here", "c", "list", "path"];
const PY_LOOK: &[&str] = &["print", "len", "type", "repr", "display", "head", "tail", "info", "describe", "value_counts", "unique",
                           "nunique", "isna", "isnull", "notna", "memory_usage", "to_string", "glimpse", "list", "set_option",
                           "keys", "sorted", "dir", "exists"];
const PY_READ: &[&str] = &["read_csv", "read_parquet", "read_excel", "read_json", "read_feather", "read_table", "read_stata",
                           "read_spss", "read_sas", "read_ipc", "read_fwf", "read_pickle", "scan_csv", "scan_parquet", "Path", "join",
                           "str"];
const PY_BLOCK_WORDS: &[&str] = &["for", "while", "if", "elif", "else", "def", "class", "with", "try", "except", "lambda", "return",
                                  "del", "global", "async", "await"];

/// Whether a block of code only looks at data or loads it: each statement shows something
/// (head, names, str, a table of a whole column, df.info()…), loads a package, or reads a
/// file into a name. A turn made only of these makes no decision an answer rests on
/// (crate::turn), so it isn't reviewed. Anything else, a condition, arithmetic, a pipe
/// into a call that isn't one of these, a change to a column, isn't looking.
pub(crate) fn only_looks(engine: &str, code: &str) -> bool {
    match engine {
        "sql" => sql_only_looks(code),
        "python" => {
            let read = read_code(code, true);
            statements(&read.text, true).iter().all(|s| statement_looks(s, true))
        }
        _ => {
            let read = read_code(code, false);
            statements(&read.text, false).iter().all(|s| statement_looks(s, false))
        }
    }
}

/// One statement (its strings set aside, as read_code leaves them) that only looks.
fn statement_looks(statement: &str, python: bool) -> bool {
    let s = statement.trim().trim_end_matches(';').trim();
    if s.is_empty() || (python && (s.starts_with("import ") || (s.starts_with("from ") && s.contains(" import ")))) {
        return true;
    }
    let first = s.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("");
    if python && PY_BLOCK_WORDS.contains(&first) {
        return false;
    }
    if !assigns(s, python) {
        return looks(s, python, if python { PY_LOOK } else { R_LOOK });
    }
    // An assignment to a plain name, of what is read from a file or of what looking gives.
    let (lhs, rhs) = if !python && s.contains("<-") && !s.contains("<<-") {
        s.split_once("<-").unwrap_or((s, ""))
    } else if !s.contains("<-") && !s.contains("->") && !s.contains(":=") {
        split_at_assignment(s).unwrap_or((s, ""))
    } else {
        return false;
    };
    let plain = |n: &str| {
        let n = n.trim();
        !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_' || (c == '.' && !python))
            && !n.starts_with(|c: char| c.is_ascii_digit())
    };
    if !plain(lhs) || rhs.trim().is_empty() {
        return false;
    }
    let rhs = rhs.trim();
    // Python joins a path with /: let it through in a read, not in arithmetic.
    let read_text: String = if python { path_joins(rhs) } else { rhs.to_string() };
    let calls = called(&read_text, python);
    let reads = calls.first().is_some_and(|f| (if python { PY_READ } else { R_READ }).contains(&f.as_str()) && f != "c");
    (reads && looks(&read_text, python, if python { PY_READ } else { R_READ }))
        || looks(rhs, python, if python { PY_LOOK } else { R_LOOK })
}

/// Python code with each / that joins a path made a comma: a chain of / at one depth,
/// with only operands between them, joins a path when one of its / is next to a string
/// (read_code leaves "") or a Path(…) call, as in Path("data") / region / "x.csv" or
/// root / pathlib.Path("x.csv"). Any other / is arithmetic, cases / pop, and stays.
fn path_joins(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let mut chains: Vec<Vec<usize>> = Vec::new();
    // The chain being built at each depth of brackets, and the depth of each /.
    let mut open: Vec<Option<usize>> = vec![None];
    let mut depth_of: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for (i, &ch) in c.iter().enumerate() {
        let d = open.len() - 1;
        if ch == '/' {
            depth_of.insert(i, d);
        }
        match ch {
            '(' | '[' | '{' => open.push(None),
            ')' | ']' | '}' => {
                if open.len() > 1 {
                    open.pop();
                }
            }
            // Floor division is arithmetic, and ends the chain.
            '/' if c.get(i + 1) == Some(&'/') || (i > 0 && c[i - 1] == '/') => open[d] = None,
            '/' => match open[d] {
                Some(k) => chains[k].push(i),
                None => {
                    chains.push(vec![i]);
                    open[d] = Some(chains.len() - 1);
                }
            },
            ',' | '+' | '-' | '*' | '%' | '=' | '<' | '>' | '&' | '|' | '^' | '~' | ':' | ';' | '@' => open[d] = None,
            _ => {}
        }
    }
    let mut joined: std::collections::HashSet<usize> = chains.iter()
        .filter(|chain| chain.iter().any(|&i| joins_a_path(&c, i))).flatten().copied().collect();
    // A / next to a bare group, (Path("data") / region) / name, joins a path when the group
    // does at its own depth; a group's arithmetic, Path("d") / (a / b), stays.
    let group_joins = |joined: &std::collections::HashSet<usize>, i: usize| {
        let d = depth_of[&i];
        let inside = |from: usize, to: usize| joined.iter().any(|&j| j > from && j < to && depth_of[&j] == d + 1);
        let before = (0..i).rev().find(|&k| !c[k].is_whitespace()).filter(|&k| c[k] == ')');
        let after = (i + 1..c.len()).find(|&k| !c[k].is_whitespace()).filter(|&k| c[k] == '(');
        before.and_then(|close| matching(&c, close, false).map(|o| (o, close))).filter(|&(o, _)| bare(&c, o)).is_some_and(|(o, close)| inside(o, close))
            || after.and_then(|o| matching(&c, o, true).map(|close| (o, close))).is_some_and(|(o, close)| inside(o, close))
    };
    loop {
        let more: Vec<usize> = chains.iter().filter(|chain| !chain.iter().all(|i| joined.contains(i)))
            .filter(|chain| chain.iter().any(|&i| group_joins(&joined, i))).flatten().copied().collect();
        if more.is_empty() {
            break;
        }
        joined.extend(more);
    }
    c.iter().enumerate().map(|(i, &ch)| if joined.contains(&i) { ',' } else { ch }).collect()
}

/// The bracket that matches the one at `at`: forward from an opening one, back from a
/// closing one.
fn matching(c: &[char], at: usize, forward: bool) -> Option<usize> {
    let mut depth = 0i32;
    let step = |ch: char| match ch { '(' | '[' | '{' => 1, ')' | ']' | '}' => -1, _ => 0 };
    let order: Box<dyn Iterator<Item = usize>> = if forward { Box::new(at..c.len()) } else { Box::new((0..=at).rev()) };
    for k in order {
        depth += step(c[k]) * if forward { 1 } else { -1 };
        if depth == 0 {
            return Some(k);
        }
    }
    None
}

/// Whether the bracket at `open` starts a bare group, not a call or an index.
fn bare(c: &[char], open: usize) -> bool {
    c[open] == '(' && (0..open).rev().find(|&k| !c[k].is_whitespace()).is_none_or(|k| !(c[k].is_alphanumeric() || c[k] == '_' || c[k] == ')' || c[k] == ']'))
}

/// Whether the / at `i` has a string or a Path(…) call next to it, on either side.
fn joins_a_path(c: &[char], i: usize) -> bool {
    let is_path = |name: &str| name == "Path" || name.ends_with(".Path");
    let ident = |ch: &char| ch.is_alphanumeric() || *ch == '_' || *ch == '.';
    let before = (0..i).rev().find(|&k| !c[k].is_whitespace());
    let after = (i + 1..c.len()).find(|&k| !c[k].is_whitespace());
    // A call that ends just before: its name is the one before its opening bracket.
    let call_before = before.filter(|&k| c[k] == ')').and_then(|close| {
        let mut depth = 0i32;
        (0..=close).rev().find(|&k| {
            match c[k] {
                ')' => depth += 1,
                '(' => depth -= 1,
                _ => {}
            }
            depth == 0
        })
    }).map(|k| c[..k].iter().rev().take_while(|ch| ident(ch)).collect::<Vec<_>>().into_iter().rev().collect::<String>());
    let name_after: Option<String> = after.map(|k| c[k..].iter().take_while(|ch| ident(ch)).collect());
    let call_after = after.zip(name_after.as_ref()).is_some_and(|(k, n)| !n.is_empty() && c.get(k + n.chars().count()) == Some(&'(') && is_path(n));
    before.is_some_and(|k| c[k] == '"') || call_before.is_some_and(|n| is_path(&n))
        || after.is_some_and(|k| c[k] == '"') || call_after
}

/// The statement split at its assignment's =, outside any call's arguments.
fn split_at_assignment(s: &str) -> Option<(&str, &str)> {
    let c: Vec<(usize, char)> = s.char_indices().collect();
    let mut depth = 0i32;
    for (k, &(i, ch)) in c.iter().enumerate() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '=' if depth <= 0 => {
                let prev = if k > 0 { c[k - 1].1 } else { ' ' };
                let next = c.get(k + 1).map(|x| x.1).unwrap_or(' ');
                if next != '=' && !matches!(prev, '=' | '!' | '<' | '>' | '+' | '-' | '*' | '/' | '%' | '&' | '|' | '^' | ':') {
                    return Some((&s[..i], &s[i + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// The functions a piece of code calls, by their own name (`dplyr::count` is count,
/// `df.head` is head).
fn called(text: &str, python: bool) -> Vec<String> {
    names(text).into_iter().filter(|(_, call)| *call).map(|(n, _)| {
        let n = n.rsplit("::").next().unwrap_or(&n).to_string();
        if python { n.rsplit('.').next().unwrap_or(&n).to_string() } else { n }
    }).collect()
}

/// Whether code only calls what `allowed` names, through pipes at most, with no
/// condition, arithmetic or index by anything but names and numbers.
fn looks(text: &str, python: bool, allowed: &[&str]) -> bool {
    let mut t = text.replace("%>%", ",").replace("|>", ",");
    if python {
        t = t.replace(".isna().sum()", ".isna()").replace(".isnull().sum()", ".isnull()");
    }
    // An index by names or numbers ([""], [1:5, ], [["a", "b"]]) only picks what to show.
    let mut kept = String::new();
    let c: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '[' {
            let mut depth = 0;
            let mut j = i;
            while j < c.len() {
                match c[j] {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let inner: String = c[i + 1..j.min(c.len())].iter().collect();
            if j < c.len() && inner.chars().all(|ch| matches!(ch, '"' | ',' | ':' | ' ' | '[' | ']') || ch.is_ascii_digit()) {
                i = j + 1;
                continue;
            }
            return false;
        }
        kept.push(c[i]);
        i += 1;
    }
    if kept.contains("==") || kept.chars().any(|ch| matches!(ch, '<' | '>' | '!' | '&' | '|' | '~' | '*' | '+' | '^' | '%' | '/' | '-' | '@' | '{')) {
        return false;
    }
    called(&kept, python).iter().all(|f| allowed.contains(&f.as_str()))
}

/// SQL that only looks: DESCRIBE, SHOW, SUMMARIZE, PRAGMA, or a SELECT of a table's columns
/// as they are (`SELECT * FROM t LIMIT 10`, `SELECT count(*) FROM t`), with no condition,
/// join, grouping or computed column.
fn sql_only_looks(code: &str) -> bool {
    let (text, _) = read_sql(code);
    text.split(';').map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()).filter(|s| !s.is_empty()).all(|s| {
        let first = s.split(' ').next().unwrap_or("");
        if matches!(first, "describe" | "show" | "summarize" | "pragma") {
            return true;
        }
        let s = s.replace("count(*)", "n");
        let padded = format!(" {s} ");
        // The top rows by a column answer a question: the five regions with the most cases.
        let ranks = padded.contains(" order by ") && padded.contains(" limit ");
        first == "select" && !s.contains('(') && !s.chars().any(|c| matches!(c, '<' | '>' | '=' | '+' | '-' | '/' | '|' | '%'))
            && ![" where ", " join ", " group ", " having ", " union ", " qualify ", " window ", " using ", " sample ", " case "]
                .iter().any(|w| padded.contains(w))
            && !ranks
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole paths a request writes out, in each language; one it completes as it runs is
    /// the folder it is in. Not a relative path, an address or a comment.
    #[test]
    fn the_whole_paths_in_a_request_are_named() {
        let named = |code: &str, lang: &str| whole_paths(code, lang).into_iter().map(|(p, deep)| (p.display().to_string(), deep)).collect::<Vec<_>>();
        let home = crate::env::home();
        assert_eq!(named("write.csv(d, \"/mnt/c/t.csv\")\nread.csv('data/a.csv') # '/old.csv'\nx <- 'https://a.b/c'\ny <- '//x'", "r"), [("/mnt/c/t.csv".to_string(), true)]);
        assert_eq!(named("ggsave(sprintf('/s/fits/p_%d.png', i)); saveRDS(m, '~/m.rds'); ggsave(sprintf('~/fit_%d.png', i))", "r"),
                   [("/s/fits/".to_string(), false), (home.join("m.rds").display().to_string(), true), (home.join("").display().to_string(), false)]);
        assert_eq!(named("df.to_csv(f'/s/{year}/t.csv')", "python"), [("/s/".to_string(), false)]);
        // As written: what .. means depends on where a link before it goes.
        assert_eq!(named("x <- '/data/current/../t.csv'", "r"), [("/data/current/../t.csv".to_string(), true)]);
        assert_eq!(named("COPY t TO '/s/t.parquet' -- '/no'", "sql"), [("/s/t.parquet".to_string(), true)]);
    }

    #[test]
    fn the_code_files_a_block_loads_are_named() {
        let (files, modules) = code_files_named("source(\"functions/a.R\")\nq <- read_query(\"sql/b.sql\", dias = 7)\nsys.source(f)\nx <- \"notes.txt\"\n# source(\"old.R\")\n", "r");
        assert_eq!(files, ["functions/a.R", "sql/b.sql"]);
        assert!(modules.is_empty());
        let py = "import helpers, numpy as np\nfrom utils.clean import tidy\nfrom . import local\nrunpy.run_path(\"steps.py\")\nq = open(f\"{year}.sql\").read()\n";
        let (files, modules) = code_files_named(py, "python");
        assert_eq!(files, ["steps.py"]);
        assert_eq!(modules, ["helpers", "numpy", "utils.clean", "utils.clean.tidy"]);
        // Continued with a backslash or in parentheses; a module of a package by its name.
        let (_, modules) = code_files_named("import helpers, \\\n    cleaning\nfrom utils import (\n    clean,\n    tidy as t,\n)\nfrom pkg import *\n", "python");
        assert_eq!(modules, ["helpers", "cleaning", "utils", "utils.clean", "utils.tidy", "pkg"]);
        assert_eq!(code_files_named("SELECT * FROM 'a.sql'", "sql"), (Vec::new(), Vec::new()));
    }

    /// Looking at data, loading a package or reading a file into a name is all a block may
    /// do to count as looking; a condition, arithmetic, a pipe into another call, a change
    /// to a column or a computed answer isn't.
    #[test]
    fn looking_is_showing_loading_and_reading() {
        for code in ["head(d)\nstr(d)\nnames(d); nrow(d)", "library(dplyr)\nd <- read.csv(file.path('data', 'raw.csv'))", "summary(d$age)",
                     "table(d$region)", "d %>% glimpse()", "d[1:5, ]", "d[[\"age\"]]", "x", "n <- nrow(d)", "# only a comment",
                     "print(head(d, n = 10))", "d |> count(region)", "options(width = 200)", "d2 <- d"] {
            assert!(only_looks("r", code), "{code}");
        }
        for code in ["adults <- subset(d, age > 18)", "mean(d$x)", "d[d$age > 18, ]", "nrow(a) / nrow(b)", "d$z <- 1",
                     "table(d$age >= 18)", "d %>% filter(age > 18)", "fit <- lm(y ~ x, d)", "d <- merge(a, b)", "x <- 1 + 1",
                     "aggregate(h ~ region, d, mean)", "d <- read.csv('x.csv')[-1, ]", "head(d, -5)", "for (i in 1:3) print(i)",
                     "write.csv(d, 'out.csv')"] {
            assert!(!only_looks("r", code), "{code}");
        }
        for code in ["import pandas as pd\ndf = pd.read_csv(Path('data') / 'x.csv')", "df.head()\ndf.info()\nprint(df.shape)",
                     "df['age'].describe()", "df.isna().sum()", "df.columns", "df['region'].value_counts()", "len(df)"] {
            assert!(only_looks("python", code), "{code}");
        }
        for code in ["import pandas as pd\ndf = pd.read_csv(DATA / 'x.csv')", "df = pd.read_parquet(str(Path(root) / 'data' / 'x.parquet'))",
                     "df = pd.read_csv(pathlib.Path('d') / name)", "df = pd.read_csv(root / pathlib.Path('cases.csv'))",
                     "df = pd.read_csv(Path('data') / region / filename)", "df = pd.read_csv(base / region / 'x.csv')",
                     "df = pd.read_csv((Path('data') / region) / filename)", "df = pd.read_csv(base / (region / 'x.csv'))"] {
            assert!(only_looks("python", code), "{code}");
        }
        for code in ["df = df[df.age > 18]", "df['age'].mean()", "df.groupby('region').size()", "df['x'] = 1", "share = a / len(df)",
                     "for c in df.columns:\n    print(c)", "df = df.dropna()", "df.to_csv('out.csv')", "df.sample(5)",
                     "ratio = str(cases / pop)", "p = Path(cases / pop)", "x = str(a) / b", "r = str(a / b / c)",
                     "x = str(Path('d') / (a / b))", "x = str(a // b)", "x = str((a / b) / c)", "x = str(f(Path('d') / a) / b)"] {
            assert!(!only_looks("python", code), "{code}");
        }
        for code in ["DESCRIBE patients", "SELECT * FROM patients LIMIT 10", "select count(*) from patients;", "SHOW TABLES"] {
            assert!(only_looks("sql", code), "{code}");
        }
        assert!(only_looks("sql", "SELECT * FROM patients ORDER BY id"));
        for code in ["SELECT * FROM patients WHERE age > 18", "SELECT region, count(*) FROM p GROUP BY region", "SELECT avg(age) FROM p",
                     "SELECT a.* FROM a JOIN b USING (id)", "DELETE FROM p", "SELECT region, rate FROM summary ORDER BY rate DESC LIMIT 5"] {
            assert!(!only_looks("sql", code), "{code}");
        }
    }

    fn kinds(code: &str, lang: &str) -> Vec<Kind> {
        let found = match lang {
            "sql" => sql_findings(code),
            "python" => python_findings(code),
            _ => r_findings(code),
        };
        let mut k: Vec<Kind> = found.into_iter().map(|(k, _)| k).collect();
        k.dedup();
        k
    }

    /// What people read about balanced (the notice of `corral profile balanced`, `corral
    /// context`, the notice of `corral config agents balanced`) names what asks() asks
    /// about, in either language: the steps it only notes aren't among them.
    #[test]
    fn balanced_is_described_by_what_it_asks() {
        let (_, harness) = crate::theme::meaning_of("agents", "balanced").unwrap();
        for text in [crate::profile::meaning("balanced"), crate::context::access_words("balanced"), harness.as_str()] {
            for noted in ["writes files", "write files", "working folder", "removes objects", "remove objects", "sample",
                          "SQL that isn't a query", "escribe archivos", "escriben archivos", "carpeta de trabajo", "borra objetos",
                          "borran objetos", "muestrea", "SQL que no es una consulta"] {
                assert!(!text.contains(noted), "{noted:?} in: {text}");
            }
            // SQL asks when it changes existing data (UPDATE, COMMIT), not when it adds rows or
            // only reads a file.
            assert!(text.contains("SQL that changes or deletes existing data") || text.contains("SQL que cambia o borra datos existentes"), "{text}");
            assert!(!text.contains("reaches files") && !text.contains("llega a archivos"), "{text}");
            // LOAD asks like INSTALL.
            assert!(text.contains("installs or loads an extension") || text.contains("instala o carga una extensión"), "{text}");
            // How it finds them, and so what gets past: what you choose by should say where it ends.
            assert!(text.contains("names of the calls") || text.contains("nombre de las llamadas"), "{text}");
        }
        // The steps the descriptions leave out are the ones asks() only notes.
        assert!(!asks(Kind::Files, "write.csv") && !asks(Kind::Environment, "setwd") && !asks(Kind::Bias, "sample_n"));
        assert!(!asks(Kind::Destroys, "rm") && !asks(Kind::Database, "CREATE") && !asks(Kind::Dynamic, "do.call"));
        assert!(asks(Kind::Deletes, "unlink") && asks(Kind::Destroys, "q") && asks(Kind::Database, "DELETE"));
        assert!(asks(Kind::Database, "UPDATE") && asks(Kind::Database, "COMMIT") && asks(Kind::Database, "COPY … TO"));
        assert!(!asks(Kind::Database, "INSERT") && !asks(Kind::Database, "COPY … FROM"));
        assert!(kinds("SELECT * FROM read_csv('payroll.csv')", "sql").is_empty());
        // The SQL the profiles page lists as asking (#balanced), and as only noted (#noted).
        for q in ["DROP TABLE t", "DELETE FROM t", "UPDATE t SET x = 1", "ALTER TABLE t ADD COLUMN y INTEGER", "TRUNCATE t",
                  "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN UPDATE SET x = s.x", "CREATE OR REPLACE TABLE t AS SELECT 1",
                  "INSERT OR REPLACE INTO t VALUES (1)", "INSERT INTO t VALUES (1) ON CONFLICT DO UPDATE SET x = 1", "COMMIT", "ROLLBACK",
                  "COPY t TO 'out.csv'", "EXPORT DATABASE 'backup'", "IMPORT DATABASE 'backup'", "ATTACH 'other.duckdb'",
                  "INSTALL spatial", "LOAD spatial", "CALL dbgen(sf = 1)"] {
            assert!(!judge(q, "sql", Place::default()).0.is_empty(), "{q} should ask");
        }
        for q in ["CREATE TABLE t AS SELECT 1", "INSERT INTO t VALUES (1)", "COPY t FROM 'in.csv'", "SET threads = 2", "BEGIN",
                  "DETACH other", "SELECT * FROM t USING SAMPLE 10%"] {
            assert!(judge(q, "sql", Place::default()).0.is_empty(), "{q} shouldn't ask");
        }
    }

    #[test]
    fn everyday_r_runs_without_asking() {
        for code in [
            "library(dplyr)\nsales <- read.csv(\"data/sales.csv\")\ncount(sales, region, wt = amount)",
            "fit <- lm(amount ~ region + product, sales)\nsummary(fit)$r.squared",
            "x <- x %>% mutate(y = log(z)) %>% filter(!is.na(y))",
            "ggplot(df, aes(x, y)) + geom_point() + labs(title = \"Update the plan\")",
            "# writeLines(x, 'f.txt') is commented out\nmean(x)",
            "cat(\"total:\", n, \"\\n\")",
            "df$source <- 'web'; url_col <- df$url; get_ids <- function(d) d$id",
            "rlang::eval_tidy(expr, data)",
            "corral_sql(\"SELECT region, sum(amount) FROM sales GROUP BY 1\")",
        ] {
            assert!(r_findings(code).is_empty(), "{code}: {:?}", r_findings(code));
        }
    }

    #[test]
    fn risky_r_asks() {
        assert_eq!(kinds("write.csv(df, \"out.csv\")", "r"), [Kind::Files]);
        assert_eq!(kinds("readr::write_csv(df, 'out.csv')", "r"), [Kind::Files]);
        assert_eq!(kinds("cat(x, file = \"log.txt\")", "r"), [Kind::Files]);
        assert_eq!(kinds("sapply(list.files(), unlink)", "r"), [Kind::Deletes]);
        assert_eq!(kinds("system(\"ls\")", "r"), [Kind::System]);
        assert_eq!(kinds("processx::run(\"ls\")", "r"), [Kind::System]);
        assert_eq!(kinds("x <- read.csv(\"https://example.org/a.csv\")", "r"), [Kind::Network]);
        assert_eq!(kinds("install.packages(\"glue\")", "r"), [Kind::Packages]);
        assert_eq!(kinds("pak::pak(\"glue\")", "r"), [Kind::Packages]);
        assert_eq!(kinds("setwd(\"/tmp\")", "r"), [Kind::Environment]);
        assert_eq!(kinds("eval(parse(text = s))", "r"), [Kind::Dynamic]);
        // Reading code isn't running it: a syntax check asks for nothing.
        assert!(kinds("invisible(parse(\"functions/a.R\")); cat(\"OK\\n\")", "r").is_empty());
        assert_eq!(kinds("source(exprs = str2expression(s))", "r"), [Kind::Dynamic]);
        assert_eq!(kinds("eval.parent(parse(\"rules.R\"))", "r"), [Kind::Dynamic]);
        assert_eq!(kinds("do.call(\"unlink\", list(f))", "r"), [Kind::Dynamic]);
        assert_eq!(kinds("rm(list = ls())", "r"), [Kind::Destroys]);
        assert_eq!(kinds("q(save = \"no\")", "r"), [Kind::Destroys]);
        assert_eq!(kinds("DBI::dbExecute(con, \"DELETE FROM t\")", "r"), [Kind::Database]);
        assert_eq!(kinds("corral_sql(\"CREATE TABLE t AS SELECT 1\")", "r"), [Kind::Database]);
        // A raw string's contents are a string too.
        assert!(r_findings("x <- r\"(C:\\path\\system(x))\"").is_empty());
    }

    #[test]
    fn everyday_python_runs_without_asking() {
        for code in [
            "import pandas as pd\ndf = pd.read_csv('data/sales.csv')\ndf.groupby('region').amount.sum()",
            "df = df.rename(columns={'a': 'b'})\ns = s.str.replace('x', 'y')\nitems.remove(3)",
            "with open('data.txt') as f:\n    rows = f.readlines()",
            "print(df.to_markdown())\njson.dumps(d)",
            "import os\npath = os.path.join(base, 'x.csv')",
            "fig, ax = plt.subplots(); ax.plot(x, y)  # then fig.savefig('a.png')",
            "title = \"Delete the outliers first\"",
        ] {
            assert!(python_findings(code).is_empty(), "{code}: {:?}", python_findings(code));
        }
    }

    #[test]
    fn risky_python_asks() {
        assert_eq!(kinds("df.to_csv('out.csv')", "python"), [Kind::Files]);
        assert_eq!(kinds("fig.savefig('a.png')", "python"), [Kind::Files]);
        assert_eq!(kinds("with open('out.txt', 'w') as f:\n    f.write(s)", "python"), [Kind::Files]);
        assert_eq!(kinds("open(p, mode='a')", "python"), [Kind::Files]);
        assert_eq!(kinds("shutil.rmtree('build')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("shutil.copy('a.csv', 'b.csv')", "python"), [Kind::Files]);
        assert_eq!(kinds("subprocess.run(['ls'])", "python"), [Kind::System]);
        assert_eq!(kinds("os.system('ls')", "python"), [Kind::System]);
        assert_eq!(kinds("!ls -la", "python"), [Kind::System]);
        assert_eq!(kinds("%pip install glue", "python"), [Kind::Packages]);
        assert_eq!(kinds("requests.get(u)", "python"), [Kind::Network]);
        assert_eq!(kinds("import urllib.request\nurllib.request.urlopen(u)", "python"), [Kind::Network]);
        // Taking an address apart reaches nothing.
        assert!(kinds("import urllib.parse\nname = urllib.parse.unquote(s)", "python").is_empty());
        assert!(kinds("from urllib.parse import urlencode, urlparse\nq = urlencode({'a': 1})\nh = urlparse(u).netloc", "python").is_empty());
        assert_eq!(kinds("pd.read_csv(\"https://example.org/a.csv\")", "python"), [Kind::Network]);
        assert_eq!(kinds("os.chdir('/tmp')", "python"), [Kind::Environment]);
        assert_eq!(kinds("os.environ['X'] = '1'", "python"), [Kind::Environment]);
        assert_eq!(kinds("exec(code)", "python"), [Kind::Dynamic]);
        assert_eq!(kinds("getattr(os, 'remove')(p)", "python"), [Kind::Dynamic]);
        assert_eq!(kinds("del df", "python"), [Kind::Destroys]);
        assert_eq!(kinds("df.to_sql('t', con)", "python"), [Kind::Database]);
        assert_eq!(kinds("duckdb.sql(\"DROP TABLE t\")", "python"), [Kind::Database]);
    }

    #[test]
    fn sql_asks_for_anything_but_a_query() {
        for q in ["SELECT * FROM sales", "with t as (select 1) select * from t", "FROM sales LIMIT 5", "SUMMARIZE sales",
                  "DESCRIBE sales", "select 'DROP TABLE x' as s", "-- DELETE FROM t\nSELECT 1"] {
            assert!(sql_findings(q).is_empty(), "{q}: {:?}", sql_findings(q));
        }
        for (q, word) in [("CREATE TABLE t AS SELECT 1", "CREATE"), ("drop table t", "DROP"), ("DELETE FROM t", "DELETE"),
                          ("COPY t TO 'out.csv'", "COPY … TO"), ("COPY t FROM 'in.csv'", "COPY … FROM"), ("INSTALL httpfs", "INSTALL"), ("SET threads = 2", "SET"),
                          ("WITH x AS (SELECT 1) INSERT INTO t SELECT * FROM x", "INSERT"), ("SELECT 1; DROP TABLE t", "DROP")] {
            assert_eq!(sql_findings(q), vec![(Kind::Database, word.to_string())], "{q}");
        }
        assert_eq!(kinds("SELECT * FROM read_csv('https://example.org/a.csv')", "sql"), [Kind::Network]);
    }

    #[test]
    fn secrets_exports_and_bias_ask() {
        assert_eq!(kinds("key <- Sys.getenv(\"OPENAI_API_KEY\")", "r"), [Kind::Secrets]);
        assert_eq!(kinds("print(Sys.getenv())", "r"), [Kind::Secrets]);
        // A path with the name of a ministry next to a variable that isn't a secret: the folder
        // of a real project, which asked as if it read credentials.
        assert!(r_findings("base <- Sys.getenv(\"DATA_FOLDER\", unset = \"~/data\")\nstop(\"ln -s '/mnt/c/OneDrive - SUBSECRETARIA DE SALUD/'\")").is_empty());
        for (name, secret) in [("Subsecretaría de Salud", false), ("secretario", false), ("SECRETARIAT", false), ("secretary_id", false),
                               ("CLIENT_SECRET", true), ("secret", true), ("secretArn", true), ("secretaria_secret", true)] {
            assert_eq!(is_secret_name(name), secret, "{name}");
        }
        assert_eq!(kinds("readLines(\"~/.aws/credentials\")", "r"), [Kind::Secrets]);
        assert_eq!(kinds("token = os.environ.get('GITHUB_TOKEN')", "python"), [Kind::Secrets]);
        assert_eq!(kinds("print(os.environ)", "python"), [Kind::Secrets]);
        assert_eq!(kinds("keyring.get_password('db', 'me')", "python"), [Kind::Secrets]);
        assert_eq!(kinds("clipr::write_clip(df)", "r"), [Kind::Exports]);
        assert_eq!(kinds("df.to_clipboard()", "python"), [Kind::Exports]);
        assert_eq!(kinds("blastula::smtp_send(msg, to = 'a@b.c')", "r"), [Kind::Exports]);
        assert_eq!(kinds("df <- na.omit(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("df <- tidyr::drop_na(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("imp <- mice::mice(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("rec <- recipe(y ~ ., d) |> step_impute_mean(all_numeric())", "r"), [Kind::Bias]);
        assert_eq!(kinds("df = df.dropna()", "python"), [Kind::Bias]);
        assert_eq!(kinds("df['x'] = df['x'].fillna(0)", "python"), [Kind::Bias]);
        assert_eq!(kinds("X2, y2 = SMOTE().fit_resample(X, y)", "python"), [Kind::Bias]);
        assert_eq!(kinds("SELECT * FROM sales USING SAMPLE 10%", "sql"), [Kind::Bias]);
        // Kept over several lines, or in place: still asks.
        assert_eq!(kinds("clean <- sales |>\n  drop_na(amount) |>\n  mutate(x = 1)", "r"), [Kind::Bias]);
        assert_eq!(kinds("df.dropna(inplace=True)", "python"), [Kind::Bias]);
        assert_eq!(kinds("df = (df\n      .dropna()\n      .reset_index())", "python"), [Kind::Bias]);
        // Only looking: no question.
        assert!(r_findings("head(drop_na(sales))\nsales |> slice_sample(n = 5)\nnrow(na.omit(df))").is_empty());
        assert!(python_findings("df.sample(5)\nprint(df.dropna().shape)").is_empty());
        // Not these: an environment variable that isn't a secret, a filter, a column named sample.
        assert!(r_findings("home <- Sys.getenv(\"HOME\")\nd <- filter(d, age > 18)\nd$sample_id").is_empty());
        assert!(python_findings("lang = os.environ.get('LANG')\nd = d[d.age > 18]").is_empty());
    }

    /// Fitting a model or running a statistical test is noted, never asked about: by the
    /// call's name or a two-sided formula among its arguments. Tests of assumptions, and
    /// formulas in plots and tables, aren't.
    #[test]
    fn models_and_tests_are_noted() {
        let models = |code: &str, lang: &str| -> Vec<String> {
            reasons(code, lang).into_iter().filter(|r| r.kind == "models").flat_map(|r| {
                assert!(!r.asks, "{code}");
                r.what
            }).collect()
        };
        assert_eq!(models("fit <- lm(amount ~ region, sales)\nsummary(fit)", "r"), ["lm"]);
        assert_eq!(models("m <- lme4::glmer(y ~ x + (1 | g), d, family = binomial)", "r"), ["glmer"]);
        assert_eq!(models("survival::coxph(Surv(time, status) ~ age, lung)", "r"), ["coxph"]);
        assert_eq!(models("glmmTMB(count ~ spp + (1|site), family = nbinom2, data = Salamanders)", "r"), ["glmmTMB"]);
        assert_eq!(models("t.test(amount ~ group, d)\nchisq.test(tab)\nrstatix::t_test(d, y ~ g)", "r"), ["t.test", "chisq.test", "t_test"]);
        assert_eq!(models("km <- kmeans(scale(x), 3)\nrf <- ranger::ranger(y ~ ., d)", "r"), ["kmeans", "ranger"]);
        assert_eq!(models("anova(m1, m2)\nTukeyHSD(aov(y ~ g, d))", "r"), ["anova", "TukeyHSD", "aov"]);
        // A formula given by name counts; a one-sided one, or one in a plot or a table, doesn't.
        assert_eq!(models("nls(formula = y ~ a * exp(b * x), data = d, start = list(a = 1, b = 0.1))", "r"), ["nls"]);
        assert!(models("ggplot(d, aes(x, y)) + facet_wrap(~ g) + geom_smooth(formula = y ~ x)\nxtabs(~ a + b, d)\n\
                        aggregate(y ~ g, d, mean)\nboxplot(y ~ g, d)", "r").is_empty());
        // Recoding, faceting and labelling a table take two-sided formulas too, and fit nothing.
        assert!(models("d <- mutate(d, g = dplyr::case_when(x > 0 ~ 'pos', TRUE ~ 'neg'), h = case_match(k, 'a' ~ 1))\n\
                        ggplot(d, aes(x, y)) + facet_grid(sex ~ arm) + facet_grid(. ~ arm)\n\
                        gtsummary::tbl_summary(d, by = arm, type = all_continuous() ~ 'continuous2', label = age ~ 'Age')\n\
                        Hmisc::summary(y ~ g, d)", "r").is_empty());
        // The usual fitters count also when the formula is in a variable, as in a loop over candidates.
        assert_eq!(models("fits <- lapply(forms, function(f) lm(f, data = d))", "r"), ["lm"]);
        assert_eq!(models("m <- glm(as.formula(paste('y ~', x)), binomial, d)", "r"), ["glm"]);
        // A model's table counts its fit once, where it was fitted, not again where it's shown.
        assert_eq!(models("fit <- glm(y ~ age, binomial, d)\ngtsummary::tbl_regression(fit, label = age ~ 'Age')", "r"), ["glm"]);
        // Tests of assumptions are evidence for a model, not one more test; nor is a power calculation.
        assert!(models("shapiro.test(resid(fit))\ncar::leveneTest(y ~ g, d)\nsurvival::cox.zph(fit)\npower.t.test(n = 20, delta = 1)", "r").is_empty());
        // In a string or a comment: nothing.
        assert!(models("cat(\"lm(y ~ x)\")\n# t.test(x)", "r").is_empty());
        // Python: .fit, and the tests by name.
        assert_eq!(models("import statsmodels.formula.api as smf\nres = smf.ols('y ~ x', data=df).fit()", "python"), [".fit"]);
        assert_eq!(models("from sklearn.ensemble import RandomForestClassifier\nclf = RandomForestClassifier()\nclf.fit(X, y)", "python"), [".fit"]);
        assert_eq!(models("from scipy import stats\nstats.ttest_ind(a, b, equal_var=False)\nstats.mannwhitneyu(a, b)", "python"), ["ttest_ind", "mannwhitneyu"]);
        assert_eq!(models("import pingouin as pg\npg.anova(data=df, dv='y', between='g')", "python"), ["anova"]);
        assert!(models("from scipy import stats\nstats.shapiro(resid)\nstats.levene(a, b)\ndf.corr()\nm = df.groupby('g').y.mean()", "python").is_empty());
        // Noted next to what else the request does, and it asks for nothing more.
        let (asks, noted) = judge("fit <- lm(y ~ x, d)\nwrite.csv(coef(fit), 'coef.csv')", "r", Place::default());
        assert!(asks.is_empty(), "{asks:?}");
        assert!(noted.iter().any(|n| n.ends_with(": lm")), "{noted:?}");
    }

    /// Whether `code` asks, and the reasons it only notes, in a place.
    fn judge(code: &str, lang: &str, place: Place) -> (Vec<String>, Vec<String>) {
        let r = reasons_in(code, lang, place);
        (r.iter().filter(|x| x.asks).map(|x| x.text.clone()).collect(), r.iter().filter(|x| !x.asks).map(|x| x.text.clone()).collect())
    }

    /// A function of the console's that the request uses is judged by its code as the
    /// console has it, whatever its name: the project's helper that reads the .env and
    /// connects asks, as on a real audit log, where `conectar_bd_viva()` had been loaded
    /// before and the request ran with nothing asked. Only what asks counts from inside.
    #[test]
    fn a_function_of_the_consoles_is_judged_by_its_code() {
        // As R's deparse() gives it: no comments, strings kept.
        let conectar = "function () \n{\n    if (file.exists(here::here(\".env\"))) {\n        dotenv::load_dot_env(here::here(\".env\"))\n    }\n    DBI::dbConnect(RPostgres::Postgres(), host = Sys.getenv(\"DB_HOST\"), password = Sys.getenv(\"DB_PASSWORD\"))\n}";
        let read_query = "function (file, ...) \n{\n    glue::glue_sql(paste(readLines(file), collapse = \"\\n\"), ...)\n}";
        let resumen = "function (d) \n{\n    fit <- lm(y ~ x, d)\n    write.csv(coef(fit), \"coef.csv\")\n    fit\n}";
        let fns: Vec<(String, String)> = [("conectar_bd_viva", conectar), ("read_query", read_query), ("resumen", resumen),
                                           ("abre", "function () conectar_bd_viva()")]
            .iter().map(|(n, c)| (n.to_string(), c.to_string())).collect();
        // The script the request sources defines read_query(), and reads no secret.
        let dir = folder("console-functions");
        std::fs::create_dir_all(dir.join("functions")).unwrap();
        std::fs::write(dir.join("functions/read_query.R"), "read_query <- function(file, ...) glue::glue_sql(readLines(file), ...)\n").unwrap();
        let place = Place { folder: Some(&dir), functions: Some(&fns), ..Place::default() };
        let request = "local({\n  source(\"functions/read_query.R\")\n  con <- conectar_bd_viva()\n  on.exit(DBI::dbDisconnect(con))\n  print(DBI::dbGetQuery(con, read_query(\"sql/frescura.sql\", dias = 10)))\n})";
        let (asks, _) = judge(request, "r", place);
        assert_eq!(asks.len(), 1, "{asks:?}");
        assert!(asks[0].contains("$DB_PASSWORD (conectar_bd_viva())") && asks[0].contains(".env (conectar_bd_viva())"), "{asks:?}");
        // Without the console's functions, only a name: nothing to ask (what happened).
        assert!(judge(request, "r", Place { folder: Some(&dir), ..Place::default() }).0.is_empty());
        // Whatever it is called, and through another function of the console's.
        let renamed: Vec<(String, String)> = vec![("x1".into(), conectar.into())];
        assert!(!judge("con <- x1()", "r", Place { functions: Some(&renamed), ..Place::default() }).0.is_empty());
        assert!(judge("con <- abre()", "r", place).0.iter().any(|a| a.contains("conectar_bd_viva())")), "through abre()");
        // Passed by name, as to lapply: it runs all the same.
        assert!(!judge("lapply(1:3, function(i) NULL); purrr::map(1, conectar_bd_viva)", "r", place).0.is_empty());
        // The everyday steps inside one aren't noted: the request didn't write them.
        let (asks, noted) = judge("m <- resumen(d)", "r", place);
        assert!(asks.is_empty() && noted.is_empty(), "{asks:?} {noted:?}");
        // A function the request defines itself is judged there, not in the console.
        assert!(judge("conectar_bd_viva <- function() 1\nconectar_bd_viva()", "r", place).0.is_empty());
        assert!(judge("conectar_bd_viva = \\() 1; conectar_bd_viva()", "r", place).0.is_empty());
        // A column or an element by that name isn't the function.
        assert!(judge("d$conectar_bd_viva", "r", place).0.is_empty());
        // Named in a string to a call that runs a function by its name.
        assert!(!judge("con <- do.call(\"conectar_bd_viva\", list())", "r", place).0.is_empty());
        assert!(!judge("f <- match.fun(\"conectar_bd_viva\"); con <- f()", "r", place).0.is_empty());
        // Defined in the request after it used the console's: the call before still counts.
        assert!(!judge("con <- conectar_bd_viva()\nconectar_bd_viva <- function() con", "r", place).0.is_empty());
        // A function reached deep first is followed again when the request calls it itself.
        let mut chain: Vec<(String, String)> = (1..5).map(|i| (format!("a{i}"), format!("function () a{}()", i + 1))).collect();
        chain.push(("a5".into(), "function () bridge()".into()));
        chain.push(("bridge".into(), "function () read_secret()".into()));
        chain.push(("read_secret".into(), "function () Sys.getenv(\"DB_PASSWORD\")".into()));
        let deep = Place { functions: Some(&chain), ..Place::default() };
        assert!(judge("a1()", "r", deep).0.is_empty(), "past FUNCTION_DEPTH from a1");
        assert!(!judge("a1(); bridge()", "r", deep).0.is_empty());
    }

    /// Python's functions too: one defined in a cell or imported from the project, as
    /// inspect.getsource() gives it.
    #[test]
    fn a_function_of_the_python_consoles_is_judged_by_its_code() {
        let fns: Vec<(String, String)> = vec![
            ("connect".into(), "def connect():\n    import os\n    return psycopg.connect(password=os.environ[\"DB_PASSWORD\"])\n".into()),
            ("clean_dir".into(), "def clean_dir(p):\n    import shutil\n    shutil.rmtree(p)\n".into()),
        ];
        let place = Place { functions: Some(&fns), ..Place::default() };
        let (asks, _) = judge("conn = connect()\ndf = pd.read_sql('select 1', conn)", "python", place);
        assert!(asks.iter().any(|a| a.contains("(connect())")), "{asks:?}");
        assert!(judge("clean_dir('out')", "python", place).0.iter().any(|a| a.contains("rmtree (clean_dir())")));
        assert!(judge("def connect():\n    return 1\nconnect()", "python", place).0.is_empty());
        assert!(judge("connect = lambda: 1\nconnect()", "python", place).0.is_empty());
        // SQL has none.
        assert!(judge("SELECT connect()", "sql", place).0.is_empty());
    }

    /// What the consoles write: functions.json, read up to its limit.
    #[test]
    fn the_consoles_functions_are_read_from_its_session_folder() {
        let dir = folder("functions");
        std::fs::write(dir.join("functions.json"), r#"{"updated":1,"functions":[{"name":"f","code":"function () Sys.getenv(\"X\")"},{"name":"","code":"x"},{"name":"g"}]}"#).unwrap();
        assert_eq!(session_functions(&dir), [("f".to_string(), "function () Sys.getenv(\"X\")".to_string())]);
        assert!(session_functions(&dir.join("none")).is_empty());
    }

    /// The functions of a loaded file nothing the blocks run names, by their lines.
    #[test]
    fn the_functions_a_turn_doesnt_use_are_told_by_name() {
        let long = |name: &str, body: &str| format!("{name} <- function(d) {{\n  a <- 1\n  b <- 2\n  {body}\n  d\n}}\n");
        let helpers = [
            "# Helpers of the project\nLIMIT <- start_value()\n".to_string(),      // 1-2
            long("start_value", "a"),                                                // 3-8, used by line 2
            "\n# Reads the visits.\n# @param d where\n".to_string(),                // 9-11
            long("read_visits", "clean(d)"),                                         // 12-17, used by the block
            long("clean", "plots_by_name[['draw_map']](d)"),                          // 18-23, used by read_visits
            long("draw_map", "a"),                                                   // 24-29, named in clean's string
            "\n# Old: calls read_visits() too.\n".to_string(),                       // 30-31
            long("old_report", "older_report(d)"),                                   // 32-37
            "\n".to_string(),                                                        // 38
            long("older_report", "a"),                                               // 39-44, only old_report's
            long("print.visits", "a"),                                               // 45-50, called unnamed
            long("summary.visits", "a"),                                             // 51-56, the block's summary()
            long("plot.visits", "a"),                                                // 57-62, no plot() anywhere
            "MAX <- 3\ntiny <- function(x) x\n".to_string(),                         // 63-64, too short to leave out
        ].concat();
        let gone = |blocks: &[(&str, bool)], files: &[(&str, bool)]| -> Vec<Vec<(usize, usize, String)>> {
            unused_functions(blocks, files).into_iter().map(|f| f.into_iter().map(|u| (u.first, u.last, u.names.join(" "))).collect()).collect()
        };
        let block = "source('helpers.R')\nv <- read_visits(d) # not old_report()\nsummary(v)\n";
        assert_eq!(gone(&[(block, false)], &[(&helpers, false)]),
                   [vec![(31, 44, "old_report older_report".to_string()), (57, 62, "plot.visits".to_string())]]);
        // Another block that names one, also as text a call takes, brings it and what it calls.
        assert_eq!(gone(&[(block, false), ("do.call('old_report', list(d)); plot(v)", false)], &[(&helpers, false)]), [vec![]]);
        // One file's function used by another's that is used.
        let other = long("monthly", "older_report(d)");
        assert_eq!(gone(&[(block, false), ("monthly(d)", false)], &[(&helpers, false), (&other, false)]),
                   [vec![(31, 37, "old_report".to_string()), (57, 62, "plot.visits".to_string())], vec![]]);
        // Python: a module's function by its dotted name; a decorated one stays, for what
        // decorates it can call it.
        let body = "    a = 1\n    b = 2\n    c = 3\n    return a\n";
        let module = format!("import functools\n\ndef load(p):\n{body}\n\n@functools.cache\ndef cached(p):\n{body}\n\ndef unused(p):\n{body}\nif ready:\n    load('x')\n");
        assert_eq!(gone(&[("import helpers\nhelpers.load('x')", true)], &[(&module, true)]), [vec![(18, 22, "unused".to_string())]]);
        // A decorator over several lines, a comment under it; and what a decorated function
        // calls stays with it.
        let module = format!("@task(\n    retries=3,\n)\n# Monthly.\ndef run(p):\n    tidy(p)\n{body}\n\ndef tidy(p):\n{body}\n\ndef unused(p):\n{body}\n");
        assert_eq!(gone(&[("import helpers", true)], &[(&module, true)]), [vec![(20, 24, "unused".to_string())]]);
        // A default runs as the file loads, whoever calls the function.
        let module = format!("def prepare():\n{body}\n\ndef report(\n    data=prepare(),\n):\n{body}\n\ndef unused(p, n=3):\n{body}\n");
        assert_eq!(gone(&[("import helpers", true)], &[(&module, true)]), [vec![(17, 21, "unused".to_string())]]);
        // SQL, or a file that wasn't read, has none.
        assert_eq!(gone(&[(block, false)], &[("", false)]), [vec![]]);
    }

    /// A folder for a test, empty, removed when the test ends.
    fn folder(name: &str) -> crate::testdir::Gone {
        crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-risk-{}-{name}", std::process::id())))
    }

    #[test]
    fn only_high_risk_asks() {
        let none = Place::default();
        for (lang, code) in [
            ("r", "unlink(\"tmp.csv\")"), ("r", "system(\"ls\")"), ("r", "d <- read.csv(\"https://example.org/a.csv\")"),
            ("r", "install.packages(\"janitor\")"), ("r", "k <- Sys.getenv(\"API_TOKEN\")"), ("r", "clipr::write_clip(d)"),
            ("r", "eval(parse(text = s))"), ("r", "q()"), ("r", "rm(list = ls())"), ("r", "source(p)"),
            ("r", "do.call(\"system\", list(\"ls\"))"), ("r", "f <- get(\"unlink\")"),
            ("r", "DBI::dbWriteTable(con, \"t\", d, overwrite = TRUE)"), ("r", "DBI::dbRemoveTable(con, \"t\")"),
            ("r", "DBI::dbExecute(con, \"DELETE FROM t WHERE x > 1\")"),
            ("python", "import os\nos.remove(\"a.csv\")"), ("python", "import subprocess\nsubprocess.run([\"ls\"])"),
            ("python", "exec(code)"), ("python", "%reset -f"), ("python", "globals().clear()"), ("python", "import sys\nsys.exit()"),
            ("python", "import os\nf = getattr(os, \"remove\")"), ("python", "import runpy\nrunpy.run_path(p)"),
            ("python", "df.to_sql(\"t\", con, if_exists=\"replace\")"),
            ("sql", "DROP TABLE t"), ("sql", "DELETE FROM t"), ("sql", "UPDATE t SET x = 1"), ("sql", "COPY t TO 'out.csv'"),
            ("sql", "ATTACH 'other.duckdb'"), ("sql", "INSTALL httpfs"), ("sql", "FORCE INSTALL httpfs"), ("sql", "CALL something()"),
            ("sql", "COPY t FROM '~/.aws/credentials'"), ("sql", "SELECT * FROM read_csv('.env')"),
            ("r", "DBI::dbExecute(con, \"FORCE INSTALL httpfs\")"), ("r", "rmarkdown::render(p)"), ("r", "quarto::quarto_render(\"q.qmd\")"),
            ("sql", "CREATE OR REPLACE TABLE sales AS SELECT 1 AS id"), ("sql", "INSERT OR REPLACE INTO t VALUES (1)"),
            ("sql", "INSERT INTO t VALUES (1) ON CONFLICT DO UPDATE SET x = 2"),
            ("r", "corral_sql(\"CREATE OR REPLACE TABLE sales AS SELECT 1\")"),
            ("sql", "INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET x = 2"),
            ("sql", "WITH s AS (SELECT 1 AS id) INSERT OR REPLACE INTO t SELECT * FROM s"),
            ("sql", "WITH s AS (SELECT 1 AS id) INSERT INTO t SELECT * FROM s ON CONFLICT (id) DO UPDATE SET x = 2"),
            ("r", "corral_sql(\"INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET x = 2\")"),
            ("r", "cat(\"echo hi\", file = \"|sh\")"), ("r", "con <- file(\"| sh\", \"w\")"), ("r", "write.csv(d, \"|gzip > d.csv.gz\")"),
        ] {
            let (asks, _) = judge(code, lang, none);
            assert!(!asks.is_empty(), "{lang}: {code} should ask");
        }
        for (lang, code) in [
            ("r", "write.csv(res, \"output/res.csv\")"), ("r", "ggsave(\"output/fig.png\")"), ("r", "saveRDS(m, \"models/m.rds\")"),
            ("r", "all <- do.call(rbind, lst)"), ("r", "x <- get(\"sales\")"), ("r", "f <- match.fun(\"mean\")"), ("r", "rm(tmp)"),
            ("r", "d2 <- na.omit(d)"), ("r", "s <- dplyr::slice_sample(d, n = 100)"), ("r", "imp <- mice::mice(d)"),
            ("r", "setwd(\"data\")"), ("r", "Sys.setenv(LANG = \"es\")"), ("r", "corral_sql(\"CREATE TABLE t AS SELECT * FROM sales\")"),
            ("r", "DBI::dbWriteTable(con, \"t\", d)"),
            ("python", "df = df.dropna()"), ("python", "df.to_csv(\"out.csv\")"), ("python", "del tmp"), ("python", "x = getattr(obj, name)"),
            ("python", "import os\nos.chdir(\"data\")"), ("python", "import matplotlib.pyplot as plt\nplt.savefig(\"fig.png\")"),
            ("python", "df.to_sql(\"t\", con)"),
            ("sql", "CREATE TABLE t AS SELECT 1"), ("sql", "INSERT INTO t VALUES (1)"), ("sql", "COPY t FROM 'in.csv'"),
            ("sql", "SET threads = 2"), ("sql", "SELECT * FROM sales USING SAMPLE 10%"), ("sql", "PRAGMA version"),
            ("sql", "CREATE OR REPLACE VIEW v AS SELECT 1"), ("sql", "INSERT INTO t VALUES (1) ON CONFLICT DO NOTHING"),
            ("sql", "WITH s AS (SELECT 1 AS id) INSERT INTO t SELECT * FROM s"), ("python", "f.write(\"a\")"),
        ] {
            let (asks, noted) = judge(code, lang, none);
            assert!(asks.is_empty(), "{lang}: {code} shouldn't ask: {asks:?}");
            assert!(!noted.is_empty(), "{lang}: {code} should be noted");
        }
    }

    #[test]
    fn changing_a_file_from_before_the_session_asks() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let dir = folder("files");
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(dir.join("data/raw.csv"), "a\n1\n").unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        // The session started after the file: it was there before.
        let place = Place { folder: Some(&dir), since: Some(now + 60.0), functions: None };
        for (lang, code) in [("r", "write.csv(d, \"data/raw.csv\")"), ("r", "readr::write_csv(d, file = \"data/raw.csv\")"),
                             ("r", "write(1, file = \"data/raw.csv\")"),
                             ("r", "file.rename(\"data/raw.csv\", \"data/old.csv\")"), ("r", "cat(\"x\", file = \"data/raw.csv\")"),
                             ("python", "df.to_csv(\"data/raw.csv\")"), ("python", "f = open(\"data/raw.csv\", \"w\")"),
                             ("python", "import shutil\nshutil.move(\"data/raw.csv\", \"old.csv\")"),
                             // A path built as R code usually builds one, as for source().
                             ("r", "write.csv(d, file.path(\"data\", \"raw.csv\"))"),
                             ("r", "readr::write_csv(d, file = here::here(\"data\", \"raw.csv\"))"),
                             ("r", "for (f in c(\"data/raw.csv\", \"data/new.csv\")) write.csv(d, f)")] {
            let (asks, _) = judge(code, lang, place);
            assert!(asks.iter().any(|a| a.contains(&p("before this session", "antes de esta sesión")) && a.contains("data/raw.csv")),
                    "{lang}: {code}: {asks:?}");
        }
        for (lang, code) in [("r", "write.csv(d, \"data/new.csv\")"), ("r", "file.copy(\"data/raw.csv\", \"backup.csv\")"),
                             ("r", "file.copy(from = \"data/raw.csv\", to = \"backup.csv\")"), ("r", "file.copy(to = \"backup.csv\", from = \"data/raw.csv\")"),
                             ("r", "fs::file_copy(path = \"data/raw.csv\", new_path = \"backup.csv\")"),
                             ("r", "d <- read.csv(\"data/raw.csv\")"), ("python", "f = open(\"data/raw.csv\")"),
                             ("python", "import shutil\nshutil.copy(\"data/raw.csv\", \"backup.csv\")"),
                             ("python", "import shutil\nshutil.copy(src=\"data/raw.csv\", dst=\"backup.csv\")"),
                             ("r", "write.csv(d, file.path(\"data\", \"new.csv\"))"),
                             ("r", "file.copy(file.path(\"data\", \"raw.csv\"), \"backup.csv\")")] {
            assert!(judge(code, lang, place).0.is_empty(), "{lang}: {code}");
        }
        // Made during the session (after its start): rewriting it is everyday.
        let later = Place { folder: Some(&dir), since: Some(now - 60.0), functions: None };
        assert!(judge("write.csv(d, \"data/raw.csv\")", "r", later).0.is_empty());
        // Where the system keeps no creation time, any existing file counts as there before.
        assert!(made_before(None, Some(now)) && made_before(Some(now - 1.0), Some(now)) && !made_before(Some(now + 1.0), Some(now)));
        assert!(made_before(Some(now + 1.0), None), "without the session's start, any existing file counts");
        // Written over since the session started (an approved overwrite, your own save): it
        // was still there before, so it still asks.
        std::fs::File::options().write(true).open(dir.join("data/raw.csv")).unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(120)).unwrap();
        if std::fs::metadata(dir.join("data/raw.csv")).unwrap().created().is_ok() {
            assert!(!judge("write.csv(d, \"data/raw.csv\")", "r", place).0.is_empty(), "a later change hid that it was there before");
        }
    }

    #[test]
    fn scripts_run_from_outside_the_folder_are_named() {
        let dir = std::env::temp_dir().join(format!("corral-outside-{}", std::process::id()));
        let away = std::env::temp_dir().join(format!("corral-outside-away-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("R")).unwrap();
        std::fs::create_dir_all(&away).unwrap();
        std::fs::write(dir.join("R/clean.R"), "x <- 1\n").unwrap();
        std::fs::write(away.join("table.R"), "x <- 1\n").unwrap();
        std::fs::write(away.join("t.py"), "x = 1\n").unwrap();
        // As written, not through the links on the way (macOS's /tmp is one).
        let (table, py) = (vec![away.join("table.R").display().to_string()], vec![away.join("t.py").display().to_string()]);
        let o = |code: &str, lang: &str| scripts_outside(code, lang, &dir);
        assert_eq!(o(&format!("source('{}')", away.join("table.R").display()), "r"), table);
        assert_eq!(o(&format!("source('../corral-outside-away-{}/table.R')\nsource('R/clean.R')", std::process::id()), "r"), table);
        assert_eq!(o(&format!("import runpy\nrunpy.run_path('{}')", away.join("t.py").display()), "python"), py);
        assert_eq!(o(&format!("%run {}", away.join("t.py").display()), "python"), py);
        // Another script whose path is built as it runs, a chdir, or %run -m doesn't hide one
        // that can be read.
        assert_eq!(o(&format!("source('{}'); source(p)", away.join("table.R").display()), "r"), table);
        assert_eq!(o(&format!("source('{}', chdir = TRUE)", away.join("table.R").display()), "r"), table);
        assert_eq!(o(&format!("%run -m tool\n%run {}", away.join("t.py").display()), "python"), py);
        // An f-string that puts a value in isn't a path; one that doesn't is.
        let t = away.join("t.py").display().to_string();
        assert_eq!(o(&format!("import runpy\nrunpy.run_path(f'/tmp/analysis_{{year}}.py')\nrunpy.run_path('{t}')"), "python"), py);
        assert_eq!(o(&format!("import runpy\nrunpy.run_path(f'{t}')"), "python"), py);
        // The project's own scripts, one whose path is built as it runs, and SQL: none.
        for (code, lang) in [("source('R/clean.R')", "r"), ("source(p)", "r"), ("SELECT 1", "sql"), ("x <- 1", "r")] {
            assert!(o(code, lang).is_empty(), "{code}");
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&away);
    }

    /// A script's named functions count when something calls them: the script itself, the
    /// request that runs it, or another function that runs. As on a real project, where
    /// reading a register asked five times as deleting files, for an unlink() inside a
    /// backup function of a helpers script the register's script loads.
    #[test]
    fn a_scripts_functions_count_when_something_calls_them() {
        let dir = folder("script-functions");
        std::fs::create_dir_all(dir.join("R")).unwrap();
        let cache = "# helpers\ncache_ruta <- function(fp) file.path(\"cache\", fp)\n\
                     cache_respaldar <- function(fp, destino = \"bak\") {\n  tmp <- tempfile()\n  # a comment with a brace {\n  msg <- \"}\"\n  unlink(tmp)\n}\n\
                     cache_detectar <- function(modelo)\n  system2(\"ollama\", \"ps\", stdout = TRUE)\n";
        for (name, text) in [
            ("R/cache.R", cache),
            ("R/registro.R", "registro_ruta <- function() \"registro.rds\"\nif (!exists(\"cache_ruta\")) source(\"R/cache.R\")\nregistro_leer <- function(ruta = registro_ruta()) {\n  readRDS(ruta)\n}\nregistro_respaldar <- function() cache_respaldar(registro_ruta())\n"),
            ("R/calls.R", "limpiar <- function() unlink(\"out\")\nlimpiar()\n"),
            ("R/byname.R", "borra <- function(p) unlink(p)\nlapply(c(\"a\", \"b\"), borra)\n"),
            ("R/after.R", "h <- function(x) x\nunlink(\"data\")\n"),
            ("R/continued.R", "h <- function(x) x |>\n  identity()\nk = \\(x) unlink(x)\n"),
            ("R/plots.R", "guardar <- function(p) ggsave(\"p.png\", p)\nguardar(p)\n"),
            ("R/inline.R", "lapply(fs, function(f) unlink(f))\n"),
            ("R/nested.R", "local({\n  f <- function() unlink(\"x\")\n})\n"),
            ("R/string.R", "msg <- \"x\"\nfunction(x) unlink(x)\n"),
            ("tidy.py", "import os, shutil\n\n@cache\ndef clean(p):\n    sql = \"\"\"\nDELETE\n\"\"\"\n# a note\n    os.remove(p)\n\nasync def wipe():\n    shutil.rmtree('out')\n\nx = 1\n"),
            ("run.py", "import os\ndef clean(p):\n    os.remove(p)\nclean('a.csv')\n"),
            ("R/steps.R", "cleanup(\"tmp\")\n"),
            ("R/clean_a.R", "cleanup <- function() message(\"ok\")\ncleanup()\n"),
            ("R/clean_b.R", "cleanup <- function() unlink(\"out\")\ncleanup()\n"),
            ("R/twice.R", "f <- function() unlink(\"out\")\nf()\nf <- function() 1\n"),
            ("R/csv.R", "is_csv <- function(ext) ext == \"csv\"\nunlink(\"tmp\")\n"),
            ("imports.py", "from os import remove\ndef clean(p):\n    remove(p)\nclean('a')\n"),
            ("margin.py", "import os\ndef clean(a,\n          b\n):\n    os.remove(a)\n\nx = 1\n"),
            ("comment.py", "import os\ndef note():\n    # use \"\"\" for docs\n    return 1\n\nos.remove('a.csv')\n"),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let place = Place { folder: Some(&dir), since: None, functions: None };
        // Loading the helpers and reading the register runs nothing that asks.
        let read = "local({\n  source(\"R/registro.R\")\n  reg <- registro_leer()\n  print(nrow(reg))\n})";
        assert!(judge(read, "r", place).0.is_empty(), "{:?}", judge(read, "r", place));
        assert!(judge("source(\"R/cache.R\")", "r", place).0.is_empty());
        // Calling one that deletes asks, named with its script, also through another.
        let asks = judge("source(\"R/cache.R\"); cache_respaldar(\"x\")", "r", place).0;
        assert!(asks.len() == 1 && asks[0].contains("unlink (R/cache.R)"), "{asks:?}");
        assert!(judge("source(\"R/registro.R\"); registro_respaldar()", "r", place).0.iter().any(|a| a.contains("unlink (R/cache.R)")));
        assert!(judge("source(\"R/cache.R\"); print(cache_detectar(\"m\"))", "r", place).0.iter().any(|a| a.contains("system2 (R/cache.R)")));
        // The script calls its own, or passes it by name: it runs.
        assert!(judge("source(\"R/calls.R\")", "r", place).0.iter().any(|a| a.contains("unlink (R/calls.R)")));
        assert!(judge("source(\"R/byname.R\")", "r", place).0.iter().any(|a| a.contains("unlink (R/byname.R)")));
        // A one-line definition ends with its line; the next line is the script's own.
        assert!(judge("source(\"R/after.R\")", "r", place).0.iter().any(|a| a.contains("unlink (R/after.R)")));
        assert!(judge("source(\"R/continued.R\")", "r", place).0.is_empty(), "{:?}", judge("source(\"R/continued.R\")", "r", place));
        // What a function called does is noted as before, with the script's name.
        let (asks, noted) = judge("source(\"R/plots.R\")", "r", place);
        assert!(asks.is_empty() && noted.iter().any(|n| n.contains("ggsave (R/plots.R)")), "{asks:?} {noted:?}");
        // A function given to a call, one inside a block, and a string before an
        // unnamed one stay in the script.
        for s in ["R/inline.R", "R/nested.R", "R/string.R"] {
            assert!(judge(&format!("source(\"{s}\")"), "r", place).0.iter().any(|a| a.contains("unlink")), "{s}");
        }
        // Python: a def counts when called; its decorator runs.
        assert!(judge("%run tidy.py", "python", place).0.is_empty(), "{:?}", judge("%run tidy.py", "python", place));
        assert!(judge("%run run.py", "python", place).0.iter().any(|a| a.contains("os.remove (run.py)")));
        assert!(judge("%run tidy.py\nclean('a')", "python", place).0.iter().any(|a| a.contains("os.remove (tidy.py)")));
        // The request itself is judged whole: a function it defines and doesn't call
        // still counts, as before.
        assert!(!judge("f <- function() unlink(\"x\")", "r", place).0.is_empty());
        // A script run as a whole (Rscript) the same way, named by its caller.
        assert!(script_reasons("r", cache, place, "R/cache.R").iter().all(|r| !r.asks));
        assert!(script_reasons("r", "limpiar <- function() unlink(\"out\")\nlimpiar()\n", place, "run.R").iter().any(|r| r.asks && r.kind == "deletes" && r.what == ["unlink (run.R)"]));
        // A function the script run as a whole defines, called by a script it loads, is
        // named with the script that defines it.
        let asks: Vec<String> = script_reasons("r", "cleanup <- function(p) unlink(p)\nsource(\"R/steps.R\")\n", place, "main.R")
            .into_iter().filter(|r| r.asks).flat_map(|r| r.what).collect();
        assert_eq!(asks, ["unlink (main.R)"]);
        // Two scripts with a function of the same name: each is judged by its own.
        assert!(judge("source(\"R/clean_a.R\"); source(\"R/clean_b.R\")", "r", place).0.iter().any(|a| a.contains("unlink (R/clean_b.R)")));
        // A name defined twice in a script: every definition counts, wherever the call is.
        assert!(judge("source(\"R/twice.R\")", "r", place).0.iter().any(|a| a.contains("unlink (R/twice.R)")));
        // A one-line definition ending in a string doesn't take the next line.
        assert!(judge("source(\"R/csv.R\")", "r", place).0.iter().any(|a| a.contains("unlink (R/csv.R)")));
        // Python: names imported by the script reach its functions; a signature closed at
        // the margin and a comment with triple quotes end where Python ends them.
        assert!(judge("%run imports.py", "python", place).0.iter().any(|a| a.contains("os.remove (imports.py)")), "{:?}", judge("%run imports.py", "python", place));
        assert!(judge("%run margin.py", "python", place).0.is_empty(), "{:?}", judge("%run margin.py", "python", place));
        assert!(judge("%run comment.py", "python", place).0.iter().any(|a| a.contains("os.remove (comment.py)")), "{:?}", judge("%run comment.py", "python", place));
    }

    /// Where definitions are found: names, bodies and what stays in the script.
    #[test]
    fn a_scripts_definitions_are_taken_out_with_their_lines_kept() {
        let r = "a <- function(x) {\n  x + 1\n}\nb = function(y) y * 2\nd$e <- function() 1\nprint(a(1))\n";
        let (rest, defs) = definitions(r, false);
        let names: Vec<&str> = defs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(defs[0].1, "function(x) {\n  x + 1\n}");
        assert_eq!(defs[1].1, "function(y) y * 2");
        assert_eq!(rest.lines().count(), r.lines().count());
        assert!(rest.contains("d$e <- function() 1") && rest.contains("print(a(1))") && !rest.contains("x + 1"), "{rest}");
        // Raw strings and backticks don't open brackets.
        let (_, defs) = definitions("f <- function() r\"(})\"\ng <- function() `{`\n", false);
        assert_eq!(defs.iter().map(|(n, c)| (n.as_str(), c.as_str())).collect::<Vec<_>>(), [("f", "function() r\"(})\""), ("g", "function() `{`")]);
        let py = "@dec\ndef f(a,\n      b):\n    return a\n\nprint(f(1, 2))\n";
        let (rest, defs) = definitions(py, true);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].1, "def f(a,\n      b):\n    return a\n");
        assert!(rest.starts_with("@dec\n") && rest.contains("print(f(1, 2))"), "{rest}");
    }

    #[test]
    fn a_script_run_with_source_is_judged_by_what_it_does() {
        let dir = folder("scripts");
        std::fs::create_dir_all(dir.join("R")).unwrap();
        for (name, text) in [("R/clean.R", "library(dplyr)\nd <- read.csv('data/a.csv') |> filter(x > 1)\n"),
                             ("R/plots.R", "p <- ggplot(d, aes(x)) + geom_bar()\nggsave('output/p.png', p)\n"),
                             ("R/tidy.R", "unlink('output', recursive = TRUE)\n"),
                             ("R/all.R", "source('R/clean.R')\nsource('R/tidy.R')\n"),
                             ("R/again.R", "source('R/again.R')\n"),
                             ("clean.py", "import pandas as pd\nd = pd.read_csv('a.csv')\n"),
                             ("tidy.py", "import os\nos.remove('a.csv')\n")] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        std::fs::write(dir.parent().unwrap().join(format!("outside-{}.R", std::process::id())), "x <- 1\n").unwrap();
        let place = Place { folder: Some(&dir), since: None, functions: None };
        // A script that only analyses runs without asking, written any of these ways.
        for code in ["source(\"R/clean.R\")", "source(file.path(\"R\", \"clean.R\"))", "source(here::here(\"R/clean.R\"))",
                     "local(source(\"R/clean.R\", local = TRUE))"] {
            assert!(judge(code, "r", place).0.is_empty(), "{code}");
        }
        // One that saves a plot is noted, with the script's name.
        let (asks, noted) = judge("source('R/plots.R')", "r", place);
        assert!(asks.is_empty() && noted.iter().any(|n| n.contains("ggsave (R/plots.R)")), "{asks:?} {noted:?}");
        // One that deletes asks, saying where, through a script that runs it too.
        assert!(judge("source('R/tidy.R')", "r", place).0.iter().any(|a| a.contains("unlink (R/tidy.R)")));
        assert!(judge("source('R/all.R')", "r", place).0.iter().any(|a| a.contains("unlink (R/tidy.R)")));
        // The loop from a real session: each script is read.
        let real = "local({\n  for (p in c(\"R/clean.R\", \"R/plots.R\")) {\n    message(\"\\n== \", p)\n    local(source(p, local = TRUE))\n  }\n})\n";
        assert!(judge(real, "r", place).0.is_empty(), "{:?}", judge(real, "r", place));
        // A script outside the project is read by its name, as an agent's scratch folder
        // keeps the ones it writes; one whose name says it holds credentials, or a file
        // that isn't a script, isn't.
        let outside = format!("source(\"../outside-{}.R\")", std::process::id());
        assert!(judge(&outside, "r", place).0.is_empty(), "{:?}", judge(&outside, "r", place));
        let parent = dir.parent().unwrap();
        std::fs::write(parent.join(format!("tidy-{}.R", std::process::id())), "unlink('out')\n").unwrap();
        std::fs::write(parent.join(format!("notes-{}.txt", std::process::id())), "x <- 1\n").unwrap();
        std::fs::write(parent.join(format!("credentials-{}.R", std::process::id())), "x <- 1\n").unwrap();
        let tidy = format!("source(\"{}\")", parent.join(format!("tidy-{}.R", std::process::id())).display());
        assert!(judge(&tidy, "r", place).0.iter().any(|a| a.contains("unlink (") && a.contains("tidy-")), "{:?}", judge(&tidy, "r", place));
        for name in ["notes-{}.txt", "credentials-{}.R"] {
            let code = format!("source(\"../{}\")", name.replace("{}", &std::process::id().to_string()));
            assert!(judge(&code, "r", place).0.iter().any(|a| a.contains("source")), "{code}");
        }
        // What can't be read keeps asking as code Corral can't see.
        for code in ["source(p)", "source('R/missing.R')", "source('R/clean.R', chdir = TRUE)", "source('R/again.R')",
                     "p <- 'R/clean.R'\nfor (p in c('R/clean.R')) source(p)"] {
            assert!(judge(code, "r", place).0.iter().any(|a| a.contains("source")), "{code}: {:?}", judge(code, "r", place));
        }
        assert!(!judge("source('R/clean.R')", "r", Place::default()).0.is_empty(), "without a folder nothing is read");
        // The others in the same request are still judged.
        let both = judge("source('R/missing.R')\nsource('R/tidy.R')", "r", place).0;
        assert!(both.iter().any(|a| a.contains("source")) && both.iter().any(|a| a.contains("unlink (R/tidy.R)")), "{both:?}");
        // After setwd() in the same request, a relative script can't be told: it asks.
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/clean.R"), "unlink('x')\n").unwrap();
        std::fs::write(dir.join("clean.R"), "x <- 1\n").unwrap();
        assert!(judge("setwd(\"sub\"); source(\"clean.R\")", "r", place).0.iter().any(|a| a.contains("source")));
        assert!(judge("source(\"clean.R\")", "r", place).0.is_empty());
        // A change to the folder it already runs in reads them still: as a pipeline's
        // scripts start, by its path or a name given it once.
        let here = dir.display().to_string();
        for code in [format!("setwd(\"{here}\"); source(\"clean.R\")"), format!("PROJ <- \"{here}\"\nsetwd(PROJ)\nsource(\"clean.R\")"),
                     format!("setwd(dir = \"{here}/\")\nsource(\"R/clean.R\")"), "setwd(\".\"); source(\"clean.R\")".to_string()] {
            assert!(judge(&code, "r", place).0.is_empty(), "{code}: {:?}", judge(&code, "r", place));
        }
        assert!(judge(&format!("setwd(\"{here}\"); source(\"sub/clean.R\")"), "r", place).0.iter().any(|a| a.contains("unlink (sub/clean.R)")));
        // Another folder, a name given twice or built, or a second move elsewhere: it asks.
        for code in [format!("PROJ <- \"{here}\"\nPROJ <- \"sub\"\nsetwd(PROJ); source(\"clean.R\")"), format!("setwd(\"{here}\"); setwd(\"sub\"); source(\"clean.R\")"),
                     "setwd(file.path(getwd(), \"sub\")); source(\"clean.R\")".to_string(), "PROJ <- paste0(\"/\", x)\nsetwd(PROJ); source(\"clean.R\")".to_string()] {
            assert!(judge(&code, "r", place).0.iter().any(|a| a.contains("source")), "{code}");
        }
        // A name holds the folder only when one statement of its own gives it, before the
        // move, and nothing else writes it: not a parameter, a loop variable, `+=`, `->`, a
        // part of it, or an assignment under an if.
        let kept = format!("library(stats)\nPROJ <- \"{here}\"\nout <- file.path(PROJ, \"out\")\nif (PROJ == \"x\") print(1)\nsetwd(PROJ)\nsource(\"clean.R\")");
        assert!(judge(&kept, "r", place).0.is_empty(), "{kept}: {:?}", judge(&kept, "r", place));
        for code in ["PROJ <- \".\"\nrun_analysis <- function(PROJ) {\n  setwd(PROJ)\n  source(\"clean.R\")\n}\nrun_analysis(\"sub\")",
                     "PROJ <- \".\"\nf <- \\(PROJ) { setwd(PROJ); source(\"clean.R\") }",
                     "if (!exists(\"PROJ\")) PROJ <- \".\"\nsetwd(PROJ)\nsource(\"clean.R\")",
                     "if (!exists(\"PROJ\"))\n  PROJ <- \".\"\nsetwd(PROJ)\nsource(\"clean.R\")",
                     "if (TRUE) {\n  PROJ <- \".\"\n}\nsetwd(PROJ)\nsource(\"clean.R\")",
                     "setwd(PROJ)\nPROJ <- \".\"\nsource(\"clean.R\")",
                     "PROJ <- \".\"\n\"sub\" -> PROJ\nsetwd(PROJ)\nsource(\"clean.R\")",
                     "PROJ <- \".\"\nfor (PROJ in c(\"sub\")) setwd(PROJ)\nsource(\"clean.R\")",
                     "PROJ <- \".\"\nPROJ[1] <- \"sub\"\nsetwd(PROJ)\nsource(\"clean.R\")",
                     "PROJ <- \".\"\nnames(PROJ) <- \"sub\"\nsetwd(PROJ)\nsource(\"clean.R\")"] {
            assert!(judge(code, "r", place).0.iter().any(|a| a.contains("source")), "{code}");
        }
        for code in ["import os, runpy\nROOT = \".\"\nROOT += \"/sub\"\nos.chdir(ROOT)\nrunpy.run_path(\"clean.py\")",
                     "import os, runpy\nROOT = \".\"\nfor ROOT in [\"sub\"]:\n    pass\nos.chdir(ROOT)\nrunpy.run_path(\"clean.py\")",
                     "import os, runpy\nif x:\n    ROOT = \".\"\nos.chdir(ROOT)\nrunpy.run_path(\"clean.py\")",
                     "import os, runpy\nROOT = \".\"\nwith open(\"f\") as ROOT:\n    pass\nos.chdir(ROOT)\nrunpy.run_path(\"clean.py\")",
                     "import os, runpy\nROOT = \".\"\ndef go(ROOT):\n    os.chdir(ROOT)\n    runpy.run_path(\"clean.py\")"] {
            assert!(judge(code, "python", place).0.iter().any(|a| a.contains("runpy")), "{code}");
        }
        assert!(judge(&format!("import os, runpy\nos.chdir(\"{here}\")\nrunpy.run_path(\"clean.py\")"), "python", place).0.is_empty());
        assert!(judge(&format!("import os, runpy\nROOT = \"{here}\"\nos.chdir(ROOT)\nrunpy.run_path(\"tidy.py\")"), "python", place).0.iter().any(|a| a.contains("os.remove (tidy.py)")));
        assert!(judge("import os\nos.chdir(\"sub\")\nimport runpy\nrunpy.run_path(\"clean.py\")", "python", place).0.iter().any(|a| a.contains("runpy")));
        // Python: %run and runpy.run_path.
        assert!(judge("%run clean.py", "python", place).0.is_empty());
        assert!(judge("import runpy\nrunpy.run_path(\"clean.py\")", "python", place).0.is_empty());
        assert!(judge("%run tidy.py", "python", place).0.iter().any(|a| a.contains("os.remove (tidy.py)")));
        assert!(!judge("%run -m clean", "python", place).0.is_empty());
        // Two quoted names: each line reads its own, so the second script is read too.
        assert!(judge("%run \"clean.py\"\n%run \"tidy.py\"", "python", place).0.iter().any(|a| a.contains("os.remove (tidy.py)")));
        // A document rendered runs its chunks: they are read and judged the same way.
        std::fs::write(dir.join("report.Rmd"), "---\ntitle: r\n---\n\nRows: `r nrow(d)`.\n\n```{r}\nd <- read.csv('a.csv')\nggplot(d) + geom_bar()\n```\n").unwrap();
        std::fs::write(dir.join("tidy.qmd"), "```{python}\nimport os\nos.remove('a.csv')\n```\n").unwrap();
        std::fs::write(dir.join("shell.Rmd"), "```{bash}\nls\n```\n").unwrap();
        std::fs::write(dir.join("inline.Rmd"), "Done `r unlink('output', recursive = TRUE)`.\n").unwrap();
        assert!(judge("rmarkdown::render(\"report.Rmd\")", "r", place).0.is_empty(), "{:?}", judge("rmarkdown::render(\"report.Rmd\")", "r", place));
        assert!(judge("quarto::quarto_render(\"tidy.qmd\")", "r", place).0.iter().any(|a| a.contains("os.remove (tidy.qmd)")));
        assert!(judge("knitr::knit(\"shell.Rmd\")", "r", place).0.iter().any(|a| a.contains("{bash} chunk (shell.Rmd)")));
        assert!(judge("rmarkdown::render(input = \"inline.Rmd\")", "r", place).0.iter().any(|a| a.contains("unlink (inline.Rmd)")));
        assert!(judge("rmarkdown::render(\"missing.Rmd\")", "r", place).0.iter().any(|a| a.contains("render")));
        // A document's Python chunks share one session: an import in one names what a
        // later one calls. Imports alone find nothing.
        std::fs::write(dir.join("split.qmd"), "```{python}\nfrom os import remove\nimport subprocess as sp\n```\n\n```{r}\nx <- 1\n```\n\n```{python}\nremove('a.csv')\n```\n").unwrap();
        assert!(judge("quarto::quarto_render(\"split.qmd\")", "r", place).0.iter().any(|a| a.contains("os.remove (split.qmd)")));
        assert!(reasons("from os import remove\nimport subprocess as sp\nfrom urllib.request import urlretrieve", "python").is_empty());
        // Quarto's inline code runs too, Python's with the imports before it.
        std::fs::write(dir.join("status.qmd"), "```{python}\nimport requests\n```\n\nStatus: `{python} requests.get('https://example.com/s').status_code`.\n").unwrap();
        assert!(judge("quarto::quarto_render(\"status.qmd\")", "r", place).0.iter().any(|a| a.contains("requests.get (status.qmd)")));
        let _ = std::fs::remove_file(dir.parent().unwrap().join(format!("outside-{}.R", std::process::id())));
    }

    #[test]
    fn reasons_say_what_and_why() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        // What asks comes first; writing new files is only noted.
        let r = reasons("write.csv(a, 'a.csv'); write.csv(b, 'b.csv'); system('ls')", "r");
        assert_eq!(r.len(), 2, "{r:?}");
        assert_eq!((r[0].kind, r[0].asks, r[1].kind, r[1].asks), ("system", true, "files", false));
        assert!(r[0].text.ends_with(": system"), "{r:?}");
        assert_eq!(r[1].text, p("writes files: write.csv", "escribe archivos: write.csv"), "{r:?}");
        assert!(reasons("summary(fit)", "r").is_empty());
    }

    #[test]
    fn review_cases_ask_only_when_they_should() {
        // Ending a transaction makes changes permanent or throws them away; starting one doesn't.
        assert_eq!(kinds("COMMIT", "sql"), [Kind::Database]);
        assert_eq!(kinds("ROLLBACK;", "sql"), [Kind::Database]);
        assert!(kinds("BEGIN", "sql").is_empty());
        // A ; inside a quoted name is part of the name; a second statement still counts.
        assert!(kinds("SELECT 1 AS \"total; net\"", "sql").is_empty());
        assert_eq!(kinds("SELECT 1; DROP TABLE t", "sql"), [Kind::Database]);
        // open(): the mode decides, not the file's name.
        assert!(kinds("f = open('a', 'r')", "python").is_empty());
        assert!(kinds("f = open('w', encoding='utf-8')", "python").is_empty());
        assert_eq!(kinds("f = open('a.txt', 'w')", "python"), [Kind::Files]);
        assert_eq!(kinds("f = open(p, mode='a')", "python"), [Kind::Files]);
        // Calls that start a program: R's pipe(), Python's asyncio, pty, exec and spawn. R's
        // file("|…") is a file with that name (it runs nothing, unlike Perl's open).
        assert_eq!(kinds("lines <- readLines(pipe(\"whoami\"))", "r"), [Kind::System]);
        assert!(kinds("con <- file(\"|notes.txt\", open = \"r\")", "r").is_empty());
        assert!(kinds("x <- read.csv(file(\"data.csv\"), sep = \"|\")", "r").is_empty());
        assert_eq!(kinds("import asyncio\np = await asyncio.create_subprocess_shell('ls')", "python"), [Kind::System]);
        assert_eq!(kinds("from asyncio import create_subprocess_exec as run\np = await run('ls')", "python"), [Kind::System]);
        assert_eq!(kinds("from asyncio.subprocess import create_subprocess_exec as run\np = await run('ls')", "python"), [Kind::System]);
        assert_eq!(kinds("import asyncio.subprocess as sp\np = await sp.create_subprocess_shell('ls')", "python"), [Kind::System]);
        assert_eq!(kinds("import pty\npty.spawn('/bin/sh')", "python"), [Kind::System]);
        assert_eq!(kinds("import os\nos.execvp('sh', ['sh'])", "python"), [Kind::System]);
        assert_eq!(kinds("import os\nos.spawnlp(os.P_WAIT, 'ls', 'ls')", "python"), [Kind::System]);
        // A key's name written in one word, as R's and Python's own patterns read it.
        assert_eq!(kinds("k <- Sys.getenv(\"PRIVATEKEY\")", "r"), [Kind::Secrets]);
        assert_eq!(kinds("import os\nk = os.environ['AWS_ACCESS.KEY']", "python"), [Kind::Secrets]);
        // mice imputes, called with or without its package, when the result is kept.
        assert_eq!(kinds("library(mice)\nimp <- mice(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("imp <- mice::mice(df)", "r"), [Kind::Bias]);
        // cat with a tab before its parenthesis.
        assert_eq!(kinds("cat\t(x, file = 'log.txt')", "r"), [Kind::Files]);
        // Keeping a count or a summary isn't keeping the dropped rows.
        assert!(kinds("n <- nrow(na.omit(df))", "r").is_empty());
        assert!(kinds("s <- summary(tidyr::drop_na(df))", "r").is_empty());
        assert!(kinds("n <- df %>% drop_na() %>% nrow()", "r").is_empty());
        assert!(kinds("n = len(df.dropna())", "python").is_empty());
        assert!(kinds("rows = df.dropna().shape[0]", "python").is_empty());
        assert_eq!(kinds("df <- na.omit(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("df2 <- df %>% drop_na()", "r"), [Kind::Bias]);
        assert_eq!(kinds("df = df.dropna()", "python"), [Kind::Bias]);
        // inplace=True on another line inside the call still keeps the result.
        assert_eq!(kinds("df.dropna(\n    inplace=\n    True)", "python"), [Kind::Bias]);
        // to_csv without a destination returns text; with one, it writes.
        assert!(kinds("s = df.to_csv(index=False)", "python").is_empty());
        assert_eq!(kinds("df.to_csv('out.csv', index=False)", "python"), [Kind::Files]);
        assert_eq!(kinds("df.to_csv(path_or_buf=p)", "python"), [Kind::Files]);
        // to_json like to_csv; print and head give back rows, so keeping them asks.
        assert!(kinds("s = df.to_json()", "python").is_empty());
        assert_eq!(kinds("df.to_json('out.json')", "python"), [Kind::Files]);
        assert_eq!(kinds("cleaned <- print(na.omit(df))", "r"), [Kind::Bias]);
        assert_eq!(kinds("top <- head(drop_na(df), 1000)", "r"), [Kind::Bias]);
        assert!(kinds("print(na.omit(df))", "r").is_empty());
        // A SQL sample kept from R asks; a plain query kept doesn't.
        assert_eq!(kinds("sampled <- corral_sql(\"SELECT * FROM sales USING SAMPLE 10%\")", "r"), [Kind::Bias]);
        assert!(kinds("rows <- corral_sql(\"SELECT * FROM sales\")", "r").is_empty());
        // The query of the call decides, not another string; Python's corral_sql keeps its result.
        assert!(kinds("rows <- corral_sql(\"SELECT * FROM sales\"); note <- \"USING SAMPLE in the demo\"", "r").is_empty());
        assert_eq!(kinds("corral_sql(\"SELECT * FROM sales TABLESAMPLE 5%\")", "python"), [Kind::Bias]);
        assert!(kinds("corral_sql(\"SELECT * FROM sales\")", "python").is_empty());
        // What a job kept, brought to the console: nothing to ask or note.
        assert!(kinds("fit <- corral_kept(\"fit\"); corral_kept()", "r").is_empty());
        assert!(kinds("fit = corral_kept(\"fit\", job=\"152130\")", "python").is_empty());
        // None as the destination returns text; a tuple keeps the dropped rows.
        assert!(kinds("s = df.to_csv(None)", "python").is_empty());
        assert!(kinds("s = df.to_json(path_or_buf=None)", "python").is_empty());
        assert_eq!(kinds("saved = df.dropna(), df.sum()", "python"), [Kind::Bias]);
        assert!(kinds("total = df.dropna().sum()", "python").is_empty());
        // A lone colon ends a name; DBI's query is its second argument; an assignment
        // a line above the call still keeps it; a tab before = still names the file.
        assert_eq!(kinds("if ok: os.chdir('..')", "python"), [Kind::Environment]);
        assert_eq!(kinds("s <- dbGetQuery(con, \"SELECT * FROM t USING SAMPLE 10%\")", "r"), [Kind::Bias]);
        assert_eq!(kinds("s <- DBI::dbGetQuery(con, statement = \"SELECT * FROM t TABLESAMPLE 5%\")", "r"), [Kind::Bias]);
        assert!(kinds("s <- dbGetQuery(con, \"SELECT * FROM t\")", "r").is_empty());
        assert_eq!(kinds("sampled <-\n  corral_sql(\"SELECT * FROM t USING SAMPLE 1%\")", "r"), [Kind::Bias]);
        assert_eq!(kinds("df.to_csv(path_or_buf\t= 'out.csv')", "python"), [Kind::Files]);
        // Imported names and aliases are read as what they are.
        assert_eq!(kinds("from os import remove\nremove('report.csv')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("import os as o\no.remove('a.csv')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("from shutil import rmtree as rt\nrt('build')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("from os import *\nremove('a.csv')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("import subprocess as sp\nsp.run(['ls'])", "python"), [Kind::System]);
        assert_eq!(kinds("from subprocess import run\nrun(['ls'])", "python"), [Kind::System]);
        assert_eq!(kinds("from requests import get\nr = get(url)", "python"), [Kind::Network]);
        assert_eq!(kinds("from os import (\n    chdir,\n)\nchdir('..')", "python"), [Kind::Environment]);
        // A continued import line; os.environ through a star; an import doesn't change an
        // earlier call; names the list knows bare keep counting when imported.
        assert_eq!(kinds("from os import \\\n    remove\nremove(p)", "python"), [Kind::Deletes]);
        assert_eq!(kinds("from os import *\nenviron.clear()", "python"), [Kind::Environment]);
        assert_eq!(kinds("import os\nos.remove(p)\nimport pathlib as os", "python"), [Kind::Deletes]);
        assert_eq!(kinds("from sqlalchemy import create_engine\ne = create_engine(url)", "python"), [Kind::Database]);
        assert_eq!(kinds("from sqlalchemy import create_engine as ce\ne = ce(url)", "python"), [Kind::Database]);
        assert_eq!(kinds("from builtins import exec\nexec(src)", "python"), [Kind::Dynamic]);
        // An import continued right after its keyword is still an import.
        assert_eq!(kinds("import\\\n os as o\no.remove(p)", "python"), [Kind::Deletes]);
        assert!(kinds("imported = 1\nfrom_x = 2", "python").is_empty());
        // A tab in an import is still an import, and the imports after it keep their places.
        assert_eq!(kinds("from os import\tremove\nimport os as o\no.remove(p)", "python"), [Kind::Deletes]);
        // A plain import binds the real module again; re.compile is not compile().
        assert_eq!(kinds("import pathlib as subprocess\nimport subprocess\nsubprocess.run(cmd)", "python"), [Kind::System]);
        assert!(kinds("import re\npattern = re.compile('abc')", "python").is_empty());
        assert!(kinds("from re import compile\np = compile('a')", "python").is_empty());
        assert_eq!(kinds("p = compile(src, 'x', 'exec')", "python"), [Kind::Dynamic]);
        // Importing alone runs nothing; everyday imports stay quiet.
        assert!(kinds("from shutil import rmtree\nfrom os import path\np = path.join('a', 'b')", "python").is_empty());
        assert!(kinds("import pandas as pd\nfrom pandas import read_csv\ndf = read_csv('a.csv')\nx = pd.DataFrame()", "python").is_empty());
        // A function kept to call later counts, as in R; code written to hide one doesn't.
        assert_eq!(kinds("f = os.remove\nf('a.csv')", "python"), [Kind::Deletes]);
        assert!(kinds("os.__dict__['remove']('a.csv')", "python").is_empty());
        // A block comment between words keeps them apart.
        assert!(kinds("SELECT/* note */1", "sql").is_empty());
        // TABLESAMPLE as a keyword, not inside a column's name.
        assert!(kinds("SELECT tablesample_rate FROM sales", "sql").is_empty());
        assert_eq!(kinds("SELECT * FROM sales TABLESAMPLE 10%", "sql"), [Kind::Bias]);
    }

    /// What reading a request costs in the balanced profile, by its length, R and Python:
    ///   cargo test --release --bins -- --ignored --nocapture reasons_cost_report
    #[test]
    #[ignore]
    fn reasons_cost_report() {
        let r = "d <- read.csv('data/sales.csv')\nm <- aggregate(amount ~ region, d, sum)\nf <- lm(amount ~ region + month, d)\nprint(summary(f)$r.squared) # a comment\nggplot(d, aes(month, amount)) + geom_line()\n";
        let py = "import pandas as pd\nd = pd.read_csv('data/sales.csv')\nm = d.groupby('region')['amount'].sum()\nprint(m.head())  # a comment\nfrom os import path\n";
        for (lang, block) in [("r", r), ("python", py)] {
            for lines in [10usize, 100, 1000, 5000] {
                let code = block.repeat(lines / 5);
                let runs = if lines >= 1000 { 5 } else { 50 };
                let start = std::time::Instant::now();
                for _ in 0..runs {
                    std::hint::black_box(reasons(&code, lang));
                }
                let each = start.elapsed().as_secs_f64() * 1000.0 / runs as f64;
                println!("{lang:<6} {lines:>5} lines: {each:.3} ms");
            }
        }
        // A request that runs a script: the script is read and judged too.
        let dir = folder("cost");
        std::fs::write(dir.join("analysis.R"), r.repeat(200)).unwrap();
        let place = Place { folder: Some(&dir), since: None, functions: None };
        let start = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(reasons_in("source(\"analysis.R\")", "r", place));
        }
        println!("r      source() of a 1000-line script: {:.3} ms", start.elapsed().as_secs_f64() * 1000.0 / 20.0);
    }

    #[test]
    fn deleting_is_not_writing() {
        assert_eq!(kinds("file.remove('a.csv')", "r"), [Kind::Deletes]);
        assert_eq!(kinds("fs::dir_delete('out')", "r"), [Kind::Deletes]);
        assert_eq!(kinds("file.rename('a.csv', 'b.csv')", "r"), [Kind::Files]);
        assert_eq!(kinds("os.remove('a.csv')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("Path('a.csv').unlink()", "python"), [Kind::Deletes]);
        assert_eq!(kinds("Path('out').mkdir()", "python"), [Kind::Files]);
    }

    #[test]
    fn only_writing_files_can_be_allowed_as_a_whole() {
        let allowed: Vec<&str> = ["files", "deletes", "system", "network", "packages", "environment", "database", "secrets",
                                  "exports", "dynamic", "destroys", "bias"].into_iter().filter(|k| allowable(k).is_some()).collect();
        assert_eq!(allowed, ["files"]);
        assert_eq!(reasons("install.packages('dplyr')", "r")[0].kind, "packages");
    }

    /// The popup's `a` on a request: what it allows, by the reasons that ask.
    fn granted(code: &str) -> Option<Vec<String>> {
        reasons(code, "r").iter().filter(|r| r.asks).map(grants).collect::<Option<Vec<_>>>().map(|g| g.concat())
    }

    #[test]
    fn the_same_thing_can_be_allowed_and_what_cant_be_undone_cant() {
        // Overwriting, as a whole; credentials, code Corral can't see, a command, an
        // address, SQL and sending data out, thing by thing.
        let files = Reason { kind: "files", words: "changes files", text: String::new(), asks: true, what: vec!["write.csv → a.csv".into()], mark: None };
        assert_eq!(grants(&files), Some(vec!["files".to_string()]));
        assert_eq!(granted("key <- Sys.getenv('API_TOKEN')"), Some(vec!["secrets: $API_TOKEN".to_string()]));
        assert_eq!(granted("f <- 'x.R'; sys.source(f, envir = e)"), Some(vec!["dynamic: sys.source".to_string()]));
        assert_eq!(granted("download.file(u, 'x.csv'); clipr::write_clip(d)"),
                   Some(vec!["network: download.file".to_string(), "exports: clipr::write_clip".to_string()]));
        // Deleting, packages and ending the session ask every time, and so does a request
        // that also does one of those.
        for code in ["unlink('out', recursive = TRUE)", "install.packages('dplyr')", "q('no')", "rm(list = ls())",
                     "key <- Sys.getenv('API_TOKEN'); unlink('out')"] {
            assert_eq!(granted(code), None, "{code}");
        }
        // A chunk of another language, whose code Corral doesn't read: it asks each time too.
        assert_eq!(chunk_reasons("bash", "rm -r out", Place::default()).iter().map(grants).collect::<Option<Vec<_>>>(), None);
        // SQL by its statement, except one that deletes or replaces data or installs an extension.
        let sql = |code: &str| reasons(code, "sql").iter().filter(|r| r.asks).map(grants).collect::<Option<Vec<_>>>().map(|g| g.concat());
        assert_eq!(sql("UPDATE visits SET region = 'X' WHERE id = 3"), Some(vec!["database: UPDATE".to_string()]));
        assert_eq!(sql("ATTACH 'other.duckdb' AS o"), Some(vec!["database: ATTACH".to_string()]));
        assert_eq!(sql("MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN UPDATE SET x = s.x"), Some(vec!["database: MERGE".to_string()]));
        for code in ["DELETE FROM visits WHERE id = 3", "DROP TABLE visits", "CREATE OR REPLACE TABLE v AS SELECT 1", "INSTALL spatial",
                     "UPDATE visits SET x = 1; DELETE FROM visits", "INSERT OR REPLACE INTO t VALUES (1)",
                     "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED AND s.gone THEN DELETE WHEN MATCHED THEN UPDATE SET x = s.x"] {
            assert_eq!(sql(code), None, "{code}");
        }
        // Removing or replacing a table from R or Python, too.
        for code in ["DBI::dbRemoveTable(con, 'scratch')", "DBI::dbWriteTable(con, 't', d, overwrite = TRUE)"] {
            assert_eq!(granted(code), None, "{code}");
        }
        for code in ["df.to_sql('t', con, if_exists='replace')", "df.write_database('t', uri, if_table_exists='replace')"] {
            let found = reasons(code, "python");
            assert!(found.iter().any(|r| r.asks), "{code}");
            assert_eq!(found.iter().filter(|r| r.asks).map(grants).collect::<Option<Vec<_>>>(), None, "{code}");
        }
        // An address or a command is kept whole: two that start alike are two things.
        let monthly = |y: u32| format!("d <- read.csv('https://data.example.org/exports/monthly/regions/{y}.csv')");
        assert_ne!(granted(&monthly(2025)), granted(&monthly(2026)));
        let long = format!("https://data.example.org/{}/x.csv", "a".repeat(100));
        let r = &reasons(&format!("download.file('{long}', 'x.csv')"), "r")[0];
        assert!(r.what.contains(&long) && r.text.ends_with('…') && r.text.chars().count() < 140, "{}", r.text);
        assert_eq!(grant_words("database: DELETE (etl.R)"), None);
        assert!(grant_words("database: UPDATE (etl.R)").is_some());
        for g in ["files", "secrets: Sys.getenv", "dynamic: sys.source (functions/canal.R)"] {
            assert!(grant_words(g).is_some(), "{g}");
        }
        for g in ["deletes: unlink", "deletes: unlink (wipe())", "packages: install.packages", "network", "dynamic: ", "secrets"] {
            assert_eq!(grant_words(g), None, "{g}");
        }
        assert_eq!(grant_words("dynamic: sys.source (functions/canal.R)").as_deref(), Some("sys.source (functions/canal.R)"));
    }

    /// A script's deletes are allowed while they are the same, told by their mark, which
    /// neither the popup nor the audit log shows. Not one a request types, nor one of a
    /// function of the console's.
    #[test]
    fn a_scripts_deletes_are_allowed_by_their_mark() {
        let (one, two) = ("a".repeat(64), "b".repeat(64));
        let found = |what: &str, mark: Option<&str>| Reason { kind: "deletes", words: "deletes files", text: format!("deletes files: {what}"), asks: true,
                                                              what: vec![what.to_string()], mark: mark.map(String::from) };
        let given = grants(&found("unlink (R/clean.R)", Some(&one))).unwrap();
        assert_eq!(given, [format!("deletes: unlink (R/clean.R) #{one}")]);
        assert!(yes_keeps(&given) && lasts(&given[0]) == Lasts::No && holds(&given[0]) == Holds::InFolder);
        assert_eq!(unmarked(&given[0]), "deletes: unlink (R/clean.R)");
        let words = tr("unlink (R/clean.R) while the script doesn't change", "unlink (R/clean.R) mientras el script no cambie");
        assert_eq!(grant_words(&given[0]).as_deref(), Some(words));
        assert_eq!(grant_words("deletes: unlink (R/clean.R)").as_deref(), Some(words));
        assert!(grant_words("deletes: unlink (R/clean.R) [~/copy]").unwrap().starts_with("unlink (R/clean.R) [~/copy] "));
        for named in ["unlink (R/clean [draft].R)", "unlink (R/clean [draft].R) [~/copy]"] {
            assert!(grant_words(&format!("deletes: {named}")).unwrap().starts_with(&format!("{named} ")), "{named}");
        }
        // The same goes through, named without its mark; another, or one that can't be told, asks.
        assert_eq!(still_asks(&found("unlink (R/clean.R)", Some(&one)), &given, &[]), (None, vec!["deletes: unlink (R/clean.R)".to_string()]));
        for other in [found("unlink (R/clean.R)", Some(&two)), found("unlink (R/clean.R)", None), found("file.remove (R/clean.R)", Some(&one)), found("unlink (b.R)", Some(&one))] {
            assert_eq!(still_asks(&other, &given, &[]).0, Some(other.clone()));
        }
        // A grant edited by hand to have none allows nothing.
        let by_hand = ["deletes: unlink (R/clean.R)".to_string(), "deletes".to_string()];
        for mark in [Some(one.as_str()), None] {
            assert!(still_asks(&found("unlink (R/clean.R)", mark), &by_hand, &[]).0.is_some());
        }
        for (what, mark) in [("unlink (R/clean.R)", None), ("unlink", Some(one.as_str())), ("unlink (wipe())", Some(one.as_str()))] {
            assert_eq!(grants(&found(what, mark)), None, "{what}");
        }
        // Only a delete's grant has one: an address can end like it.
        let address = format!("network: https://example.org/a #{one}");
        assert_eq!(unmarked(&address), address);
    }

    /// What can last past the session: only what a yes keeps, and of that, not a function of
    /// the console's nor a credentials file a request names itself.
    #[test]
    fn what_lasts_is_named_exactly() {
        let var = format!("secrets: $DB_{}", "PASSWORD");
        for g in [var.as_str(), "secrets: .env (any script)", "network: https://example.org/a.csv", "system: cat(\"|gzip > a.gz\")"] {
            assert_eq!(lasts(g), Lasts::ByName, "{g}");
        }
        for (g, script) in [("dynamic: sys.source (functions/canal.R)", "functions/canal.R"), ("system: system2 (/srv/x.R)", "/srv/x.R"),
                            ("network: https://example.org/a.csv (load.R)", "load.R"), ("secrets: Sys.getenv (load.R)", "load.R")] {
            assert_eq!(lasts(g), Lasts::WithScript(script), "{g}");
        }
        for g in ["files", "secrets: Sys.getenv", "secrets: .env", "secrets: Sys.getenv (connect())", "dynamic: source", "dynamic: source (load())",
                  "database: UPDATE (etl.R)", "database: DELETE (etl.R)", "deletes: unlink (a.R)", "packages: install.packages (a.R)", "system: make", ""] {
            assert_eq!(lasts(g), Lasts::No, "{g}");
        }
    }

    /// A plain yes keeps what is named exactly, and only when all of it is.
    #[test]
    fn a_yes_keeps_only_what_its_name_says_exactly() {
        let keeps = |g: &[&str]| yes_keeps(&g.iter().map(|g| g.to_string()).collect::<Vec<_>>());
        for g in ["secrets: $API_TOKEN", "secrets: .env (any script)", "secrets: Sys.getenv (functions/common.R)", "secrets: .env", "secrets: ~/.aws/credentials",
                  "dynamic: sys.source (functions/canal.R)", "system: system2 (cache.R)", "network: https://example.org/a.csv",
                  "exports: clipr::write_clip (report.R)"] {
            assert!(keeps(&[g]), "{g}");
        }
        for g in ["files", "secrets: Sys.getenv", "secrets: os.environ", "dynamic: source", "dynamic: eval", "system: system2", "network: download.file",
                  "exports: clipr::write_clip", "database: UPDATE", "database: UPDATE (etl.R)", "deletes: unlink (a.R)"] {
            assert!(!keeps(&[g]), "{g}");
        }
        let piped: Vec<String> = reasons("write.csv(d, \"|gzip > d.csv.gz\")", "r").iter().filter(|r| r.asks).filter_map(grants).flatten().collect();
        assert!(yes_keeps(&piped), "{piped:?}");
        assert!(!keeps(&[]) && !keeps(&["secrets: .env", "dynamic: source"]));
        assert!(keeps(&["secrets: .env (functions/common.R)", "dynamic: source (run.R)"]));
    }

    #[test]
    fn what_is_allowed_stops_asking_and_what_is_new_still_asks() {
        let found = |kind: &'static str, words: &'static str, what: &[&str]| Reason { kind, words, text: String::new(), asks: true, what: what.iter().map(|w| w.to_string()).collect(), mark: None };
        let r = found("dynamic", "runs code it builds or hides", &["sys.source (functions/common.R)", "eval (functions/common.R)"]);
        let both = vec!["dynamic: sys.source (functions/common.R)".to_string(), "dynamic: eval (functions/common.R)".to_string()];
        assert_eq!(still_asks(&r, &both, &[]), (None, both.clone()));
        // One of them allowed: the other asks, and the popup names only it.
        let (left, applied) = still_asks(&r, &both[..1], &[]);
        let left = left.expect("a new thing found should ask");
        assert_eq!(left.text, "runs code it builds or hides: eval (functions/common.R)");
        assert_eq!(left.what, ["eval (functions/common.R)"]);
        assert_eq!(applied, &both[..1]);
        // Another kind's grant, or another script's, allows nothing here.
        let other = vec!["system: sys.source (functions/common.R)".to_string(), "dynamic: sys.source (run.R)".to_string(), "dynamic: eval".to_string()];
        assert_eq!(still_asks(&r, &other, &[]).0.map(|r| r.what.len()), Some(2));
        // A kind that can't be allowed asks whatever the session holds.
        let del = Reason { kind: "deletes", words: "deletes files", text: "deletes files: unlink".into(), asks: true, what: vec!["unlink".into()], mark: None };
        assert_eq!(still_asks(&del, &["deletes: unlink".to_string(), "deletes".to_string()], &[]).0, Some(del.clone()));
        let over = Reason { kind: "files", words: "changes files", text: "x".into(), asks: true, what: vec!["saveRDS → a.rds".into()], mark: None };
        assert_eq!(still_asks(&over, &["files".to_string()], &[]), (None, vec!["files".to_string()]));
    }

    /// The variables a script reads by their names, and those of the scripts it runs: what it
    /// can be told apart from its code. Not one whose name the code makes up, nor one in a
    /// comment.
    #[test]
    fn the_variables_a_script_and_its_scripts_read_are_named() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-variables-{}", std::process::id())));
        std::fs::write(dir.join("helpers.R"), "limit <- as.numeric(Sys.getenv('MOST_SECONDS', '300'))\nout <- Sys.getenv(\"OUT\")\n").unwrap();
        let weekly = "# Sys.getenv('OLD')\nfirm <- identical(Sys.getenv(\"REGISTER\"), \"1\")\nsource('helpers.R')\nx <- Sys.getenv(c('OUT', 'YEAR'))\ny <- Sys.getenv(v)\nall <- Sys.getenv()\n";
        let judge = |code: &str| with_variables_named(code, "r", || script_reasons("r", code, Place { folder: Some(&*dir), ..Place::default() }, "weekly.R")).1;
        assert_eq!(judge(weekly), ["REGISTER", "OUT", "YEAR", "MOST_SECONDS"]);
        assert!(judge("x <- 1").is_empty());
        let py = "import os\nfirm = os.environ.get('REGISTER') == '1'\nyear = os.environ[\"YEAR\"]\nmode = os.getenv('MODE', 'test')\n";
        assert_eq!(with_variables_named(py, "python", || ()).1, ["REGISTER", "YEAR", "MODE"]);
        // Judged without asking for them, nothing is kept for the next one.
        assert!(VARIABLES_NAMED.with(|v| v.borrow().is_none()));
    }

    /// The same credentials are one thing, whichever script reads them: on a real project
    /// each script that connected to the database asked again. Another variable or file
    /// asks, and so does a request that names the file itself, which can print it.
    #[test]
    fn a_credential_is_allowed_by_what_it_is() {
        let [key, other] = ["DB", "OTHER"].map(|who| format!("{who}_{}", "PASSWORD"));
        let connect = |v: &str| format!("load_dot_env(here::here(\".env\"))\ncon <- connect(user = Sys.getenv(\"DB_USER\"), password = Sys.getenv(\"{v}\"))");
        let left = |found: Vec<Reason>, allows: &[String]| -> Vec<String> {
            found.iter().filter(|r| r.asks).filter_map(|r| still_asks(r, allows, &[]).0).flat_map(|r| r.what).collect()
        };
        let script = |v: &str, name: &str| script_reasons("r", &connect(v), Place::default(), name).into_iter().map(|r| in_script(r, name)).collect::<Vec<_>>();
        let first = script(&key, "scripts/one.R");
        assert_eq!(first[0].text, format!("{}: ${key} (scripts/one.R), .env (scripts/one.R)", Kind::Secrets.words()));
        let given = grants(&first[0]).unwrap();
        assert_eq!(given, [format!("secrets: ${key}"), "secrets: .env (any script)".to_string()]);
        assert!(yes_keeps(&given));
        // Another script, and a function of the console's.
        assert!(left(script(&key, "scripts/two.R"), &given).is_empty());
        let fns = vec![("connect_db".to_string(), format!("function () \n{{\n{}\n}}", connect(&key)))];
        assert!(left(reasons_in("connect_db()", "r", Place { functions: Some(&fns), ..Place::default() }), &given).is_empty());
        // Another variable: it asks, named.
        assert_eq!(left(script(&other, "scripts/two.R"), &given), [format!("${other} (scripts/two.R)")]);
        // The file named in the request itself: what it holds can come back to the agent.
        assert_eq!(left(reasons("readLines('.env')", "r"), &given), [".env"]);
        // Allowed there, it is for the scripts as well.
        assert!(left(script(&key, "scripts/two.R"), &[given[0].clone(), "secrets: .env".to_string()]).is_empty());
        // A name the code makes up can be any: it isn't named. Written there, each is; Python's, too.
        let names = |code: &str, lang: &str| reasons(code, lang).into_iter().filter(|r| r.kind == "secrets").flat_map(|r| r.what).collect::<Vec<_>>();
        assert_eq!(names(&format!("for (v in c('DB_USER', '{key}')) print(nchar(Sys.getenv(v)))"), "r"), ["Sys.getenv"]);
        assert_eq!(names("Sys.getenv(paste0(who, '_TOKEN'))", "r"), ["Sys.getenv"]);
        assert_eq!(names(&format!("x <- Sys.getenv(c('DB_USER', \"{key}\",\n  '{other}'), unset = NA)"), "r"), [format!("${key}"), format!("${other}")]);
        assert_eq!(names("all <- Sys.getenv(); f('the token')", "r"), ["Sys.getenv()"]);
        assert_eq!(names(&format!("import os\na = os.environ['{key}']\nb = os.getenv(\"{other}\", '')\nc = os.environ.get('HOME')"), "python"), [format!("${key}"), format!("${other}")]);
        // A variable that is no secret, next to a string that names one: nothing is read.
        assert!(names("base <- Sys.getenv('DATA_FOLDER', unset = '~/data'); stop('Set the token first')", "r").is_empty());
    }

    /// `a` on what a script does holds for the functions the console loaded from it, while
    /// they are what the script defines: on a real project, the popup asked twice in two
    /// minutes for the same credentials, once loading the helpers and once calling one.
    #[test]
    fn what_a_script_was_allowed_holds_for_the_functions_loaded_from_it() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-risk-{}-loaded", std::process::id())));
        let session = dir.join("session");
        std::fs::create_dir_all(dir.join("functions")).unwrap();
        std::fs::create_dir_all(&session).unwrap();
        let (key, other) = ("north", "south");
        let body = |rules: &str| format!("function() {{ # the rules\n  sys.source(path, envir = e)\n  system2('rules-{rules}')\n}}");
        let script = |rules: &str| format!("# Helpers\r\nload_rules <- {}\r\nother <- \\(x) x + 1 # one\r\n", body(rules).replace('\n', "\r\n"));
        std::fs::write(dir.join("functions/common.R"), script(key)).unwrap();
        let printed = |rules: &str| format!("function () \n{{\n    sys.source(path, envir = e)\n    system2(\"rules-{rules}\")\n}}");
        let console = |listed: &[(&str, String, &str)]| {
            let fns = listed.iter().map(|(n, code, source)| crate::json::obj(vec![("name", (*n).into()), ("code", code.as_str().into()), ("source", (*source).into())])).collect();
            std::fs::write(session.join("functions.json"), crate::json::obj(vec![("functions", crate::json::Value::Arr(fns))]).to_json()).unwrap();
        };
        let allows = ["system: system2 (functions/common.R)".to_string(), "dynamic: sys.source (functions/common.R)".to_string()];
        // What still asks in `code`, and the grants that applied.
        let left = |code: &str, lang: &str, allows: &[String]| {
            let fns = session_functions(&session);
            let place = Place { folder: Some(&*dir), since: None, functions: Some(&fns) };
            let loaded = grants_in_functions(allows, &session, lang, Some(&*dir));
            let (mut asks, mut applied) = (Vec::new(), Vec::new());
            for r in reasons_in(code, lang, place).iter().filter(|r| r.asks) {
                let (l, used) = still_asks(r, allows, &loaded);
                asks.extend(l.map(|r| format!("{}: {}", r.kind, r.what.join(", "))));
                applied.extend(used);
            }
            (asks, applied)
        };
        let asks_both = vec!["system: system2 (load_rules())".to_string(), "dynamic: sys.source (load_rules())".to_string()];

        // As loaded: the same things stop asking, and the log gets the grants as given.
        console(&[("load_rules", printed(key), &body(key)), ("other", "function (x) \nx + 1".into(), "\\(x) x + 1")]);
        let (asks, applied) = left("d <- query(load_rules())", "r", &allows);
        assert!(asks.is_empty(), "{asks:?}");
        assert_eq!(applied, allows);
        // Through another function of the console's that calls it, too.
        console(&[("load_rules", printed(key), &body(key)), ("read_all", "function () \nquery(load_rules())".into(), "")]);
        assert!(left("d <- read_all()", "r", &allows).0.is_empty());
        // One of the two allowed: the other asks. Nothing allowed for the script, all does.
        console(&[("load_rules", printed(key), &body(key))]);
        assert_eq!(left("load_rules()", "r", &allows[..1]).0, ["dynamic: sys.source (load_rules())"]);
        assert_eq!(left("load_rules()", "r", &[]).0, asks_both);
        assert_eq!(left("load_rules()", "r", &["system: system2 (load())".to_string()]).0, asks_both);

        // Defined again in the console, by hand or from another file: it asks.
        console(&[("load_rules", printed(other), "")]);
        assert_eq!(left("load_rules()", "r", &allows).0, asks_both);
        console(&[("load_rules", printed(other), &body(other))]);
        assert_eq!(left("load_rules()", "r", &allows).0, asks_both);
        // The script changed after it was loaded, or is gone: it asks.
        console(&[("load_rules", printed(key), &body(key))]);
        std::fs::write(dir.join("functions/common.R"), script(other)).unwrap();
        assert_eq!(left("load_rules()", "r", &allows).0, asks_both);
        std::fs::remove_file(dir.join("functions/common.R")).unwrap();
        assert_eq!(left("load_rules()", "r", &allows).0, asks_both);

        // What can't be allowed asks, whatever the script was allowed.
        std::fs::write(dir.join("clean.R"), "wipe <- function(p) unlink(p)\n").unwrap();
        console(&[("wipe", "function (p) \nunlink(p)".into(), "function(p) unlink(p)")]);
        assert_eq!(left("wipe('out')", "r", &["deletes: unlink (clean.R)".to_string()]).0, ["deletes: unlink (wipe())"]);

        // Python: the console gives each function's own text, after its file's imports.
        let def = format!("def load_rules():\n    return subprocess.run(['{key}'])\n");
        std::fs::write(dir.join("helpers.py"), format!("import subprocess\n\n{def}\n\ndef other():\n    return 1\n")).unwrap();
        let code = |def: &str| format!("import subprocess\n{def}");
        console(&[("load_rules", code(&def), "")]);
        let (asks, _) = left("load_rules()", "python", &[]);
        assert_eq!(asks.len(), 1, "{asks:?}");
        let what = reasons_in("%run helpers.py\nload_rules()", "python", Place { folder: Some(&*dir), ..Place::default() }).iter().filter(|r| r.asks)
            .map(grants).collect::<Option<Vec<_>>>().unwrap().concat();
        assert!(what.iter().all(|g| g.ends_with(" (helpers.py)")), "{what:?}");
        assert!(left("load_rules()", "python", &what).0.is_empty());
        console(&[("load_rules", code(&def.replace(key, other)), "")]);
        assert_eq!(left("load_rules()", "python", &what).0.len(), 1);
    }
}
