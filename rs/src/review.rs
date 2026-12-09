//! `corral review`: a second look at the decisions in a verified script, before its results
//! go out, by an agent that never saw the conversation that made them.
//!
//! The working agent is anchored on its own choices; this one starts clean. Corral writes
//! its brief from its own record, not from what the working agent says: the script as
//! verified (the receipt's SHA-256 must still match), the scripts it runs, the decisions
//! its classifier finds in the code (dropping, imputing or sampling data, models and
//! tests…), and what the run measured: its checks, warnings, random numbers, packages and
//! the shape of the objects it left (no values). The reviewer gets no tools and no
//! context of yours: Claude Code with `--tools ""`, none of your settings, hooks, MCP
//! servers or project files, in an empty folder. It answers in a set JSON: for each
//! decision a verdict (holds, doubtful, wrong, can't tell), why, and a check that would
//! fail if the problem is there.
//!
//! Corral runs those checks itself, from scratch, in a copy of the project
//! (crate::verify::run_with_checks), each judged first by your rules: one that would ask
//! in a console (deleting files, the network, a system command…) doesn't run. What the
//! reviewer learns from them follows your agent_output: whether each held, and R's or
//! Python's message only with full output. Then it gives its final verdicts, once.
//!
//! The review is kept in state_dir/verify/review-<id>.json (with the brief it was given,
//! for as long as the audit log keeps its entries), and goes in the audit log. It is
//! evidence for your decision, not a decision: you still approve (crate::approved).
//!
//! It runs when you ask (`corral review`, the palette, or r at the end of a verification
//! in the palette) and, unless `approval_review` is off, when an agent asks you to approve
//! a script: the agent waits for it, and its verdict comes in the popup where you decide.
//! An agent can't start one on its own: a review spends your account's tokens.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long each of the reviewer's answers may take.
const ASK_TIMEOUT: u64 = 300;
/// At most this many checks run, and this much the reviewer may spend per answer.
const MAX_CHECKS: usize = 8;
const MAX_BUDGET_USD: &str = "1.00";
/// What of a script goes in the brief: lines, and bytes.
const SCRIPT_LINES: usize = 2000;
const SCRIPT_BYTES: usize = 150_000;

const VERDICTS: &[&str] = &["holds", "doubtful", "wrong", "cannot_tell"];

fn usage() -> &'static str {
    tr("usage: corral review [SCRIPT] [--root FOLDER] [--json]",
       "uso: corral review [SCRIPT] [--root CARPETA] [--json]")
}

/// A sensitive project makes no connections, and a review sends the script to a model: the
/// project's folder or the script's own, whichever is stricter.
fn local_only(script: &Path, root: &Path) -> bool {
    crate::profile::local_only(Some(root)) || crate::profile::local_only(Some(script))
}

fn sensitive_refusal() -> String {
    tr("this project is sensitive: Corral makes no connections for it, and a review sends the script to a model; it didn't run",
       "este proyecto es sensible: Corral no hace conexiones para él, y una revisión envía el script a un modelo; no corrió").into()
}

pub fn run(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    let (mut given, mut root, mut json, mut popup) = (Vec::new(), None::<PathBuf>, false, false);
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--json" => json = true,
            "--popup" => popup = true,
            "--root" => root = Some(PathBuf::from(rest.next().ok_or(usage())?)),
            o if o.starts_with("--") => return Err(trf!("unknown option {o}\n{}", "opción desconocida {o}\n{}", usage())),
            f => given.push(f.to_string()),
        }
    }
    if given.len() > 1 {
        return Err(usage().into());
    }
    // A review spends your account's tokens: it is yours to start, or it comes with an
    // agent's request to approve a result.
    if crate::theme::agent_caller() {
        println!("{}", tr("[corral] a review is the user's to start (corral review, or the palette); it didn't run.",
                          "[corral] una revisión la inicia el usuario (corral review, o la paleta); no corrió."));
        std::process::exit(3);
    }
    let script = crate::verify::script_file(given.first(), true)?;
    let lang = crate::verify::lang_of(&script).ok_or_else(|| trf!("{} isn't an R or Python script (.R, .py)", "{} no es un script de R o Python (.R, .py)", script.display()))?;
    let root = crate::verify::project_root(&script, root.as_deref())?;
    let rel = crate::verify::shown_path(&script, &root);
    // A sensitive project makes no connections; a review would send its script out.
    if local_only(&script, &root) {
        return Err(sensitive_refusal());
    }
    let receipt = reviewable(&script, &root, &rel)?;
    // From the palette there is no terminal to print to: a popup has one.
    if popup && env::in_herdr() {
        let (s, r) = (script.display().to_string(), root.display().to_string());
        return crate::vars::open_popup("review-script", &[("CORRAL_REVIEW_FILE", &s), ("CORRAL_REVIEW_ROOT", &r)]);
    }
    let review = if json {
        let review = review(&script, &root, lang, &receipt, "you");
        println!("{}", review.to_json_pretty(2));
        review
    } else {
        run_and_show(&script, &root, lang, &receipt)
    };
    match review.get("outcome").str() {
        Some("no concerns") => Ok(()),
        Some("concerns") => std::process::exit(1),
        _ => std::process::exit(2),
    }
}

