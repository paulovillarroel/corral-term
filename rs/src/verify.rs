//! `corral verify`: reruns an R or Python script from scratch, apart from your session, and
//! keeps a receipt of what it found. It is the evidence that what goes out (a table, a
//! model, a report's numbers) comes from the script and the project's files, not from
//! objects left in a session or steps run once by hand.
//!
//! The script runs in a copy of its project (state_dir/verify/run-<id>/project), so none of
//! your files change, in a fresh R or Python started there: the R and libraries the
//! console uses, with the project's .Rprofile (where renv activates its library) but not
//! ~/.Rprofile; for Python, uv with the console's packages, as the console starts. Tools'
//! folders aren't copied: .git, renv, .venv and venv are linked from the project, so git,
//! renv's library and the virtual environment work as there; the rest of them (caches) are
//! left out. A link in the project stays a link. The copy is removed when the run ends.
//!
//! r/verify.R and py/verify.py run the script and record what corral eval records about a
//! request: the checks (stopifnot, assert), the warnings, random numbers and seeds, the
//! packages. Corral lists the copy before and after, and compares each file the script
//! wrote with the project's: the same, different, or not there. The run can write only in
//! its copy, its temporary files, the caches and the tools' folders it links (crate::
//! contain): a script that writes elsewhere, by a full path or one built from a config
//! outside the project, gets an error there, and the run fails naming the file. Where that
//! can't be had, the receipt says so, and Corral lists your project before and after: a
//! full path to it gets past the copy, and the receipt says that too.
//!
//! The receipt (state_dir/verify/<id>.json, the run's output in <id>.log) says it all, with
//! one of four results:
//!   verified    it ran to its end, every check held, and each file it wrote that the
//!               project has is the same there;
//!   differs     it ran to its end, but files it wrote differ from the project's;
//!   failed      an error, a check that failed, or it stopped before its end;
//!   unverified  it didn't run: stopped at the time limit, or it couldn't start.
//! A run that didn't end is never counted as passing.

use crate::env;
use crate::files::{self, Listing};
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// How long a run may take, unless --timeout says otherwise.
const DEFAULT_TIMEOUT: u64 = 600;
/// Tools' folders at the project's top linked into the copy: git, renv's library and a
/// virtual environment, read there as in the project.
const LINKED: &[&str] = &[".git", "renv", ".venv", "venv"];
/// Files that can hold the time they were written or random identifiers, so two runs
/// can differ with the same content.
const STAMPED: &[&str] = &["pdf", "xlsx", "docx", "pptx", "html", "htm", "svg", "zip", "odt", "ods"];
/// The longest a verification waits for a listing of the project or its copy.
const LIST_LIMIT: Duration = Duration::from_secs(120);
/// At most this many files in the report; the receipt has them all.
const SHOWN: usize = 20;

fn usage() -> &'static str {
    tr("usage: corral verify [SCRIPT] [--timeout SECONDS] [--root FOLDER]",
       "uso: corral verify [SCRIPT] [--timeout SEGUNDOS] [--root CARPETA]")
}

pub fn run(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    let (mut given, mut timeout, mut root, mut popup) = (Vec::new(), DEFAULT_TIMEOUT, None::<PathBuf>, false);
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--popup" => popup = true,
            "--timeout" => timeout = rest.next().and_then(|t| t.parse().ok()).filter(|t| *t > 0).ok_or(usage())?,
            "--root" => root = Some(PathBuf::from(rest.next().ok_or(usage())?)),
            o if o.starts_with("--") => return Err(trf!("unknown option {o}\n{}", "opción desconocida {o}\n{}", usage())),
            f => given.push(f.to_string()),
        }
    }
    if given.len() > 1 {
        return Err(usage().into());
    }
    // A person's run saves the script in the editor first; an agent's runs it as it is on
    // disk, without touching what the person hasn't saved.
    let agent = crate::theme::agent_caller();
    let script = script_file(given.first(), !agent)?;
    let lang = lang_of(&script).ok_or_else(|| trf!("{} isn't an R or Python script (.R, .py); a document is rendered with corral render",
                                                    "{} no es un script de R o Python (.R, .py); un documento se renderiza con corral render",
                                                    script.display()))?;
    let root = project_root(&script, root.as_deref())?;
    let allowed = if agent { Some(agent_may_verify(&script, &root, lang)) } else { None };
    if popup && env::in_herdr() && !agent {
        let (s, r, t) = (script.display().to_string(), root.display().to_string(), timeout.to_string());
        return crate::vars::open_popup("verify", &[("CORRAL_VERIFY_FILE", &s), ("CORRAL_VERIFY_ROOT", &r), ("CORRAL_VERIFY_TIMEOUT", &t)]);
    }
    // An agent whose rules keep results from it gets how it went, not what was printed.
    let rules = crate::profile::script_rules(&script, &root);
    let kept = (agent && (rules.sensitive || rules.output != "full")).then_some(if rules.sensitive { "structure" } else { rules.output });
    if !agent {
        println!("{}\n", trf!("Corral reruns {} from scratch, in a copy of {}…", "Corral vuelve a correr {} desde cero, en una copia de {}…",
                              shown_path(&script, &root), crate::profile::short(&root)));
    }
    let receipt = verify(&script, &root, lang, timeout, !agent, allowed.as_ref().map(|(_, _, code, contained)| (code.as_str(), *contained)));
    for line in report(&receipt, agent, kept) {
        println!("{}{line}", if agent { "[corral] " } else { "" });
    }
    if let Some((access, why, code, _)) = allowed {
        audit(&script, &code, &access, &why, &receipt);
    }
    match receipt.get("status").str() {
        Some("verified") => Ok(()),
        Some("unverified") => std::process::exit(2),
        _ => std::process::exit(1),
    }
}

/// `corral _verify`, in the popup the palette opens: the run of CORRAL_VERIFY_FILE, its
/// output as it comes, then what it found, until Enter closes it.
pub fn popup(_args: &[String]) -> Result<(), String> {
    // Yours alone, with what it prints: an agent's run is corral verify, under its rules.
    if crate::theme::agent_caller() {
        return Err(tr("corral _verify is the palette's popup; an agent runs corral verify", "corral _verify es la ventana de la paleta; un agente usa corral verify").into());
    }
    let var = |k: &str| std::env::var(k).map_err(|_| trf!("{k} is missing", "falta {k}"));
    let script = PathBuf::from(var("CORRAL_VERIFY_FILE")?);
    let root = PathBuf::from(var("CORRAL_VERIFY_ROOT")?);
    let timeout = var("CORRAL_VERIFY_TIMEOUT")?.parse().unwrap_or(DEFAULT_TIMEOUT);
    let lang = lang_of(&script).unwrap_or("r");
    println!("{}\n", trf!("Corral reruns {} from scratch, in a copy of {}…", "Corral vuelve a correr {} desde cero, en una copia de {}…",
                          shown_path(&script, &root), crate::profile::short(&root)));
    let receipt = verify(&script, &root, lang, timeout, true, None);
    println!();
    for line in report(&receipt, false, None) {
        println!("{line}");
    }
    // A run that can be approved is approved here, with a key, after a second agent's
    // review if you want one: the decision is yours.
    if !crate::review::decide(&script, &root, lang, &receipt, None) {
        return Ok(());
    }
    println!("\n{}", tr("Enter closes this window.", "Enter cierra esta ventana."));
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    Ok(())
}

/// The script named, or the one in the editor (saved first when `save`).
pub(crate) fn script_file(given: Option<&String>, save: bool) -> Result<PathBuf, String> {
    let file = match given {
        Some(f) => std::path::absolute(f).map_err(|e| format!("{f}: {e}"))?,
        None => crate::workspace::editor_file(save)?.ok_or(tr(
            "no script to verify: open it in the script editor, or name it (corral verify analysis.R)",
            "no hay script que verificar: ábrelo en el editor de scripts, o nómbralo (corral verify analisis.R)"))?,
    };
    if !file.is_file() {
        return Err(trf!("{} doesn't exist (save it first)", "{} no existe (guárdalo primero)", file.display()));
    }
    Ok(file)
}

pub(crate) fn lang_of(file: &Path) -> Option<&'static str> {
    match file.extension()?.to_str()? {
        "R" | "r" => Some("r"),
        "py" => Some("python"),
        _ => None,
    }
}

/// The folder the script runs from, which is copied: the one given; else the folder of
/// the console the script is in (where the session ran it); else the nearest folder
/// above the script that marks a project (.git, an .Rproj, renv.lock, pyproject.toml,
/// DESCRIPTION, _quarto.yml, .here), as here() finds it; else the script's own folder.
/// Never your home folder itself, nor the root.
pub(crate) fn project_root(script: &Path, given: Option<&Path>) -> Result<PathBuf, String> {
    let script = std::fs::canonicalize(script).map_err(|e| format!("{}: {e}", script.display()))?;
    if let Some(g) = given {
        let g = std::fs::canonicalize(g).map_err(|e| format!("{}: {e}", g.display()))?;
        return if script.starts_with(&g) { Ok(g) } else {
            Err(trf!("{} isn't inside {}", "{} no está dentro de {}", script.display(), g.display()))
        };
    }
    Ok(folder_root(script.parent().unwrap_or(Path::new("/"))))
}

