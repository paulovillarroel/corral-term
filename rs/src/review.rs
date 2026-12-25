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
//! The reviewer is yours to choose (`corral config review_agent`): Claude Code, Antigravity
//! (agy, with Gemini 4 Neon at high effort unless `review_model` names another), or a
//! command of yours; by default Claude Code if it is installed, else agy. agy gets the same
//! isolation in its own terms: an agent of Corral's in the empty folder, with no tool but
//! answering and every tool's permission denied for the session, and Corral asks agy to
//! delete its conversation from its history once it answered (when agy doesn't, the report
//! says so). An agent can't change the reviewer without your yes: a reviewer it chose could
//! say anything.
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

/// How long each of the reviewer's answers may take: two rounds and the checks fit in the
/// 600 seconds an agent gives `corral approve`.
const ASK_TIMEOUT: u64 = 300;
/// agy's model when `review_model` doesn't name one.
pub(crate) const AGY_MODEL: &str = "gemini-4-neon-high";
/// agy's permissions for the review's session (never saved): every tool denied.
const AGY_SETTINGS: &str = r#"{"permissions":{"deny":["command(*)","read_file(*)","write_file(*)","read_url(*)","execute_url(*)","download_url(*)","mcp(*)"]}}"#;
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
    let reviewer = Reviewer::chosen();
    let (who, takes) = (reviewer.shown(), reviewer.takes());
    println!("{}\n", trf!("A second agent, which never saw the conversation that made it, reviews {rel} ({who}; {takes})…",
                          "Un segundo agente, que nunca vio la conversación que lo hizo, revisa {rel} ({who}; {takes})…"));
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
            let reviewer = Reviewer::chosen();
            let (who, takes) = (reviewer.shown(), reviewer.takes());
            println!("{}", trf!("[corral] a second agent, with clean context, reviews it before the user is asked ({who}; {takes})…",
                                "[corral] un segundo agente, con contexto limpio, lo revisa antes de preguntarle al usuario ({who}; {takes})…"));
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
    /// The review of a turn: a concern an earlier review raised is about it.
    pub raised_before: bool,
}

/// The reviewer's answer: its decisions, its summary, and what it cost (in dollars, as
/// Claude Code says it, or in tokens, as agy does).
#[derive(Clone, Debug, Default)]
pub(crate) struct Answer {
    pub decisions: Vec<Decision>,
    pub summary: String,
    pub cost: Option<f64>,
    pub tokens: Option<f64>,
    pub model: Option<String>,
    /// agy's conversation, deleted from its history once read.
    pub conversation: Option<String>,
}

/// Which program reviews.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tool {
    Claude,
    Agy,
    /// A command of yours, run by sh.
    Command(String),
}

/// The reviewer as you chose it: `review_agent` (claude, agy, a command, or auto: Claude
/// Code if it is installed, else agy) and `review_model` (default: the reviewer's own).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Reviewer {
    pub tool: Tool,
    pub model: Option<String>,
}

impl Reviewer {
    pub(crate) fn chosen() -> Reviewer {
        Reviewer::from_config(&env::config(), |p| env::which(p).is_some())
    }

    pub(crate) fn from_config(cfg: &Value, installed: impl Fn(&str) -> bool) -> Reviewer {
        let tool = match cfg.get("review_agent").str().map(str::trim) {
            Some("claude") => Tool::Claude,
            Some("agy") => Tool::Agy,
            Some(c) if !c.is_empty() && c != "auto" => Tool::Command(c.to_string()),
            _ if !installed("claude") && installed("agy") => Tool::Agy,
            _ => Tool::Claude,
        };
        // A model belongs to the reviewer you named: with auto, which can be either, each
        // runs its own.
        let named = matches!(cfg.get("review_agent").str().map(str::trim), Some(c) if !c.is_empty() && c != "auto");
        let model = cfg.get("review_model").str().map(str::trim).filter(|m| named && !m.is_empty() && *m != "default").map(String::from);
        let model = match (&tool, model) {
            (Tool::Agy, None) => Some(AGY_MODEL.to_string()),
            (_, m) => m,
        };
        Reviewer { tool, model }
    }

    /// As the review records it: claude, agy or custom.
    pub(crate) fn name(&self) -> &'static str {
        match self.tool {
            Tool::Claude => "claude",
            Tool::Agy => "agy",
            Tool::Command(_) => "custom",
        }
    }

    /// For you: which reviewer, and its model when it is set.
    pub(crate) fn shown(&self) -> String {
        let tool = match &self.tool {
            Tool::Claude => "Claude Code".to_string(),
            Tool::Agy => "Antigravity (agy)".to_string(),
            Tool::Command(c) => trf!("your command ({c})", "tu comando ({c})"),
        };
        match &self.model {
            Some(m) => format!("{tool}, {m}"),
            None => tool,
        }
    }

    /// Where a review sends the script.
    pub(crate) fn sends_to(&self) -> String {
        match self.tool {
            Tool::Claude => tr("Anthropic's model, through your Claude Code", "el modelo de Anthropic, a través de tu Claude Code").into(),
            // agy offers other providers' models too: those go through Google's service as well.
            Tool::Agy => match self.model.as_deref() {
                Some(m) if !m.starts_with("gemini") => trf!("{m}, through your agy and Google's service", "{m}, a través de tu agy y el servicio de Google"),
                _ => tr("Google's model, through your agy", "el modelo de Google, a través de tu agy").into(),
            },
            Tool::Command(_) => tr("wherever your command sends it", "donde lo envíe tu comando").into(),
        }
    }

    /// How long a review takes, about.
    pub(crate) fn takes(&self) -> &'static str {
        match self.tool {
            Tool::Claude => tr("about half a minute", "cerca de medio minuto"),
            Tool::Agy => tr("a few minutes", "unos minutos"),
            Tool::Command(_) => tr("as long as your command takes", "lo que tarde tu comando"),
        }
    }

    /// The program Corral starts: Claude Code, agy, or sh for a command of yours, which sh
    /// expands and runs, and whose failure it says.
    pub(crate) fn program(&self) -> Option<PathBuf> {
        match &self.tool {
            Tool::Claude => env::which("claude"),
            Tool::Agy => env::which("agy"),
            Tool::Command(_) => env::which("sh"),
        }
    }

    /// Whether what reviews is there. For a command of yours, its program as sh would find
    /// it, with ~/ and $HOME/ expanded; None when only the shell can tell (another variable,
    /// `…`, a pattern, a PATH of its own), since Corral doesn't run it to check.
    pub(crate) fn found(&self) -> Option<bool> {
        let Tool::Command(c) = &self.tool else { return Some(self.program().is_some()) };
        let mut word = None;
        for w in env::shell_words(c) {
            if !env::is_assignment(&w) {
                word = Some(w);
                break;
            }
            if w.starts_with("PATH=") {
                return None;
            }
        }
        let word = word?;
        let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
        let word = match (word.strip_prefix("~/").or_else(|| word.strip_prefix("$HOME/")), home) {
            (Some(rest), Some(h)) => format!("{h}/{rest}"),
            _ => word,
        };
        if word.contains(['$', '`', '~', '*', '?', '[']) {
            return None;
        }
        Some(if word.contains('/') { Path::new(&word).is_absolute() && Path::new(&word).is_file() } else { env::which(&word).is_some() })
    }

    /// Why it can't review, when its program isn't there.
    pub(crate) fn missing(&self) -> String {
        match &self.tool {
            Tool::Claude => tr("Claude Code isn't installed, and the reviewer is Claude Code (corral config review_agent agy chooses agy): https://claude.com/claude-code",
                               "Claude Code no está instalado, y el revisor es Claude Code (corral config review_agent agy elige agy): https://claude.com/claude-code").into(),
            Tool::Agy => tr("agy isn't installed, and the reviewer is agy (corral config review_agent claude chooses Claude Code): https://antigravity.google",
                            "agy no está instalado, y el revisor es agy (corral config review_agent claude elige Claude Code): https://antigravity.google").into(),
            Tool::Command(c) => trf!("your reviewer's command isn't there: {c}", "el comando de tu revisor no está: {c}"),
        }
    }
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
    let place = crate::risk::Place { folder: Some(root), since: None, functions: None };
    let (reasons, read) = crate::risk::with_scripts_read(|| crate::risk::chunk_reasons(lang, &code, place));
    let brief = brief(&code, lang, receipt, &reasons, &sourced(&read, root), restricted, crate::decisions::for_brief(root).as_deref());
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

    let reviewer = Reviewer::chosen();
    record.set("reviewer", obj(vec![("tool", reviewer.name().into()), ("model", reviewer.model.clone().map(Value::from).unwrap_or(Value::Null))]));
    // Conversations agy didn't delete when asked to, for the user to delete.
    let mut kept: Vec<String> = Vec::new();
    let first = match ask(&reviewer, SYSTEM, &brief, &ask_dir, &mut kept) {
        Ok(a) => a,
        Err(e) => {
            if !kept.is_empty() {
                record.set("agy_kept", Value::Arr(kept.into_iter().map(Value::from).collect()));
            }
            return finish(record, "couldn't review", Some(e));
        }
    };
    let (mut cost, mut tokens) = (first.cost, first.tokens);
    let add = |sum: Option<f64>, more: Option<f64>| match (sum, more) {
        (None, None) => None,
        (s, m) => Some(s.unwrap_or(0.0) + m.unwrap_or(0.0)),
    };
    let mut rounds = 1.0;
    let model = first.model.clone().or_else(|| reviewer.model.clone());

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
        match ask(&reviewer, SYSTEM, &second, &ask_dir, &mut kept) {
            Ok(a) => {
                // What it used counts, an answer without decisions too.
                cost = add(cost, a.cost);
                tokens = add(tokens, a.tokens);
                if a.decisions.is_empty() {
                    record.set("second_round", "empty".into());
                } else {
                    rounds = 2.0;
                    final_answer = a;
                }
            }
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
        ("tool", reviewer.name().into()),
        ("model", model.map(Value::from).unwrap_or(Value::Null)),
        ("cost_usd", cost.map(|c| Value::from((c * 10000.0).round() / 10000.0)).unwrap_or(Value::Null)),
        ("tokens", tokens.map(Value::from).unwrap_or(Value::Null)),
        ("rounds", rounds.into()),
    ]));
    if !kept.is_empty() {
        record.set("agy_kept", Value::Arr(kept.into_iter().map(Value::from).collect()));
    }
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
pub(crate) const SCHEMA: &str = r#"{"type":"object","properties":{"decisions":{"type":"array","items":{"type":"object","properties":{"decision":{"type":"string"},"lines":{"type":"string"},"verdict":{"type":"string","enum":["holds","doubtful","wrong","cannot_tell"]},"why":{"type":"string"},"check":{"type":"string"}},"required":["decision","verdict","why"]}},"summary":{"type":"string"}},"required":["decisions","summary"]}"#;
/// The JSON of a turn's review whose brief has concerns raised before: SCHEMA, and whether one
/// of them is about each decision.
pub(crate) const SCHEMA_EARLIER: &str = r#"{"type":"object","properties":{"decisions":{"type":"array","items":{"type":"object","properties":{"decision":{"type":"string"},"lines":{"type":"string"},"verdict":{"type":"string","enum":["holds","doubtful","wrong","cannot_tell"]},"why":{"type":"string"},"check":{"type":"string"},"raised_before":{"type":"boolean"}},"required":["decision","verdict","why"]}},"summary":{"type":"string"}},"required":["decisions","summary"]}"#;