/// The script's last receipt, when it can be reviewed: it ran to its end (verified, or
/// its files differ from the project's) and the script is the one it ran.
/// `corral _review`, in the popup the palette opens: the review of CORRAL_REVIEW_FILE as
/// last verified, then, when it can be approved, your decision.
pub fn popup(_args: &[String]) -> Result<(), String> {
    if crate::theme::agent_caller() {
        return Err(tr("corral _review is the palette's popup; a review is the user's to start",
                      "corral _review es la ventana de la paleta; una revisión la inicia el usuario").into());
    }
    let var = |k: &str| std::env::var(k).map_err(|_| trf!("{k} is missing", "falta {k}"));
    let script = PathBuf::from(var("CORRAL_REVIEW_FILE")?);
    let root = PathBuf::from(var("CORRAL_REVIEW_ROOT")?);
    let lang = crate::verify::lang_of(&script).unwrap_or("r");
    // As corral review checks it, before anything is read: the popup's variables can name any project.
    let checked = if local_only(&script, &root) { Err(sensitive_refusal()) } else { Ok(()) };
    let wait = match checked.and_then(|_| reviewable(&script, &root, &crate::verify::shown_path(&script, &root))) {
        Ok(receipt) => {
            let review = run_and_show(&script, &root, lang, &receipt);
            decide(&script, &root, lang, &receipt, Some(review))
        }
        Err(e) => {
            println!("{e}");
            true
        }
    };
    if wait {
        println!("\n{}", tr("Enter closes this window.", "Enter cierra esta ventana."));
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    Ok(())
}

/// A review you started, as it goes: what runs, then what it found.
fn run_and_show(script: &Path, root: &Path, lang: &str, receipt: &Value) -> Value {
    let rel = receipt.get("script").str().unwrap_or("");
    println!("{}\n", trf!("A second agent, which never saw the conversation that made it, reviews {rel}…",
                          "Un segundo agente, que nunca vio la conversación que lo hizo, revisa {rel}…"));
    let review = review(script, root, lang, receipt, "you");
    for line in report(&review) {
        println!("{line}");
    }
    review
}

/// In a popup, a run that can be approved: a and Enter approves it, r and Enter has a
/// second agent review it first (when none has yet), Enter alone closes. The approval
/// names the review. False when Enter alone closed it; true when there is still a window
/// to close.
pub(crate) fn decide(script: &Path, root: &Path, lang: &str, receipt: &Value, mut review: Option<Value>) -> bool {
    loop {
        if crate::approved::approvable(receipt, root, true).is_err() {
            return true;
        }
        let offer = review.is_none() && !local_only(script, root);
        println!("\n{}", if offer {
            tr("Type a and Enter to approve it to go out, or r and Enter for a second agent to review it first; Enter alone closes this window.",
               "Escribe a y Enter para aprobarlo para que salga, o r y Enter para que antes lo revise un segundo agente; Enter solo cierra esta ventana.")
        } else {
            tr("Type a and Enter to approve it to go out; Enter alone closes this window.",
               "Escribe a y Enter para aprobarlo para que salga; Enter solo cierra esta ventana.")
        });
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        match line.trim().to_lowercase().as_str() {
            "a" => {
                match crate::approved::record(receipt, root, "you", None, review.as_ref()) {
                    Ok(_) => println!("{}", tr("Approved: it holds while the script and the project's files stay as they are now (corral approve --status).",
                                               "Aprobado: vale mientras el script y los archivos del proyecto sigan como están ahora (corral approve --status).")),
                    Err(e) => println!("{e}"),
                }
                return true;
            }
            "r" if offer => {
                println!();
                review = Some(run_and_show(script, root, lang, receipt));
            }
            _ => return false,
        }
    }
}

/// What a review adds to an agent's request to approve a script (crate::approved).
pub(crate) enum Before {
    /// `approval_review` is off: no review, and nothing said.
    Off,
    /// Why none ran.
    NotRun(String),
    /// The review, whatever came of it.
    Ran(Value),
}

impl Before {
    /// Its lines in the popup where you decide.
    pub(crate) fn lines(&self) -> Vec<String> {
        match self {
            Before::Off => Vec::new(),
            Before::NotRun(why) => vec![trf!("Not reviewed by a second agent: {why}.", "Sin revisión de un segundo agente: {why}.")],
            Before::Ran(r) => report(r),
        }
    }

    pub(crate) fn review(&self) -> Option<&Value> {
        match self {
            Before::Ran(r) => Some(r),
            _ => None,
        }
    }
}

/// Whether a second agent reviews a script before an agent's request to approve it
/// reaches you (`corral config approval_review`, on by default).
pub(crate) fn before_approvals() -> bool {
    env::config().get("approval_review").str() != Some("off")
}

/// When an agent asks you to approve a script, a second agent reviews it first, so the
/// popup carries its verdict: the agent waits for it, you don't. A verification already
/// reviewed isn't reviewed again: asking twice costs nothing more, unless it was made under
/// rules that gave agents full output and now they don't: its text can then hold what a
/// check or a warning said, so a new one is made under the rules of now. The agent gets
/// what it found as its rules allow now: with restricted output, no message from a check.
pub(crate) fn before_approval(script: &Path, root: &Path, receipt: &Value) -> Before {
    if !before_approvals() {
        return Before::Off;
    }
    if local_only(script, root) {
        return Before::NotRun(tr("the project is sensitive, and Corral makes no connections for it",
                                 "el proyecto es sensible, y Corral no hace conexiones para él").into());
    }
    let rules = crate::profile::script_rules(script, root);
    let kept = rules.sensitive || rules.output != "full";
    let review = match last_of(receipt).filter(|r| !kept || r.get("restricted") == &Value::Bool(true)) {
        Some(r) => {
            println!("{}", tr("[corral] a second agent reviewed this verification already; the user sees that review where they decide:",
                              "[corral] un segundo agente ya revisó esta verificación; el usuario ve esa revisión donde decide:"));
            r
        }
        None => {
            println!("{}", tr("[corral] a second agent, with clean context, reviews it before the user is asked (about half a minute)…",
                              "[corral] un segundo agente, con contexto limpio, lo revisa antes de preguntarle al usuario (cerca de medio minuto)…"));
            let lang = receipt.get("lang").str().or_else(|| crate::verify::lang_of(script)).unwrap_or("r");
            review(script, root, lang, receipt, "agent")
        }
    };
    for line in report_for(&review, true, kept) {
        println!("[corral] {line}");
    }
    Before::Ran(review)
}

/// The latest review of a receipt that came to a verdict, if any: an approval you make
/// yourself names it.
pub(crate) fn last_of(receipt: &Value) -> Option<Value> {
    let id = receipt.get("id").str()?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(crate::verify::verify_dir()).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("review-") && n.ends_with(".json") && !n.ends_with("-run.json")))
        .collect();
    files.sort();
    files.into_iter().rev().map(|p| env::read_json(&p))
        .find(|r| r.get("receipt").str() == Some(id) && r.get("outcome").str() != Some("couldn't review"))
}