/// The project folder `folder` (its real path) is in, found as project_root finds a script's.
pub(crate) fn folder_root(folder: &Path) -> PathBuf {
    let home = std::fs::canonicalize(env::home()).unwrap_or_else(|_| env::home());
    let fits = |d: &Path| folder.starts_with(d) && d != home && d.parent().is_some();
    let consoles = crate::console::pick_session().into_iter()
        .filter_map(|s| s.get("started_in").str().or(s.get("cwd").str()).map(PathBuf::from))
        .filter_map(|d| std::fs::canonicalize(d).ok());
    if let Some(d) = consoles.into_iter().find(|d| fits(d)) {
        return d;
    }
    marked_folder(folder).unwrap_or_else(|| folder.to_path_buf())
}

/// The closest folder, from `folder` (its real path) up to your home folder, with what
/// marks a project: a repository, renv's or uv's files, a Quarto or RStudio project.
pub(crate) fn marked_folder(folder: &Path) -> Option<PathBuf> {
    let home = std::fs::canonicalize(env::home()).unwrap_or_else(|_| env::home());
    const MARKS: &[&str] = &[".git", "renv.lock", "pyproject.toml", "uv.lock", "DESCRIPTION", "_quarto.yml", ".here"];
    let marked = |d: &Path| MARKS.iter().any(|m| d.join(m).exists())
        || std::fs::read_dir(d).map(|it| it.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".Rproj"))).unwrap_or(false);
    folder.ancestors().take_while(|d| *d != home && d.parent().is_some()).find(|d| marked(d)).map(Path::to_path_buf)
}

/// The script's path from the project's folder, as the report shows it.
pub(crate) fn shown_path(script: &Path, root: &Path) -> String {
    let script = std::fs::canonicalize(script).unwrap_or_else(|_| script.to_path_buf());
    script.strip_prefix(root).map(|p| p.display().to_string()).unwrap_or_else(|_| script.display().to_string())
}

/// An agent's run runs the script's code, so its rules apply as to `corral eval` and to
/// a render (crate::quarto): on runs it, off refuses, balanced asks only about what is high
/// risk, and ask (or a sensitive project) always asks. The copy and containment
/// (crate::contain) keep its writes in its own folders, so overwriting files asks only
/// where the run can't be contained; the network and system commands are judged as in a
/// console. When they don't let it run, it says why and exits 3; nothing ran.
/// Otherwise, the rule that let it run, what asked and the code judged, for the audit log
/// and for verify(), which runs only that code, and whether overwriting files was let go
/// because runs here are contained, which the run then must be.
fn agent_may_verify(script: &Path, root: &Path, lang: &str) -> (String, Vec<String>, String, bool) {
    let rules = crate::profile::script_rules(script, root);
    let access = if rules.sensitive && rules.access != "off" { "ask" } else { rules.access };
    let code = std::fs::read_to_string(script).unwrap_or_default();
    // The script runs from scratch, without the console's functions.
    let place = crate::risk::Place { folder: Some(root), since: None, functions: None };
    let contained = crate::contain::available().is_ok();
    let why: Vec<String> = crate::risk::with_scripts_read(|| crate::risk::chunk_reasons(lang, &code, place)).0
        .into_iter().filter(|r| r.asks && !(contained && r.kind == "files") && !in_the_copy(r, root)).map(|r| r.text).collect();
    let entry = |decision: &str, note: Option<&str>| {
        let mut e = audit_entry(decision, script, &code, access, &why);
        if let Some(n) = note {
            e.set("note", n.into());
        }
        crate::audit::record(e);
    };
    match access {
        "on" => return (access.into(), Vec::new(), code, contained),
        "balanced" if why.is_empty() => return (access.into(), Vec::new(), code, contained),
        "off" => {
            entry("blocked", None);
            println!("{}", tr("[corral] agents can't run code here (corral config agents off), and verifying runs the script: it didn't run. Ask the user to verify it from the palette.",
                              "[corral] los agentes no pueden ejecutar código aquí (corral config agents off), y verificar ejecuta el script: no corrió. Pídele al usuario que lo verifique desde la paleta."));
            std::process::exit(3);
        }
        _ => {}
    }
    let name = script.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match crate::eval::approve_verify(&name, &code, lang, &why) {
        Ok(crate::eval::Approval::Refused(note)) => {
            entry("refused", note.as_deref());
            match &note {
                Some(n) => {
                    println!("{}", tr("[corral] the user refused to let Corral rerun this script: it didn't run. They said why; take it into account:",
                                      "[corral] el usuario no dejó que Corral volviera a correr este script: no corrió. Dijo por qué; tenlo en cuenta:"));
                    println!("[corral] \"{n}\"");
                }
                None => println!("{}", tr("[corral] the user refused to let Corral rerun this script: it didn't run. Don't ask again unless they ask for it.",
                                          "[corral] el usuario no dejó que Corral volviera a correr este script: no corrió. No lo vuelvas a pedir salvo que te lo pida.")),
            }
            std::process::exit(3);
        }
        Ok(_) => {
            // The popup can wait minutes: a script that changed meanwhile isn't the one approved.
            if std::fs::read_to_string(script).unwrap_or_default() != code {
                entry("not approved", Some("changed while the popup waited"));
                println!("{}", tr("[corral] the script changed while the user was deciding: it didn't run. Run corral verify again.",
                                  "[corral] el script cambió mientras el usuario decidía: no corrió. Vuelve a correr corral verify."));
                std::process::exit(3);
            }
            (access.into(), why, code, contained)
        }
        Err(e) => {
            entry("not approved", None);
            println!("[corral] {e}");
            std::process::exit(3);
        }
    }
}

/// What asks in a console but stays in the copy here: overwriting files the script names
/// by a path inside the project (`write.csv → results/table1.csv`), and ending the
/// session or clearing its objects, which is a run's own R or Python. Where the run can't
/// be contained, a full path, a path with `..` or a path through a link in the project
/// (`raw.csv` → a file elsewhere: the copy keeps the link) still asks; a deletion whose
/// files Corral can't name always does.
fn in_the_copy(r: &crate::risk::Reason, root: &Path) -> bool {
    let through_link = |p: &str| {
        let mut at = root.to_path_buf();
        p.split(['/', '\\']).filter(|c| !c.is_empty() && *c != ".").any(|c| {
            at.push(c);
            std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink())
        })
    };
    let inside = |p: &str| !(p.starts_with('/') || p.starts_with('~') || p.split(['/', '\\']).any(|c| c == "..") || through_link(p));
    match r.kind {
        "destroys" => true,
        "files" => !r.what.is_empty() && r.what.iter().all(|w| w.split_once(" → ").is_some_and(|(_, p)| inside(p))),
        _ => false,
    }
}