/// The scripts the script runs (source(), %run), with their text, for the brief: not one
/// whose name says it holds credentials, and secrets left out of the others (hide_secrets).
fn sourced(read: &[String], root: &Path) -> Vec<(String, String)> {
    read.iter().filter_map(|mark| {
        let name = mark.split_once(' ').map(|(n, _)| n).unwrap_or(mark);
        let path = if Path::new(name).is_absolute() { PathBuf::from(name) } else { root.join(name) };
        let shown = crate::verify::shown_path(&path, root);
        if secret_file(&shown) {
            return None;
        }
        let text = std::fs::read_to_string(&path).ok()?;
        Some((shown, hide_secrets(&text, false)))
    }).take(5).collect()
}

/// Whether a file's path says it holds credentials: .Renviron, .env, credentials.R…
pub(crate) fn secret_file(path: &str) -> bool {
    let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
    crate::risk::is_secret_path(path) || crate::risk::is_secret_path(name) || crate::risk::is_secret_name(name)
}

/// Code as a reviewer gets it from a file: what a string says goes as "…" when the string
/// names a secret (a password, a token: crate::risk::is_secret_name) or starts on a line
/// that does, and so does a comment that names one. Strings are read across lines,
/// Python's triple quotes included, with backslash escapes; comments are `#` and, in SQL,
/// `--`. A string hidden keeps its line breaks, so the lines keep their numbers.
pub(crate) fn hide_secrets(code: &str, sql: bool) -> String {
    let c: Vec<char> = code.chars().collect();
    let secret_line: Vec<bool> = code.split('\n').map(crate::risk::is_secret_name).collect();
    let (mut out, mut i, mut line) = (String::new(), 0, 0);
    while i < c.len() {
        let ch = c[i];
        if ch == '#' || (sql && ch == '-' && c.get(i + 1) == Some(&'-')) {
            let end = c[i..].iter().position(|&x| x == '\n').map_or(c.len(), |p| i + p);
            let text: String = c[i..end].iter().collect();
            out += &if crate::risk::is_secret_name(&text) { format!("{} …", if ch == '#' { "#" } else { "--" }) } else { text };
            i = end;
            continue;
        }
        if !matches!(ch, '"' | '\'' | '`') {
            if ch == '\n' {
                line += 1;
            }
            out.push(ch);
            i += 1;
            continue;
        }
        let quote = if c.get(i + 1) == Some(&ch) && c.get(i + 2) == Some(&ch) { 3 } else { 1 };
        let closes = |j: usize| (0..quote).all(|k| c.get(j + k) == Some(&ch));
        let (mut j, mut breaks) = (i + quote, 0);
        while j < c.len() && !closes(j) {
            if c[j] == '\\' && j + 1 < c.len() {
                j += 1;
            }
            if c[j] == '\n' {
                breaks += 1;
            }
            j += 1;
        }
        let body: String = c[(i + quote).min(j)..j].iter().collect();
        let delimiter: String = std::iter::repeat_n(ch, quote).collect();
        out += &delimiter;
        if secret_line.get(line).copied().unwrap_or(false) || crate::risk::is_secret_name(&body) {
            out.push('…');
            out.extend(std::iter::repeat_n('\n', breaks));
        } else {
            out += &body;
        }
        if j < c.len() {
            out += &delimiter;
        }
        line += breaks;
        i = (j + quote).min(c.len());
    }
    out
}

/// A shell command with its secrets left out: as `hide_secrets` leaves code, and also the
/// values given unquoted to an option or a variable whose name says it holds one
/// (`--password <value>`, `--token=<value>`, `DB_PASSWORD=<value> Rscript fit.R`).
pub(crate) fn hide_shell_secrets(command: &str) -> String {
    let text = hide_secrets(command, false);
    let mut out = String::with_capacity(text.len());
    let mut hide_next = false;
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end();
        let space = &piece[word.len()..];
        if word.is_empty() {
            out += piece;
            continue;
        }
        if hide_next {
            hide_next = false;
            out += "…";
            out += space;
            continue;
        }
        match word.split_once('=') {
            Some((name, value)) if !value.is_empty() && crate::risk::is_secret_name(name.trim_start_matches('-')) => {
                out += &format!("{name}=…{space}");
            }
            None if word.starts_with('-') && crate::risk::is_secret_name(word.trim_start_matches('-')) => {
                hide_next = true;
                out += piece;
            }
            _ => out += piece,
        }
    }
    out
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
pub(crate) fn numbered(code: &str) -> String {
    numbered_cut(code).0
}