/// What a review found, counted: problems (wrong) weigh more than doubts.
pub(crate) fn found(problems: usize, doubts: usize) -> String {
    match (problems, doubts) {
        (0, 0) => tr("no concerns", "sin reparos").to_string(),
        (0, d) => trf!("{d} doubt(s)", "{d} duda(s)"),
        (p, 0) => trf!("{p} problem(s)", "{p} problema(s)"),
        (p, d) => trf!("{p} problem(s) and {d} doubt(s)", "{p} problema(s) y {d} duda(s)"),
    }
}

pub(crate) fn reviewable(script: &Path, root: &Path, rel: &str) -> Result<Value, String> {
    let receipt = crate::approved::last_receipt(root, rel).ok_or_else(|| trf!(
        "{rel} hasn't been verified: run corral verify first, so the review is of a script that runs from scratch",
        "{rel} no se ha verificado: corre primero corral verify, para que se revise un script que corre desde cero"))?;
    let status = receipt.get("status").str().unwrap_or("");
    if !matches!(status, "verified" | "differs") {
        return Err(trf!("{rel}: its last verification wasn't verified ({status}); fix the script and verify it again first",
                        "{rel}: su última verificación no quedó verificada ({status}); arregla el script y verifícalo de nuevo primero"));
    }
    if crate::files::sha256_file(script).as_deref() != receipt.get("script_sha256").str() {
        return Err(trf!("{rel} changed after its last verification: verify it again first (corral verify)",
                        "{rel} cambió después de su última verificación: verifícalo de nuevo primero (corral verify)"));
    }
    Ok(receipt)
}

/// One decision as the reviewer judged it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Decision {
    pub decision: String,
    pub lines: String,
    pub verdict: String,
    pub why: String,
    pub check: String,
}

/// The reviewer's answer: its decisions, its summary, and what it cost.
#[derive(Clone, Debug, Default)]
pub(crate) struct Answer {
    pub decisions: Vec<Decision>,
    pub summary: String,
    pub cost: Option<f64>,
    pub model: Option<String>,
}

