//! `corral approve`: your decision that a script's results may go out, held to the files
//! it was made on, and `corral approve --status`: whether it still holds. This is about a
//! script that was verified; what a `corral run` left, which isn't rerun, is approved in
//! crate::approved_job, and both kinds are kept and checked here.
//!
//! Only a run `corral verify` found verified can be approved, and only while the files it
//! wrote are in the project as the run made them and the project hasn't changed since the
//! run: what you approve is what was verified. The approval keeps the SHA-256 of every
//! file in the project (the script, the files it writes, and the rest, which it may read),
//! so it holds only while they stay as they were; a later verification that didn't pass
//! voids it too. Files that change on their own without being part of the analysis (R's
//! history and saved workspace, which a script run from scratch doesn't load, the
//! system's folder files, editors' lock files) aren't held, nor tools' folders (renv,
//! .venv, .git), nor the project's decisions (crate::decisions), which a review before the
//! approval can add to, unless the project's code names their file. A link in the project
//! is held by where it points and, when it points to a file, by that file's content; what
//! is inside a linked folder isn't.
//!
//! You approve: in a terminal, `corral approve SCRIPT`; in the palette, at the end of a
//! verification that can be approved, or of a review. An agent can only ask: its `corral
//! approve` opens a popup with what the verification found and, unless `approval_review`
//! is off, what a second agent's review found first (crate::review); nothing is approved
//! without your yes. An approval names the review it was made with: the agent's, or the
//! latest of that verification when you approve yourself.
//! Approvals are kept in state_dir/verify/approved-<id>.json, one per decision, as long as
//! the audit log keeps its entries (audit_days), and each goes in the audit log.

use crate::env;
use crate::files;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::path::{Path, PathBuf};

fn usage() -> &'static str {
    tr("usage: corral approve [SCRIPT] [--note TEXT] [--root FOLDER]   (a script corral verify found verified)\n\
        \x20      corral approve --job ID [--question TEXT --population TEXT --data FILES…] [--manifest FILE] [--note TEXT]   (what a corral run left, not rerun from scratch)\n\
        \x20      corral approve --status [SCRIPT] [--json]\n\
        With --job, what the analysis is goes in options, each as often as needed: --question, --population, --exclusion, --assumption, --result and --limit take TEXT,\n\
        and --data the FILES it read. --manifest puts a copy of the approval's manifest (.md or .json) next to the report.",
       "uso: corral approve [SCRIPT] [--note TEXTO] [--root CARPETA]   (un script que corral verify dejó verificado)\n\
        \x20    corral approve --job ID [--question TEXTO --population TEXTO --data ARCHIVOS…] [--manifest ARCHIVO] [--note TEXTO]   (lo que dejó un corral run, sin rehacerlo desde cero)\n\
        \x20    corral approve --status [SCRIPT] [--json]\n\
        Con --job, qué es el análisis va en opciones, cada una las veces que haga falta: --question, --population, --exclusion, --assumption, --result y --limit llevan TEXTO,\n\
        y --data los ARCHIVOS que leyó. --manifest deja una copia del manifiesto (.md o .json) junto al reporte.")
}

/// Files that change without being part of the analysis, never held by an approval:
/// R's history and saved workspace (Rscript doesn't load .RData), the system's folder
/// files, and editors' lock and swap files.
fn noise(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(name, ".Rhistory" | ".RData" | ".DS_Store" | "Thumbs.db" | "desktop.ini")
        || name.starts_with(".~lock.") || name.starts_with("~$")
        || name.ends_with(".swp") || name.ends_with(".swo") || name.ends_with('~')
}

/// The files an approval holds, by path: their size and time.
type Listing = std::collections::BTreeMap<String, (u64, u128)>;

fn held(listing: Listing) -> Listing {
    listing.into_iter().filter(|(p, _)| !noise(p)).collect()
}

/// The project's files, listed whole as a verification lists them, or why they weren't:
/// a folder that can't be read holds files an approval couldn't hold.
fn project_files(root: &Path) -> Result<Listing, String> {
    crate::verify::list_whole(root).map(|l| l.files).map_err(|e| match e.strip_prefix("unread: ") {
        Some(folders) => trf!("folders in {} couldn't be read ({folders}), and an approval can't hold files it can't read",
                              "no se pudieron leer carpetas de {} ({folders}), y una aprobación no puede atar archivos que no lee", root.display()),
        None => format!("{}: {e}", root.display()),
    })
}

/// The links an approval holds, by path: where each points and, for one to a file, that
/// file's size and time.
type Links = std::collections::BTreeMap<String, (String, Option<(u64, u128)>)>;

/// Links as a receipt or an approval keeps them (crate::verify::links_record).
fn links_from(v: &Value) -> Links {
    let (paths, targets, sizes, times) = (v.get("path").arr(), v.get("target").arr(), v.get("size").arr(), v.get("mtime").arr());
    paths.iter().enumerate().filter_map(|(i, p)| {
        let meta = sizes.get(i).and_then(Value::num).zip(times.get(i).and_then(Value::str).and_then(|t| t.parse().ok()))
            .map(|(s, t)| (s as u64, t));
        Some((p.str()?.to_string(), (targets.get(i)?.str()?.to_string(), meta)))
    }).collect()
}

fn project_links(root: &Path) -> Links {
    links_from(&crate::verify::links_record(root))
}

/// What differs between two sets of links: one new, removed, pointing elsewhere, or whose
/// file changed, unless `same(path)` says its content is the same. Without `then` (a
/// receipt or an approval from before links were held), nothing.
fn link_differences(then: &Value, now: &Links, same: impl Fn(&str) -> bool) -> Vec<(String, &'static str)> {
    if then.is_null() {
        return Vec::new();
    }
    let then = links_from(then);
    let mut out = Vec::new();
    for (p, (target, meta)) in now {
        match then.get(p) {
            None => out.push((p.clone(), "new")),
            Some((t, m)) if t != target || (m != meta && !same(p)) => out.push((p.clone(), "changed")),
            _ => {}
        }
    }
    out.extend(then.keys().filter(|p| !now.contains_key(*p)).map(|p| (p.clone(), "removed")));
    out
}