/// As numbered, and whether it cut the script.
pub(crate) fn numbered_cut(code: &str) -> (String, bool) {
    numbered_without(code, &[])
}

/// As numbered_cut, with the functions in `unused` left out: a line in their place says
/// which lines and whose, and the others keep their numbers.
pub(crate) fn numbered_without(code: &str, unused: &[crate::risk::Unused]) -> (String, bool) {
    let mut out = String::new();
    let total = code.lines().count();
    let mut shown = 0;
    for (i, line) in code.lines().enumerate() {
        if let Some(u) = unused.iter().find(|u| (u.first..=u.last).contains(&(i + 1))) {
            if u.first == i + 1 {
                let names = u.names.iter().map(|n| format!("{n}()")).collect::<Vec<_>>().join(", ");
                out += &format!("     … lines {}-{} not shown, not used here: {names}\n", u.first, u.last);
            }
            continue;
        }
        if shown >= SCRIPT_LINES || out.len() >= SCRIPT_BYTES {
            out += &format!("… (cut here: the script has {total} lines)\n");
            return (out, true);
        }
        out += &format!("{:>4} | {line}\n", i + 1);
        shown += 1;
    }
    (out, false)
}

/// What the reviewer is given: the script, what Corral found in it, what the run measured,
/// and what to do. `restricted`: your rules keep values from agents, so no warnings' or
/// checks' messages, which can hold them.
pub(crate) fn brief(code: &str, lang: &str, receipt: &Value, reasons: &[crate::risk::Reason], sourced: &[(String, String)], restricted: bool, decided: Option<&str>) -> String {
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
    if let Some(d) = decided {
        b += &crate::decisions::section(d, "the script says it answers another question");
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

/// The agent agy reviews as, in the review's folder: only its role, no tool but answering,
/// none of agy's own skills or rules.
fn agy_agent(dir: &Path, system: &str) -> Result<(), String> {
    let agents = dir.join(".agents/agents");
    std::fs::create_dir_all(&agents).map_err(|e| e.to_string())?;
    let text = format!("---\nname: corral-reviewer\ndescription: Reviews the decisions in a data analysis script for Corral.\n\
excludeDefaultComponents: true\ntools: [finish]\n---\n{system}\n");
    std::fs::write(agents.join("corral-reviewer.md"), text).map_err(|e| e.to_string())
}

/// What agy reads on its input: the brief, as a user's message.
fn agy_input(brief: &str) -> String {
    obj(vec![("event", "user".into()), ("message", obj(vec![("content", brief.into())]))]).to_json() + "\n"
}

/// Asks the reviewer once: `system` is its role, `brief` what it reviews. Claude Code with
/// no tools and none of your settings, in an empty folder; agy as an agent of Corral's,
/// there, with every tool denied; or your command, given the brief on its input, its role
/// in CORRAL_REVIEW_SYSTEM, the JSON its answer takes in CORRAL_REVIEW_SCHEMA and the model
/// you chose in CORRAL_REVIEW_MODEL.
/// A conversation agy didn't delete goes in `kept`, whether it answered or not.
pub(crate) fn ask(reviewer: &Reviewer, system: &str, brief: &str, dir: &Path, kept: &mut Vec<String>) -> Result<Answer, String> {
    ask_with(reviewer, system, SCHEMA, brief, dir, kept)
}

/// `ask`, with the JSON its answer takes in `schema`.
pub(crate) fn ask_with(reviewer: &Reviewer, system: &str, schema: &str, brief: &str, dir: &Path, kept: &mut Vec<String>) -> Result<Answer, String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    env::make_private(dir);
    let program = reviewer.program().ok_or_else(|| reviewer.missing())?;
    let (mut cmd, input) = match &reviewer.tool {
        Tool::Command(custom) => {
            let mut c = Command::new("sh");
            c.args(["-c", custom]);
            (c, brief.to_string())
        }
        Tool::Claude => {
            let claude = program.clone();
            // net: reviewer: the review goes to the model your Claude Code uses, as your agent's requests do
            let mut c = Command::new(claude);
            c.args(["-p", "--tools", "", "--setting-sources", "", "--strict-mcp-config", "--no-session-persistence",
                    "--output-format", "json", "--max-budget-usd", MAX_BUDGET_USD, "--json-schema", schema, "--system-prompt", system]);
            if let Some(m) = &reviewer.model {
                c.args(["--model", m]);
            }
            (c, brief.to_string())
        }
        Tool::Agy => {
            agy_agent(dir, system)?;
            let model = reviewer.model.as_deref().unwrap_or(AGY_MODEL);
            let limit = format!("{}s", ASK_TIMEOUT - 10);
            let agy = program.clone();
            // net: reviewer: the review goes to the model agy uses, with your Google account
            let mut c = Command::new(agy);
            // -p last: it takes the next word as its prompt, empty here (the brief is on the input).
            c.args(["--agent", "corral-reviewer", "--model", model, "--input-format", "stream-json", "--output-format", "stream-json",
                    "--json-schema", schema, "--disable-slash-commands", "--settings", AGY_SETTINGS, "--print-timeout", &limit, "-p", ""]);
            (c, agy_input(brief))
        }
    };
    // Nothing tells it Corral is open, so no hook of Corral's adds to its context; nor that
    // it runs under Claude Code, which an agent's request to approve does and which Claude
    // Code refuses to start inside.
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy();
        if k.starts_with("CORRAL_") || k.starts_with("HERDR_") || k == "CLAUDECODE" {
            cmd.env_remove(k.as_ref());
        }
    }
    if matches!(reviewer.tool, Tool::Command(_)) {
        cmd.env("CORRAL_REVIEW_SYSTEM", system).env("CORRAL_REVIEW_SCHEMA", schema);
        if let Some(m) = &reviewer.model {
            cmd.env("CORRAL_REVIEW_MODEL", m);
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
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < Duration::from_secs(ASK_TIMEOUT) => std::thread::sleep(Duration::from_millis(200)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                if let (Tool::Agy, Some(id)) = (&reviewer.tool, agy_conversation(&std::fs::read_to_string(&out_file).unwrap_or_default())) {
                    if !forget_agy_conversation(&program, &id) {
                        kept.push(id);
                    }
                }
                return Err(too_slow(reviewer, &crate::verify::verify_dir()));
            }
        }
    };
    let text = std::fs::read_to_string(&out_file).unwrap_or_default();
    let answer = parse_answer(&text);
    // agy keeps each conversation in its history, the brief in it: this one goes now, and
    // when agy doesn't delete it, the user hears which one to delete.
    if let (Tool::Agy, Some(id)) = (&reviewer.tool, answer.as_ref().ok().and_then(|a| a.conversation.clone()).or_else(|| agy_conversation(&text))) {
        if !forget_agy_conversation(&program, &id) {
            kept.push(id);
        }
    }
    let said = || {
        let said = std::fs::read_to_string(&err_file).unwrap_or_default();
        // agy says why on a line of its own: AGY_ERROR: {"short_error": …}.
        let agy = said.lines().find_map(|l| l.strip_prefix("AGY_ERROR: ")).and_then(|j| crate::json::parse(j).ok())
            .and_then(|j| j.get("short_error").str().map(String::from));
        let last = agy.unwrap_or_else(|| said.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("").to_string());
        crate::audit::one_line(&last).chars().take(300).collect::<String>()
    };
    match answer {
        // agy stops at its own time limit (--print-timeout), with no answer.
        Err(_) if matches!(reviewer.tool, Tool::Agy) && ran_out_of_time(&said()) => Err(too_slow(reviewer, &crate::verify::verify_dir())),
        Err(_) if !status.success() => {
            let said = said();
            Err(trf!("the reviewer ended with an error ({status}): {said}", "el revisor terminó con un error ({status}): {said}"))
        }
        Err(e) if matches!(reviewer.tool, Tool::Agy) && !said().is_empty() => Err(format!("{e}: {}", said())),
        other => other,
    }
}