/// Reviews `script`, whose receipt is `receipt`: the review, also saved and audited.
pub(crate) fn review(script: &Path, root: &Path, lang: &str, receipt: &Value, asked_by: &str) -> Value {
    let dir = crate::verify::verify_dir();
    let _ = std::fs::create_dir_all(&dir);
    env::make_private(&dir);
    crate::verify::remove_old(&dir);
    let now = env::local_now();
    let id = crate::verify::sortable_id();
    let (y, mo, d, h, mi, s) = now;
    let file = dir.join(format!("review-{id}.json"));
    let rules = crate::profile::script_rules(script, root);
    let restricted = rules.sensitive || rules.output != "full";
    let started = Instant::now();

    let code = std::fs::read_to_string(script).unwrap_or_default();
    let place = crate::risk::Place { folder: Some(root), since: None };
    let (reasons, read) = crate::risk::with_scripts_read(|| crate::risk::chunk_reasons(lang, &code, place));
    let brief = brief(&code, lang, receipt, &reasons, &sourced(&read, root), restricted);
    let mut record = obj(vec![
        ("review", 1.0.into()),
        ("id", id.as_str().into()),
        ("time", format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}").into()),
        ("script", receipt.get("script").clone()),
        ("root", root.display().to_string().into()),
        ("lang", lang.into()),
        ("script_sha256", receipt.get("script_sha256").clone()),
        ("receipt", receipt.get("id").clone()),
        ("receipt_file", receipt.get("receipt_file").clone()),
        ("asked_by", asked_by.into()),
        ("restricted", restricted.into()),
        ("review_file", file.display().to_string().into()),
        ("brief", brief.as_str().into()),
    ]);
    let ask_dir = dir.join(format!("review-{id}-ask"));
    let finish = |mut record: Value, outcome: &str, why: Option<String>| {
        record.set("outcome", outcome.into());
        if let Some(w) = why {
            record.set("why", w.into());
        }
        record.set("seconds", ((started.elapsed().as_secs_f64() * 10.0).round() / 10.0).into());
        let _ = std::fs::remove_dir_all(&ask_dir);
        let _ = env::write_private(&file, record.to_json_pretty(2).as_bytes());
        audit(&record);
        record
    };

    let first = match ask(SYSTEM, &brief, &ask_dir) {
        Ok(a) => a,
        Err(e) => return finish(record, "couldn't review", Some(e)),
    };
    let mut cost = first.cost.unwrap_or(0.0);
    let mut rounds = 1.0;
    let model = first.model.clone();

    // Its checks, run by Corral from scratch, each judged by your rules first.
    let mut checks: Vec<(String, String)> = Vec::new();
    let mut skipped: Vec<(String, String)> = Vec::new();
    for (i, d) in first.decisions.iter().enumerate() {
        if d.check.trim().is_empty() || checks.len() + skipped.len() >= MAX_CHECKS {
            continue;
        }
        let cid = format!("{:02}", i + 1);
        let asks: Vec<String> = crate::risk::chunk_reasons(lang, &d.check, place).into_iter()
            .filter(|r| r.asks && r.kind != "destroys").map(|r| r.text).collect();
        if asks.is_empty() {
            checks.push((cid, d.check.clone()));
        } else {
            skipped.push((cid, asks.join("; ")));
        }
    }
    let mut results: Vec<(String, &'static str, Option<String>)> = skipped.iter()
        .map(|(cid, why)| (cid.clone(), "skipped", Some(trf!("not run: it {why}", "no corrió: {why}")))).collect();
    let mut final_answer = first.clone();
    if !checks.is_empty() {
        let run = crate::verify::run_with_checks(script, root, lang, ASK_TIMEOUT, &checks);
        record.set("check_run", obj(vec![
            ("status", run.get("status").clone()), ("why", run.get("why").clone()),
            ("seconds", run.get("seconds").clone()), ("log", run.get("log").clone()), ("file", run.get("receipt_file").clone()),
        ]));
        let found = run.get("review_checks").arr();
        for (cid, _) in &checks {
            match found.iter().find(|c| c.get("id").str() == Some(cid.as_str())) {
                Some(c) if c.get("ok") == &Value::Bool(true) => results.push((cid.clone(), "held", None)),
                Some(c) => results.push((cid.clone(), "failed", c.get("why").str().map(String::from))),
                None => results.push((cid.clone(), "not run", run.get("why").str().map(String::from))),
            }
        }
        results.sort();
        let second = format!("{brief}\n\n{}", second_round(&first, &results, restricted));
        match ask(SYSTEM, &second, &ask_dir) {
            Ok(a) if !a.decisions.is_empty() => {
                cost += a.cost.unwrap_or(0.0);
                rounds = 2.0;
                final_answer = a;
            }
            Ok(_) => record.set("second_round", "empty".into()),
            Err(e) => record.set("second_round", e.into()),
        }
    }

    // The checks stay with the decisions of the first round they came from.
    let decisions: Vec<Value> = final_answer.decisions.iter().map(|d| {
        let mut v = obj(vec![
            ("decision", d.decision.as_str().into()), ("lines", d.lines.as_str().into()),
            ("verdict", d.verdict.as_str().into()), ("why", d.why.as_str().into()),
        ]);
        if !d.check.trim().is_empty() {
            v.set("check", d.check.as_str().into());
        }
        v
    }).collect();
    let checks_out: Vec<Value> = results.iter().map(|(cid, result, why)| {
        let i: usize = cid.parse().unwrap_or(1);
        let mut c = obj(vec![
            ("id", cid.as_str().into()),
            ("for", first.decisions.get(i - 1).map(|d| d.decision.as_str()).unwrap_or("").into()),
            ("code", first.decisions.get(i - 1).map(|d| d.check.as_str()).unwrap_or("").into()),
            ("result", (*result).into()),
        ]);
        if let Some(w) = why {
            c.set("why", w.as_str().into());
        }
        c
    }).collect();
    let count = |v: &str| final_answer.decisions.iter().filter(|d| d.verdict == v).count();
    let (problems, doubts) = (count("wrong"), count("doubtful"));
    let concerns = problems + doubts;
    if rounds > 1.0 {
        // What it said before its checks ran: how much they changed is part of the evidence.
        record.set("first_round", Value::Arr(first.decisions.iter().map(|d| obj(vec![
            ("decision", d.decision.as_str().into()), ("verdict", d.verdict.as_str().into()), ("why", d.why.as_str().into()),
        ])).collect()));
    }
    record.set("decisions", Value::Arr(decisions));
    record.set("checks", Value::Arr(checks_out));
    record.set("summary", final_answer.summary.as_str().into());
    record.set("concerns", (concerns as f64).into());
    record.set("problems", (problems as f64).into());
    record.set("doubts", (doubts as f64).into());
    record.set("reviewer", obj(vec![
        ("tool", reviewer_name().into()),
        ("model", model.map(Value::from).unwrap_or(Value::Null)),
        ("cost_usd", ((cost * 10000.0).round() / 10000.0).into()),
        ("rounds", rounds.into()),
    ]));
    finish(record, if concerns > 0 { "concerns" } else { "no concerns" }, None)
}

/// The reviewer's role, the same every time.
const SYSTEM: &str = "You review the decisions in a data analysis script before its results go out. \
You did not write it and you never saw the conversation that did: you have only what Corral recorded about it. \
You can't run code; Corral runs the checks you propose. Judge each decision for what the script computes: whether it \
suits the data and the question the script itself states (its comments, titles, names and outputs). The verdicts: \
wrong, when the decision changes a result or how it reads, and the evidence shows it; doubtful, when it may, and what \
you have can't settle it; holds, when it suits the question and the data as far as you can see; cannot_tell, when \
nothing here bears on it. Call a decision wrong only when the record, or a check Corral ran, shows it. When a verdict \
rests on something you assume that neither the script nor its data states (a scale, a threshold, a period, what the \
data covers), it is doubtful at most, and why names the assumption. How results are presented, statistics a report \
could add (a median, a baseline, counts), and general advice are not concerns: leave them out, or say them in the \
summary. When a check would settle a verdict, propose it. Answer only with the JSON the schema asks for.";

/// The JSON the reviewer answers in.
const SCHEMA: &str = r#"{"type":"object","properties":{"decisions":{"type":"array","items":{"type":"object","properties":{"decision":{"type":"string"},"lines":{"type":"string"},"verdict":{"type":"string","enum":["holds","doubtful","wrong","cannot_tell"]},"why":{"type":"string"},"check":{"type":"string"}},"required":["decision","verdict","why"]}},"summary":{"type":"string"}},"required":["decisions","summary"]}"#;

/// The scripts the script runs (source(), %run), with their text, for the brief.
fn sourced(read: &[String], root: &Path) -> Vec<(String, String)> {
    read.iter().filter_map(|mark| {
        let name = mark.split_once(' ').map(|(n, _)| n).unwrap_or(mark);
        let path = if Path::new(name).is_absolute() { PathBuf::from(name) } else { root.join(name) };
        let text = std::fs::read_to_string(&path).ok()?;
        Some((crate::verify::shown_path(&path, root), text))
    }).take(5).collect()
}

/// The lines of `code` where a call to `name` is.
fn lines_of(code: &str, name: &str) -> Vec<usize> {
    let name = name.split([' ', '(']).next().unwrap_or(name).rsplit("::").next().unwrap_or(name);
    if name.is_empty() {
        return Vec::new();
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    code.lines().enumerate().filter(|(_, l)| {
        let mut from = 0;
        while let Some(i) = l[from..].find(name) {
            let at = from + i;
            let before = l[..at].chars().next_back();
            let after = l[at + name.len()..].trim_start().chars().next();
            if before.is_none_or(|c| !word(c)) && after == Some('(') {
                return true;
            }
            from = at + name.len();
        }
        false
    }).map(|(i, _)| i + 1).take(12).collect()
}

/// A script's text with its line numbers, cut when long.
fn numbered(code: &str) -> String {
    let mut out = String::new();
    let total = code.lines().count();
    for (i, line) in code.lines().enumerate() {
        if i >= SCRIPT_LINES || out.len() >= SCRIPT_BYTES {
            out += &format!("… (cut here: the script has {total} lines)\n");
            break;
        }
        out += &format!("{:>4} | {line}\n", i + 1);
    }
    out
}

/// What the reviewer is given: the script, what Corral found in it, what the run measured,
/// and what to do. `restricted`: your rules keep values from agents, so no warnings' or
/// checks' messages, which can hold them.
pub(crate) fn brief(code: &str, lang: &str, receipt: &Value, reasons: &[crate::risk::Reason], sourced: &[(String, String)], restricted: bool) -> String {
    let language = if lang == "r" { "R" } else { "Python" };
    let name = receipt.get("script").str().unwrap_or("");
    let mut b = String::new();
    b += &format!("# What goes out\n\n{name} ({language} {}), verified by Corral on {}: it ran from start to end, from scratch, in a copy of its project.\n",
                  receipt.get("version").str().unwrap_or(""), receipt.get("time").str().unwrap_or(""));
    let outputs = receipt.get("outputs").arr();
    if outputs.is_empty() {
        b += "It wrote no files: what goes out is what it prints or the objects it leaves.\n";
    } else {
        b += "The files it wrote:\n";
        for o in outputs.iter().take(30) {
            b += &format!("- {} ({})\n", o.get("path").str().unwrap_or(""), crate::audit::size_text(o.get("size").num().unwrap_or(0.0) as u64));
        }
    }
    b += &format!("\n# The script, with its line numbers\n\n```{}\n{}```\n", lang, numbered(code));
    for (path, text) in sourced {
        b += &format!("\nIt runs {path}, which says:\n\n```{lang}\n{}```\n", numbered(text));
    }
    b += "\n# Decisions Corral found in it\n\n";
    // Writing its results isn't a decision to judge: they are listed above. Changing a file
    // that was there (an input, say) is.
    let found: Vec<&crate::risk::Reason> = reasons.iter().filter(|r| !r.what.is_empty() && (r.kind != "files" || r.asks)).collect();
    if found.is_empty() {
        b += "None by the names of the calls Corral knows.\n";
    }
    for r in &found {
        let at: Vec<String> = r.what.iter().filter_map(|w| {
            let l = lines_of(code, w);
            (!l.is_empty()).then(|| format!("{} (line{} {})", w, if l.len() > 1 { "s" } else { "" },
                                           l.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")))
        }).collect();
        let what = if at.is_empty() { r.what.join(", ") } else { at.join(", ") };
        let kind = r.text.split(": ").next().unwrap_or("");
        b += &format!("- {kind}: {what}\n");
    }
    b += "Corral finds these by the names of the calls. Others the results rest on may be there too: a filter that changes \
the population, a recode, a join that can duplicate or drop rows, a denominator, a threshold, several tests of one question.\n";

    b += "\n# What the run recorded\n\n";
    let checks = receipt.get("checks").arr();
    if checks.is_empty() {
        b += "The script runs no checks of its own (stopifnot, assert).\n";
    } else {
        b += "The script's own checks:\n";
        for c in checks.iter().take(40) {
            let held = c.get("ok") == &Value::Bool(true);
            let why = c.get("why").str().filter(|_| !restricted && !held).map(|w| format!(": {}", crate::audit::one_line(w))).unwrap_or_default();
            b += &format!("- {} {}{why}\n", c.get("check").str().unwrap_or(""), if held { "held" } else { "failed" });
        }
    }
    let warnings = receipt.get("warnings").arr();
    if !warnings.is_empty() {
        if restricted {
            b += &format!("It gave {} warning(s); the user's rules keep their text from agents.\n", warnings.len());
        } else {
            for w in warnings.iter().filter_map(|w| w.str()).take(20) {
                b += &format!("Warning: {}\n", crate::audit::one_line(w));
            }
        }
    }
    match receipt.get("random").str() {
        Some("unseeded") => b += "It draws random numbers with no seed set first.\n",
        Some("seeded") => b += "It draws random numbers, after setting a seed.\n",
        _ => {}
    }
    let loaded: Vec<&str> = receipt.get("loaded").arr().iter().filter_map(|v| v.str()).collect();
    if !loaded.is_empty() {
        b += &format!("Packages: {}.\n", loaded.join(", "));
    }
    let objects = receipt.get("objects").arr();
    if !objects.is_empty() {
        b += "The objects it leaves, by their shape (no values):\n";
        for o in objects {
            let mut line = format!("- {}: {}", o.get("name").str().unwrap_or(""), o.get("class").str().unwrap_or(""));
            if let (Some(r), Some(c)) = (o.get("rows").num(), o.get("cols").num()) {
                line += &format!(", {r} row{} × {c} column{}", if r == 1.0 { "" } else { "s" }, if c == 1.0 { "" } else { "s" });
                let cols: Vec<String> = o.get("columns").arr().iter()
                    .map(|c| format!("{} {}", c.get("name").str().unwrap_or(""), c.get("type").str().unwrap_or(""))).collect();
                if !cols.is_empty() {
                    line += &format!(": {}", cols.join(", "));
                }
            } else if !o.get("dim").arr().is_empty() {
                let dim: Vec<String> = o.get("dim").arr().iter().filter_map(|d| d.num()).map(|d| d.to_string()).collect();
                line += &format!(", {}", dim.join(" × "));
            } else if let Some(n) = o.get("length").num() {
                line += &format!(", length {n}");
            }
            b += &format!("{line}\n");
        }
    }

    let reply = if crate::i18n::es() { "Spanish" } else { "English" };
    let check_lang = if lang == "r" {
        "R code, such as stopifnot(...), that Corral runs after the script in a fresh R, on the objects it leaves in the global environment, and that fails (an error, or FALSE)"
    } else {
        "Python code, such as an assert, that Corral runs after the script in a fresh Python, on the names it leaves, and that fails (an exception)"
    };
    b += &format!("\n# What to do\n\nFor each decision above, and each other choice the results rest on, give:\n\
- decision: what it is, in a few words\n\
- lines: where, as \"12\" or \"12-15\"\n\
- verdict: holds, doubtful, wrong or cannot_tell\n\
- why: one to three sentences, in {reply}, naming the evidence\n\
- check (when it would settle the verdict): {check_lang} when the problem is there. It tests a fact the result rests on \
(a value that should be there, a count that should match, a row that shouldn't repeat), not a threshold you pick. It only reads \
objects and the project's files: no writing files, no network, no installing packages, and no printing of data values. One check \
per decision, at most {MAX_CHECKS} in all.\n\
Then summary: one sentence, in {reply}, on whether the results can go out as they are.\n");
    b
}

/// What the reviewer is told after its checks ran: its first answer and each result.
fn second_round(first: &Answer, results: &[(String, &str, Option<String>)], restricted: bool) -> String {
    let mut b = String::from("# Your first answer\n\n");
    for (i, d) in first.decisions.iter().enumerate() {
        b += &format!("{:02}. {} (lines {}): {}. {}\n", i + 1, d.decision, d.lines, d.verdict, d.why);
    }
    b += "\n# Corral ran your checks\n\n";
    for (cid, result, why) in results {
        let why = match (why, *result) {
            (Some(_), "failed") if restricted => " (its message is kept from agents by the user's rules)".to_string(),
            (Some(w), _) => format!(": {}", crate::audit::one_line(w)),
            _ => String::new(),
        };
        b += &format!("- {cid}: {result}{why}\n");
    }
    b += "\nA check that failed is evidence the problem is there; one that held, that it isn't, for what it tested. \
A check that failed only because of a threshold or premise you chose shows no more than that. Give your final \
verdicts now, in the same JSON, one per decision in the same order, keeping each check you proposed.\n";
    b
}

/// The reviewer's name, as the review records it.
fn reviewer_name() -> String {
    if std::env::var_os("CORRAL_REVIEWER").is_some() { "custom".into() } else { "claude".into() }
}

/// Asks the reviewer once: `system` is its role, `brief` what it reviews. Claude Code with
/// no tools and none of your settings, in an empty folder; or, for tests and other
/// agents, the command in CORRAL_REVIEWER, given the brief on its input.
fn ask(system: &str, brief: &str, dir: &Path) -> Result<Answer, String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    env::make_private(dir);
    let mut cmd = match std::env::var("CORRAL_REVIEWER") {
        Ok(custom) => {
            let mut c = Command::new("sh");
            c.args(["-c", &custom]);
            c
        }
        Err(_) => {
            let claude = env::which("claude").ok_or(tr(
                "Claude Code isn't installed, and corral review asks it for the review: https://claude.com/claude-code",
                "Claude Code no está instalado, y corral review le pide la revisión: https://claude.com/claude-code"))?;
            // net: reviewer: the review goes to the model your Claude Code uses, as your agent's requests do
            let mut c = Command::new(claude);
            c.args(["-p", "--tools", "", "--setting-sources", "", "--strict-mcp-config", "--no-session-persistence",
                    "--output-format", "json", "--max-budget-usd", MAX_BUDGET_USD, "--json-schema", SCHEMA, "--system-prompt", system]);
            c
        }
    };
    // Nothing tells it Corral is open, so no hook of Corral's adds to its context; nor that
    // it runs under Claude Code, which an agent's request to approve does and which Claude
    // Code refuses to start inside.
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy();
        if (k.starts_with("CORRAL_") && k != "CORRAL_REVIEWER") || k.starts_with("HERDR_") || k == "CLAUDECODE" {
            cmd.env_remove(k.as_ref());
        }
    }
    let out_file = dir.join("answer.json");
    let err_file = dir.join("errors.txt");
    let out = std::fs::File::create(&out_file).map_err(|e| e.to_string())?;
    let err = std::fs::File::create(&err_file).map_err(|e| e.to_string())?;
    cmd.current_dir(dir).stdin(Stdio::piped()).stdout(out).stderr(err);
    let start = Instant::now();
    let mut child = cmd.spawn().map_err(|e| trf!("the reviewer didn't start: {e}", "el revisor no partió: {e}"))?;
    // Written apart, so a reviewer that doesn't read its input is still stopped at the
    // time limit; killed, its input closes and the writing ends.
    if let Some(mut input) = child.stdin.take() {
        let brief = brief.to_string();
        std::thread::spawn(move || {
            let _ = input.write_all(brief.as_bytes());
        });
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < Duration::from_secs(ASK_TIMEOUT) => std::thread::sleep(Duration::from_millis(200)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(trf!("the reviewer didn't answer within {ASK_TIMEOUT} s", "el revisor no respondió en {ASK_TIMEOUT} s"));
            }
        }
    };
    let text = std::fs::read_to_string(&out_file).unwrap_or_default();
    let answer = parse_answer(&text);
    if answer.is_err() && !status.success() {
        let said = std::fs::read_to_string(&err_file).unwrap_or_default();
        let said = crate::audit::one_line(said.lines().last().unwrap_or("")).chars().take(300).collect::<String>();
        return Err(trf!("the reviewer ended with an error ({status}): {said}", "el revisor terminó con un error ({status}): {said}"));
    }
    answer
}

/// The reviewer's answer, from Claude Code's JSON (its structured_output) or the object
/// itself: checked, verdicts it doesn't know read as cannot_tell, text clipped.
pub(crate) fn parse_answer(text: &str) -> Result<Answer, String> {
    let all = crate::json::parse(text.trim()).map_err(|_| tr("the reviewer's answer isn't JSON", "la respuesta del revisor no es JSON").to_string())?;
    if all.get("is_error") == &Value::Bool(true) {
        let why = all.get("subtype").str().or(all.get("result").str()).unwrap_or("error");
        return Err(trf!("the reviewer couldn't answer: {}", "el revisor no pudo responder: {}", crate::audit::one_line(why)));
    }
    let a = if all.get("structured_output").is_null() { &all } else { all.get("structured_output") };
    let clip = |v: &Value, n: usize| v.str().map(|s| s.chars().take(n).collect::<String>()).unwrap_or_default();
    let decisions: Vec<Decision> = a.get("decisions").arr().iter().take(20).map(|d| {
        let verdict = d.get("verdict").str().filter(|v| VERDICTS.contains(v)).unwrap_or("cannot_tell");
        Decision {
            decision: crate::audit::one_line(&clip(d.get("decision"), 200)),
            lines: crate::audit::one_line(&clip(d.get("lines"), 40)),
            verdict: verdict.into(),
            why: crate::audit::one_line(&clip(d.get("why"), 1000)),
            check: clip(d.get("check"), 2000),
        }
    }).collect();
    if decisions.is_empty() && a.get("summary").str().is_none() {
        return Err(tr("the reviewer's answer has no decisions", "la respuesta del revisor no tiene decisiones").into());
    }
    let model = match all.get("modelUsage") {
        Value::Obj(kv) => kv.first().map(|(k, _)| k.clone()),
        _ => None,
    };
    Ok(Answer { decisions, summary: crate::audit::one_line(&clip(a.get("summary"), 500)), cost: all.get("total_cost_usd").num(), model })
}

/// The audit line for a review: what was reviewed, its outcome and what it cost.
fn audit(r: &Value) {
    crate::audit::record(obj(vec![
        ("decision", "reviewed".into()),
        ("lang", "review".into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
        ("file", Path::new(r.get("root").str().unwrap_or("")).join(r.get("script").str().unwrap_or("")).display().to_string().into()),
        ("outcome", r.get("outcome").clone()),
        ("concerns", r.get("concerns").clone()),
        ("receipt", r.get("receipt_file").clone()),
        ("review", r.get("review_file").clone()),
        ("cost_usd", r.get("reviewer").get("cost_usd").clone()),
        ("asked_by", r.get("asked_by").clone()),
    ]));
}

/// What a review says, line by line, for you.
pub(crate) fn report(r: &Value) -> Vec<String> {
    report_for(r, false, false)
}

/// report, for the agent that asked to approve the script (`agent`): its last line points
/// to the popup, and with `kept` (its rules don't give it full output) no check's message.
fn report_for(r: &Value, agent: bool, kept: bool) -> Vec<String> {
    let name = r.get("script").str().unwrap_or("");
    let mut out = Vec::new();
    let model = r.get("reviewer").get("model").str().map(|m| format!(" ({m})")).unwrap_or_default();
    match r.get("outcome").str().unwrap_or("") {
        "couldn't review" => {
            out.push(trf!("{name}: not reviewed: {}.", "{name}: sin revisar: {}.", r.get("why").str().unwrap_or("")));
            return out;
        }
        "no concerns" => out.push(trf!("{name}: reviewed by a second agent{model}, with no concerns.", "{name}: revisado por un segundo agente{model}, sin reparos.")),
        _ => {
            // A problem the record shows weighs more than a doubt about an assumption.
            let found = found(r.get("problems").num().unwrap_or(0.0) as usize, r.get("doubts").num().unwrap_or(0.0) as usize);
            out.push(trf!("{name}: reviewed by a second agent{model}: {found}.", "{name}: revisado por un segundo agente{model}: {found}."));
        }
    }
    let checks = r.get("checks").arr();
    for (i, d) in r.get("decisions").arr().iter().enumerate() {
        let (mark, word) = match d.get("verdict").str().unwrap_or("") {
            "holds" => ("✓", tr("holds", "se sostiene")),
            "doubtful" => ("?", tr("doubtful", "dudoso")),
            "wrong" => ("✗", tr("wrong", "equivocado")),
            _ => ("·", tr("can't tell", "no se puede saber")),
        };
        let lines = d.get("lines").str().filter(|l| !l.is_empty()).map(|l| trf!(" (line {l})", " (línea {l})")).unwrap_or_default();
        out.push(format!("  {mark} {word}: {}{lines}", d.get("decision").str().unwrap_or("")));
        out.push(format!("      {}", d.get("why").str().unwrap_or("")));
        let cid = format!("{:02}", i + 1);
        if let Some(c) = checks.iter().find(|c| c.get("id").str() == Some(cid.as_str())) {
            let why = c.get("why").str().filter(|_| !kept).map(|w| format!(": {w}")).unwrap_or_default();
            let result = match c.get("result").str().unwrap_or("") {
                "held" => tr("held", "se cumplió"),
                "failed" => tr("failed", "falló"),
                "skipped" => tr("skipped", "omitida"),
                _ => tr("not run", "no corrió"),
            };
            out.push(trf!("      Its check, run by Corral from scratch: {result}{why}", "      Su comprobación, corrida por Corral desde cero: {result}{why}"));
        }
    }
    if let Some(s) = r.get("summary").str().filter(|s| !s.is_empty()) {
        out.push(trf!("Summary: {s}", "Resumen: {s}"));
    }
    let cost = r.get("reviewer").get("cost_usd").num().map(|c| trf!(" and cost USD {c:.2}", " y costó USD {c:.2}")).unwrap_or_default();
    let (secs, file) = (r.get("seconds").num().unwrap_or(0.0), r.get("review_file").str().unwrap_or(""));
    out.push(if agent {
        trf!("It took {secs} s{cost}. The user sees it where they decide. The review: {file}",
             "Tardó {secs} s{cost}. El usuario la ve donde decide. La revisión: {file}")
    } else {
        trf!("It took {secs} s{cost}. It's evidence for your decision; you still decide. The review: {file}",
             "Tardó {secs} s{cost}. Es evidencia para tu decisión; decides tú. La revisión: {file}")
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_found_by_their_lines() {
        let code = "d <- read.csv('d.csv')\nd <- na.omit(d) # na.omit here\nfit <- lm(y ~ x, d)\nx <- dplyr::filter(d, a > 1)\nnot_lm(1)\n";
        assert_eq!(lines_of(code, "na.omit"), [2]);
        assert_eq!(lines_of(code, "lm"), [3]);
        assert_eq!(lines_of(code, "filter"), [4]);
        assert_eq!(lines_of(code, "lm (other.R)"), [3]);
        assert!(lines_of(code, "glm").is_empty());
    }

    #[test]
    fn the_answer_is_read_checked() {
        let claude = r#"{"type":"result","is_error":false,"total_cost_usd":0.12,"modelUsage":{"claude-opus-5-5":{}},
            "structured_output":{"decisions":[
              {"decision":"filter(age > 18)","lines":"12","verdict":"wrong","why":"leaves out\nthose aged 18","check":"stopifnot(min(d$age) == 18)"},
              {"decision":"lm","verdict":"maybe","why":"?"}],"summary":"not as it is"}}"#;
        let a = parse_answer(claude).unwrap();
        assert_eq!(a.decisions.len(), 2);
        assert_eq!(a.decisions[0].verdict, "wrong");
        assert_eq!(a.decisions[0].why, "leaves out those aged 18");
        assert_eq!(a.decisions[1].verdict, "cannot_tell", "a verdict it doesn't know");
        assert_eq!(a.cost, Some(0.12));
        assert_eq!(a.model.as_deref(), Some("claude-opus-5-5"));
        // A bare answer, as another reviewer gives it.
        let bare = parse_answer(r#"{"decisions":[],"summary":"fine"}"#).unwrap();
        assert!(bare.decisions.is_empty() && bare.summary == "fine");
        assert!(parse_answer(r#"{"is_error":true,"subtype":"error_max_budget_usd"}"#).unwrap_err().contains("error_max_budget_usd"));
        assert!(parse_answer("not json").is_err());
        assert!(parse_answer(r#"{"other":1}"#).is_err());
    }

    #[test]
    fn the_brief_keeps_values_out_when_the_rules_say_so() {
        let receipt = crate::json::parse(r#"{"script":"a.R","version":"4.5.2","time":"2026-12-09 10:00:00",
            "outputs":[{"path":"out/t.csv","size":2048}],
            "checks":[{"check":"nrow(d) == 3","ok":false,"why":"nrow(d) == 3 is not TRUE: 7 rows of patient 0042"}],
            "warnings":["NAs introduced by coercion in 'x = 12.5'"],"random":"unseeded","loaded":["R 4.5.2","dplyr 1.1.4"],
            "objects":[{"name":"d","class":"data.frame","rows":7,"cols":2,"columns":[{"name":"id","type":"integer"},{"name":"age","type":"numeric"}]},
                       {"name":"m","class":"matrix","dim":[2,3]},{"name":"l","class":"list","length":4}]}"#).unwrap();
        let reasons = crate::risk::reasons("d <- na.omit(d)\nfit <- lm(age ~ id, d)", "r");
        let code = "d <- na.omit(d)\nfit <- lm(age ~ id, d)\n";
        let open = brief(code, "r", &receipt, &reasons, &[], false);
        assert!(open.contains("   1 | d <- na.omit(d)") && open.contains("na.omit (line 1)") && open.contains("lm (line 2)"), "{open}");
        assert!(open.contains("7 rows of patient 0042") && open.contains("NAs introduced"), "{open}");
        assert!(open.contains("d: data.frame, 7 rows × 2 columns: id integer, age numeric") && open.contains("m: matrix, 2 × 3") && open.contains("l: list, length 4"), "{open}");
        assert!(open.contains("no seed set") && open.contains("out/t.csv (2 KB)") && open.contains("dplyr 1.1.4"), "{open}");
        let kept = brief(code, "r", &receipt, &reasons, &[], true);
        assert!(!kept.contains("patient 0042") && !kept.contains("12.5") && kept.contains("1 warning(s)") && kept.contains("nrow(d) == 3 failed"), "{kept}");
    }

    #[test]
    fn the_report_tells_problems_from_doubts() {
        let r = |p: f64, d: f64| crate::json::parse(&format!(r#"{{"script":"a.R","outcome":"concerns","problems":{p},"doubts":{d},"concerns":{},
            "decisions":[],"checks":[],"reviewer":{{"model":"m","cost_usd":0.08}},"seconds":21,"review_file":"f"}}"#, p + d)).unwrap();
        let first = |p, d| report(&r(p, d))[0].clone();
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        assert!(first(1.0, 0.0).ends_with(&p(": 1 problem(s).", ": 1 problema(s).")), "{}", first(1.0, 0.0));
        assert!(first(0.0, 2.0).ends_with(&p(": 2 doubt(s).", ": 2 duda(s).")), "{}", first(0.0, 2.0));
        assert!(first(1.0, 1.0).ends_with(&p(": 1 problem(s) and 1 doubt(s).", ": 1 problema(s) y 1 duda(s).")), "{}", first(1.0, 1.0));
    }

    #[test]
    fn the_second_round_says_how_each_check_went() {
        let first = Answer { decisions: vec![Decision { decision: "filter".into(), lines: "3".into(), verdict: "doubtful".into(), why: "w".into(), check: "c".into() }], ..Default::default() };
        let results = vec![("01".to_string(), "failed", Some("min(d$age) == 18 is not TRUE: 19".to_string())), ("02".to_string(), "held", None)];
        let open = second_round(&first, &results, false);
        assert!(open.contains("01. filter (lines 3): doubtful. w") && open.contains("- 01: failed: min(d$age) == 18 is not TRUE: 19") && open.contains("- 02: held"), "{open}");
        let kept = second_round(&first, &results, true);
        assert!(!kept.contains(": 19") && kept.contains("01: failed (its message is kept"), "{kept}");
    }
}