fn audit_entry(decision: &str, script: &Path, code: &str, access: &str, why: &[String]) -> Value {
    let mut e = obj(vec![
        ("decision", decision.into()),
        ("lang", "verify".into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
        ("access", access.into()),
        ("file", script.display().to_string().into()),
        ("code", code.into()),
    ]);
    if !why.is_empty() {
        e.set("why", Value::Arr(why.iter().map(|w| Value::from(w.as_str())).collect()));
        e.set("asked", true.into());
    }
    e
}

/// The audit line for an agent's run that its rules let run: the code that ran, with the
/// result and receipt.
fn audit(script: &Path, code: &str, access: &str, why: &[String], receipt: &Value) {
    let mut e = audit_entry("allowed", script, code, access, why);
    e.set("verified", receipt.get("status").clone());
    e.set("receipt", receipt.get("receipt_file").clone());
    crate::audit::record(e);
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = crate::sha256::Sha256::new();
    h.update(bytes);
    h.finish().iter().map(|b| format!("{b:02x}")).collect()
}

/// Where the receipts are, and the copies while they run.
pub(crate) fn verify_dir() -> PathBuf {
    env::state_dir().join("verify")
}

/// Reruns `script` from scratch in a copy of `root`, and returns its receipt, also saved.
/// With `live`, what the script prints shows as it runs.
/// `judged`: the code an agent's rules judged (and you approved, if they asked); the run
/// is of those bytes or of none.
fn verify(script: &Path, root: &Path, lang: &str, timeout: u64, live: bool, judged: Option<(&str, bool)>) -> Value {
    verify_run(script, root, lang, timeout, live, judged, None)
}

/// The same run, with a reviewer's checks after the script (crate::review): each (id, code)
/// runs on its own, and whether it held is in `review_checks`. Its record is saved as
/// review-<id>-run.json, which is never taken for a receipt.
pub(crate) fn run_with_checks(script: &Path, root: &Path, lang: &str, timeout: u64, checks: &[(String, String)]) -> Value {
    verify_run(script, root, lang, timeout, false, None, Some(checks))
}

fn verify_run(script: &Path, root: &Path, lang: &str, timeout: u64, live: bool, judged: Option<(&str, bool)>,
              checks: Option<&[(String, String)]>) -> Value {
    let dir = verify_dir();
    let _ = std::fs::create_dir_all(&dir);
    env::make_private(&dir);
    remove_old(&dir);
    let (y, mo, d, h, mi, s) = env::local_now();
    let id = sortable_id();
    let run = dir.join(format!("run-{id}"));
    let copy = run.join("project");
    // Its temporary files, in a folder of its own: in the system's temporary folder, where
    // a path stays short (a Unix socket's can't pass 107 characters, and Python's
    // multiprocessing makes one there), else in the run's.
    let tmp = private_tmp(&id).unwrap_or_else(|| run.join("tmp"));
    let rel = shown_path(script, root);
    let mut receipt = obj(vec![
        ("receipt", 1.0.into()),
        ("id", id.as_str().into()),
        ("time", format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}").into()),
        ("script", rel.as_str().into()),
        ("root", root.display().to_string().into()),
        ("lang", lang.into()),
        ("timeout", (timeout as f64).into()),
    ]);
    let script_sha = match judged {
        Some((code, _)) => Some(sha256_hex(code.as_bytes())),
        None => files::sha256_file(script),
    };
    if let Some(h) = &script_sha {
        receipt.set("script_sha256", h.as_str().into());
    }
    let stem = if checks.is_some() { format!("review-{id}-run") } else { id.clone() };
    let receipt_file = dir.join(format!("{stem}.json"));
    let log_file = dir.join(format!("{stem}.log"));
    receipt.set("receipt_file", receipt_file.display().to_string().into());
    receipt.set("log", log_file.display().to_string().into());
    let finish = |mut receipt: Value, status: &str, why: Option<String>| {
        receipt.set("status", status.into());
        if let Some(w) = why {
            receipt.set("why", w.into());
        }
        let _ = std::fs::remove_dir_all(&run);
        let _ = std::fs::remove_dir_all(&tmp);
        if let Err(e) = env::write_private(&receipt_file, receipt.to_json_pretty(2).as_bytes()) {
            // Never a pass without its record, nor a path to a receipt that isn't there.
            receipt.set("status", "unverified".into());
            receipt.set("why", trf!("couldn't save the receipt: {e}", "no pude guardar el recibo: {e}").into());
            receipt.set("receipt_file", Value::Null);
        }
        receipt
    };
    // Corral's state folder inside the project would be copied into itself.
    if std::fs::canonicalize(&dir).is_ok_and(|d| d.starts_with(root)) {
        return finish(receipt, "unverified", Some(trf!("Corral's state folder ({}) is inside the project, so the project can't be copied",
                                                       "la carpeta de estado de Corral ({}) está dentro del proyecto, así que no se puede copiar", dir.display())));
    }

    // The project as it is: what the copy starts from, and what the run must not change.
    let project = match list_whole(root) {
        Ok(l) => l,
        Err(e) => {
            let why = if e == "too many files" {
                trf!("the project has more than {} files to copy (corral verify --root FOLDER for a smaller one)",
                     "el proyecto tiene más de {} archivos que copiar (corral verify --root CARPETA para una más chica)", files::MAX_FILES)
            } else if e == "slow" {
                trf!("listing the project took longer than {} s", "listar el proyecto tardó más de {} s", LIST_LIMIT.as_secs())
            } else if let Some(folders) = e.strip_prefix("unread: ") {
                trf!("folders in the project couldn't be read ({folders}), and a verification can't vouch for files it can't read",
                     "no se pudieron leer carpetas del proyecto ({folders}), y una verificación no puede responder por archivos que no lee")
            } else {
                trf!("couldn't read {}", "no pude leer {}", root.display())
            };
            return finish(receipt, "unverified", Some(why));
        }
    };
    receipt.set("project_files", project_record(&project));
    receipt.set("project_links", links_record(root));
    let started = Instant::now();
    match copy_project(root, &copy) {
        Ok((n, bytes, linked)) => receipt.set("copy", obj(vec![
            ("files", (n as f64).into()), ("bytes", (bytes as f64).into()),
            ("seconds", round(started.elapsed().as_secs_f64()).into()),
            ("linked", Value::Arr(linked.into_iter().map(Value::from).collect())),
        ])),
        Err(e) => return finish(receipt, "unverified", Some(trf!("couldn't copy the project: {e}", "no pude copiar el proyecto: {e}"))),
    }
    // What runs is the copy's script: the one hashed above (and judged), or no run.
    if script_sha.is_none() || files::sha256_file(&copy.join(&rel)) != script_sha {
        return finish(receipt, "unverified", Some(tr("the script changed as the run started: verify it again", "el script cambió al empezar la corrida: verifícalo de nuevo").into()));
    }
    let Ok(before) = list_whole(&copy) else {
        return finish(receipt, "unverified", Some(tr("couldn't list the copy", "no pude listar la copia").into()));
    };
    let result = run.join("result.json");
    let (mut cmd, profile) = match command(lang, &copy.join(&rel), &result, &copy, root) {
        Ok(c) => c,
        Err(e) => return finish(receipt, "unverified", Some(e)),
    };
    receipt.set("profile", profile.map(Value::from).unwrap_or(Value::Null));
    if let Some(list) = checks {
        let folder = run.join("checks");
        let ext = if lang == "r" { "R" } else { "py" };
        let written = std::fs::create_dir_all(&folder).is_ok()
            && list.iter().all(|(id, code)| std::fs::write(folder.join(format!("{id}.{ext}")), code).is_ok());
        if !written {
            return finish(receipt, "unverified", Some(tr("couldn't write the checks", "no pude escribir las comprobaciones").into()));
        }
        cmd.env("VERIFY_CHECKS", &folder);
    }
    let Ok(log) = std::fs::File::create(&log_file) else {
        return finish(receipt, "unverified", Some(tr("couldn't write the log", "no pude escribir el registro").into()));
    };
    let (out, err) = match (log.try_clone(), log.try_clone()) {
        (Ok(o), Ok(e)) => (o, e),
        _ => return finish(receipt, "unverified", Some(tr("couldn't write the log", "no pude escribir el registro").into())),
    };
    // The run writes only in its own folders (the copy, its temporary files), the caches and
    // the tools' folders the copy links to (crate::contain): a script that writes elsewhere
    // by a full path, or by one built from a config outside the project, is stopped there,
    // as by a file it may not write, and the receipt names what it tried.
    if std::fs::create_dir_all(&tmp).is_ok() {
        cmd.env("TMPDIR", &tmp).env("TMP", &tmp).env("TEMP", &tmp);
    }
    // uv's cache and Pythons where uv puts them with no config file (a uv.toml, the
    // project's or one above, could name any folder), and the run told to use that cache,
    // which wins over any uv.toml.
    let (uv_cache, uv_python) = match (lang, env::which("uv")) {
        ("python", Some(uv)) => crate::contain::uv_dirs(&uv, &run),
        _ => (None, None),
    };
    if let Some(cache) = &uv_cache {
        cmd.env("UV_CACHE_DIR", cache);
    }
    let own: Vec<&Path> = [Some(run.as_path()), Some(tmp.as_path()), uv_cache.as_deref(), uv_python.as_deref()].into_iter().flatten().collect();
    let allowed = crate::contain::verify_allowed(&own, root, LINKED);
    let (contained, kept) = crate::contain::writes_only_in(&mut cmd, &allowed);
    match &contained {
        Ok(how) => receipt.set("contained", (*how).into()),
        Err(why) => receipt.set("not_contained", why.as_str().into()),
    }
    if let Some(why) = uncontained_refused(judged.is_some_and(|(_, relied)| relied), &contained) {
        return finish(receipt, "unverified", Some(why));
    }
    // Its own process group: what the script starts (a cluster's workers) stops with it.
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd.current_dir(&copy).stdin(Stdio::null()).stdout(out).stderr(err);
    let ran = Instant::now();
    let spawned = cmd.spawn();
    drop(kept);
    let child = match spawned {
        Ok(c) => c,
        Err(e) => {
            let what = if lang == "r" { "R" } else { "uv" };
            return finish(receipt, "unverified", Some(trf!("{what} didn't start: {e}", "{what} no partió: {e}")));
        }
    };
    let (exit, timed_out) = wait_for(child, Duration::from_secs(timeout), &log_file, &run.join("pid"), live);
    receipt.set("seconds", round(ran.elapsed().as_secs_f64()).into());
    let started_up = run.join("pid").is_file();
    if let Some(code) = exit.and_then(|e| e.code()) {
        receipt.set("exit", (code as f64).into());
    }

    // What the session measured, read and checked as corral eval reads a request's.
    let outcome = env::read_json(&result);
    for (k, v) in crate::eval::runtime_facts(&outcome) {
        receipt.set(k, v);
    }
    if let Some(v) = outcome.get("version").str().filter(|v| v.len() < 40) {
        receipt.set("version", v.into());
    }
    if let Some(e) = outcome.get("error").str() {
        receipt.set("error", crate::audit::one_line(e).chars().take(500).collect::<String>().into());
    }
    let shapes = objects(&outcome);
    if !shapes.is_empty() {
        receipt.set("objects", Value::Arr(shapes));
    }
    if checks.is_some() {
        receipt.set("review_checks", Value::Arr(review_checks(&outcome)));
    }
    // The files it wrote, each compared with the project's: without that listing, or the
    // project's, nothing can be said about them, and the run is unverified.
    let mut unlisted = None;
    match list_whole(&copy) {
        Ok(after) => receipt.set("outputs", Value::Arr(outputs(&copy, root, &before, &after))),
        Err(e) => unlisted = Some(trf!("couldn't list what it wrote ({})", "no pude listar lo que escribió ({})", listing_why(&e))),
    }
    // What changed in the project itself meanwhile: a full path in the script, or you.
    match list_whole(root) {
        Ok(now) => {
            let (changed, more) = files::changes_up_to(root, &project, &now, 50, 0, 0);
            if !changed.is_empty() {
                receipt.set("project_changed", Value::Arr(changed.iter().filter_map(|c| c.get("path").str().map(Value::from)).collect()));
                if more > 0 {
                    receipt.set("project_changed_more", (more as f64).into());
                }
            }
        }
        Err(e) => {
            unlisted = unlisted.or(Some(trf!("couldn't list the project after the run ({})", "no pude listar el proyecto después de la corrida ({})", listing_why(&e))));
        }
    }

    // What containment kept it from writing, as R or Python said it: the paths in its
    // error, warnings and last lines that are outside what it may write, and that you could.
    if contained.is_ok() {
        let mut said = String::new();
        said += receipt.get("error").str().unwrap_or("");
        for w in receipt.get("warnings").arr().iter().filter_map(|w| w.str()) {
            said += "\n";
            said += w;
        }
        said += "\n";
        said += &last_lines(&log_file, 200).join("\n");
        let outside = crate::contain::kept_out(&said, &allowed);
        if !outside.is_empty() {
            receipt.set("kept_out", Value::Arr(outside.into_iter().map(Value::from).collect()));
        }
    }
    let kept_out: Vec<String> = receipt.get("kept_out").arr().iter().filter_map(|p| p.str().map(String::from)).collect();
    let failed_check = receipt.get("checks").arr().iter().find(|c| c.get("ok") == &Value::Bool(false))
        .and_then(|c| c.get("check").str()).map(String::from);
    let differ = receipt.get("outputs").arr().iter().filter(|o| o.get("project").str() == Some("differs")).count();
    let exit_text = || exit.map(|e| e.to_string()).unwrap_or_else(|| tr("no exit status", "sin estado de salida").into());
    if timed_out {
        let why = trf!("stopped at the time limit, after {timeout} s (corral verify --timeout SECONDS)",
                       "detenido al llegar al límite de tiempo, a los {timeout} s (corral verify --timeout SEGUNDOS)");
        return finish(receipt, "unverified", Some(why));
    }
    // A run that wanted to write outside isn't what runs in the project, even when it got to
    // its end: the error or warning it got is containment's, and its file went nowhere.
    if started_up && !kept_out.is_empty() {
        let paths = kept_out.join(", ");
        return finish(receipt, "failed", Some(trf!(
            "it tried to write outside its copy of the project ({paths}), which a verification doesn't allow: have it write its results inside the project",
            "intentó escribir fuera de su copia del proyecto ({paths}), lo que una verificación no permite: haz que escriba sus resultados dentro del proyecto")));
    }
    if outcome.is_null() {
        if !started_up {
            let what = if lang == "r" { "R" } else { "Python" };
            return finish(receipt, "unverified", Some(trf!("{what} didn't start ({}): see the log", "{what} no partió ({}): mira el registro", exit_text())));
        }
        return finish(receipt, "failed", Some(trf!("it stopped before its end ({})", "se detuvo antes de terminar ({})", exit_text())));
    }
    if let Some(label) = &failed_check {
        return finish(receipt, "failed", Some(trf!("a check failed: {label}", "una comprobación falló: {label}")));
    }
    if outcome.get("status").str() == Some("error") {
        let why = receipt.get("error").str().map(String::from).unwrap_or_else(exit_text);
        return finish(receipt, "failed", Some(why));
    }
    if exit.is_none_or(|e| !e.success()) {
        return finish(receipt, "failed", Some(trf!("it ended with an error ({})", "terminó con un error ({})", exit_text())));
    }
    if let Some(why) = unlisted {
        return finish(receipt, "unverified", Some(why));
    }
    if differ > 0 {
        let of = receipt.get("outputs").arr().len();
        return finish(receipt, "differs", Some(trf!("files it wrote differ from the project's ({differ} of {of})",
                                                    "archivos que escribió difieren de los del proyecto ({differ} de {of})")));
    }
    finish(receipt, "verified", None)
}

/// An agent's run whose overwriting files didn't ask because runs here were contained when
/// it was judged (agent_may_verify), and that then couldn't be contained, doesn't run: why.
fn uncontained_refused(relied: bool, contained: &crate::contain::Containment) -> Option<String> {
    match contained {
        Err(why) if relied => Some(trf!("Corral couldn't keep the run in its copy ({why}), so it didn't run",
                                        "Corral no pudo mantener la corrida en su copia ({why}), así que no corrió")),
        _ => None,
    }
}

/// A new folder only you can open, for a run's temporary files: corral-verify-<the end of
/// its id> in the system's temporary folder. None when it can't be made (or was there).
fn private_tmp(id: &str) -> Option<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let short = &id[id.len().saturating_sub(7)..];
    let dir = std::env::temp_dir().join(format!("corral-verify-{short}"));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).ok().map(|_| dir)
}