pub fn run(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    let (mut given, mut note, mut root, mut status, mut json, mut popup) = (Vec::new(), None::<String>, None::<PathBuf>, false, false, false);
    let (mut job, mut manifest, mut declared) = (None::<String>, None::<PathBuf>, crate::approved_job::Declared::default());
    let mut rest = args.iter().peekable();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--job" => job = Some(rest.next().ok_or(usage())?.clone()),
            "--manifest" => manifest = Some(PathBuf::from(rest.next().ok_or(usage())?)),
            // As many files as follow: a shell writes raw/*.csv as its names.
            "--data" => {
                let before = declared.data.len();
                while let Some(f) = rest.next_if(|f| !f.starts_with("--")) {
                    declared.data.push(f.clone());
                }
                if declared.data.len() == before {
                    return Err(usage().into());
                }
            }
            "--status" => status = true,
            "--json" => json = true,
            "--popup" => popup = true,
            "--note" => note = Some(rest.next().ok_or(usage())?.clone()),
            "--root" => root = Some(PathBuf::from(rest.next().ok_or(usage())?)),
            o if o.starts_with("--") && declared.said_by(o, &mut rest)? => {}
            o if o.starts_with("--") => return Err(trf!("unknown option {o}\n{}", "opción desconocida {o}\n{}", usage())),
            f => given.push(f.to_string()),
        }
    }
    if let (Some(_), Some(text)) = (&job, given.first()) {
        return Err(trf!("--job takes no text of its own, and got \"{text}\": say what the analysis is with --question, --population, --exclusion, --assumption, --result and --limit, each with its text",
                        "--job no lleva texto suelto, y recibió \"{text}\": di qué es el análisis con --question, --population, --exclusion, --assumption, --result y --limit, cada una con su texto"));
    }
    if given.len() > 1 || (json && !status) {
        return Err(usage().into());
    }
    if (job.is_some() && (status || root.is_some())) || (job.is_none() && (manifest.is_some() || !declared.is_empty())) {
        return Err(usage().into());
    }
    // What verify keeps goes after audit_days, here too, not only when a script is verified.
    crate::verify::remove_old(&crate::verify::verify_dir());
    if status {
        // From the palette there is no terminal to print to: a popup has one.
        if !popup && std::env::var_os("HERDR_PLUGIN_ID").is_some() {
            // The project of the pane in view: the popup itself starts in the plugin's folder.
            let focused = env::plugin_context().get("focused_pane_cwd").str().unwrap_or("").to_string();
            return crate::vars::open_popup("approvals", &[("CORRAL_APPROVALS_FOLDER", &focused)]);
        }
        // A script deleted since its approval is looked up by where it was.
        let script = given.first().map(|g| std::path::absolute(g).map_err(|e| format!("{g}: {e}"))).transpose()?;
        let (all, place) = statuses(script.as_deref(), root.as_deref())?;
        if json {
            println!("{}", Value::Arr(all.iter().map(|s| s.json()).collect()).to_json_pretty(2));
        } else {
            print!("{}", status_text(&all, &place));
        }
        if popup {
            println!("\n{}", tr("Press Enter to close.", "Presiona Enter para cerrar."));
            let _ = std::io::stdin().read_line(&mut String::new());
            return Ok(());
        }
        if all.is_empty() || all.iter().any(|s| !s.holds()) {
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Some(id) = job {
        return crate::approved_job::run(&id, &declared, note.as_deref(), manifest.as_deref());
    }
    let agent = crate::jobs::by_agent();
    let script = crate::verify::script_file(given.first(), !agent)?;
    let root = crate::verify::project_root(&script, root.as_deref())?;
    let rel = crate::verify::shown_path(&script, &root);
    let receipt = last_receipt(&root, &rel).ok_or_else(|| trf!(
        "{rel} hasn't been verified: corral verify {rel} first. When it can't be rerun (a live database, files outside the project), corral approve --job ID approves what a corral run left",
        "{rel} no se ha verificado: primero corral verify {rel}. Si no se puede rehacer (una base viva, archivos fuera del proyecto), corral approve --job ID aprueba lo que dejó un corral run"))?;
    // An agent whose rules keep results from it doesn't get a failed run's reason either.
    let rules = crate::profile::script_rules(&script, &root);
    let show_why = !agent || !(rules.sensitive || rules.output != "full");
    approvable(&receipt, &root, show_why)?;
    let (asked_by, review) = if agent {
        let before = crate::review::before_approval(&script, &root, &receipt);
        ask_user(&receipt, &before)?;
        // The review and the popup take minutes: what was approved must still be what was verified.
        approvable(&receipt, &root, show_why)?;
        ("agent", before.review().cloned())
    } else {
        ("you", crate::review::last_of(&receipt))
    };
    let approval = record(&receipt, &root, asked_by, note.as_deref(), review.as_ref())?;
    let files = approval.get("files").get("path").arr().len();
    let outputs = approval.get("outputs").arr().len();
    let line = trf!(
        "{rel}: approved to go out. It holds the script, the {outputs} file(s) it writes and the project's other {} file(s) as they are now; corral approve --status says whether it still holds.",
        "{rel}: aprobado para salir. Queda atado al script, a los {outputs} archivo(s) que escribe y a los otros {} archivo(s) del proyecto tal como están ahora; corral approve --status dice si sigue valiendo.",
        files.saturating_sub(outputs + 1));
    println!("{}{line}", if agent { "[corral] " } else { "" });
    Ok(())
}

/// The latest receipt for `script` (its path from `root`) in that project, if any. Receipts
/// are named by their id, which sorts in time order: read newest first, up to the first
/// that matches, not all of them.
pub(crate) fn last_receipt(root: &Path, script: &str) -> Option<Value> {
    let root = root.display().to_string();
    let mut names = json_files(false);
    names.sort();
    names.into_iter().rev().map(|p| env::read_json(&p))
        .find(|r| r.get("receipt").num().is_some() && r.get("root").str() == Some(&root) && r.get("script").str() == Some(script))
}

/// Every receipt for `script` in that project.
fn receipts(root: &Path, script: &str) -> Vec<Value> {
    let root = root.display().to_string();
    json_files(false).into_iter().map(|p| env::read_json(&p))
        .filter(|r| r.get("receipt").num().is_some() && r.get("root").str() == Some(&root) && r.get("script").str() == Some(script))
        .collect()
}

/// The JSON files in the verify folder: the approvals, or the receipts.
fn json_files(approvals: bool) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(crate::verify::verify_dir()) else { return Vec::new() };
    entries.flatten().map(|e| e.path()).filter(|p| {
        let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        n.ends_with(".json") && !n.starts_with("review-") && n.starts_with("approved-") == approvals
    }).collect()
}