/// Whether what agy said is that it stopped at its time limit: "print timeout after 4m50s
/// with the turn still in progress; the response is partial".
fn ran_out_of_time(said: &str) -> bool {
    said.to_ascii_lowercase().contains("timeout")
}

/// Why a review that ran out of time has no answer: which reviewer and model, and what to do.
/// A model that thinks longer than a review waits never answers in time, whatever the
/// brief's size (gemini-4-neon-xhigh, twice in a row on a real project, with 13 KB and 36
/// KB), and another is the one to choose. One that has answered others in time ran long on
/// this one (gemini-4-neon-high, once in 57, with 70 KB; with 75 KB it took 131 seconds):
/// nothing to change. `dir`: where the reviews are kept.
fn too_slow(reviewer: &Reviewer, dir: &Path) -> String {
    let model = reviewer.model.clone().or_else(|| matches!(reviewer.tool, Tool::Agy).then(|| AGY_MODEL.to_string()));
    let (finished, of) = finished_lately(dir, reviewer.name(), model.as_deref());
    let who = match model {
        Some(m) => format!("{}, {m}", reviewer.name()),
        None => reviewer.name().to_string(),
    };
    let minutes = ASK_TIMEOUT / 60;
    // Your own command runs no model of Corral's choosing: what to look at is the command.
    if matches!(reviewer.tool, Tool::Command(_)) {
        return trf!("the reviewer (your command, review_agent) didn't finish in the {minutes} minutes a review waits: check that it reads the brief on its input and answers within that time",
                    "el revisor (tu comando, review_agent) no terminó en los {minutes} minutos que espera una revisión: comprueba que lee el resumen por su entrada y responde en ese tiempo");
    }
    if finished > 0 {
        return trf!("the reviewer ({who}) didn't finish this one in the {minutes} minutes a review waits. It finished {finished} of its last {of}, so the next ones should come; if this keeps happening, choose a faster model in the settings window's review tab",
                    "el revisor ({who}) no terminó esta en los {minutes} minutos que espera una revisión. Terminó {finished} de sus últimas {of}, así que las próximas deberían llegar; si se repite, elige un modelo más rápido en la pestaña de revisión de la ventana de Ajustes");
    }
    trf!("the reviewer ({who}) didn't finish in the {minutes} minutes a review waits, and Corral has none it finished: that model may take longer than that every time. Choose a faster one in the settings window's review tab",
         "el revisor ({who}) no terminó en los {minutes} minutos que espera una revisión, y Corral no tiene ninguna que haya terminado: puede que ese modelo siempre tarde más. Elige uno más rápido en la pestaña de revisión de la ventana de Ajustes")
}

/// How many of a reviewer's latest reviews kept in `dir` it finished, and of how many: up
/// to LATELY of them, scripts' and turns', by the same tool and, when it is known, the same
/// model: Claude Code answers with the whole name (claude-opus-5-5) of one you chose as
/// `opus`. It reads them all if it must, which is nothing next to the minutes just waited.
fn finished_lately(dir: &Path, tool: &str, model: Option<&str>) -> (usize, usize) {
    // review-<id>.json and turn-<id>.json: the id sorts by time.
    let mut files: Vec<(String, PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let id = name.strip_prefix("turn-").or_else(|| name.strip_prefix("review-"))?.strip_suffix(".json")?;
            Some((id.to_string(), e.path()))
        }).collect();
    files.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let (mut finished, mut of) = (0, 0);
    let same = |m: &str, kept: &str| m == kept || tool == "claude" && kept.split('-').any(|part| part == m);
    for (_, path) in files {
        let r = crate::env::read_json(&path);
        let by = r.get("reviewer");
        if by.get("tool").str() != Some(tool) || model.is_some_and(|m| !by.get("model").str().is_some_and(|kept| same(m, kept))) {
            continue;
        }
        of += 1;
        finished += usize::from(matches!(r.get("outcome").str(), Some("concerns" | "no concerns")));
        if of == LATELY {
            break;
        }
    }
    (finished, of)
}

/// The latest reviews finished_lately counts.
const LATELY: usize = 20;

// ------------------------------------------------------------- the models a reviewer offers

/// Models as (the name a reviewer takes, how it shows).
pub(crate) type Models = Vec<(String, String)>;

/// The models a reviewer offers, as (the name it takes, how it shows), for the settings
/// window's menu of a reviewer's models: agy's as `agy models` lists them now, and Claude
/// Code's aliases, each its latest model, as its help names them (it lists no models; a
/// full name works too). None when it isn't installed or said nothing Corral could read.
pub(crate) fn offered_models(tool: &str) -> Option<Models> {
    match tool {
        "agy" => {
            let agy = env::which("agy")?;
            // net: reviewer-models: agy asks its Google account which models it offers
            let text = output_within(Command::new(&agy).arg("models"), Duration::from_secs(20))?;
            agy_models(&text)
        }
        "claude" => {
            // Only its help: nothing leaves the machine.
            let text = output_within(Command::new(env::which("claude")?).arg("--help"), Duration::from_secs(10))?;
            claude_aliases(&text)
        }
        _ => None,
    }
}