/// Why list_whole failed, in words.
pub(crate) fn listing_why(e: &str) -> String {
    if let Some(folders) = e.strip_prefix("unread: ") {
        trf!("folders it couldn't read: {folders}", "carpetas que no pudo leer: {folders}")
    } else if e == "slow" {
        trf!("it took longer than {} s", "tardó más de {} s", LIST_LIMIT.as_secs())
    } else if e == "too many files" {
        trf!("more than {} files", "más de {} archivos", files::MAX_FILES)
    } else {
        e.to_string()
    }
}

/// The objects the script left, by their shape, as the run reports them: checked, with no
/// field but those, and text clipped.
pub(crate) fn objects(outcome: &Value) -> Vec<Value> {
    let text = |v: &Value, n: usize| v.str().map(|s| crate::audit::one_line(s).chars().take(n).collect::<String>());
    let count = |v: &Value| v.num().filter(|n| *n >= 0.0 && n.fract() == 0.0);
    outcome.get("objects").arr().iter().take(50).filter_map(|o| {
        let mut item = obj(vec![("name", text(o.get("name"), 80)?.into())]);
        if let Some(c) = text(o.get("class"), 60) {
            item.set("class", c.into());
        }
        for k in ["rows", "cols", "length"] {
            if let Some(n) = count(o.get(k)) {
                item.set(k, n.into());
            }
        }
        let dim: Vec<Value> = o.get("dim").arr().iter().filter_map(count).map(Value::from).collect();
        if !dim.is_empty() {
            item.set("dim", Value::Arr(dim));
        }
        let cols: Vec<Value> = o.get("columns").arr().iter().take(60).filter_map(|c| {
            Some(obj(vec![("name", text(c.get("name"), 80)?.into()), ("type", text(c.get("type"), 60).unwrap_or_default().into())]))
        }).collect();
        if !cols.is_empty() {
            item.set("columns", Value::Arr(cols));
        }
        Some(item)
    }).collect()
}

/// A reviewer's checks as the run found them: each id, whether it held, and why not.
fn review_checks(outcome: &Value) -> Vec<Value> {
    let r = outcome.get("review_checks");
    let (ids, oks, whys) = (r.get("id").arr(), r.get("ok").arr(), r.get("why").arr());
    if ids.len() != oks.len() {
        return Vec::new();
    }
    ids.iter().zip(oks).enumerate().filter_map(|(i, (id, ok))| {
        let Value::Bool(ok) = ok else { return None };
        let mut c = obj(vec![("id", id.str()?.into()), ("ok", (*ok).into())]);
        if let Some(w) = whys.get(i).and_then(|w| w.str()).filter(|_| !*ok) {
            c.set("why", crate::audit::one_line(w).chars().take(300).collect::<String>().into());
        }
        Some(c)
    }).collect()
}

/// An id that sorts in time order, two in the same second too, and when the clock goes
/// back an hour as daylight saving time ends: the date and time in UTC, its milliseconds
/// and a random suffix. Receipts and approvals show the local time apart ("time").
pub(crate) fn sortable_id() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs() as i64;
    let (y, mo, d) = civil_from_days(secs.div_euclid(86400));
    let rem = secs.rem_euclid(86400);
    format!("{y:04}{mo:02}{d:02}-{:02}{:02}{:02}-{:03}{}", rem / 3600, rem % 3600 / 60, rem % 60, now.subsec_millis(), env::random_hex(2))
}

/// The Gregorian date of a day counted from 1970-01-01 (crate::audit::days_from_civil's inverse).
pub(crate) fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The project's links (files::links), each with where it points and, for one to a file,
/// that file's size and time: what an approval holds them to.
pub(crate) fn links_record(root: &Path) -> Value {
    let links = files::links(root);
    let meta: Vec<Option<(u64, u128)>> = links.iter().map(|(p, _)| file_meta(&root.join(p))).collect();
    obj(vec![
        ("path", Value::Arr(links.iter().map(|(p, _)| Value::from(p.as_str())).collect())),
        ("target", Value::Arr(links.iter().map(|(_, t)| Value::from(t.as_str())).collect())),
        ("size", Value::Arr(meta.iter().map(|m| m.map(|(s, _)| Value::from(s as f64)).unwrap_or(Value::Null)).collect())),
        ("mtime", Value::Arr(meta.iter().map(|m| m.map(|(_, t)| Value::from(t.to_string())).unwrap_or(Value::Null)).collect())),
    ])
}