/// Whether a receipt can be approved now: it was verified, every file the run wrote is in
/// the project as the run made it, and the project is as it was when the run started.
/// Err says why not, and what to do; with `show_why`, a failed run's reason too (an agent
/// whose rules keep results from it doesn't get it: it can hold the data's values).
pub(crate) fn approvable(receipt: &Value, root: &Path, show_why: bool) -> Result<(), String> {
    let rel = receipt.get("script").str().unwrap_or("");
    let time = receipt.get("time").str().unwrap_or("");
    if receipt.get("status").str() != Some("verified") {
        let status = receipt.get("status").str().unwrap_or("");
        let why = receipt.get("why").str().filter(|_| show_why).map(|w| format!(": {w}")).unwrap_or_default();
        return Err(trf!("{rel}: its last verification ({time}) wasn't verified ({status}{why}); only a verified run can be approved",
                        "{rel}: su última verificación ({time}) no quedó verificada ({status}{why}); solo se aprueba una corrida verificada"));
    }
    if !matches!(receipt.get("outputs"), Value::Arr(_)) {
        return Err(trf!("{rel}: its verification ({time}) didn't list the files it wrote: verify it again",
                        "{rel}: su verificación ({time}) no listó los archivos que escribió: vuelve a verificarlo"));
    }
    let missing: Vec<&str> = receipt.get("outputs").arr().iter().filter(|o| o.get("project").str() != Some("same"))
        .filter_map(|o| o.get("path").str()).collect();
    if !missing.is_empty() {
        return Err(trf!("{rel}: the project doesn't have {} as the run made them: run the script in the project, then verify it again",
                        "{rel}: el proyecto no tiene {} como los hizo la corrida: corre el script en el proyecto y vuelve a verificarlo",
                        shown_list(&missing)));
    }
    let then = receipt_listing(receipt);
    let now = held(project_files(root)?);
    let mut changed = that_count(differences(&then, &now, |_, _| false), root, &now);
    changed.extend(link_differences(receipt.get("project_links"), &project_links(root), |_| false));
    if !changed.is_empty() {
        let paths: Vec<&str> = changed.iter().map(|(p, _)| p.as_str()).collect();
        return Err(trf!("{rel}: the project changed since its verification at {time} ({}): verify it again",
                        "{rel}: el proyecto cambió desde su verificación de las {time} ({}): vuelve a verificarlo", shown_list(&paths)));
    }
    Ok(())
}

/// The project's files as a receipt lists them, those an approval holds.
fn receipt_listing(receipt: &Value) -> Listing {
    let f = receipt.get("project_files");
    let (paths, sizes, times) = (f.get("path").arr(), f.get("size").arr(), f.get("mtime").arr());
    held(paths.iter().zip(sizes).zip(times).filter_map(|((p, s), t)| {
        Some((p.str()?.to_string(), (s.num()? as u64, t.str()?.parse().ok()?)))
    }).collect())
}

/// What differs between two listings: each path changed, new or removed, in order. A file
/// whose size or time changed counts unless `same(path, now)` says its content is the same.
fn differences(then: &Listing, now: &Listing, same: impl Fn(&str, &(u64, u128)) -> bool) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = Vec::new();
    for (p, n) in now {
        match then.get(p) {
            None => out.push((p.clone(), "new")),
            Some(t) if t != n && !same(p, n) => out.push((p.clone(), "changed")),
            _ => {}
        }
    }
    out.extend(then.keys().filter(|p| !now.contains_key(*p)).map(|p| (p.clone(), "removed")));
    out.sort();
    out
}

/// Whether code of the project names the file of its decisions, as a report that includes it
/// does: then the results can depend on it. So does code that can't be read, or that is too
/// long to look in.
fn names_decisions(root: &Path, files: &Listing) -> bool {
    const CODE: &[&str] = &["R", "r", "qmd", "Rmd", "rmd", "ipynb", "py", "sql", "sh", "yml", "yaml", "Rprofile"];
    const MAX_BYTES: u64 = 20_000_000;
    let name = crate::decisions::FILE.to_lowercase();
    files.iter().filter(|(p, _)| p.rsplit('/').next().and_then(|n| n.rsplit_once('.')).is_some_and(|(_, ext)| CODE.contains(&ext)))
        .any(|(p, (size, _))| *size > MAX_BYTES
            || std::fs::read(root.join(p)).map_or(true, |b| String::from_utf8_lossy(&b).to_lowercase().contains(&name)))
}