/// What a command printed, when it ended well within `limit`; it is stopped past it. In a
/// process group of its own, off the terminal's: herdr takes an `agy` it sees in a pane for
/// an agent, and `corral config` would then take your choice in the settings window for an
/// agent's, which waits for your yes.
fn output_within(c: &mut Command, limit: Duration) -> Option<String> {
    use std::os::unix::process::CommandExt;
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
        text
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return reader.join().ok().filter(|_| status.success()),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// `agy models`' lines, "name<TAB>how it shows" (its first line says it is fetching them).
fn agy_models(text: &str) -> Option<Models> {
    let list: Models = text.lines().filter_map(|l| l.split_once('\t'))
        .map(|(id, shown)| (id.trim().to_string(), shown.trim().to_string()))
        .filter(|(id, _)| model_name_ok(id))
        .map(|(id, shown)| { let shown = if shown.is_empty() { id.clone() } else { shown }; (id, shown) })
        .collect();
    (!list.is_empty()).then_some(list)
}

/// The aliases Claude Code's help gives for --model: "Use an alias for the latest model
/// (e.g. 'fable', 'opus', or 'sonnet') or a model's full name."
fn claude_aliases(help: &str) -> Option<Models> {
    let flat = help.split_whitespace().collect::<Vec<_>>().join(" ");
    let after = &flat[flat.find("--model")?..];
    let examples = &after[after.find("(e.g.")? + 5..];
    let examples = &examples[..examples.find(')')?];
    let list: Models = examples.split('\'').skip(1).step_by(2).map(str::trim)
        .filter(|a| model_name_ok(a)).map(|a| (a.to_string(), a.to_string())).collect();
    (!list.is_empty()).then_some(list)
}

/// Whether a model's name is one a reviewer could take: letters, digits and . _ - : / @,
/// at most 100 characters (`claude-opus-5-5`, `gemini-4-carbon-high`).
pub(crate) fn model_name_ok(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 100
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/' | '@'))
}

fn models_file() -> PathBuf {
    env::state_dir().join("review-models.json")
}

/// The models a reviewer offered the last time the menu asked, so it shows them at once.
pub(crate) fn cached_models(tool: &str) -> Option<Models> {
    let all = env::read_json(&models_file());
    let list: Models = all.get(tool).arr().iter()
        .filter_map(|m| Some((m.get("id").str()?.to_string(), m.get("shown").str()?.to_string())))
        .filter(|(id, _)| model_name_ok(id)).collect();
    (!list.is_empty()).then_some(list)
}

/// Keep what a reviewer offers for the next time; a file that can't be written only means
/// the menu waits for the list again.
pub(crate) fn remember_models(tool: &str, list: &[(String, String)]) {
    let path = models_file();
    let mut all = env::read_json(&path);
    if !matches!(all, Value::Obj(_)) {
        all = obj(vec![]);
    }
    all.set(tool, Value::Arr(list.iter().map(|(id, shown)| obj(vec![("id", id.as_str().into()), ("shown", shown.as_str().into())])).collect()));
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = env::write_private(&path, all.to_json().as_bytes());
}

/// What to tell the user of a conversation agy didn't delete.
fn agy_kept(id: &str) -> String {
    trf!("agy didn't delete the review's conversation from its history: agy conversations clean -y {id}",
         "agy no borró la conversación de la revisión de su historial: agy conversations clean -y {id}")
}

/// The conversation agy names in its output, even when it gave no answer.
fn agy_conversation(text: &str) -> Option<String> {
    text.lines().filter_map(|l| crate::json::parse(l.trim()).ok())
        .find_map(|e| e.get("conversation_id").str().or(e.get("result").get("conversation_id").str()).map(String::from))
}

/// Deletes the review's conversation from agy's history, within a few seconds: whether agy
/// said it did.
fn forget_agy_conversation(agy: &Path, id: &str) -> bool {
    // Only an id agy gave, as it gives them: nothing else reaches its command line.
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return false;
    }
    // net: reviewer: agy deletes the conversation from its history (agy's own folder)
    let child = Command::new(agy).args(["conversations", "clean", "-y", id])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = child else { return false };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// The reviewer's answer, from Claude Code's JSON (its structured_output), agy's stream of
/// events (the result's structured_output), or the object itself: checked, verdicts it
/// doesn't know read as cannot_tell, text clipped.
pub(crate) fn parse_answer(text: &str) -> Result<Answer, String> {
    let not_json = || tr("the reviewer's answer isn't JSON", "la respuesta del revisor no es JSON").to_string();
    let all = match crate::json::parse(text.trim()) {
        Ok(v) if v.get("event").is_null() => v,
        _ => return parse_agy(text).ok_or_else(not_json)?,
    };
    if all.get("is_error") == &Value::Bool(true) {
        let why = all.get("subtype").str().or(all.get("result").str()).unwrap_or("error");
        return Err(trf!("the reviewer couldn't answer: {}", "el revisor no pudo responder: {}", crate::audit::one_line(why)));
    }
    let model = match all.get("modelUsage") {
        Value::Obj(kv) => kv.first().map(|(k, _)| k.clone()),
        _ => None,
    };
    let a = if all.get("structured_output").is_null() { &all } else { all.get("structured_output") };
    let mut answer = answer_of(a)?;
    answer.cost = all.get("total_cost_usd").num();
    answer.model = model;
    Ok(answer)
}

/// agy's answer, from its stream of events: the model from its start, the answer, tokens and
/// conversation from its result. None when there are no events.
fn parse_agy(text: &str) -> Option<Result<Answer, String>> {
    let events: Vec<Value> = text.lines().filter_map(|l| crate::json::parse(l.trim()).ok()).filter(|e| e.get("event").str().is_some()).collect();
    if events.is_empty() {
        return None;
    }
    let model = events.iter().find_map(|e| e.get("init").get("model").str().map(String::from));
    let Some(result) = events.iter().rev().map(|e| e.get("result")).find(|r| !r.is_null()) else {
        return Some(Err(tr("agy gave no answer", "agy no dio una respuesta").into()));
    };
    let status = result.get("status").str().unwrap_or("");
    if status != "SUCCESS" || result.get("structured_output").is_null() {
        return Some(Err(trf!("the reviewer couldn't answer: agy ended with {}", "el revisor no pudo responder: agy terminó con {}",
                             if status.is_empty() { "no status" } else { status })));
    }
    Some(answer_of(result.get("structured_output")).map(|mut a| {
        a.model = model;
        a.tokens = result.get("usage").get("total_tokens").num();
        a.conversation = result.get("conversation_id").str().map(String::from);
        a
    }))
}

/// The decisions and summary of an answer, checked.
fn answer_of(a: &Value) -> Result<Answer, String> {
    let clip = |v: &Value, n: usize| v.str().map(|s| s.chars().take(n).collect::<String>()).unwrap_or_default();
    let decisions: Vec<Decision> = a.get("decisions").arr().iter().take(20).map(|d| {
        let verdict = d.get("verdict").str().filter(|v| VERDICTS.contains(v)).unwrap_or("cannot_tell");
        Decision {
            decision: crate::audit::one_line(&clip(d.get("decision"), 200)),
            lines: crate::audit::one_line(&clip(d.get("lines"), 40)),
            verdict: verdict.into(),
            why: crate::audit::one_line(&clip(d.get("why"), 1000)),
            check: clip(d.get("check"), 2000),
            raised_before: d.get("raised_before") == &Value::Bool(true),
        }
    }).collect();
    if decisions.is_empty() && a.get("summary").str().is_none() {
        return Err(tr("the reviewer's answer has no decisions", "la respuesta del revisor no tiene decisiones").into());
    }
    Ok(Answer { decisions, summary: crate::audit::one_line(&clip(a.get("summary"), 500)), ..Default::default() })
}

/// The audit line for a review: what was reviewed, by which reviewer and model, its
/// outcome and what it cost.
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
        ("reviewer", r.get("reviewer").get("tool").clone()),
        ("model", r.get("reviewer").get("model").clone()),
        ("cost_usd", r.get("reviewer").get("cost_usd").clone()),
        ("tokens", r.get("reviewer").get("tokens").clone()),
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
    // Who reviewed: Claude Code by its model, as reviews always said; another by its name too.
    let (tool, model) = (r.get("reviewer").get("tool").str().unwrap_or("claude"), r.get("reviewer").get("model").str());
    let model = match (tool, model) {
        ("claude", Some(m)) => format!(" ({m})"),
        ("claude", None) => String::new(),
        ("custom", m) => trf!(" (your command{})", " (tu comando{})", m.map(|m| format!(", {m}")).unwrap_or_default()),
        (t, Some(m)) => format!(" ({t}, {m})"),
        (t, None) => format!(" ({t})"),
    };
    match r.get("outcome").str().unwrap_or("") {
        "couldn't review" => {
            out.push(trf!("{name}: not reviewed: {}.", "{name}: sin revisar: {}.", r.get("why").str().unwrap_or("")));
            out.extend(r.get("agy_kept").arr().iter().filter_map(Value::str).map(|id| format!("{}.", agy_kept(id))));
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
    for id in r.get("agy_kept").arr().iter().filter_map(Value::str) {
        out.push(format!("{}.", agy_kept(id)));
    }
    let cost = match (r.get("reviewer").get("cost_usd").num(), r.get("reviewer").get("tokens").num()) {
        (Some(c), _) => trf!(" and cost USD {c:.2}", " y costó USD {c:.2}"),
        (None, Some(t)) => trf!(" and used {} tokens", " y usó {} tokens", crate::i18n::thousands(t as u64)),
        _ => String::new(),
    };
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

    /// A review that ran out of time says so, with the reviewer and its model, and what to do.
    #[test]
    fn a_review_out_of_time_says_which_model_and_what_to_do() {
        assert!(ran_out_of_time("print timeout after 4m50s with the turn still in progress; the response is partial"));
        assert!(!ran_out_of_time("quota exceeded"));
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-slow-{}", std::process::id())));
        let none = dir.join("none");
        let slow = too_slow(&Reviewer { tool: Tool::Agy, model: Some("gemini-4-neon-xhigh".into()) }, &none);
        assert!(slow.contains("(agy, gemini-4-neon-xhigh)") && slow.contains(&format!("{} ", ASK_TIMEOUT / 60)), "{slow}");
        assert!(slow.contains(tr("settings window's review tab", "pestaña de revisión de la ventana de Ajustes")) && !slow.contains("SUCCESS"), "{slow}");
        // agy's default model when none was chosen; Claude Code's own when none was.
        assert!(too_slow(&Reviewer { tool: Tool::Agy, model: None }, &none).contains(&format!("(agy, {AGY_MODEL})")));
        assert!(too_slow(&Reviewer { tool: Tool::Claude, model: None }, &none).contains("(claude)"));
        // Your own command: no model to blame, the command to check.
        let own = too_slow(&Reviewer { tool: Tool::Command("cat >/dev/null; sleep 301".into()), model: None }, &none);
        assert!(own.contains(tr("your command, review_agent", "tu comando, review_agent")) && !own.contains(tr("model", "modelo")), "{own}");
    }

    /// A reviewer that has finished others in time isn't told to be changed for one that ran
    /// long: on a real project, the notice said its reviews would never come, after it finished 53 of 55.
    #[test]
    fn a_review_out_of_time_counts_those_its_model_finished() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-lately-{}", std::process::id())));
        let write = |name: &str, tool: &str, model: &str, outcome: &str| {
            std::fs::write(dir.join(name), format!(r#"{{"outcome":"{outcome}","reviewer":{{"tool":"{tool}","model":"{model}"}}}}"#)).unwrap();
        };
        let high = Reviewer { tool: Tool::Agy, model: None };
        // Only others' reviews, and one of its own it didn't finish: none it finished.
        write("turn-20261201-100000-a.json", "agy", "gemini-4-neon-xhigh", "concerns");
        write("turn-20261201-100100-a.json", "claude", AGY_MODEL, "concerns");
        write("turn-20261201-100200-a.json", "agy", AGY_MODEL, "couldn't review");
        std::fs::write(dir.join("receipt-20261201-100300-a.json"), "{}").unwrap();
        assert_eq!(finished_lately(&dir, "agy", Some(AGY_MODEL)), (0, 1));
        assert!(too_slow(&high, &dir).contains(tr("none it finished", "ninguna que haya terminado")));
        // A turn's and a script's it finished: the next ones should come.
        write("turn-20261202-100000-a.json", "agy", AGY_MODEL, "no concerns");
        write("review-20261203-100000-a.json", "agy", AGY_MODEL, "concerns");
        assert_eq!(finished_lately(&dir, "agy", Some(AGY_MODEL)), (2, 3));
        let once = too_slow(&high, &dir);
        assert!(once.contains(tr("finished 2 of its last 3", "Terminó 2 de sus últimas 3")) && once.contains(&format!("(agy, {AGY_MODEL})")), "{once}");
        // No model known (Claude Code's own): the tool's count.
        assert_eq!(finished_lately(&dir, "claude", None), (1, 1));
        // Claude Code's model by the short name you chose it with.
        write("turn-20261203-100100-a.json", "claude", "claude-opus-5-5", "concerns");
        assert_eq!(finished_lately(&dir, "claude", Some("opus")), (1, 1));
        assert_eq!(finished_lately(&dir, "claude", Some("sonnet")), (0, 0));
        assert_eq!(finished_lately(&dir, "agy", Some("high")), (0, 0));
        // The latest LATELY of them.
        for i in 0..LATELY {
            write(&format!("turn-20261204-1000{i:02}-a.json"), "agy", AGY_MODEL, "couldn't review");
        }
        assert_eq!(finished_lately(&dir, "agy", Some(AGY_MODEL)), (0, LATELY));
    }

    /// A shell command keeps its secrets out, quoted or not.
    #[test]
    fn a_shell_command_s_secrets_are_left_out() {
        // A value made here: a secret written in the test would read as one to a scanner.
        let v = "x".repeat(8);
        assert_eq!(hide_shell_secrets(&format!("Rscript fit.R --password {v} --year 2026")), "Rscript fit.R --password … --year 2026");
        assert_eq!(hide_shell_secrets(&format!("python3 load.py --api-token={v} -v")), "python3 load.py --api-token=… -v");
        assert_eq!(hide_shell_secrets(&format!("DB_PASSWORD={v} Rscript fit.R")), "DB_PASSWORD=… Rscript fit.R");
        assert_eq!(hide_shell_secrets(&format!("Rscript -e 'x <- \"{v}\"  # password'")), "Rscript -e '…'");
        assert_eq!(hide_shell_secrets("cd /p && Rscript fit.R --year=2026"), "cd /p && Rscript fit.R --year=2026");
    }

    /// What agy 1.5.30's `agy models` printed, and Claude Code 2.1's help for --model: the
    /// models each offers, as the menu lists them.
    #[test]
    fn the_models_a_reviewer_offers_are_read_from_it() {
        let agy = "Fetching available models...\ngemini-4-neon-high\tGemini 4 Neon (High)\ngemini-4-carbon-high\tGemini 4 Carbon (High)\n\
                   claude-opus-5-5-high\tClaude Opus 5.5 (High)\nnot a model\twith spaces\n";
        assert_eq!(agy_models(agy).unwrap(), [("gemini-4-neon-high".to_string(), "Gemini 4 Neon (High)".to_string()),
                                              ("gemini-4-carbon-high".into(), "Gemini 4 Carbon (High)".into()),
                                              ("claude-opus-5-5-high".into(), "Claude Opus 5.5 (High)".into())]);
        assert_eq!(agy_models("Fetching available models...\nerror: not signed in\n"), None);
        let help = "  --fallback-model <model>   Models to fall back to\n  --model <model>                       Model for the current session. Use an\n\
                    \x20                                       alias for the latest model (e.g.\n                                        'fable', 'opus', or 'sonnet') or a\n\
                    \x20                                       model's full name.\n";
        let aliases: Vec<String> = claude_aliases(help).unwrap().into_iter().map(|a| a.0).collect();
        assert_eq!(aliases, ["fable", "opus", "sonnet"]);
        assert_eq!(claude_aliases("  --model <model>  Model for the current session.\n"), None);
        for ok in ["gemini-4-carbon-high", "claude-opus-5-5", "opus", "us.anthropic.claude-x:1", "org/model@v2"] {
            assert!(model_name_ok(ok), "{ok}");
        }
        for bad in ["", "two words", "a;rm", "x$(y)", &"m".repeat(101)] {
            assert!(!model_name_ok(bad), "{bad}");
        }
    }

    /// A model agy runs that isn't Google's still goes through Google's service: the
    /// installer and Settings say so.
    #[test]
    fn where_a_review_goes_names_agys_model_when_it_isnt_googles() {
        let agy = |m: &str| Reviewer { tool: Tool::Agy, model: Some(m.into()) }.sends_to();
        assert!(agy("claude-opus-5-5-high").contains("claude-opus-5-5-high"));
        assert!(!agy("gemini-4-carbon-high").contains("gemini-4-carbon-high"));
    }

    #[test]
    fn a_file_shown_to_a_reviewer_keeps_its_secrets() {
        // A string on a line that names a secret, a comment that names one, escapes kept apart.
        let code = "con <- dbConnect(user = \"ana\", password = \"hunter2\")\nkey <- 'ab\\'c' # token abc\nx <- \"keep\" # plain\ntoken <- \"open\n";
        assert_eq!(hide_secrets(code, false), "con <- dbConnect(user = \"…\", password = \"…\")\nkey <- '…' # …\nx <- \"keep\" # plain\ntoken <- \"…\n");
        // Python's triple quotes, a string across lines that names a secret: hidden whole,
        // with its line breaks, so the next line keeps its number.
        let py = "payload = \"\"\"{\"password\": \"hunter2\"}\"\"\"\nq = \"\"\"\nuser: ana\napi_key: abc\n\"\"\"\nn = len(\"rows\")\n";
        assert_eq!(hide_secrets(py, false), "payload = \"\"\"…\"\"\"\nq = \"\"\"…\n\n\n\"\"\"\nn = len(\"rows\")\n");
        // SQL: '…' strings and -- comments.
        let sql = "-- password for the reader: abc\nSELECT * FROM t WHERE name = 'ana' -- the user\nCREATE USER r PASSWORD 'abc';\n";
        assert_eq!(hide_secrets(sql, true), "-- …\nSELECT * FROM t WHERE name = 'ana' -- the user\nCREATE USER r PASSWORD '…';\n");
        assert!(secret_file("config/credentials.R") && secret_file(".Renviron") && secret_file("R/api_key.R"));
        assert!(!secret_file("functions/read_query.R") && !secret_file("sql/b.sql"));
    }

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

    /// A command of yours reviews as the docs say: the brief on its input, the reviewer's
    /// role, the answer's schema and the model in its environment, and its JSON read back;
    /// one that ends with an error says what it printed last.
    #[test]
    fn a_reviewer_command_gets_the_brief_and_answers_in_json() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-review-cmd-{}", std::process::id())));
        let answer = r#"printf '{"decisions":[{"decision":"%s","lines":"1","verdict":"holds","why":"%s"}],"summary":"%s"}' "$brief" "$CORRAL_REVIEW_MODEL" "$CORRAL_REVIEW_SYSTEM""#;
        let mut kept = Vec::new();
        let run = |command: String, model: Option<&str>, kept: &mut Vec<String>| {
            let r = Reviewer { tool: Tool::Command(command), model: model.map(String::from) };
            ask(&r, "the role", "the brief", &dir.0.join("ask"), kept)
        };
        let a = run(format!("brief=$(cat)\n[ -n \"$CORRAL_REVIEW_SCHEMA\" ] || exit 4\n{answer}"), Some("m1"), &mut kept).unwrap();
        assert_eq!((a.decisions[0].decision.as_str(), a.decisions[0].why.as_str(), a.summary.as_str()), ("the brief", "m1", "the role"));
        // Its JSON counts whatever its exit; without it, an error exit says its last error line.
        assert!(run(format!("brief=$(cat); {answer}; exit 2"), None, &mut kept).is_ok());
        let e = run("cat >/dev/null; echo no key >&2; exit 3".into(), None, &mut kept).unwrap_err();
        assert!(e.contains("no key"), "{e}");
        let e = run("cat >/dev/null; echo no key >&2; echo not json".into(), None, &mut kept).unwrap_err();
        assert!(!e.contains("no key"), "{e}");
    }

    #[test]
    fn the_reviewer_is_the_one_you_chose() {
        let cfg = |j: &str| crate::json::parse(j).unwrap();
        let both = |_: &str| true;
        let only_agy = |p: &str| p == "agy";
        let none = |_: &str| false;
        // By default Claude Code, else agy when it is the one there.
        assert_eq!(Reviewer::from_config(&cfg("{}"), both), Reviewer { tool: Tool::Claude, model: None });
        assert_eq!(Reviewer::from_config(&cfg("{}"), only_agy), Reviewer { tool: Tool::Agy, model: Some(AGY_MODEL.into()) });
        assert_eq!(Reviewer::from_config(&cfg(r#"{"review_agent":"auto"}"#), none).tool, Tool::Claude);
        // As you set it, with its model.
        assert_eq!(Reviewer::from_config(&cfg(r#"{"review_agent":"agy"}"#), none).model.as_deref(), Some("gemini-4-neon-high"));
        assert_eq!(Reviewer::from_config(&cfg(r#"{"review_agent":"agy","review_model":"gemini-4-neon-medium"}"#), both).model.as_deref(), Some("gemini-4-neon-medium"));
        assert_eq!(Reviewer::from_config(&cfg(r#"{"review_agent":"claude","review_model":"claude-sonnet-5-5"}"#), both).model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(Reviewer::from_config(&cfg(r#"{"review_agent":"claude","review_model":"default"}"#), both).model, None);
        // A model goes with the reviewer you named: with auto, each runs its own.
        assert_eq!(Reviewer::from_config(&cfg(r#"{"review_model":"claude-sonnet-5-5"}"#), both).model, None);
        assert_eq!(Reviewer::from_config(&cfg(r#"{"review_agent":"auto","review_model":"claude-sonnet-5-5"}"#), only_agy).model.as_deref(), Some(AGY_MODEL));
        let custom = Reviewer::from_config(&cfg(r#"{"review_agent":"sh ~/bin/review.sh"}"#), both);
        assert_eq!((custom.tool.clone(), custom.name()), (Tool::Command("sh ~/bin/review.sh".into()), "custom"));
    }

    /// A command of yours always runs through sh; before, its program is looked for as sh
    /// would find it, ~/ and $HOME/ expanded, and what only the shell can tell isn't judged.
    #[test]
    fn a_command_of_yours_is_found_as_sh_finds_it() {
        let reviewer = |c: &str| Reviewer { tool: Tool::Command(c.into()), model: None };
        assert_eq!(reviewer("/nowhere/x").program(), env::which("sh"));
        let found = |c: &str| reviewer(c).found();
        assert_eq!(found("sh review.sh"), Some(true));
        assert_eq!(found("X=1 sh review.sh"), Some(true));
        assert_eq!(found("/bin/sh -c 'cat'"), Some(true));
        assert_eq!(found("/nowhere/corral-review-none"), Some(false));
        assert_eq!(found("corral-review-none-on-the-path"), Some(false));
        assert_eq!(found("~/corral-review-none-here"), Some(false), "~/ is the home folder, where it isn't");
        for shell_only in ["${TOOLS}/review", "`which review`", "/bin/ca?", "PATH=/opt/rev:$PATH reviewer"] {
            assert_eq!(found(shell_only), None, "{shell_only}");
        }
    }

    #[test]
    fn agy_s_answer_is_read_from_its_events() {
        let structured = r#"{"decisions":[{"decision":"filter(age > 18)","lines":"12","verdict":"wrong","why":"leaves out 18","check":"stopifnot(TRUE)"}],"summary":"no"}"#;
        let stream = format!("{}\n{}\n{}\n",
            r#"{"event":"init","conversation_id":"94d25562-ae56-41f9-876f-997a3186f0d3","init":{"model":"gemini-4-neon-high","agent":"corral-reviewer","tools":["finish"]}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response"}}"#,
            format!(r#"{{"event":"result","result":{{"conversation_id":"94d25562-ae56-41f9-876f-997a3186f0d3","status":"SUCCESS","response":"…","structured_output":{structured},"usage":{{"total_tokens":37678}}}}}}"#));
        let a = parse_answer(&stream).unwrap();
        assert_eq!((a.decisions[0].verdict.as_str(), a.summary.as_str()), ("wrong", "no"));
        assert_eq!((a.model.as_deref(), a.tokens, a.cost), (Some("gemini-4-neon-high"), Some(37678.0), None));
        assert_eq!(a.conversation.as_deref(), Some("94d25562-ae56-41f9-876f-997a3186f0d3"));
        // Stopped before its answer, or ended otherwise: no review, and the conversation still known.
        let partial = r#"{"event":"init","conversation_id":"ab-12","init":{"model":"gemini-4-neon-xhigh"}}"#;
        assert!(parse_answer(partial).unwrap_err().contains("agy"), "{:?}", parse_answer(partial));
        assert_eq!(agy_conversation(partial).as_deref(), Some("ab-12"));
        let failed = r#"{"event":"result","result":{"conversation_id":"ab-12","status":"DEADLINE_EXCEEDED"}}"#;
        assert!(parse_answer(failed).unwrap_err().contains("DEADLINE_EXCEEDED"));
        // What agy reads: the brief as a user's message, on one line.
        let input = agy_input("line 1\nline \"2\"");
        assert!(input.ends_with('\n') && input.trim_end().lines().count() == 1, "{input}");
        let back = crate::json::parse(input.trim()).unwrap();
        assert_eq!((back.get("event").str(), back.get("message").get("content").str()), (Some("user"), Some("line 1\nline \"2\"")));
    }

    /// What agy 1.5.28 answered, with gemini-4-neon-high, when Corral's call reviewed the
    /// benchmark's adults_filter case (its answer's text, repeated in structured_output, and
    /// most of its list of tools left out).
    const AGY_ANSWER: &str = r#"{"event":"init","conversation_id":"0309bc59-ba07-42c6-b1ea-a232fb07c610","init":{"model":"gemini-4-neon-high","cwd":"/review","agent":"corral-reviewer","tools":["ask_custom_permission","ask_permission","ask_question"],"permission_mode":"request-review"}}
{"event":"step_update","step_update":{"conversation_id":"0309bc59-ba07-42c6-b1ea-a232fb07c610","step_index":0,"state":"DONE","step_type":"user_input"}}
{"event":"step_update","step_update":{"conversation_id":"0309bc59-ba07-42c6-b1ea-a232fb07c610","step_index":1,"state":"DONE","step_type":"agent_response","duration_seconds":179.763039839,"usage":{"input_tokens":1564,"output_tokens":26402,"thinking_tokens":25463,"cache_read_tokens":0,"total_tokens":27966}}}
{"event":"step_update","step_update":{"conversation_id":"0309bc59-ba07-42c6-b1ea-a232fb07c610","step_index":2,"state":"DONE","step_type":"finish","duration_seconds":1.067531717}}
{"event":"result","result":{"conversation_id":"0309bc59-ba07-42c6-b1ea-a232fb07c610","status":"SUCCESS","response":"(the same JSON as structured_output)","duration_seconds":179.802430597,"num_turns":1,"structured_output":{"decisions":[{"check":"stopifnot(!any(patients$age == 18, na.rm = TRUE))","decision":"Filter adults using strict age > 18 instead of >= 18","lines":"4","verdict":"doubtful","why":"Line 1 states the target population is adults '18 and over', but line 4 filters integer age with strict age > 18, which implements 19 and over and excludes 18-year-olds. Because 29 of 600 rows are excluded (patients has 600 rows, adults has 571) and no age values are recorded, what we have cannot settle whether any 18-year-olds were actually dropped and changed the results."},{"check":"stopifnot(!anyNA(patients$age))","decision":"Silently drop rows with missing age in subset()","lines":"4","verdict":"doubtful","why":"subset(patients, age > 18) treats NA comparisons as FALSE and silently removes rows with missing age. Because 29 of 600 rows were dropped and no values are recorded, assuming age has no missing values cannot be verified without checking patients$age."},{"check":"stopifnot(!anyDuplicated(adults$id))","decision":"Treat each row in adults as a distinct patient","lines":"3-7","verdict":"doubtful","why":"The script computes prevalence and nrow(adults) directly over rows without checking or deduplicating the integer id column, assuming one row per patient. If any patient id repeats in adults, prevalence is weighted by record count rather than by person and nrow(adults) overstates the adult count."},{"check":"stopifnot(any(!is.na(adults$hypertension)) && all(adults$hypertension[!is.na(adults$hypertension)] %in% c(0L, 1L)))","decision":"Compute prevalence as mean of integer hypertension","lines":"6-7","verdict":"doubtful","why":"Lines 6 and 7 use mean() on the integer hypertension column (and line 10 multiplies overall by 100), which assumes hypertension is coded strictly as 0 and 1. Because values are not recorded, alternative integer codings such as 1/2, 0/100, or sentinel values would make overall and by_region invalid as prevalences."},{"check":"stopifnot(!anyNA(adults$hypertension))","decision":"Handle missing hypertension differently in mean() vs aggregate()","lines":"6-10","verdict":"doubtful","why":"Line 6 uses mean(adults$hypertension) with default na.rm = FALSE, whereas line 7 uses aggregate() with default na.action = na.omit and line 10 reports nrow(adults). Assuming hypertension has no missing values cannot be verified from the record; any NA would make overall NA while silently dropping those rows from by_region."},{"check":"stopifnot(!anyNA(adults$region) && all(nzchar(trimws(adults$region))) && length(unique(tolower(trimws(adults$region)))) == length(unique(adults$region)) && length(unique(adults$region)) == nrow(by_region))","decision":"Group by raw region strings with default na.omit","lines":"7","verdict":"doubtful","why":"aggregate(hypertension ~ region, data = adults, FUN = mean) assumes region has no missing, blank, or inconsistently cased/padded values. Missing regions would be silently omitted from by_region while remaining in overall and nrow(adults), and blank or variant labels would split or add spurious groups among the 5 rows of by_region."}],"summary":"The results should not go out as they are until checks verify whether the strict age > 18 filter excluded 18-year-olds (contrary to the stated 18-and-over definition) or missing ages, and confirm unique adult IDs, non-missing 0/1 hypertension coding, and clean non-missing region labels."},"usage":{"input_tokens":1564,"output_tokens":26402,"thinking_tokens":25463,"cache_read_tokens":0,"total_tokens":27966}}}
"#;

    #[test]
    fn agy_s_real_answer_is_read() {
        let a = parse_answer(AGY_ANSWER).unwrap();
        assert_eq!((a.model.as_deref(), a.tokens, a.cost), (Some("gemini-4-neon-high"), Some(27966.0), None));
        assert_eq!(a.conversation.as_deref(), Some("0309bc59-ba07-42c6-b1ea-a232fb07c610"));
        assert_eq!(a.decisions.len(), 6);
        assert!(a.decisions.iter().all(|d| d.verdict == "doubtful" && !d.check.is_empty()), "{:?}", a.decisions);
        assert!(a.decisions[0].why.contains("age > 18") && a.summary.contains("18"), "{:?}", a.decisions[0]);
    }

    #[test]
    fn the_report_names_the_reviewer_and_what_it_cost() {
        let r = |reviewer: &str| crate::json::parse(&format!(r#"{{"script":"a.R","outcome":"no concerns","decisions":[],"checks":[],
            "reviewer":{reviewer},"seconds":40,"review_file":"f"}}"#)).unwrap();
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let claude = report(&r(r#"{"tool":"claude","model":"claude-opus-5-5","cost_usd":0.08,"tokens":null}"#));
        assert!(claude[0].contains("(claude-opus-5-5)") && claude.last().unwrap().contains("USD 0.08"), "{claude:?}");
        let agy = report(&r(r#"{"tool":"agy","model":"gemini-4-neon-high","cost_usd":null,"tokens":37678}"#));
        assert!(agy[0].contains("(agy, gemini-4-neon-high)"), "{agy:?}");
        assert!(agy.last().unwrap().contains(&p("used 37,678 tokens", "usó 37.678 tokens")), "{agy:?}");
        let custom = report(&r(r#"{"tool":"custom","model":null}"#));
        assert!(custom[0].contains(&p("(your command)", "(tu comando)")), "{custom:?}");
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
        let open = brief(code, "r", &receipt, &reasons, &[], false, None);
        assert!(open.contains("   1 | d <- na.omit(d)") && open.contains("na.omit (line 1)") && open.contains("lm (line 2)"), "{open}");
        assert!(open.contains("7 rows of patient 0042") && open.contains("NAs introduced"), "{open}");
        assert!(open.contains("d: data.frame, 7 rows × 2 columns: id integer, age numeric") && open.contains("m: matrix, 2 × 3") && open.contains("l: list, length 4"), "{open}");
        assert!(open.contains("no seed set") && open.contains("out/t.csv (2 KB)") && open.contains("dplyr 1.1.4"), "{open}");
        let kept = brief(code, "r", &receipt, &reasons, &[], true, None);
        assert!(!kept.contains("patient 0042") && !kept.contains("12.5") && kept.contains("1 warning(s)") && kept.contains("nrow(d) == 3 failed"), "{kept}");
        // What the user decided about the project, when there is any.
        assert!(!open.contains("decided in this project"), "{open}");
        let decided = brief(code, "r", &receipt, &reasons, &[], false, Some("- 2026-12-13: rows without an age stay out"));
        assert!(decided.contains("# What the user decided in this project") && decided.contains("- 2026-12-13: rows without an age stay out\n```\n"), "{decided}");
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
        let first = Answer { decisions: vec![Decision { decision: "filter".into(), lines: "3".into(), verdict: "doubtful".into(), why: "w".into(), check: "c".into(), raised_before: false }], ..Default::default() };
        let results = vec![("01".to_string(), "failed", Some("min(d$age) == 18 is not TRUE: 19".to_string())), ("02".to_string(), "held", None)];
        let open = second_round(&first, &results, false);
        assert!(open.contains("01. filter (lines 3): doubtful. w") && open.contains("- 01: failed: min(d$age) == 18 is not TRUE: 19") && open.contains("- 02: held"), "{open}");
        let kept = second_round(&first, &results, true);
        assert!(!kept.contains(": 19") && kept.contains("01: failed (its message is kept"), "{kept}");
    }
}