/// A file's size and time, through a link; None for anything else (a folder, nothing).
pub(crate) fn file_meta(path: &Path) -> Option<(u64, u128)> {
    let m = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos()))
}

fn round(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// A verification lists a folder whole, however long that takes up to LIST_LIMIT: it is a
/// step you wait for, not a request's 50 ms (files::BUDGET). A folder in it that can't be
/// read is an error ("unread: " and the first few): what isn't read can't be compared.
pub(crate) fn list_whole(dir: &Path) -> Result<Listing, String> {
    let listing = files::list(dir, LIST_LIMIT)?;
    if listing.unread.is_empty() {
        return Ok(listing);
    }
    let shown: Vec<&str> = listing.unread.iter().take(3).map(String::as_str).collect();
    let more = listing.unread.len().saturating_sub(shown.len());
    Err(format!("unread: {}{}", shown.join(", "), if more > 0 { format!(" +{more}") } else { String::new() }))
}

/// The project's files when the run started, as columns, with a digest of them all: what a
/// later approval can be held to.
fn project_record(listing: &Listing) -> Value {
    let listing = &listing.files;
    let mut h = crate::sha256::Sha256::new();
    for (p, (size, time)) in listing {
        h.update(format!("{p}\0{size}\0{time}\n").as_bytes());
    }
    let digest: String = h.finish().iter().map(|b| format!("{b:02x}")).collect();
    obj(vec![
        ("files", (listing.len() as f64).into()),
        ("digest", digest.into()),
        ("path", Value::Arr(listing.keys().map(|p| Value::from(p.as_str())).collect())),
        ("size", Value::Arr(listing.values().map(|(s, _)| Value::from(*s as f64)).collect())),
        ("mtime", Value::Arr(listing.values().map(|(_, t)| Value::from(t.to_string())).collect())),
    ])
}

/// What verify keeps goes as the audit log's entries do: receipts, their runs' output
/// (what the script printed, which can hold the data's values) and approvals to go out,
/// once older than `audit_days` by the date their id starts with; nothing with
/// `forever`. A run's copy of the project left by a run cut short goes after a day.
pub(crate) fn remove_old(dir: &Path) {
    remove_old_before(dir, crate::audit::cutoff_day());
}

fn remove_old_before(dir: &Path, cutoff: Option<i64>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("run-") {
            let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(86400));
            if old {
                let _ = std::fs::remove_dir_all(e.path());
            }
        } else if let Some(cut) = cutoff {
            if [".json", ".log", ".md"].iter().any(|e| name.ends_with(e)) && record_day(&name).is_some_and(|d| d < cut) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// The day of a receipt, a run's output or an approval, from the date its id starts with
/// (YYYYMMDD), in days since 1970-01-01.
fn record_day(name: &str) -> Option<i64> {
    let date = ["approved-", "review-", "manifest-"].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name).get(..8)?;
    if !date.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(crate::audit::days_from_civil(date[..4].parse().ok()?, date[4..6].parse().ok()?, date[6..].parse().ok()?))
}

/// Copies the project at `root` to `to`: its files, its links as links (to where they
/// point), and LINKED tools' folders at its top as links; other tools' folders left out.
/// How many files, how many bytes, and what was linked.
fn copy_project(root: &Path, to: &Path) -> Result<(usize, u64, Vec<String>), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let (mut n, mut bytes, mut linked) = (0usize, 0u64, Vec::new());
    let mut dirs = vec![PathBuf::new()];
    while let Some(rel) = dirs.pop() {
        let entries = std::fs::read_dir(root.join(&rel)).map_err(|e| format!("{}: {e}", root.join(&rel).display()))?;
        // An entry it can't read stops the copy: a run without it isn't the project's.
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", root.join(&rel).display()))?;
            let name = entry.file_name();
            let (from, dest) = (entry.path(), to.join(&rel).join(&name));
            let kind = entry.file_type().map_err(|e| format!("{}: {e}", from.display()))?;
            let top = rel.as_os_str().is_empty();
            if top && LINKED.iter().any(|l| name == *l) {
                std::os::unix::fs::symlink(&from, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
                linked.push(name.to_string_lossy().into_owned());
            } else if kind.is_symlink() {
                let target = std::fs::read_link(&from).map_err(|e| format!("{}: {e}", from.display()))?;
                let target = if target.is_absolute() { target } else { from.parent().unwrap_or(root).join(target) };
                std::os::unix::fs::symlink(std::fs::canonicalize(&target).unwrap_or(target), &dest)
                    .map_err(|e| format!("{}: {e}", dest.display()))?;
            } else if kind.is_dir() {
                if !files::SKIP.iter().any(|s| name == *s) {
                    std::fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
                    dirs.push(rel.join(&name));
                }
            } else if kind.is_file() {
                bytes += std::fs::copy(&from, &dest).map_err(|e| format!("{}: {e}", from.display()))?;
                n += 1;
                if n > files::MAX_FILES {
                    return Err(trf!("more than {} files", "más de {} archivos", files::MAX_FILES));
                }
            }
        }
    }
    Ok((n, bytes, linked))
}

/// The command that runs the script in the copy, and the R profile it reads, if any.
fn command(lang: &str, script: &Path, result: &Path, copy: &Path, root: &Path) -> Result<(Command, Option<String>), String> {
    let repo = env::repo();
    let mut c;
    let mut profile = None;
    if lang == "r" {
        let rscript = crate::versions::rscript().or_else(|| env::which("Rscript"))
            .ok_or(tr("R isn't installed (corral versions r)", "R no está instalado (corral versions r)"))?;
        c = Command::new(rscript);
        // The script as `Rscript script.R` from the project's folder runs it, verify.R as
        // the profile R reads first: commandArgs() and sys.nframe() are the script's own.
        c.arg(script.strip_prefix(copy).unwrap_or(script)).env("R_PROFILE_USER", repo.join("r/verify.R")).env("VERIFY_RESULT", result);
        // The project's profile (renv's activation), never ~/.Rprofile: code that isn't in
        // the project doesn't run.
        let own = copy.join(".Rprofile");
        if own.is_file() {
            profile = Some(".Rprofile".to_string());
            c.env("VERIFY_PROFILE", own);
        }
    } else {
        c = fresh_python(copy, crate::profile::local_only(Some(root)) || crate::profile::local_only(Some(script)))?;
        c.arg(repo.join("py/verify.py")).arg(script).arg(result);
    }
    // Outside Corral: nothing tells the run it is in a console of Corral's or in herdr.
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy();
        if k.starts_with("CORRAL_") || k.starts_with("HERDR_") || k == "R_PROFILE" {
            c.env_remove(k.as_ref());
        }
    }
    Ok((c, profile))
}

/// A Python of its own in `dir`, with the packages the console has, as uv starts it; `offline`:
/// without fetching what its cache lacks. What follows are Python's own words.
pub(crate) fn fresh_python(dir: &Path, offline: bool) -> Result<Command, String> {
    let uv = env::which("uv").ok_or(tr("uv isn't installed: https://docs.astral.sh/uv/", "uv no está instalado: https://docs.astral.sh/uv/"))?;
    // net: python-console: uv fetches the Python and packages its cache lacks, as the console does
    let mut c = Command::new(uv);
    c.args(["run", "--quiet"]).args(crate::versions::uv_python_args(dir));
    for p in crate::console::PYTHON_PACKAGES {
        c.args(["--with", p]);
    }
    c.arg("python");
    if offline {
        c.env("UV_OFFLINE", "1");
    }
    Ok(c)
}