/// The differences since a verification, or an approval, that count: a decision kept
/// meanwhile isn't one (the review before an approval is what asks for it), unless the
/// project's code names the file. Code that came to name it since is a difference itself.
fn that_count(mut changed: Vec<(String, &'static str)>, root: &Path, now: &Listing) -> Vec<(String, &'static str)> {
    let decided = |p: &str| p == crate::decisions::FILE;
    if changed.iter().any(|(p, _)| decided(p)) && !names_decisions(root, now) {
        changed.retain(|(p, _)| !decided(p));
    }
    changed
}

fn shown_list(paths: &[&str]) -> String {
    let mut s = paths.iter().take(5).copied().collect::<Vec<_>>().join(", ");
    if paths.len() > 5 {
        s += &trf!(" and {} more", " y {} más", paths.len() - 5);
    }
    s
}

/// An agent's request: the popup shows the user what the verification found, and only
/// their yes approves it. Err, after printing what the agent hears, when they don't.
fn ask_user(receipt: &Value, before: &crate::review::Before) -> Result<(), String> {
    let name = receipt.get("script").str().unwrap_or("").to_string();
    let mut body = crate::verify::report(receipt, false, None).join("\n");
    let review = before.lines();
    if !review.is_empty() {
        body += &format!("\n\n{}", review.join("\n"));
    }
    body += &format!("\n\n{}", tr(
        "Approving it holds the script, the files it writes and the project's other files as they are now: if any of them changes, the approval no longer holds.",
        "Aprobarlo lo deja atado al script, a los archivos que escribe y a los otros archivos del proyecto tal como están ahora: si alguno cambia, la aprobación deja de valer."));
    let mut about = receipt.clone();
    if let Some(r) = before.review() {
        about.set("review", review_of(r));
    }
    ask(&name, vec![body], receipt.get("lang").str().unwrap_or("r"), true, &about)
}

/// The popup with `body`, which approves `name` or doesn't: without a yes, says so to the
/// agent, notes it in the audit log (`about`) and ends here with 3. `rerun`: whether what
/// is approved was rerun from scratch.
pub(crate) fn ask(name: &str, body: Vec<String>, lang: &str, rerun: bool, about: &Value) -> Result<(), String> {
    match crate::eval::approve_release(name, &body.join("\n"), lang, rerun) {
        Ok(crate::eval::Approval::Refused(note)) => {
            println!("{}", tr("[corral] the user didn't approve it to go out.", "[corral] el usuario no lo aprobó para salir."));
            if let Some(n) = &note {
                println!("[corral] \"{n}\"");
            }
            audit_line("not approved", about, note.as_deref());
            std::process::exit(3);
        }
        Ok(_) => Ok(()),
        Err(e) => {
            println!("[corral] {e}");
            std::process::exit(3);
        }
    }
}

/// What an approval keeps of the review it was made with.
pub(crate) fn review_of(r: &Value) -> Value {
    obj(vec![
        ("file", r.get("review_file").clone()),
        ("outcome", r.get("outcome").clone()),
        ("problems", r.get("problems").clone()),
        ("doubts", r.get("doubts").clone()),
        ("asked_by", r.get("asked_by").clone()),
    ])
}

/// Approves a receipt that approvable() let through: every project file it holds, with its
/// SHA-256, saved as an approval and in the audit log. `asked_by`: "you" or "agent";
/// `review`: the second agent's review it was made with, if any.
pub(crate) fn record(receipt: &Value, root: &Path, asked_by: &str, note: Option<&str>, review: Option<&Value>) -> Result<Value, String> {
    let rel = receipt.get("script").str().unwrap_or("");
    // Only the latest verification is approved: a newer one, passed or not, is what holds now.
    if last_receipt(root, rel).as_ref().and_then(|r| r.get("id").str()) != receipt.get("id").str() {
        return Err(trf!("{rel}: it was verified again meanwhile: approve that verification (corral approve {rel})",
                        "{rel}: se volvió a verificar mientras tanto: aprueba esa verificación (corral approve {rel})"));
    }
    let listing = held(project_files(root)?);
    let links = project_links(root);
    // What it holds is what was verified: the files as the run found them.
    let mut changed = that_count(differences(&receipt_listing(receipt), &listing, |_, _| false), root, &listing);
    changed.extend(link_differences(receipt.get("project_links"), &links, |_| false));
    if !changed.is_empty() {
        let paths: Vec<&str> = changed.iter().map(|(p, _)| p.as_str()).collect();
        return Err(trf!("{rel}: the project changed since its verification ({}): verify it again",
                        "{rel}: el proyecto cambió desde su verificación ({}): vuelve a verificarlo", shown_list(&paths)));
    }
    // About 400 MB a second: a large project takes a while, and says so.
    let bytes: u64 = listing.values().map(|(s, _)| s).sum();
    if bytes > 500_000_000 {
        eprintln!("{}", trf!("Reading the project's {} to take each file's SHA-256…", "Leyendo los {} del proyecto para sacar el SHA-256 de cada archivo…",
                             crate::audit::size_text(bytes)));
    }
    let mut hashes = Vec::with_capacity(listing.len());
    for p in listing.keys() {
        let h = files::sha256_file(&root.join(p)).ok_or_else(|| trf!("couldn't read {p}", "no pude leer {p}"))?;
        hashes.push(Value::from(h));
    }
    let link_hashes: Vec<Value> = links.iter().map(|(p, (_, meta))| match meta {
        Some(_) => files::sha256_file(&root.join(p)).map(Value::from).unwrap_or(Value::Null),
        None => Value::Null,
    }).collect();
    // A file saved while it was being read isn't what was hashed: read the listing again.
    if held(project_files(root)?) != listing || project_links(root) != links {
        return Err(trf!("{rel}: the project changed while its files were read: approve it again",
                        "{rel}: el proyecto cambió mientras se leían sus archivos: apruébalo de nuevo"));
    }
    let (y, mo, d, h, mi, s) = env::local_now();
    let id = crate::verify::sortable_id();
    let file = crate::verify::verify_dir().join(format!("approved-{id}.json"));
    let mut a = obj(vec![
        ("approval", 1.0.into()),
        ("id", id.as_str().into()),
        ("time", format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}").into()),
        ("script", receipt.get("script").clone()),
        ("root", root.display().to_string().into()),
        ("lang", receipt.get("lang").clone()),
        ("receipt", receipt.get("id").clone()),
        ("receipt_file", receipt.get("receipt_file").clone()),
        ("script_sha256", receipt.get("script_sha256").clone()),
        ("outputs", Value::Arr(receipt.get("outputs").arr().iter().filter_map(|o| o.get("path").str().map(Value::from)).collect())),
        ("asked_by", asked_by.into()),
        ("user", std::env::var("USER").ok().map(Value::from).unwrap_or(Value::Null)),
        ("approval_file", file.display().to_string().into()),
        ("files", obj(vec![
            ("path", Value::Arr(listing.keys().map(|p| Value::from(p.as_str())).collect())),
            ("size", Value::Arr(listing.values().map(|(s, _)| Value::from(*s as f64)).collect())),
            ("mtime", Value::Arr(listing.values().map(|(_, t)| Value::from(t.to_string())).collect())),
            ("sha256", Value::Arr(hashes)),
        ])),
        ("links", obj(vec![
            ("path", Value::Arr(links.keys().map(|p| Value::from(p.as_str())).collect())),
            ("target", Value::Arr(links.values().map(|(t, _)| Value::from(t.as_str())).collect())),
            ("size", Value::Arr(links.values().map(|(_, m)| m.map(|(s, _)| Value::from(s as f64)).unwrap_or(Value::Null)).collect())),
            ("mtime", Value::Arr(links.values().map(|(_, m)| m.map(|(_, t)| Value::from(t.to_string())).unwrap_or(Value::Null)).collect())),
            ("sha256", Value::Arr(link_hashes)),
        ])),
    ]);
    if let Some(n) = note.filter(|n| !n.trim().is_empty()) {
        a.set("note", n.trim().into());
    }
    if let Some(r) = review {
        a.set("review", review_of(r));
    }
    let _ = std::fs::create_dir_all(crate::verify::verify_dir());
    env::write_private(&file, a.to_json_pretty(2).as_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
    audit_line("approved", &a, note);
    Ok(a)
}

pub(crate) fn audit_line(decision: &str, about: &Value, note: Option<&str>) {
    let mut e = obj(vec![
        ("decision", decision.into()),
        ("lang", "approve".into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
        ("file", format!("{}/{}", about.get("root").str().unwrap_or(""), about.get("script").str().unwrap_or("")).into()),
    ]);
    match about.get("job").str() {
        Some(job) => e.set("approves_job", job.into()),
        None => e.set("receipt", about.get("receipt_file").clone()),
    }
    if let Some(a) = about.get("approval_file").str() {
        e.set("approval", a.into());
    }
    if let Some(r) = about.get("review").get("file").str() {
        e.set("review", r.into());
    }
    if let Some(n) = note {
        e.set("note", n.into());
    }
    crate::audit::record(e);
}

/// Whether an approval still holds, and if not, why.
pub(crate) struct Status {
    approval: Value,
    changed: Vec<(String, &'static str)>,
    /// A verification after the approval that didn't pass: its time and result.
    later: Option<(String, String)>,
    /// The R or Python and packages its verification ran with, against what is installed
    /// now: those that changed (name, then, now; now empty when it isn't installed), or
    /// why they couldn't be compared. None when the receipt lists none.
    packages: Option<Result<Vec<(String, String, String)>, String>>,
}

impl Status {
    fn holds(&self) -> bool {
        self.changed.is_empty() && self.later.is_none()
    }

    fn json(&self) -> Value {
        let a = &self.approval;
        let mut v = obj(vec![
            ("script", a.get("script").clone()),
            ("root", a.get("root").clone()),
            ("approved", a.get("time").clone()),
            ("holds", self.holds().into()),
            ("changed", Value::Arr(self.changed.iter().map(|(p, c)| obj(vec![("path", p.as_str().into()), ("change", (*c).into())])).collect())),
            ("approval_file", a.get("approval_file").clone()),
            ("rerun_from_scratch", a.get("job").is_null().into()),
        ]);
        for k in ["job", "command", "manifest", "review"] {
            if !a.get(k).is_null() {
                v.set(k, a.get(k).clone());
            }
        }
        if let Some((time, status)) = &self.later {
            v.set("later_verification", obj(vec![("time", time.as_str().into()), ("status", status.as_str().into())]));
        }
        match &self.packages {
            Some(Ok(changed)) => v.set("packages_changed", Value::Arr(changed.iter().map(|(n, then, now)| obj(vec![
                ("name", n.as_str().into()), ("then", then.as_str().into()),
                ("now", if now.is_empty() { Value::Null } else { now.as_str().into() }),
            ])).collect())),
            Some(Err(why)) => v.set("packages_unchecked", why.as_str().into()),
            None => {}
        }
        v
    }
}

/// What a receipt's `loaded` lists, as (name, version): R's or Python's own first.
fn loaded(receipt: &Value) -> Vec<(String, String)> {
    receipt.get("loaded").arr().iter().filter_map(|l| l.str()?.split_once(' ')).map(|(n, v)| (n.to_string(), v.to_string())).collect()
}

/// The R or Python and packages an approval's verification ran with that are another
/// version now, or no longer installed (crate::verify::versions_now). They don't void
/// the approval: the results it holds are the same files. A rerun would use these.
fn packages_since(approval: &Value, root: &Path) -> Option<Result<Vec<(String, String, String)>, String>> {
    let script = root.join(approval.get("script").str()?);
    // A job's approval has them itself.
    let then = match approval.get("receipt_file").str() {
        Some(file) => loaded(&env::read_json(Path::new(file))),
        None => loaded(approval),
    };
    let lang = approval.get("lang").str().filter(|l| matches!(*l, "r" | "python"))?;
    if then.is_empty() || !root.is_dir() {
        return None;
    }
    Some(crate::verify::versions_now(lang, root, &script, &then).map(|now| {
        then.iter().filter_map(|(n, v)| {
            let found = now.get(n).cloned().unwrap_or_default();
            (!same_version(lang, &found, v)).then(|| (n.clone(), v.clone(), found))
        }).collect()
    }))
}

/// Whether two versions are the same one: R writes RColorBrewer's as 1.1-3 or as 1.1.3.
fn same_version(lang: &str, a: &str, b: &str) -> bool {
    a == b || (lang == "r" && a.replace('-', ".") == b.replace('-', "."))
}

/// Each script's latest approval in a project (one script's, when given), with whether it
/// still holds: the project's files compared with the approval's, by size and time first
/// and by SHA-256 when those changed, and any later verification that didn't pass. Without
/// a script or a folder: the current folder's, else the console's. Also the place looked at.
fn statuses(script: Option<&Path>, root: Option<&Path>) -> Result<(Vec<Status>, String), String> {
    if let Some(s) = script.filter(|s| !s.exists()) {
        // Deleted since: its latest approval by where it was, which then no longer holds.
        let at = s.parent().and_then(|p| std::fs::canonicalize(p).ok()).map(|p| p.join(s.file_name().unwrap_or_default()))
            .unwrap_or_else(|| s.to_path_buf());
        let latest = json_files(true).iter().map(|p| env::read_json(p))
            .filter(|a| a.get("root").str().zip(a.get("script").str()).is_some_and(|(r, sc)| Path::new(r).join(sc) == at))
            .max_by(|a, b| a.get("id").str().cmp(&b.get("id").str()));
        return Ok((latest.into_iter().map(check).collect(), s.display().to_string()));
    }
    if let Some(s) = script {
        let r = crate::verify::project_root(s, root)?;
        let rel = crate::verify::shown_path(s, &r);
        return Ok((approvals_in(&r, Some(&rel)), s.display().to_string()));
    }
    if let Some(r) = root {
        let r = std::fs::canonicalize(r).map_err(|e| format!("{}: {e}", r.display()))?;
        return Ok((approvals_in(&r, None), crate::profile::short(&r)));
    }
    // The palette's popup names the folder of the pane in view; then this one's.
    let focused = std::env::var("CORRAL_APPROVALS_FOLDER").ok().filter(|f| !f.is_empty()).and_then(|d| std::fs::canonicalize(d).ok());
    let here = focused.into_iter().chain(std::env::current_dir().ok().and_then(|d| std::fs::canonicalize(d).ok()));
    let console = crate::console::pick_session().and_then(|s| s.get("started_in").str().or(s.get("cwd").str()).map(PathBuf::from))
        .and_then(|d| std::fs::canonicalize(d).ok());
    let mut first = None;
    for base in here.chain(console) {
        let found = approvals_in(&base, None);
        if !found.is_empty() {
            return Ok((found, crate::profile::short(&base)));
        }
        first.get_or_insert(base);
    }
    Ok((Vec::new(), first.map(|b| crate::profile::short(&b)).unwrap_or_default()))
}

/// The latest approval of each script in projects at, inside or around `base` (of `rel`
/// alone, in `base` itself, when given), each checked.
fn approvals_in(base: &Path, rel: Option<&str>) -> Vec<Status> {
    let mut latest: std::collections::BTreeMap<(String, String, String), Value> = std::collections::BTreeMap::new();
    for a in json_files(true).iter().map(|p| env::read_json(p)) {
        let (Some(r), Some(s)) = (a.get("root").str(), a.get("script").str()) else { continue };
        let inside = Path::new(r) == base || Path::new(r).starts_with(base) || base.starts_with(r);
        if !inside || rel.is_some_and(|rel| rel != s || Path::new(r) != base) {
            continue;
        }
        // A script run for March and for April is two results: a job's goes by its command.
        let key = (r.to_string(), s.to_string(), a.get("command").str().unwrap_or("").to_string());
        if latest.get(&key).is_none_or(|b| b.get("id").str() < a.get("id").str()) {
            latest.insert(key, a);
        }
    }
    latest.into_values().map(check).collect()
}

fn check(approval: Value) -> Status {
    let root = PathBuf::from(approval.get("root").str().unwrap_or(""));
    let f = approval.get("files");
    let (paths, sizes, times, hashes) = (f.get("path").arr(), f.get("size").arr(), f.get("mtime").arr(), f.get("sha256").arr());
    let mut then = Listing::new();
    let mut sha = std::collections::HashMap::new();
    for (((p, s), t), h) in paths.iter().zip(sizes).zip(times).zip(hashes) {
        if let (Some(p), Some(s), Some(t), Some(h)) = (p.str(), s.num(), t.str().and_then(|t| t.parse().ok()), h.str()) {
            then.insert(p.to_string(), (s as u64, t));
            sha.insert(p.to_string(), h.to_string());
        }
    }
    let links = approval.get("links");
    let link_sha: std::collections::HashMap<&str, &str> = links.get("path").arr().iter().zip(links.get("sha256").arr())
        .filter_map(|(p, h)| Some((p.str()?, h.str()?))).collect();
    // Asked first: R reads the project's .Rprofile, which could change a held file, and the
    // comparison below then sees it.
    let packages = packages_since(&approval, &root);
    let changed = if !approval.get("job").is_null() {
        // Its own files, wherever they are, not the project's others: the run didn't list them.
        let now = then.keys().filter_map(|p| Some((p.clone(), crate::verify::file_meta(&root.join(p))?))).collect();
        differences(&then, &now, |p, _| files::sha256_file(&root.join(p)).as_deref() == sha.get(p).map(String::as_str))
    } else { match crate::verify::list_whole(&root) {
        Ok(now) => {
            let same = |p: &str, _: &(u64, u128)| files::sha256_file(&root.join(p)).as_deref() == sha.get(p).map(String::as_str);
            let now = held(now.files);
            let mut c = that_count(differences(&then, &now, same), &root, &now);
            c.extend(link_differences(links, &project_links(&root), |p| files::sha256_file(&root.join(p)).as_deref() == link_sha.get(p).copied()));
            c.sort();
            c
        }
        Err(_) if !root.exists() => vec![(root.display().to_string(), "removed")],
        // There, but not readable now: it doesn't hold, and says why.
        Err(e) => vec![(format!("{} ({})", root.display(), crate::verify::listing_why(&e)), "unread")],
    } };
    // Any later run that didn't pass voids it, even if one after that passed: that pass
    // wasn't approved.
    let script = approval.get("script").str().unwrap_or("");
    let since = approval.get("receipt").str().or(approval.get("id").str()).unwrap_or("");
    let later = receipts(&root, script).into_iter()
        .filter(|r| r.get("id").str().is_some_and(|id| id > since) && r.get("status").str() != Some("verified"))
        .min_by(|a, b| a.get("id").str().cmp(&b.get("id").str()))
        .map(|r| (r.get("time").str().unwrap_or("").to_string(), r.get("status").str().unwrap_or("").to_string()));
    Status { approval, changed, later, packages }
}

/// The packages line of a status, or nothing when they are as they were.
fn packages_words(s: &Status, name: &str) -> String {
    if !s.approval.get("job").is_null() {
        // A rerun was never what it says: the number is enough.
        return match &s.packages {
            Some(Ok(changed)) if !changed.is_empty() => trf!("  {} of the packages it ran with are another version now\n", "  {} de los paquetes con que corrió tienen hoy otra versión\n", changed.len()),
            _ => String::new(),
        };
    }
    match &s.packages {
        Some(Ok(changed)) if !changed.is_empty() => {
            let list: Vec<String> = changed.iter().take(10).map(|(n, then, now)| if now.is_empty() {
                trf!("{n} {then} → not installed", "{n} {then} → no instalado")
            } else {
                format!("{n} {then} → {now}")
            }).collect();
            let more = if changed.len() > 10 { trf!(" and {} more", " y {} más", changed.len() - 10) } else { String::new() };
            trf!("  ! the versions it was verified with changed since: {}{more}. The approved results are the same files, but a rerun now uses these: corral verify {name} says whether it still gives them.\n",
                 "  ! cambiaron las versiones con que se verificó: {}{more}. Los resultados aprobados son los mismos archivos, pero una nueva corrida usa estas: corral verify {name} dice si todavía los da.\n",
                 list.join(", "))
        }
        Some(Err(why)) => trf!("  couldn't compare the packages it was verified with: {why}\n", "  no se pudieron comparar los paquetes con que se verificó: {why}\n"),
        _ => String::new(),
    }
}

/// The review an approval was made with, in one line, or nothing.
fn reviewed(a: &Value) -> String {
    let r = a.get("review");
    let Some(file) = r.get("file").str() else { return String::new() };
    let count = |k: &str| r.get(k).num().unwrap_or(0.0) as usize;
    match r.get("outcome").str() {
        Some("no concerns") | Some("concerns") => {
            let found = crate::review::found(count("problems"), count("doubts"));
            if r.get("after_approval") == &Value::Bool(true) {
                let mark = if r.get("outcome").str() == Some("concerns") { "!" } else { " " };
                return trf!("{mark} a second agent reviewed the turn it ran in after you approved it: {found} ({file})\n",
                            "{mark} un segundo agente revisó el turno en que corrió después de que lo aprobaste: {found} ({file})\n");
            }
            if !a.get("job").is_null() {
                return trf!("  a second agent reviewed the turn it ran in: {found} ({file})\n", "  un segundo agente revisó el turno en que corrió: {found} ({file})\n");
            }
            trf!("  a second agent reviewed it first: {found} ({file})\n", "  un segundo agente lo revisó antes: {found} ({file})\n")
        }
        _ => trf!("  a second agent couldn't review it ({file})\n", "  un segundo agente no pudo revisarlo ({file})\n"),
    }
}

/// What a job's approval was made on: its command, and its manifest.
fn about_job(a: &Value) -> String {
    let mut out = format!("  {}\n", a.get("command").str().unwrap_or(""));
    if let Some(m) = a.get("manifest").str() {
        out += &trf!("  its manifest: {m}\n", "  su manifiesto: {m}\n");
    }
    out + &reviewed(a)
}

fn status_text(all: &[Status], place: &str) -> String {
    if all.is_empty() {
        return trf!("Nothing approved to go out in {place}. Verify a script (corral verify) and approve it (corral approve), or approve what a corral run left (corral approve --job).\n",
                    "Nada aprobado para salir en {place}. Verifica un script (corral verify) y apruébalo (corral approve), o aprueba lo que dejó un corral run (corral approve --job).\n");
    }
    let mut out = String::new();
    for s in all {
        let a = &s.approval;
        let name = a.get("script").str().unwrap_or("");
        let time = a.get("time").str().unwrap_or("");
        let who = if a.get("asked_by").str() == Some("agent") { tr("by you, at an agent's request", "por ti, a pedido de un agente") } else { tr("by you", "por ti") };
        let files = a.get("files").get("path").arr().len();
        let job = !a.get("job").is_null();
        if job && s.holds() {
            out += &trf!("{name}: approved {time} {who}; it still holds: the {files} file(s) of the run of {} are as they were. It wasn't rerun from scratch.\n",
                         "{name}: aprobado el {time} {who}; sigue valiendo: los {files} archivo(s) de la corrida del {} están como estaban. No se rehízo desde cero.\n", a.get("ran").str().unwrap_or("?"));
            out += &about_job(a);
            out += &packages_words(s, name);
        } else if s.holds() {
            out += &trf!("{name}: approved {time} {who}; it still holds: the project's {files} file(s), the script among them, are as they were.\n",
                         "{name}: aprobado el {time} {who}; sigue valiendo: los {files} archivo(s) del proyecto, el script entre ellos, están como estaban.\n");
            out += &reviewed(a);
            out += &packages_words(s, name);
        } else {
            out += &trf!("{name}: approved {time} {who}, but it no longer holds:\n", "{name}: aprobado el {time} {who}, pero ya no vale:\n");
            out += &if job { about_job(a) } else { reviewed(a) };
            for (p, c) in s.changed.iter().take(10) {
                out += &match *c {
                    "new" => trf!("  {p}: new since the approval\n", "  {p}: nuevo desde la aprobación\n"),
                    "removed" => trf!("  {p}: gone since the approval\n", "  {p}: ya no está desde la aprobación\n"),
                    "unread" => trf!("  {p}: couldn't be read now\n", "  {p}: no se pudo leer ahora\n"),
                    _ => trf!("  {p}: changed since the approval\n", "  {p}: cambió desde la aprobación\n"),
                };
            }
            if s.changed.len() > 10 {
                out += &trf!("  …and {} more\n", "  …y {} más\n", s.changed.len() - 10);
            }
            if let Some((t, st)) = &s.later {
                out += &trf!("  verified again at {t}, after the approval: {st}\n", "  verificado de nuevo el {t}, después de la aprobación: {st}\n");
            }
            out += &packages_words(s, name);
            out += &if job { tr("  Run it again (corral run) and approve that run.\n", "  Vuelve a correrlo (corral run) y aprueba esa corrida.\n").to_string() }
                    else { trf!("  Verify it again (corral verify {name}) and approve it.\n", "  Vuelve a verificarlo (corral verify {name}) y apruébalo.\n") };
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What it was verified with, against what is installed now: said with a !, and
    /// the approval still holds; nothing when all is as it was, and why when it couldn't ask.
    #[test]
    fn changed_packages_are_said_and_the_approval_holds() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let receipt = crate::json::parse(r#"{"loaded":["R 4.6.1","dplyr 1.2.1","odd"]}"#).unwrap();
        assert_eq!(loaded(&receipt), vec![("R".to_string(), "4.6.1".to_string()), ("dplyr".to_string(), "1.2.1".to_string())]);
        assert!(same_version("r", "1.1.3", "1.1-3") && !same_version("r", "1.1.4", "1.1-3") && !same_version("python", "1.1.3", "1.1-3"));
        let status = |packages| Status { approval: crate::json::parse(r#"{"script":"a.R","time":"t"}"#).unwrap(), changed: Vec::new(), later: None, packages };
        let s = status(Some(Ok(vec![("dplyr".into(), "1.2.1".into(), "1.2.2".into()), ("arrow".into(), "25.0.1".into(), String::new())])));
        assert!(s.holds());
        let words = packages_words(&s, "a.R");
        assert!(words.starts_with("  !") && words.contains("dplyr 1.2.1 → 1.2.2") && words.contains(&p("arrow 25.0.1 → not installed", "arrow 25.0.1 → no instalado"))
                && words.contains("corral verify a.R"), "{words}");
        let json = s.json();
        assert_eq!(json.get("packages_changed").arr().len(), 2);
        assert_eq!(json.get("packages_changed").arr()[1].get("now"), &Value::Null);
        assert_eq!(packages_words(&status(Some(Ok(Vec::new()))), "a.R"), "");
        assert_eq!(status(Some(Ok(Vec::new()))).json().get("packages_changed").arr().len(), 0, "compared, and nothing changed");
        assert_eq!(packages_words(&status(None), "a.R"), "");
        assert!(status(None).json().get("packages_changed").is_null(), "nothing to compare");
        let unchecked = status(Some(Err("R didn't answer".into())));
        assert!(packages_words(&unchecked, "a.R").contains("R didn't answer"));
        assert_eq!(unchecked.json().get("packages_unchecked").str(), Some("R didn't answer"));
    }

    /// Files that change without being part of the analysis aren't held.
    #[test]
    fn noise_isnt_held() {
        for p in [".Rhistory", "sub/.RData", ".DS_Store", "~$book.xlsx", "notes.txt~", ".~lock.data.csv#", "a.R.swp"] {
            assert!(noise(p), "{p}");
        }
        for p in ["data/raw.csv", "analysis.R", "results/table1.csv", "renv.lock", "DECISIONS.md"] {
            assert!(!noise(p), "{p}");
        }
    }

    /// A decision kept since the verification doesn't count, unless code of the project names
    /// the file: a report that includes it. Notes that name it aren't code.
    #[test]
    fn a_decision_counts_only_when_the_code_names_its_file() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-approved-decided-{}", std::process::id())));
        let write = |p: &str, t: &str| std::fs::write(dir.0.join(p), t).unwrap();
        write("analysis.R", "x <- 1\n");
        write("README.md", "See DECISIONS.md\n");
        let now = |files: &[&str]| -> Listing { files.iter().map(|p| (p.to_string(), (1, 1))).collect() };
        let changed = || vec![("DECISIONS.md".to_string(), "changed"), ("data.csv".to_string(), "changed")];
        let files = now(&["analysis.R", "README.md", "DECISIONS.md"]);
        assert_eq!(that_count(changed(), &dir.0, &files), [("data.csv".to_string(), "changed")]);
        write("report.qmd", "{{< include DECISIONS.md >}}\n");
        assert_eq!(that_count(changed(), &dir.0, &now(&["analysis.R", "report.qmd", "DECISIONS.md"])), changed());
        // Code that is listed and can't be read could name it.
        assert!(names_decisions(&dir.0, &now(&["gone.py"])) && !names_decisions(&dir.0, &now(&["gone.csv"])));
    }

    /// New, removed and changed files are told apart; a file touched with the same content
    /// doesn't count.
    #[test]
    fn differences_are_new_changed_or_removed() {
        let then: Listing = [("a", (1, 1)), ("b", (1, 1)), ("c", (1, 1)), ("t", (1, 1))].map(|(p, v)| (p.to_string(), v)).into_iter().collect();
        let now: Listing = [("a", (1, 1)), ("b", (2, 2)), ("d", (1, 1)), ("t", (1, 9))].map(|(p, v)| (p.to_string(), v)).into_iter().collect();
        let got = differences(&then, &now, |p, _| p == "t");
        assert_eq!(got, [("b".to_string(), "changed"), ("c".to_string(), "removed"), ("d".to_string(), "new")]);
    }

    /// A receipt that wasn't verified, or whose files aren't in the project, can't be approved.
    #[test]
    fn only_a_verified_run_whose_files_are_there_is_approvable() {
        let d = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-approved-{}", std::process::id())));
        std::fs::write(d.join("a.R"), "x").unwrap();
        let listing = crate::verify::list_whole(&d).unwrap().files;
        let (p, (s, t)) = listing.iter().next().unwrap();
        let receipt = |status: &str, project: &str| crate::json::parse(&format!(
            r#"{{"status":"{status}","script":"a.R","time":"t","outputs":[{{"path":"o.csv","project":"{project}"}}],
                "project_files":{{"path":["{p}"],"size":[{s}],"mtime":["{t}"]}}}}"#)).unwrap();
        assert!(approvable(&receipt("differs", "same"), &d, true).is_err());
        assert!(approvable(&receipt("verified", "absent"), &d, true).unwrap_err().contains("o.csv"));
        assert!(approvable(&receipt("verified", "same"), &d, true).is_ok());
        std::fs::write(d.join("new.csv"), "1").unwrap();
        assert!(approvable(&receipt("verified", "same"), &d, true).unwrap_err().contains("new.csv"));
        std::fs::write(d.join(".Rhistory"), "q()").unwrap();
        std::fs::remove_file(d.join("new.csv")).unwrap();
        assert!(approvable(&receipt("verified", "same"), &d, true).is_ok(), "R's history isn't held");
        // A failed run's reason reaches you, not an agent whose rules keep results from it.
        let failed = crate::json::parse(r#"{"status":"failed","why":"top income 52817","script":"a.R","time":"t"}"#).unwrap();
        assert!(approvable(&failed, &d, true).unwrap_err().contains("52817"));
        assert!(!approvable(&failed, &d, false).unwrap_err().contains("52817"));
        // A run whose outputs weren't listed isn't approvable; one that wrote nothing is.
        let unlisted = crate::json::parse(&format!(r#"{{"status":"verified","script":"a.R","time":"t",
            "project_files":{{"path":["{p}"],"size":[{s}],"mtime":["{t}"]}}}}"#)).unwrap();
        assert!(approvable(&unlisted, &d, true).is_err());
        let wrote_nothing = crate::json::parse(&format!(r#"{{"status":"verified","script":"a.R","time":"t","outputs":[],
            "project_files":{{"path":["{p}"],"size":[{s}],"mtime":["{t}"]}}}}"#)).unwrap();
        assert!(approvable(&wrote_nothing, &d, true).is_ok());
    }

    /// Links are held by where they point and, for a file, by its content: one new, gone,
    /// pointing elsewhere or whose file changed counts; a receipt from before links didn't.
    #[test]
    fn links_are_held_by_where_they_point() {
        let then = crate::json::parse(r#"{"path":["data","raw.csv","old.csv"],"target":["/mnt/data","/mnt/raw.csv","/mnt/old.csv"],
            "size":[null,10,5],"mtime":[null,"1","1"]}"#).unwrap();
        let now: Links = [("data", ("/mnt/data2", None)), ("raw.csv", ("/mnt/raw.csv", Some((11, 2)))), ("new.csv", ("/mnt/new.csv", Some((1, 1))))]
            .map(|(p, (t, m))| (p.to_string(), (t.to_string(), m))).into_iter().collect();
        let mut got = link_differences(&then, &now, |_| false);
        got.sort();
        assert_eq!(got, [("data".to_string(), "changed"), ("new.csv".to_string(), "new"), ("old.csv".to_string(), "removed"), ("raw.csv".to_string(), "changed")]);
        assert!(!link_differences(&then, &now, |p| p == "raw.csv").iter().any(|(p, _)| p == "raw.csv"), "same content");
        assert!(link_differences(&Value::Null, &now, |_| false).is_empty());
    }
}