/// The versions installed now of what a receipt's `loaded` lists (`name version`, R's or
/// Python's own first), from an R or Python started as a verification starts one in
/// `root`: R with the project's .Rprofile (renv's library) and never ~/.Rprofile; Python
/// with uv and the console's packages, offline as a verification is (the root's or the
/// script's profile; `script` is its full path). A name that isn't installed now has an empty version; a Python module
/// that is a file of the project (next to the script, or in the root) keeps the receipt's
/// version: the approval holds it by its SHA-256, and its code doesn't run here. Err when
/// it couldn't ask: no R or uv, an answer that ended badly or left names out, or none in 30
/// seconds.
pub(crate) fn versions_now(lang: &str, root: &Path, script: &Path, then: &[(String, String)]) -> Result<std::collections::BTreeMap<String, String>, String> {
    const MARK: &str = "corral-version\t";
    let mut c = if lang == "r" {
        let rscript = crate::versions::rscript().or_else(|| env::which("Rscript"))
            .ok_or(tr("R isn't installed (corral versions r)", "R no está instalado (corral versions r)"))?;
        let mut c = Command::new(rscript);
        // The project's profile only: R reads none when the file isn't there.
        c.env("R_PROFILE_USER", root.join(".Rprofile")).arg("-e").arg(
            "v <- function(p) tryCatch(as.character(utils::packageVersion(p)), error = function(e) ''); \
             cat(sprintf('corral-version\\tR\\t%s.%s\\n', R.version$major, R.version$minor)); \
             for (p in commandArgs(trailingOnly = TRUE)) cat(sprintf('corral-version\\t%s\\t%s\\n', p, v(p)))").arg("--args");
        c
    } else {
        let uv = env::which("uv").ok_or(tr("uv isn't installed: https://docs.astral.sh/uv/", "uv no está instalado: https://docs.astral.sh/uv/"))?;
        // net: python-console: uv fetches the Python and packages its cache lacks, as the console does
        let mut c = Command::new(uv);
        c.args(["run", "--quiet"]).args(crate::versions::uv_python_args(root));
        for p in crate::console::PYTHON_PACKAGES {
            c.args(["--with", p]);
        }
        if crate::profile::local_only(Some(root)) || crate::profile::local_only(Some(script)) {
            c.env("UV_OFFLINE", "1");
        }
        // The distribution's version, without importing it; a module imported only when
        // that differs from the receipt's, which took its __version__. One that is a file
        // of the project is looked for first, as the script's import finds it before what
        // is installed, without running it, and keeps the receipt's version.
        let dir = script.parent().unwrap_or(root);
        c.args(["python", "-I", "-c",
            "import sys, os, platform, importlib, importlib.machinery, importlib.metadata as md\n\
             print('corral-version\\tPython\\t' + platform.python_version())\n\
             dists = md.packages_distributions()\n\
             places = sys.argv[1:3]\n\
             for arg in sys.argv[3:]:\n\
             \x20   name, _, then = arg.partition('=')\n\
             \x20   try:\n\
             \x20       spec = importlib.machinery.PathFinder.find_spec(name, places)\n\
             \x20   except Exception:\n\
             \x20       spec = None\n\
             \x20   if spec is not None and spec.origin and any(os.path.realpath(spec.origin).startswith(os.path.realpath(p) + os.sep) for p in places):\n\
             \x20       print('corral-version\\t%s\\t%s' % (name, then))\n\
             \x20       continue\n\
             \x20   now = ''\n\
             \x20   for d in dists.get(name, []):\n\
             \x20       try:\n\
             \x20           now = md.version(d)\n\
             \x20           break\n\
             \x20       except Exception:\n\
             \x20           pass\n\
             \x20   if now != then:\n\
             \x20       try:\n\
             \x20           now = str(getattr(importlib.import_module(name), '__version__', '') or now)\n\
             \x20       except BaseException:\n\
             \x20           pass\n\
             \x20   print('corral-version\\t%s\\t%s' % (name, now))\n"]);
        c.arg(&dir).arg(root);
        c
    };
    let asked: Vec<&String> = then.iter().map(|(n, _)| n).collect();
    for (name, version) in then.iter().filter(|(n, _)| n != "R" && n != "Python") {
        c.arg(if lang == "r" { name.clone() } else { format!("{name}={version}") });
    }
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy();
        if k.starts_with("CORRAL_") || k.starts_with("HERDR_") || k == "R_PROFILE" {
            c.env_remove(k.as_ref());
        }
    }
    // In a process group of its own, so that what it leaves running, holding its output
    // open, stops with it; the 30 seconds cover reading the answer too.
    use std::os::unix::process::CommandExt;
    let mut child = c.current_dir(root).process_group(0).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
        .map_err(|e| e.to_string())?;
    let group = child.id() as i32;
    let mut stdout = child.stdout.take();
    let (tx, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = o.read_to_string(&mut text);
        }
        let _ = tx.send(text);
    });
    let end = Instant::now() + Duration::from_secs(30);
    let stop = |child: &mut std::process::Child| {
        env::kill_group(group, 9);
        let _ = child.wait();
    };
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                stop(&mut child);
                return Err(tr("no answer in 30 seconds", "sin respuesta en 30 segundos").into());
            }
        }
    };
    // Its answer is in the pipe by now: what it left running stops, and the pipe closes.
    env::kill_group(group, 9);
    let Ok(text) = answer.recv_timeout(end.saturating_duration_since(Instant::now())) else {
        return Err(tr("no answer in 30 seconds", "sin respuesta en 30 segundos").into());
    };
    let found: std::collections::BTreeMap<String, String> = text.lines().filter_map(|l| l.strip_prefix(MARK))
        .filter_map(|l| l.split_once('\t')).map(|(n, v)| (n.to_string(), v.trim().to_string())).collect();
    // A name left without an answer isn't one that isn't installed: the comparison is off.
    let who = if lang == "r" { "R" } else { "Python" };
    if !ended.success() {
        return Err(trf!("{who} ended with {ended} before answering", "{who} terminó con {ended} antes de responder"));
    }
    if let Some(missing) = asked.iter().find(|n| !found.contains_key(n.as_str())) {
        return Err(trf!("{who} didn't answer for {missing}", "{who} no respondió por {missing}"));
    }
    Ok(found)
}

/// Waits for the run, up to `limit`: its exit status (None when stopped), and whether it
/// was stopped at the limit. With `live`, the log shows as it grows. At the limit the
/// interpreter (its process id in `pid`) and what started it are stopped.
fn wait_for(mut child: std::process::Child, limit: Duration, log: &Path, pid: &Path, live: bool) -> (Option<ExitStatus>, bool) {
    let start = Instant::now();
    let group = child.id() as i32;
    let mut shown = 0u64;
    let show = |shown: &mut u64| {
        if !live {
            return;
        }
        if let Ok(mut f) = std::fs::File::open(log) {
            if f.seek(SeekFrom::Start(*shown)).is_ok() {
                let mut buf = Vec::new();
                if let Ok(n) = f.read_to_end(&mut buf) {
                    *shown += n as u64;
                    let mut out = std::io::stdout();
                    let _ = out.write_all(&buf);
                    let _ = out.flush();
                }
            }
        }
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // What it left running in its group (workers never stopped) goes too.
                env::kill_group(group, 9);
                show(&mut shown);
                return (Some(status), false);
            }
            Ok(None) => {}
            Err(_) => return (None, false),
        }
        if start.elapsed() >= limit {
            if let Some(p) = std::fs::read_to_string(pid).ok().and_then(|p| p.trim().parse::<i32>().ok()) {
                env::kill(p, 9);
            }
            env::kill_group(group, 9);
            let _ = child.kill();
            let _ = child.wait();
            show(&mut shown);
            return (None, true);
        }
        show(&mut shown);
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Each file the run wrote, changed or removed in the copy, with its SHA-256, and how it
/// compares with the project's: the same, differs, absent (the project doesn't have it),
/// or, for one removed, kept (the project still has it).
fn outputs(copy: &Path, root: &Path, before: &Listing, after: &Listing) -> Vec<Value> {
    let (items, _) = files::changes_up_to(copy, before, after, usize::MAX, u64::MAX, u64::MAX);
    items.into_iter().map(|mut item| {
        let theirs = root.join(item.get("path").str().unwrap_or(""));
        let compared = match (item.get("change").str(), item.get("sha256").str()) {
            (Some("removed"), _) => if theirs.is_file() { "kept" } else { "absent" },
            _ if !theirs.is_file() => "absent",
            (_, Some(h)) if files::sha256_file(&theirs).as_deref() == Some(h) => "same",
            _ => "differs",
        };
        item.set("project", compared.into());
        item
    }).collect()
}

/// What a receipt says, line by line: how it went, where and how it ran, the checks, the
/// files compared with the project's, warnings and random numbers, and, for a run that
/// failed, its last lines. `agent`: lines for an agent; `kept`: its rules keep results
/// from it, so it gets no output, warnings or error past its first line.
pub(crate) fn report(r: &Value, agent: bool, kept: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let name = r.get("script").str().unwrap_or("");
    // Corral's own words, except an error's message, which can hold values: kept from an
    // agent whose rules keep results from it, as a render's messages are.
    let why = r.get("why").str().unwrap_or("");
    let tried = r.get("kept_out").arr().len();
    let why = if kept.is_some() && r.get("error").str().is_some_and(|e| e == why) {
        tr("it ended with an error, whose message your rules keep from you", "terminó con un error, cuyo mensaje tus reglas te ocultan").to_string()
    } else if kept.is_some() && r.get("kept_out").arr().iter().filter_map(Value::str).any(|p| why.contains(p)) {
        // Where it tried to write can hold a value (an id in a file's name): the receipt has it.
        trf!("it tried to write outside its copy of the project ({tried} place(s), which your rules keep from you; the receipt names them), which a verification doesn't allow: have it write its results inside the project",
             "intentó escribir fuera de su copia del proyecto ({tried} lugar(es), que tus reglas te ocultan; el recibo los nombra), lo que una verificación no permite: haz que escriba sus resultados dentro del proyecto")
    } else {
        why.to_string()
    };
    let lang = if r.get("lang").str() == Some("python") { "Python" } else { "R" };
    let engine = match r.get("version").str() {
        Some(v) => format!("{lang} {v}"),
        None => lang.to_string(),
    };
    let checked = if r.get("checks").arr().is_empty() {
        tr("it ran no checks", "no corrió comprobaciones")
    } else {
        tr("every check held", "todas las comprobaciones se cumplieron")
    };
    let wrote = if r.get("outputs").arr().is_empty() {
        tr("it wrote no files", "no escribió archivos")
    } else {
        tr("the files it wrote that the project has are the same there", "los archivos que escribió que el proyecto tiene son iguales allí")
    };
    out.push(match r.get("status").str().unwrap_or("") {
        "verified" => trf!("{name}: verified. It ran from start to end in a fresh {engine}; {checked}; {wrote}.",
                           "{name}: verificado. Corrió de principio a fin en un {engine} nuevo; {checked}; {wrote}."),
        "differs" => trf!(
            "{name}: it ran from start to end, but {why}: what the project has isn't what the script makes now.",
            "{name}: corrió de principio a fin, pero {why}: lo que tiene el proyecto no es lo que el script produce hoy."),
        "failed" => trf!("{name}: failed: {why}.", "{name}: falló: {why}."),
        _ => trf!("{name}: unverified: {why}. A run that didn't end proves nothing.",
                  "{name}: sin verificar: {why}. Una corrida que no terminó no prueba nada."),
    });
    if let Some(copy) = r.get("copy").get("files").num() {
        let bytes = crate::audit::size_text(r.get("copy").get("bytes").num().unwrap_or(0.0) as u64);
        let secs = r.get("copy").get("seconds").num().unwrap_or(0.0);
        let root = crate::profile::short(Path::new(r.get("root").str().unwrap_or("")));
        let setup = if lang == "R" {
            match r.get("profile").str() {
                Some(_) => tr("with the project's .Rprofile but not ~/.Rprofile", "con el .Rprofile del proyecto pero no ~/.Rprofile"),
                None => tr("without ~/.Rprofile", "sin ~/.Rprofile"),
            }
        } else {
            tr("with the Python and packages uv gives the console", "con el Python y los paquetes que uv le da a la consola")
        };
        let ran = r.get("seconds").num().map(|s| trf!("; it took {s} s", "; tardó {s} s")).unwrap_or_default();
        let only = if r.get("contained").str().is_some() { tr(", able to write only there", ", pudiendo escribir solo allí") } else { "" };
        out.push(trf!("Ran in a copy of {root} ({} files, {bytes}, copied in {secs} s){only}, {setup}, without your session's objects{ran}.",
                      "Corrió en una copia de {root} ({} archivos, {bytes}, copiados en {secs} s){only}, {setup}, sin los objetos de tu sesión{ran}.",
                      copy as u64));
    }
    if let Some(why) = r.get("not_contained").str() {
        out.push(trf!("It could write outside its copy: {why}.", "Podía escribir fuera de su copia: {why}."));
    }
    let (held, failed) = crate::audit::check_counts(r);
    if held + failed > 0 {
        out.push(trf!("Checks: {held} held, {failed} failed.", "Comprobaciones: {held} cumplidas, {failed} fallidas."));
        // What R said about a failed check can carry values: by its label alone when kept.
        let failed_lines = if kept.is_some() { crate::audit::check_lines_that(&crate::audit::for_agent(r.clone()), false) }
                           else { crate::audit::check_lines_that(r, false) };
        out.extend(failed_lines.into_iter().map(|l| format!("  {l}")));
    }
    let outputs = r.get("outputs").arr();
    for o in outputs.iter().take(SHOWN) {
        let path = o.get("path").str().unwrap_or("");
        let size = o.get("size").num().map(|s| format!(" ({})", crate::audit::size_text(s as u64))).unwrap_or_default();
        let stamped = Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| STAMPED.contains(&e.to_ascii_lowercase().as_str()));
        out.push(match o.get("project").str().unwrap_or("") {
            "same" => trf!("File {path}{size}: the same as the project's.", "Archivo {path}{size}: igual al del proyecto."),
            "differs" if stamped => trf!("File {path}{size}: differs from the project's (a file of this kind can hold the time it was written, so it can differ with the same content).",
                                         "Archivo {path}{size}: difiere del del proyecto (un archivo de este tipo puede guardar la hora en que se escribió, así que puede diferir con el mismo contenido)."),
            "differs" => trf!("File {path}{size}: differs from the project's.", "Archivo {path}{size}: difiere del del proyecto."),
            "kept" => trf!("File {path}: removed by the script; the project still has it.", "Archivo {path}: el script lo borró; el proyecto todavía lo tiene."),
            _ => trf!("File {path}{size}: new; the project doesn't have it.", "Archivo {path}{size}: nuevo; el proyecto no lo tiene."),
        });
    }
    if outputs.len() > SHOWN {
        out.push(trf!("…and {} more files, in the receipt.", "…y {} archivos más, en el recibo.", outputs.len() - SHOWN));
    }
    let changed = r.get("project_changed").arr();
    if !changed.is_empty() {
        let list: Vec<&str> = changed.iter().filter_map(|c| c.str()).take(5).collect();
        out.push(trf!("Your project changed while it ran ({}): a full path in the script writes there, past the copy, or someone saved meanwhile.",
                      "Tu proyecto cambió mientras corría ({}): una ruta completa en el script escribe allí, saltándose la copia, o alguien guardó mientras tanto.",
                      list.join(", ")));
    }
    let warnings = r.get("warnings").arr();
    if !warnings.is_empty() {
        if kept.is_some() {
            out.push(trf!("{} warning(s), not shown.", "{} advertencia(s), sin mostrar.", warnings.len()));
        } else {
            out.extend(warnings.iter().filter_map(|w| w.str()).map(|w| trf!("Warning: {}", "Advertencia: {}", crate::audit::one_line(w))));
        }
    }
    if r.get("random").str() == Some("unseeded") {
        out.push(tr("It drew random numbers with no seed set first: its results can change from run to run. Set one (set.seed(), np.random.seed() or a seeded generator) before the first draw.",
                    "Sacó números aleatorios sin fijar antes una semilla: sus resultados pueden cambiar de una corrida a otra. Fija una (set.seed(), np.random.seed() o un generador con semilla) antes del primer sorteo.").into());
    }
    if r.get("status").str() == Some("failed") && kept.is_none() && agent {
        let tail = last_lines(Path::new(r.get("log").str().unwrap_or("")), 15);
        if !tail.is_empty() {
            out.push(tr("Its last lines:", "Sus últimas líneas:").into());
            out.extend(tail.into_iter().map(|l| format!("  {l}")));
        }
    }
    if kept.is_some() {
        out.push(trf!("Your rules (agent_output {}) keep its output from you; the receipt: {}", "Tus reglas (agent_output {}) te ocultan su salida; el recibo: {}",
                      kept.unwrap_or(""), r.get("receipt_file").str().unwrap_or("")));
    } else {
        out.push(trf!("Receipt: {}", "Recibo: {}", r.get("receipt_file").str().unwrap_or("")));
    }
    out
}

/// The last `n` lines of a file, without colors or control characters.
fn last_lines(file: &Path, n: usize) -> Vec<String> {
    // From its last 64 KB at most: a log can be as large as what the script printed.
    const TAIL: u64 = 64 * 1024;
    let mut bytes = Vec::new();
    if let Ok(mut f) = std::fs::File::open(file) {
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).is_ok() {
            let _ = f.take(TAIL).read_to_end(&mut bytes);
        }
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| crate::audit::one_line(l)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder for a test, empty, removed when the test ends.
    fn dir(name: &str) -> crate::testdir::Gone {
        crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-verify-{name}-{}", std::process::id())))
    }

    /// The copy has the project's files and its links, tools' folders linked at the top
    /// (renv, .git) or left out (caches), and nothing written in it reaches the project.
    #[test]
    fn the_copy_has_the_project_and_links_its_tools() {
        let d = dir("copy");
        let (root, to) = (d.join("p"), d.join("copy"));
        for f in ["data/raw.csv", "analysis.R", "renv/activate.R", "results/__pycache__/x.pyc", ".git/HEAD"] {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), "x").unwrap();
        }
        std::os::unix::fs::symlink("data/raw.csv", root.join("raw-link.csv")).unwrap();
        let (n, bytes, mut linked) = copy_project(&root, &to).unwrap();
        linked.sort();
        assert_eq!((n, bytes, linked), (2, 2, vec![".git".to_string(), "renv".to_string()]));
        assert!(to.join("renv").is_symlink() && to.join("renv/activate.R").is_file());
        assert!(!to.join("results/__pycache__").exists() && to.join("results").is_dir());
        assert!(to.join("raw-link.csv").is_symlink());
        assert_eq!(std::fs::read_link(to.join("raw-link.csv")).unwrap(), std::fs::canonicalize(root.join("data/raw.csv")).unwrap());
        std::fs::write(to.join("data/raw.csv"), "changed").unwrap();
        assert_eq!(std::fs::read_to_string(root.join("data/raw.csv")).unwrap(), "x");
    }

    /// Each file written is compared with the project's: the same, differs, absent, kept.
    #[test]
    fn written_files_are_compared_with_the_project() {
        let d = dir("outputs");
        let (root, copy) = (d.join("p"), d.join("copy"));
        std::fs::create_dir_all(&root).unwrap();
        for (f, t) in [("same.csv", "1"), ("differs.csv", "1"), ("gone.csv", "1")] {
            std::fs::write(root.join(f), t).unwrap();
        }
        copy_project(&root, &copy).unwrap();
        let before = list_whole(&copy).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(copy.join("same.csv"), "1").unwrap();
        std::fs::write(copy.join("differs.csv"), "2").unwrap();
        std::fs::write(copy.join("new.csv"), "3").unwrap();
        std::fs::remove_file(copy.join("gone.csv")).unwrap();
        let after = list_whole(&copy).unwrap();
        let got: Vec<(String, String)> = outputs(&copy, &root, &before, &after).iter()
            .map(|o| (o.get("path").str().unwrap().to_string(), o.get("project").str().unwrap().to_string())).collect();
        let want = [("differs.csv", "differs"), ("gone.csv", "kept"), ("new.csv", "absent"), ("same.csv", "same")];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
    }

    /// The project's folder: a marked one above the script, never the home folder.
    #[test]
    fn the_project_is_the_marked_folder_above_the_script() {
        let d = dir("root");
        let p = d.join("study");
        std::fs::create_dir_all(p.join("scripts")).unwrap();
        std::fs::write(p.join("study.Rproj"), "").unwrap();
        std::fs::write(p.join("scripts/clean.R"), "1").unwrap();
        let canon = std::fs::canonicalize(&p).unwrap();
        // A console elsewhere doesn't count; here(), the .Rproj, does.
        assert_eq!(project_root(&p.join("scripts/clean.R"), None).unwrap(), canon);
        assert_eq!(project_root(&p.join("scripts/clean.R"), Some(&p.join("scripts"))).unwrap(), canon.join("scripts"));
        assert!(project_root(&p.join("scripts/clean.R"), Some(&d.join("elsewhere"))).is_err());
    }

    /// A failed run's receipt reads as failed, with the check and no output for an agent
    /// whose rules keep it; one stopped at the limit is unverified, never passed.
    #[test]
    fn the_report_says_how_it_went() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let r = crate::json::parse(r#"{"status":"failed","why":"a check failed: one row per patient","script":"a.R","lang":"r","version":"4.6.1",
            "checks":[{"check":"one row per patient","ok":false}],"warnings":["x is 3"],"receipt_file":"/r.json","log":"/nowhere"}"#).unwrap();
        let lines = report(&r, true, Some("structure"));
        // The reason is kept as the receipt has it, in the language it was written in.
        assert!(lines[0].contains(&p("a.R: failed: a check failed: one row per patient.", "a.R: falló: a check failed: one row per patient.")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains(&p("1 warning(s), not shown", "1 advertencia(s), sin mostrar"))), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("x is 3")), "{lines:?}");
        // Kept output: a failed check by its label, without what R said about the data.
        let r = crate::json::parse(r#"{"status":"failed","why":"a check failed: totals","script":"a.R","lang":"r",
            "checks":[{"check":"totals","ok":false,"why":"Mean relative difference: 12"}],"checks_more":{"held":120,"failed":0}}"#).unwrap();
        let kept = report(&r, true, Some("structure")).join("\n");
        assert!(kept.contains(&p("120 held, 1 failed", "120 cumplidas, 1 fallidas")) && kept.contains(&p("check failed: totals", "comprobación fallida: totals"))
                && !kept.contains("relative"), "{kept}");
        assert!(report(&r, true, None).join("\n").contains("Mean relative difference: 12"));
        let r = crate::json::parse(r#"{"status":"unverified","why":"stopped at the time limit, after 5 s","script":"a.py","lang":"python","receipt_file":"/r.json"}"#).unwrap();
        assert!(report(&r, false, None)[0].contains(&p("unverified", "sin verificar")));
        // Where it tried to write outside can hold a value (an id in a file's name): kept
        // from an agent whose rules keep results from it, said to the one they don't.
        let r = crate::json::parse(r#"{"status":"failed","why":"it tried to write outside its copy of the project (/shared/patient-4471.csv), which a verification doesn't allow","script":"a.R","lang":"r",
            "kept_out":["/shared/patient-4471.csv"],"receipt_file":"/r.json"}"#).unwrap();
        let kept = report(&r, true, Some("structure")).join("\n");
        assert!(!kept.contains("4471") && kept.contains(&p("1 place(s), which your rules keep from you", "1 lugar(es), que tus reglas te ocultan")), "{kept}");
        assert!(report(&r, true, None).join("\n").contains("/shared/patient-4471.csv"));
    }

    /// An agent's run judged where runs are contained, which let overwriting files go
    /// without asking, doesn't start uncontained; one judged where they weren't does.
    #[test]
    fn a_run_that_relied_on_containment_needs_it() {
        let failed: crate::contain::Containment = Err("Landlock: busy".into());
        assert!(uncontained_refused(true, &failed).is_some_and(|w| w.contains("Landlock: busy")));
        assert_eq!(uncontained_refused(false, &failed), None);
        assert_eq!(uncontained_refused(true, &Ok("landlock")), None);
    }

    /// Overwriting a file inside the project stays in the copy and doesn't ask; a full
    /// path, `..`, the network or a deletion Corral can't place still asks.
    #[test]
    fn what_stays_in_the_copy_doesnt_ask() {
        let place = crate::risk::Place::default();
        let asks = |code: &str, lang: &str| -> Vec<String> {
            crate::risk::chunk_reasons(lang, code, place).into_iter().filter(|r| r.asks && !in_the_copy(r, Path::new("/nowhere"))).map(|r| r.kind.to_string()).collect()
        };
        let d = dir("asks");
        std::fs::write(d.join("t1.csv"), "1").unwrap();
        std::fs::create_dir_all(d.join("elsewhere")).unwrap();
        std::fs::write(d.join("elsewhere/t2.csv"), "2").unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join("linked")).unwrap();
        std::os::unix::fs::symlink(d.join("t1.csv"), d.join("raw.csv")).unwrap();
        let place = crate::risk::Place { folder: Some(&d), ..crate::risk::Place::default() };
        let asks_here = |code: &str| -> Vec<String> {
            crate::risk::chunk_reasons("r", code, place).into_iter().filter(|r| r.asks && !in_the_copy(r, &d)).map(|r| r.kind.to_string()).collect()
        };
        assert!(asks_here("write.csv(df, 't1.csv')").is_empty());
        // Through a link, the write would reach the file it points to: it asks.
        assert_eq!(asks_here("write.csv(df, 'raw.csv')"), ["files"]);
        assert_eq!(asks_here("write.csv(df, 'linked/t2.csv')"), ["files"]);
        assert_eq!(asks_here("write.csv(df, '../t1.csv')").len(), asks_here("write.csv(df, '/etc/t1.csv')").len());
        assert!(asks("rm(list = ls())", "r").is_empty());
        assert_eq!(asks("download.file('https://x.org/a.csv', 'a.csv')", "r"), ["network"]);
        assert_eq!(asks("unlink(f)", "r"), ["deletes"]);
    }

    /// Ids sort in UTC: the date from the days since 1970 is the calendar's.
    #[test]
    fn ids_are_utc_and_dates_round_trip() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        for (y, m, d) in [(2000, 2, 29), (2026, 4, 5), (2026, 12, 31), (1999, 1, 1)] {
            assert_eq!(civil_from_days(crate::audit::days_from_civil(y, m, d)), (y, m, d));
        }
        let id = sortable_id();
        assert_eq!(id.len(), "20261209-153000-123abcd".len(), "{id}");
        assert!(id.as_bytes()[8] == b'-' && id.as_bytes()[15] == b'-', "{id}");
    }

    /// verify.R records stopifnot with corral.R's own wrapper, letter for letter.
    /// Receipts, their output and approvals go once older than audit_days, by their id's
    /// date; with forever, none; anything else in the folder stays.
    #[test]
    fn old_records_go_as_the_audit_log_s_do() {
        let d = dir("old");
        let names = ["20260101-101010-1234ab.json", "20260101-101010-1234ab.log", "approved-20260101-111111-0001cd.json",
                     "20261201-101010-5678ef.json", "20261201-101010-5678ef.log", "approved-20261201-111111-0002cd.json", "notes.txt", "odd.json"];
        for n in names {
            std::fs::write(d.join(n), "{}").unwrap();
        }
        remove_old_before(&d, None);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), names.len(), "forever keeps everything");
        remove_old_before(&d, Some(crate::audit::days_from_civil(2026, 11, 1)));
        let mut left: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["20261201-101010-5678ef.json", "20261201-101010-5678ef.log", "approved-20261201-111111-0002cd.json", "notes.txt", "odd.json"]);
        assert_eq!(record_day("approved-20261209-000000-1.json"), Some(crate::audit::days_from_civil(2026, 12, 9)));
        assert_eq!(record_day("run-x"), None);
    }

    #[test]
    fn verify_r_records_checks_as_corral_r_does() {
        for start in ["  check_env$stopifnot <- function(", "  keep_check <- function("] {
            let block = |file: &str| {
                let text = std::fs::read_to_string(env::repo().join(file)).unwrap();
                let at = text.find(start).unwrap_or_else(|| panic!("{start} not in {file}"));
                let end = at + text[at..].find("\n  }\n").unwrap();
                text[at..end].to_string()
            };
            assert_eq!(block("r/verify.R"), block("r/corral.R"), "{start}");
        }
    }
}
