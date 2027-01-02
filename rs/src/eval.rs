//! `corral eval`: an agent (Claude) runs R or Python code in the user's console
//! and gets back what it printed. The code goes to a file, the console runs it
//! with `.corral_eval()` / `_corral_eval()`, which writes the output and a
//! status file; new plots are saved as PNG. A console that isn't there, isn't
//! in view or was quit is started or brought into view first.
//!
//! What agents may do is the user's call, and Corral enforces it here, whatever the
//! agent was told: `corral config agents off|ask|balanced|on` (off refuses; ask shows
//! every request in a popup first, see approve.rs; balanced, the default, shows only
//! those crate::risk finds risky, minus what the user allowed for the rest of the
//! session; on runs it without asking) and `corral config agent_output
//! full|review|structure` (review shows you the result before the agent gets it;
//! structure returns no values, only whether it worked and the shape of the
//! objects). A session marked with corral_sensitive() is always ask, plus review or
//! structure. Every request goes to the local audit log (audit.rs).

use crate::audit;
use crate::console;
use crate::env;
use crate::herdr;
use crate::i18n::tr;
use crate::json::{self, obj, Value};
use crate::mirador::{plots_json, plots_raw};
use crate::profile::Offer;
use std::fs::File;
use std::io::{IsTerminal, Read};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

extern "C" {
    pub(crate) fn flock(fd: i32, operation: i32) -> i32;
}
pub(crate) const LOCK_EX: i32 = 2;
pub(crate) const LOCK_NB: i32 = 4;

struct Opts {
    code: Vec<String>,
    /// The console's language, r or python: SQL runs in one of them.
    lang: String,
    /// The request was SQL (--lang sql): the audit log and the popups say so.
    sql: bool,
    file: Option<String>,
    timeout: f64,
    wait_idle: f64,
    max_chars: usize,
    check: bool,
    replace: bool,
    /// In the balanced profile, what in the code needs approval (crate::risk), for the
    /// audit log: empty when there was nothing risky. None in the other profiles.
    risk: Option<Vec<String>>,
    /// What it found and only noted, without asking: everyday steps in the balanced
    /// profile (writes files, drops missing values…), everything with `agents on`.
    noted: Vec<String>,
    /// The models it fits and the tests it runs, by their calls (lm, t.test, .fit), with
    /// `agents balanced` or `on`: `corral audit --summary` counts them.
    models: Vec<String>,
    /// The scripts it runs from outside the console's folder (source, runpy, %run, or
    /// itself given with --file): code no file of the project keeps.
    code_outside: Vec<String>,
    /// What it didn't ask about, because the user had allowed it, in the session or for the
    /// project.
    allowed: Vec<String>,
    /// What the user allowed for the rest of the session on this request, and whether it
    /// was for the project too.
    granted: Vec<String>,
    lasts: bool,
    /// Whether the approval popup asked the user about it, and why (the reasons it showed
    /// in the balanced profile).
    asked: bool,
    why: Vec<String>,
    /// What the agent says the request does and why (--why): the first line of the approval
    /// popup, as the agent's words, and kept in the audit log. Its claim, not Corral's.
    purpose: Option<String>,
    /// The console session it ran in, and when that session started (an id can come back
    /// with a new console), for `corral audit --summary`.
    session: Option<String>,
    session_started: Option<f64>,
    /// The project it was for: the folder that console started in (crate::audit::project_of).
    project: Option<String>,
    /// Whether that session is sensitive, by its rules before the request or where it left
    /// the session: a review of the agent's turn (crate::turn) never sends its code out.
    sensitive: bool,
}

fn usage() -> &'static str {
    tr("usage: corral eval [--lang r|python|sql] [--file FILE] [--why TEXT] [--timeout S] [--wait-idle S] [--max-chars N] [--check] [--replace] [CODE…]",
       "uso: corral eval [--lang r|python|sql] [--file ARCHIVO] [--why TEXTO] [--timeout S] [--wait-idle S] [--max-chars N] [--check] [--replace] [CÓDIGO…]")
}

fn parse(args: &[String]) -> Opts {
    let mut o = Opts { code: Vec::new(), lang: String::new(), sql: false, file: None, timeout: 300.0, wait_idle: 20.0,
                       max_chars: 20000, check: false, replace: false, risk: None, noted: Vec::new(), models: Vec::new(), code_outside: Vec::new(),
                       allowed: Vec::new(), granted: Vec::new(), lasts: false, asked: false, why: Vec::new(), purpose: None, session: None,
                       session_started: None, project: None, sensitive: false };
    let mut it = args.iter();
    let mut lang = None;
    let mut rest = false;
    while let Some(a) = it.next() {
        if rest {
            o.code.push(a.clone());
            continue;
        }
        let mut value = |name: &str| -> String {
            it.next().cloned().unwrap_or_else(|| {
                eprintln!("corral eval: {}", trf!("{name} needs a value", "falta el valor de {name}"));
                std::process::exit(2)
            })
        };
        match a.as_str() {
            "--" => rest = true,
            "--lang" => lang = Some(value("--lang")),
            "--file" => o.file = Some(value("--file")),
            "--why" => o.purpose = purpose_line(&value("--why")),
            "--timeout" => o.timeout = value("--timeout").parse().unwrap_or(300.0),
            "--wait-idle" => o.wait_idle = value("--wait-idle").parse().unwrap_or(20.0),
            "--max-chars" => o.max_chars = value("--max-chars").parse().unwrap_or(20000),
            "--check" => o.check = true,
            "--replace" => o.replace = true,
            "-h" | "--help" => {
                println!("{}", usage());
                std::process::exit(0)
            }
            // An option has no spaces; `-- name: x` is a comment of the SQL (or R) to run.
            s if s.starts_with("--") && !s.contains(char::is_whitespace) => {
                let usage = usage();
                fail(2, &trf!("unknown option {s}\n{usage}", "opción desconocida {s}\n{usage}"))
            }
            _ => o.code.push(a.clone()),
        }
    }
    if lang.as_ref().is_some_and(|l| !["r", "python", "sql"].contains(&l.as_str())) {
        fail(2, usage());
    }
    o.lang = lang.unwrap_or_default();
    o
}

/// The agent's --why as the popup shows it: one line, at most PURPOSE_CHARS characters.
pub(crate) fn purpose_line(text: &str) -> Option<String> {
    let line = crate::audit::one_line(text);
    let line = line.trim();
    let mut out: String = line.chars().take(PURPOSE_CHARS).collect();
    if line.chars().count() > PURPOSE_CHARS {
        out.push('…');
    }
    (!out.is_empty()).then_some(out)
}

/// Room for what the code does and what for, and, when it does a high-risk step, that
/// step and why the task needs it: the skill asks for both in one line.
const PURPOSE_CHARS: usize = 300;

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// The output, cut in its middle when it is longer than `limit` characters. `full`: the file
/// that has it whole; None when the agent gets only what the user saw of it (review).
pub(crate) fn clip_output(text: &str, limit: usize, full: Option<&Path>) -> String {
    let n = text.chars().count();
    if n <= limit {
        return text.to_string();
    }
    let head: String = text.chars().take(limit / 2).collect();
    let tail: String = text.chars().skip(n - limit / 2).collect();
    let Some(full) = full.map(Path::display) else {
        return trf!("{head}\n\n[corral] … output cut: the agent gets what is shown here, not the rest …\n\n{tail}",
                    "{head}\n\n[corral] … salida recortada: el agente recibe lo que se ve aquí, no el resto …\n\n{tail}");
    };
    trf!("{head}\n\n[corral] … output cut ({n} characters); full output in {full} …\n\n{tail}",
         "{head}\n\n[corral] … salida recortada ({n} caracteres); completa en {full} …\n\n{tail}")
}

/// Whether the output holds anything besides the console echoing the code back
/// (`> ` and `+ ` in R, `>>> ` and `... ` in Python): an assignment prints nothing
/// worth reviewing.
fn prints_something(output: &str, code: &str) -> bool {
    let code_lines: Vec<&str> = code.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    output.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).any(|l| {
        let rest = ["> ", "+ ", ">>> ", "... "].iter().find_map(|p| l.strip_prefix(p));
        !matches!(rest, Some(r) if code_lines.contains(&r.trim()))
    })
}

fn plot_ids(sid: &str) -> Vec<String> {
    plots_json(sid, "plots").get("plots").arr().iter().filter_map(|p| match p.get("id") {
        Value::Str(s) => Some(s.clone()),
        Value::Num(n) => Some(format!("{}", *n as i64)),
        _ => None,
    }).collect()
}

fn fail(code: i32, msg: &str) -> ! {
    env::notify("Error", msg);
    std::process::exit(code)
}

/// A request that ends before its code runs: the audit log keeps it, with why,
/// and the agent hears the reason.
fn not_run(o: &Opts, code: &str, access: &str, output: &str, why: &str, exit: i32, msg: &str) -> ! {
    let mut e = audit_entry(o, code, access, output, "not run");
    e.set("status", why.into());
    audit::record(e);
    fail(exit, msg)
}

/// off, ask, balanced (the default) or on: `corral config agents`. balanced asks only
/// for what crate::risk finds in the code; a mistyped setting asks for everything, so a
/// typo never loosens the rules. An installation from before balanced keeps ask
/// (install::keep_approvals).
fn access_mode() -> &'static str {
    access_setting(&env::config())
}

/// The rules for an agent's request in one session: who must approve it (`on`, `ask`,
/// `off`) and what comes back (`full`, `review`, `structure`). A sensitive session
/// always asks and never gives full output. `corral context` reports the same.
pub(crate) fn policy(access: &'static str, output: Option<&str>, sensitive: bool) -> (&'static str, &'static str) {
    let output = match (output, sensitive) {
        (Some("review"), _) => "review",
        (Some("structure"), _) | (_, true) => "structure",
        _ => "full",
    };
    let access = if sensitive && access != "off" { "ask" } else { access };
    (access, output)
}

/// The `agents` rule from the settings: access_from, except that settings that are there
/// but can't be read ask for everything, as before balanced was the default.
pub(crate) fn access_setting(cfg: &Value) -> &'static str {
    // The install record is read only when there is no setting to decide by.
    let legacy = cfg.get("agents").is_null() && !env::config_unreadable(cfg) && crate::install::from_before_balanced();
    access_setting_with(cfg, legacy)
}

/// access_setting, told whether this is an installation from before balanced.
pub(crate) fn access_setting_with(cfg: &Value, from_before_balanced: bool) -> &'static str {
    if env::config_unreadable(cfg) {
        return "ask";
    }
    // No setting on an installation from before balanced: it asked for everything, and
    // still does until its update saves that (crate::install::keep_approvals).
    if cfg.get("agents").is_null() && from_before_balanced {
        return "ask";
    }
    access_from(cfg.get("agents"))
}

pub(crate) fn access_from(setting: &Value) -> &'static str {
    match setting {
        Value::Null => "balanced",
        Value::Str(s) if s == "off" => "off",
        Value::Str(s) if s == "on" => "on",
        Value::Str(s) if s == "balanced" => "balanced",
        // A mistyped value, or one of the wrong type ("agents": 1), asks for everything.
        _ => "ask",
    }
}

/// What every audit line of this request carries.
/// The language the agent asked for: sql, or the console's.
fn asked_lang(o: &Opts) -> &str {
    if o.sql { "sql" } else { &o.lang }
}

/// One audit entry. `code` is what ran in the console; for SQL that is the
/// corral_sql() call, and `console` says which console it ran in.
fn audit_entry(o: &Opts, code: &str, access: &str, output: &str, decision: &str) -> Value {
    let mut e = audit_fields(o, code, access, output, decision);
    if o.sql {
        e.set("console", o.lang.as_str().into());
    }
    e
}

fn audit_fields(o: &Opts, code: &str, access: &str, output: &str, decision: &str) -> Value {
    let mut e = obj(vec![
        ("decision", decision.into()),
        ("lang", asked_lang(o).into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
        ("access", access.into()),
        ("output", output.into()),
        ("code", code.into()),
    ]);
    let list = |v: &[String]| Value::Arr(v.iter().map(|r| Value::from(r.as_str())).collect());
    if let Some(risk) = &o.risk {
        e.set("risk", list(risk));
    }
    if !o.noted.is_empty() {
        e.set("noted", list(&o.noted));
    }
    if !o.models.is_empty() {
        e.set("models", list(&o.models));
    }
    if !o.code_outside.is_empty() {
        e.set("code_outside", list(&o.code_outside));
    }
    if !o.allowed.is_empty() {
        e.set("allowed", list(&o.allowed));
    }
    if !o.granted.is_empty() {
        e.set("granted", list(&o.granted));
    }
    if o.lasts {
        e.set("granted_for", "project".into());
    }
    if o.asked {
        e.set("asked", true.into());
    }
    if !o.why.is_empty() {
        e.set("why", list(&o.why));
    }
    if let Some(p) = &o.purpose {
        e.set("purpose", p.as_str().into());
    }
    if let Some(sid) = &o.session {
        e.set("session", sid.as_str().into());
    }
    if let Some(t) = o.session_started {
        e.set("session_started", t.into());
    }
    if let Some(p) = &o.project {
        e.set("project", p.as_str().into());
    }
    if o.sensitive {
        e.set("sensitive", true.into());
    }
    e
}

/// Why the user couldn't be asked, or didn't answer.
pub(crate) enum NoAnswer {
    Busy,
    Failed(String),
    Timeout,
}

/// Open one of Corral's question popups (approve.rs) and wait for the answer:
/// true for yes (run it, share it). herdr shows one popup at a time, so while the
/// user has another one open (the palette, a viewer), wait for it instead of failing.
pub(crate) fn ask_user(edir: &Path, rid: &str, entrypoint: &str, request: Value) -> Result<bool, NoAnswer> {
    ask_user_for(edir, rid, entrypoint, request).map(|answer| matches!(split_answer(&answer).0, "run" | "run-session" | "share" | "allow"))
}

/// As ask_user, with the answer's word: run, run-session (run it, and allow what it asked
/// about for the rest of the session), refuse, share, keep, allow.
fn ask_user_for(edir: &Path, rid: &str, entrypoint: &str, mut request: Value) -> Result<String, NoAnswer> {
    let job = if request.get("render") == &Value::Bool(true) {
        Some("render")
    } else {
        ["preview", "release", "verify", "shell", "job", "decide"].into_iter().find(|k| request.get(k).str().is_some())
    };
    let notice = waiting_notice(entrypoint, request.get("lang").str(), job);
    let path = edir.join(format!("{rid}.{entrypoint}.json"));
    let decision = edir.join(format!("{rid}.{entrypoint}.decision"));
    request.set("kind", entrypoint.into());
    request.set("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null));
    request.set("decision", decision.to_string_lossy().to_string().into());
    env::write_json(&path, &request);
    // However the question ends, herdr gets the agent's state back: the popup gives it
    // back when it closes, and this covers a popup that ended without doing so.
    struct GiveBack(PathBuf);
    impl Drop for GiveBack {
        fn drop(&mut self) {
            crate::approve::stop_waiting_for(&self.0);
        }
    }
    let _give_back = GiveBack(path.clone());
    let end = Instant::now() + Duration::from_secs(APPROVAL_SECS);
    let open = || loop {
        match crate::vars::open_popup(entrypoint, &[("CORRAL_REQUEST", &path.to_string_lossy())]) {
            Ok(()) => return Ok(()),
            Err(e) if e.to_lowercase().contains("busy") && Instant::now() < end => std::thread::sleep(Duration::from_secs(1)),
            Err(e) if e.to_lowercase().contains("busy") => return Err(NoAnswer::Busy),
            Err(e) => return Err(NoAnswer::Failed(e)),
        }
    };
    // herdr's popup is modal for the whole session: it opens over whatever you look at.
    // A question from an agent in another workspace waits for you to go there, so the
    // project in view isn't covered by another's question; meanwhile herdr's sidebar names
    // the agent as needing you, and the notice below tells you. Without notices
    // (approval_notice off), nothing would, and it opens where you are.
    let away = away_workspace(&path);
    if away.is_none() {
        open()?;
    }
    let mut look_at = Instant::now() + LOOK_EVERY;
    // Unanswered for a few seconds, the user may be in another window: tell them, once.
    let notice_at = Instant::now() + NOTICE_AFTER;
    let mut noticed = !notices_on();
    // Set once the question is over, so a notice still on its way doesn't go out after it.
    let over = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    struct Over(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Over {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let _over = Over(over.clone());
    let mut waiting_there = away;
    let mut named_at = Instant::now();
    while Instant::now() < end {
        if let Some((home, pane, agent)) = waiting_there.clone().filter(|_| Instant::now() >= look_at) {
            look_at = Instant::now() + LOOK_EVERY;
            // Past its time while herdr answered: no popup for a question that is over.
            if crate::herdr::workspace_focused(&home) != Some(false) && Instant::now() < end {
                // One try: with another popup up (busy), it waits and looks again, where
                // you are included, so it never opens over a workspace you went on to.
                match crate::vars::open_popup_once(entrypoint, &[("CORRAL_REQUEST", &path.to_string_lossy())]) {
                    Ok(()) => waiting_there = None,
                    Err(e) if e.to_lowercase().contains("busy") => {}
                    Err(e) => return Err(NoAnswer::Failed(e)),
                }
            } else if named_at.elapsed() >= NAME_AGAIN {
                // Named again now and then: another request from the same pane that ended
                // took the name back while this one still waits.
                named_at = Instant::now();
                let _ = crate::approve::name_waiting(&path, &pane, &agent);
            }
        }
        if let Ok(answer) = std::fs::read_to_string(&decision) {
            return Ok(answer.trim().to_string());
        }
        if !noticed && Instant::now() >= notice_at {
            noticed = true;
            // In its own thread: herdr's answer can take seconds, and the loop keeps reading.
            let (title, body) = notice.clone();
            let over = over.clone();
            std::thread::spawn(move || {
                let answered = || over.load(std::sync::atomic::Ordering::SeqCst);
                if !answered() {
                    let _ = herdr::call("notification.show", obj(vec![("title", title.as_str().into()), ("body", body.as_str().into()),
                                                                      ("sound", "request".into())]));
                }
                if !answered() {
                    crate::plots::desktop_notice(&title, &body);
                }
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // An answer written at the last moment still counts.
    if let Ok(answer) = std::fs::read_to_string(&decision) {
        return Ok(answer.trim().to_string());
    }
    let _ = std::fs::write(&decision, "expired"); // the popup sees it and closes
    Err(NoAnswer::Timeout)
}

/// How often a question from another workspace looks whether you went there.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// How often it names its agent in the sidebar again while it waits there.
const NAME_AGAIN: Duration = Duration::from_secs(2);

/// The workspace the agent asking (`corral eval` from its pane) works in, with the pane
/// and the agent, when it isn't the one in view: the question waits there, with the
/// agent named in herdr's sidebar as needing you (approve::name_waiting) for the request
/// at `req`. None, and the popup opens at once, when it is in view, when herdr can't say,
/// without notices, or when herdr sees no agent in the pane or didn't take its name.
fn away_workspace(req: &Path) -> Option<(String, String, String)> {
    if !notices_on() {
        return None;
    }
    let pane = std::env::var("HERDR_PANE_ID").ok()?;
    let p = crate::herdr::panes(None).ok()?.into_iter().find(|p| crate::herdr::pane_id(p) == pane)?;
    let (home, agent) = (p.get("workspace_id").str()?.to_string(), p.get("agent").str()?.to_string());
    if crate::herdr::workspace_focused(&home) != Some(false) {
        return None;
    }
    (crate::approve::name_waiting(req, &pane, &agent) == Some(true)).then_some((home, pane, agent))
}

/// How long a question waits before Corral tells you about it outside its popup: enough
/// to answer one you saw open without a sound, short enough to reach you in another
/// window while the agent waits.
const NOTICE_AFTER: Duration = Duration::from_secs(3);

/// Whether a question that waits gets a notice (`corral config approval_notice`, on by default).
pub(crate) fn notices_on() -> bool {
    env::config().get("approval_notice").str() != Some("off")
}

/// The notice for a question nobody has answered yet: what kind of question, never its
/// code or its result, which a notification can show on a locked screen.
/// `quarto`: what Quarto waits to do with a document, preview or render.
/// `job`: what the request is when it isn't code for a console: Quarto's render or
/// preview, an approval to go out (release) or a verification.
fn waiting_notice(entrypoint: &str, lang: Option<&str>, job: Option<&str>) -> (String, String) {
    let lang = match lang {
        Some("python") => "Python",
        Some("sql") => "SQL",
        _ => "R",
    };
    let body = match entrypoint {
        "review" => tr("A result waits for your review before the agent gets it. Answer in herdr.",
                       "Un resultado espera tu revisión antes de llegar al agente. Responde en herdr.").to_string(),
        "setting" => tr("It wants to change one of Corral's rules. Answer in herdr.",
                        "Quiere cambiar una de las reglas de Corral. Responde en herdr.").to_string(),
        _ if job == Some("release") => tr("It asks you to approve a script's results to go out. Answer in herdr.",
                                          "Te pide aprobar que salgan los resultados de un script. Responde en herdr.").to_string(),
        _ if job == Some("decide") => tr("It asks you to confirm a decision of yours about the analysis. Answer in herdr.",
                                         "Te pide confirmar una decisión tuya sobre el análisis. Responde en herdr.").to_string(),
        _ if job == Some("verify") => tr("It wants to rerun a script from scratch, in a copy of the project. Answer in herdr.",
                                         "Quiere volver a correr un script desde cero, en una copia del proyecto. Responde en herdr.").to_string(),
        _ if job == Some("shell") => tr("It wants to run R or Python in its own shell, outside your consoles. Answer in herdr.",
                                        "Quiere ejecutar R o Python en su propia terminal, fuera de tus consolas. Responde en herdr.").to_string(),
        _ if job == Some("job") => tr("It wants to run R or Python apart from your consoles. Answer in herdr.",
                                      "Quiere ejecutar R o Python aparte de tus consolas. Responde en herdr.").to_string(),
        _ if job == Some("render") => tr("Quarto's render waits for you before it runs a document's code. Answer in herdr.",
                                            "El render de Quarto te espera antes de ejecutar el código de un documento. Responde en herdr.").to_string(),
        _ if job == Some("preview") => tr("Quarto's preview waits for you before it runs a document's code. Answer in herdr.",
                                    "La vista previa de Quarto te espera antes de ejecutar el código de un documento. Responde en herdr.").to_string(),
        _ if lang == "SQL" => tr("It wants to run SQL in your session. Answer in herdr.", "Quiere ejecutar SQL en tu sesión. Responde en herdr.").to_string(),
        _ => trf!("It wants to run code in your {lang} console. Answer in herdr.", "Quiere ejecutar código en tu consola de {lang}. Responde en herdr."),
    };
    (tr("Corral: an agent is waiting for you", "Corral: un agente te espera").to_string(), body)
}

/// An agent asks to loosen the harness (`corral config agents on`, say):
/// the user decides in a popup, and the audit log keeps the request either way.
pub(crate) fn confirm_setting(key: &str, from: &str, to: &str, meaning: &str) -> Result<(), String> {
    let dir = env::state_dir().join("requests");
    let _ = std::fs::create_dir_all(&dir);
    env::remove_old(&dir, "json", 86400);
    env::remove_old(&dir, "decision", 86400);
    let rid = format!("{}-{}", now() as u64, env::random_hex(3));
    let setting = obj(vec![("key", key.into()), ("from", from.into()), ("to", to.into()), ("meaning", meaning.into())]);
    let answer = ask_user(&dir, &rid, "setting", obj(vec![("setting", setting)]));
    let decision = match answer {
        Ok(true) => "allowed",
        Ok(false) => "refused",
        Err(_) => "not asked",
    };
    audit::record(obj(vec![
        ("decision", decision.into()), ("lang", "setting".into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
        ("code", format!("corral config {key} {to}").into()),
    ]));
    match answer {
        Ok(true) => Ok(()),
        Ok(false) => Err(trf!("the user refused to set {key} to {to}; it stays {from}", "el usuario rechazó poner {key} en {to}; sigue en {from}")),
        Err(_) => Err(trf!("{key} stays {from}: an agent loosening it needs the user's approval, and they couldn't be asked; they can change it in Settings (ctrl+b space → Settings)",
                           "{key} sigue en {from}: que un agente lo afloje necesita la aprobación del usuario, y no se le pudo preguntar; puede cambiarlo en Ajustes (ctrl+b space → Ajustes)")),
    }
}

/// The user's answer to the approval popup.
#[derive(PartialEq, Debug)]
pub(crate) enum Approval {
    Run,
    /// Run it, and stop asking about what it asked about for the rest of the session.
    RunForSession,
    /// Refused, with what the user wrote about why, if anything (the popup's `r`).
    Refused(Option<String>),
}

/// The longest note about a refusal that reaches the agent.
const NOTE_MAX: usize = 500;

/// A popup's answer: its word on the first line, and, after a refusal, what the user
/// wrote about why on the next ones. The note comes back as text only: no control
/// characters, one line, at most NOTE_MAX characters.
fn split_answer(answer: &str) -> (&str, Option<String>) {
    let (word, rest) = answer.split_once('\n').unwrap_or((answer, ""));
    let note: String = rest.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>()
        .split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NOTE_MAX).collect();
    (word.trim(), (!note.is_empty()).then_some(note))
}

/// The approval popup's answer as an Approval: one for the session only counts when it
/// was offered.
fn approval_from(answer: &str, offered: bool) -> Approval {
    match split_answer(answer) {
        ("run", _) => Approval::Run,
        ("run-session", _) if offered => Approval::RunForSession,
        (_, note) => Approval::Refused(note),
    }
}

/// What the popup can allow for the rest of the session, in its request: in words, whether
/// a plain yes does, and whether it is for the project too (crate::profile::Offer).
fn offered(request: &mut Value, offer: &Offer) {
    let words = crate::profile::allows_words(&offer.named());
    if !words.is_empty() {
        request.set("allow", words.into());
        request.set("yes_keeps", offer.yes_keeps().into());
        request.set("lasts", offer.lasts().into());
    }
}

/// Ask before the code runs. `purpose`: what the agent says it does.
fn approve(edir: &Path, rid: &str, code: &str, lang: &str, output_mode: &str, why: &[String], offer: &Offer,
           purpose: Option<&str>) -> Result<Approval, String> {
    let mut request = obj(vec![("code", code.into()), ("lang", lang.into()), ("output", output_mode.into())]);
    if let Some(p) = purpose {
        request.set("purpose", p.into());
    }
    if !why.is_empty() {
        request.set("why", Value::Arr(why.iter().map(|w| Value::from(w.as_str())).collect()));
    }
    offered(&mut request, offer);
    ask_user_for(edir, rid, "approve", request).map(|answer| approval_from(&answer, !offer.is_empty())).map_err(not_asked)
}

/// Why nothing ran when the user couldn't be asked, or didn't answer.
fn not_asked(why: NoAnswer) -> String {
    match why {
        NoAnswer::Busy => tr("another Corral window stayed open in herdr, so the user couldn't be asked; nothing ran",
                             "otra ventana de Corral siguió abierta en herdr, así que no pude preguntarle al usuario; no se ejecutó nada").into(),
        NoAnswer::Failed(e) => trf!("couldn't ask the user ({e}); nothing ran", "no pude preguntarle al usuario ({e}); no se ejecutó nada"),
        NoAnswer::Timeout => trf!("the user didn't answer within {APPROVAL_SECS} s; nothing ran", "el usuario no respondió en {APPROVAL_SECS} s; no se ejecutó nada"),
    }
}

/// Ask before Quarto runs a document's code (crate::quarto): an agent starting a preview
/// or a render (`render`), or a change to the document while its preview runs (`changed`;
/// who made it is unknown). `name` is the document's, `code` its chunks as the popup shows
/// them, `offer` what it can allow for the rest of the console's session.
pub(crate) fn approve_render(name: &str, code: &str, lang: &str, why: &[String], offer: &Offer, changed: bool, render: bool) -> Result<Approval, String> {
    let dir = env::state_dir().join("requests");
    let _ = std::fs::create_dir_all(&dir);
    env::remove_old(&dir, "json", 86400);
    env::remove_old(&dir, "decision", 86400);
    let rid = format!("{}-{}", now() as u64, env::random_hex(3));
    let mut request = obj(vec![("code", code.into()), ("lang", lang.into()), ("preview", name.into()), ("changed", changed.into()), ("render", render.into())]);
    if !why.is_empty() {
        request.set("why", Value::Arr(why.iter().map(|w| Value::from(w.as_str())).collect()));
    }
    offered(&mut request, offer);
    ask_user_for(&dir, &rid, "approve", request).map(|answer| approval_from(&answer, !offer.is_empty())).map_err(not_asked)
}

/// The approval popup for `corral verify` (crate::verify): an agent wants a script rerun
/// from scratch, in a copy of its project, apart from the consoles.
pub(crate) fn approve_verify(name: &str, code: &str, lang: &str, why: &[String]) -> Result<Approval, String> {
    let dir = env::state_dir().join("requests");
    let _ = std::fs::create_dir_all(&dir);
    env::remove_old(&dir, "json", 86400);
    env::remove_old(&dir, "decision", 86400);
    let rid = format!("{}-{}", now() as u64, env::random_hex(3));
    let mut request = obj(vec![("code", code.into()), ("lang", lang.into()), ("verify", name.into())]);
    if !why.is_empty() {
        request.set("why", Value::Arr(why.iter().map(|w| Value::from(w.as_str())).collect()));
    }
    ask_user_for(&dir, &rid, "approve", request).map(|answer| approval_from(&answer, false)).map_err(not_asked)
}

/// The approval popup for a shell command of the agent's own that runs R or Python code
/// that asks (crate::gate): `command` as the agent gave it, `code` what the popup shows
/// (the command, and each script it runs as Corral read it), `offer` what it can allow for
/// the rest of the session, `purpose` the agent's own words about it.
pub(crate) fn approve_shell(command: &str, code: &str, lang: &str, why: &[String], offer: &Offer, purpose: Option<&str>) -> Result<Approval, String> {
    let dir = env::state_dir().join("requests");
    let _ = std::fs::create_dir_all(&dir);
    env::remove_old(&dir, "json", 86400);
    env::remove_old(&dir, "decision", 86400);
    let rid = format!("{}-{}", now() as u64, env::random_hex(3));
    let mut request = obj(vec![("code", code.into()), ("lang", lang.into()), ("shell", crate::audit::one_line(command).into())]);
    if let Some(p) = purpose {
        request.set("purpose", p.into());
    }
    if !why.is_empty() {
        request.set("why", Value::Arr(why.iter().map(|w| Value::from(w.as_str())).collect()));
    }
    offered(&mut request, offer);
    ask_user_for(&dir, &rid, "approve", request).map(|answer| approval_from(&answer, !offer.is_empty())).map_err(not_asked)
}

/// The approval popup for a job (crate::jobs): an agent wants `name`, a script or code of its
/// own, run apart from your consoles. `code` is what the popup shows, `output` what comes
/// back to the agent, `offer` what it can allow for the rest of the console's session.
pub(crate) fn approve_job(name: &str, code: &str, lang: &str, output: &str, why: &[String], offer: &Offer, purpose: Option<&str>) -> Result<Approval, String> {
    let dir = env::state_dir().join("requests");
    let _ = std::fs::create_dir_all(&dir);
    env::remove_old(&dir, "json", 86400);
    env::remove_old(&dir, "decision", 86400);
    let rid = format!("{}-{}", now() as u64, env::random_hex(3));
    let mut request = obj(vec![("code", code.into()), ("lang", lang.into()), ("output", output.into()), ("job", name.into())]);
    if let Some(p) = purpose {
        request.set("purpose", p.into());
    }
    if !why.is_empty() {
        request.set("why", Value::Arr(why.iter().map(|w| Value::from(w.as_str())).collect()));
    }
    offered(&mut request, offer);
    ask_user_for(&dir, &rid, "approve", request).map(|answer| approval_from(&answer, !offer.is_empty())).map_err(not_asked)
}

/// The popup for `corral approve` from an agent (crate::approved): it asks the user to
/// approve a verified script's results to go out; `summary` is what its verification found.
pub(crate) fn approve_release(name: &str, summary: &str, lang: &str, rerun: bool) -> Result<Approval, String> {
    let dir = env::state_dir().join("requests");
    let _ = std::fs::create_dir_all(&dir);
    env::remove_old(&dir, "json", 86400);
    env::remove_old(&dir, "decision", 86400);
    let rid = format!("{}-{}", now() as u64, env::random_hex(3));
    let request = obj(vec![("code", summary.into()), ("lang", lang.into()), ("release", name.into()), ("rerun", rerun.into())]);
    ask_user_for(&dir, &rid, "approve", request).map(|answer| approval_from(&answer, false)).map_err(not_asked)
}

/// The popup for `corral decide` from an agent (crate::decisions): whether `text` is what the
/// user decided about `project`, as its DECISIONS.md would keep it.
pub(crate) fn approve_decision(project: &str, text: &str) -> Result<Approval, String> {
    let dir = env::state_dir().join("requests");
    let _ = std::fs::create_dir_all(&dir);
    env::remove_old(&dir, "json", 86400);
    env::remove_old(&dir, "decision", 86400);
    let rid = format!("{}-{}", now() as u64, env::random_hex(3));
    let request = obj(vec![("code", text.into()), ("decide", project.into())]);
    ask_user_for(&dir, &rid, "approve", request).map(|answer| approval_from(&answer, false)).map_err(|e| match e {
        NoAnswer::Busy => tr("another Corral window stayed open in herdr, so the user couldn't be asked; the decision wasn't kept",
                             "otra ventana de Corral siguió abierta en herdr, así que no pude preguntarle al usuario; la decisión no se guardó").into(),
        NoAnswer::Failed(e) => trf!("couldn't ask the user ({e}); the decision wasn't kept", "no pude preguntarle al usuario ({e}); la decisión no se guardó"),
        NoAnswer::Timeout => trf!("the user didn't answer within {APPROVAL_SECS} s; the decision wasn't kept",
                                  "el usuario no respondió en {APPROVAL_SECS} s; la decisión no se guardó"),
    })
}

/// Review mode: show the user the result before the agent gets it; true to share it.
/// No answer (or no way to ask) keeps it: the agent gets only the structure.
pub(crate) fn review(edir: &Path, rid: &str, text: &str, lang: &str, plots: usize) -> bool {
    let request = obj(vec![("text", text.into()), ("lang", lang.into()), ("plots", (plots as f64).into())]);
    ask_user(edir, rid, "review", request).unwrap_or(false)
}

pub(crate) const APPROVAL_SECS: u64 = 300;

/// Restricted output: whether it worked, the error's first line, how many warnings,
/// and the shape of the session's objects. No printed output, no values, no plots.
fn restricted_report(sdir: &Path, since: SystemTime, output: &str, result: &Value) -> String {
    let mut out = Vec::new();
    let printed = output.lines().count();
    out.push(trf!("[corral] restricted output: the agent doesn't see values ({printed} lines printed in the user's console)",
                  "[corral] salida restringida: el agente no ve valores ({printed} líneas impresas en la consola del usuario)"));
    if result.get("status").str() == Some("error") {
        let first = result.get("error").str().unwrap_or("").lines().next().unwrap_or("").to_string();
        let first: String = first.chars().take(200).collect();
        out.push(trf!("[corral] error: {first}", "[corral] error: {first}"));
    }
    let warnings = result.get("warnings").arr().len();
    if warnings > 0 {
        out.push(trf!("[corral] {warnings} warning(s), not shown", "[corral] {warnings} advertencia(s), sin mostrar"));
    }
    // The session describes its objects right after the command; give it a moment.
    let vars_file = sdir.join("vars.json");
    let end = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < end {
        let fresh = std::fs::metadata(&vars_file).and_then(|m| m.modified()).is_ok_and(|t| t >= since);
        if fresh {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let vars = env::read_json(&vars_file);
    let shapes: Vec<String> = vars.get("vars").arr().iter().take(40).map(|v| {
        let (name, kind, class) = (v.get("name").str().unwrap_or("?"), v.get("kind").str().unwrap_or(""), v.get("class").str().unwrap_or(""));
        // Only dimensions and signatures: a value's preview can be the data itself.
        match kind {
            "data" | "function" => format!("{name} ({class}, {})", v.get("preview").str().unwrap_or("")),
            _ => format!("{name} ({class})"),
        }
    }).collect();
    if !shapes.is_empty() {
        out.push(trf!("[corral] objects: {}", "[corral] objetos: {}", shapes.join("; ")));
    }
    out.join("\n")
}

/// Requests and their results older than a day go away; the audit log keeps the
/// record. `last-plots.json` stays: `--replace` reads it.
fn remove_old_requests(edir: &Path) {
    for ext in ["R", "py", "out", "deadline", "decision", "shown", "waiting"] {
        env::remove_old(edir, ext, 86400);
    }
    let keep = edir.join("last-plots.json");
    for p in std::fs::read_dir(edir).into_iter().flatten().flatten().map(|e| e.path()) {
        let old = p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() > 86400);
        if old && p != keep && p.extension().is_some_and(|x| x == "json") {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// Ask the user before the request runs, and do what they answer: go on when they say
/// yes (and keep what it allows for the session), or record the refusal and exit 3.
#[allow(clippy::too_many_arguments)]
fn decide(o: &mut Opts, edir: &Path, rid: &str, code: &str, access: &str, output_mode: &str, why: &[String], offer: &Offer) {
    match approve(edir, rid, code, asked_lang(o), output_mode, why, offer, o.purpose.as_deref()) {
        Ok(Approval::Run) => {}
        Ok(Approval::RunForSession) => match offer.allow(o.session_started) {
            // The request runs either way (the user said yes); only a saved grant is recorded.
            Ok(lasts) => {
                o.granted.extend(offer.named());
                o.lasts |= lasts;
            }
            Err(e) => env::notify(tr("Not allowed for the session", "No se autorizó para la sesión"),
                                  &trf!("This request runs, but I couldn't save the permission ({e}): the next one asks again.",
                                        "Esta petición corre, pero no pude guardar la autorización ({e}): la próxima vuelve a preguntar.")),
        },
        Ok(Approval::Refused(note)) => {
            let mut entry = audit_entry(o, code, access, output_mode, "refused");
            if let Some(n) = &note {
                entry.set("note", n.as_str().into());
            }
            audit::record(entry);
            match &note {
                // Their own words: what to change, so the next request takes another way.
                Some(n) => {
                    println!("{}", tr("[corral] the user refused this request: nothing ran. They said why; take it into account and don't run this code again:",
                                      "[corral] el usuario rechazó esta petición: no se ejecutó nada. Dijo por qué; tenlo en cuenta y no vuelvas a ejecutar este código:"));
                    println!("[corral] \"{n}\"");
                }
                None => println!("{}", tr("[corral] the user refused this request: nothing ran. Don't run it again unless they ask for it.",
                                          "[corral] el usuario rechazó esta petición: no se ejecutó nada. No la repitas salvo que te lo pida.")),
            }
            std::process::exit(3);
        }
        Err(e) => {
            audit::record(audit_entry(o, code, access, output_mode, "not approved"));
            println!("[corral] {e}");
            std::process::exit(3);
        }
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut o = parse(args);
    let ws = env::current_workspace();
    // SQL runs in the console in view, R or Python, as a corral_sql() call; code that comes
    // without its language runs there too. What herdr said of the panes then is what the
    // request goes by: one that didn't answer runs nothing, in either language.
    o.sql = o.lang == "sql";
    let looked = (o.sql || o.lang.is_empty()).then(|| herdr::panes(ws.as_deref()));
    if let Some(panes) = &looked {
        o.lang = console::lang_here(ws.as_deref(), panes).into();
    }
    if o.check {
        let (pane, s) = console::session(&o.lang, ws.as_deref()).unwrap_or_else(|e| fail(1, &e));
        let panes = herdr::panes(ws.as_deref()).unwrap_or_default();
        let version = s.get(if o.lang == "python" { "python_version" } else { "r_version" }).clone();
        println!("{}", obj(vec![("console", pane.into()), ("lang", o.lang.as_str().into()), ("session", s.get("id").clone()),
                               ("version", version), ("cwd", s.get("cwd").clone()),
                               ("active", (env::active_lang(ws.as_deref(), &panes) == o.lang).into())]).to_json());
        return Ok(());
    }

    let code = if !o.code.is_empty() {
        o.code.join(" ")
    } else if let Some(f) = &o.file {
        std::fs::read_to_string(f).unwrap_or_else(|e| fail(1, &format!("{f}: {e}")))
    } else if !std::io::stdin().is_terminal() {
        let mut s = String::new();
        let _ = std::io::stdin().read_to_string(&mut s);
        s
    } else {
        fail(1, tr("pass the code as an argument, with --file or on stdin", "pasa el código como argumento, con --file o por stdin"))
    };
    if code.trim().is_empty() {
        fail(1, tr("no code to run", "no hay código que ejecutar"));
    }
    // What the balanced profile looks at: the code as the agent wrote it, SQL as SQL.
    let (written, written_lang) = (code.clone(), if o.sql { "sql".to_string() } else { o.lang.clone() });
    let code = if o.sql { console::sql_call(&o.lang, &code) } else { code };
    let access = access_mode();
    if access == "off" {
        audit::record(audit_entry(&o, &code, access, "-", "blocked"));
        println!("{}", tr("[corral] agents can't run code in the user's console (corral config agents off). Nothing ran; ask the user.",
                          "[corral] los agentes no pueden ejecutar código en la consola del usuario (corral config agents off). No se ejecutó nada; pregúntale al usuario."));
        std::process::exit(3);
    }

    // The console has to be there, running, and in view: the usual case needs nothing;
    // otherwise it is brought into view, or started, first.
    let panes = looked.unwrap_or_else(|| herdr::panes(ws.as_deref())).unwrap_or_else(|e| not_run(&o, &code, access, "-", "herdr not reachable", 1, &e));
    let current = env::active_lang(ws.as_deref(), &panes);
    let found = herdr::labeled(&panes, &console::label(&o.lang)).map(|t| herdr::pane_id(t).to_string());
    let pane = match found {
        Some(p) if o.lang == current && env::session_for(&p).is_some() => p,
        _ => console::ready(&o.lang).unwrap_or_else(|e| not_run(&o, &code, access, "-", "no console", 1, &e)),
    };
    let session = env::session_for(&pane).unwrap_or_else(|| {
        not_run(&o, &code, access, "-", "no console", 1, &console::session(&o.lang, ws.as_deref()).err()
            .unwrap_or_else(|| tr("the console does not have Corral active", "la consola no tiene Corral activo").into()))
    });
    let sdir = PathBuf::from(session.get("dir").str().unwrap_or(""));
    let sid = session.get("id").str().unwrap_or("").to_string();
    // From here every audit line names the session, a request that times out in the queue too.
    o.session = Some(sid.clone()).filter(|s| !s.is_empty());
    o.session_started = session.get("started").num();
    o.project = session.get("started_in").str().or(session.get("cwd").str())
        .map(|d| crate::audit::project_of(Path::new(d)));
    let edir = sdir.join("eval");
    std::fs::create_dir_all(&edir).map_err(|e| e.to_string())?;
    remove_old_requests(&edir);

    // Whether the session is sensitive, known before a request can time out in the queue,
    // so that its line says so and its copy keeps to the machine; read again below, once
    // it is this request's turn, in case it changed meanwhile.
    o.sensitive = crate::profile::session_rules(&sdir, &session).sensitive;

    // One request at a time per console: several agents queue instead of interleaving.
    let lock = File::create(edir.join(".lock")).map_err(|e| e.to_string())?;
    let queued = Instant::now();
    let give_up = queued + Duration::from_secs_f64(o.wait_idle + o.timeout);
    let mut told = false;
    // SAFETY: flock on a file we keep open; released when the process ends.
    while unsafe { flock(lock.as_raw_fd(), LOCK_EX | LOCK_NB) } != 0 {
        if Instant::now() > give_up {
            // The request ahead may have made the session sensitive while this one waited.
            o.sensitive |= crate::profile::session_rules(&sdir, &session).sensitive;
            if !told {
                eprintln!("{}", tr(console::MEANWHILE.0, console::MEANWHILE.1));
            }
            not_run(&o, &code, access, "-", "queue timeout", 2,
                    &trf!("nothing ran, its turn didn't come: {}", "no se ejecutó nada, no le tocó el turno: {}", console::busy_with(&o.lang, &edir)));
        }
        if !told && queued.elapsed() > console::TELL_AFTER {
            told = true;
            eprintln!("[corral] {}\n{}", trf!("waiting for its turn: {}", "esperando su turno: {}", console::busy_with(&o.lang, &edir)),
                      tr(console::MEANWHILE.0, console::MEANWHILE.1));
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    // The settings, the project's profile and the session's own mark, the stricter winning
    // (a sensitive session always asks and never gives full output): crate::profile.
    let rules = crate::profile::session_rules(&sdir, &session);
    o.sensitive = rules.sensitive;
    let (access, output_mode) = (rules.access, rules.output);
    let secs = now() as u64;
    let rid = format!("{:02}{:02}{:02}-{}", secs / 3600 % 24, secs / 60 % 60, secs % 60, env::random_hex(3));
    // balanced: only what is high risk waits for approval, with the reasons on the popup
    // and in the log; everyday steps are only noted. Not what the user allowed for the
    // rest of this session or for its project. Judged where the console is (a script it
    // runs, a file it changes) and since its session started (a file older than that was
    // there before).
    let cwd = crate::profile::live_cwd(&session).or_else(|| session.get("cwd").str().map(PathBuf::from));
    // The console's own functions, as it has them: a request that uses one is judged by
    // what it does.
    let functions = crate::risk::session_functions(&sdir);
    let place = crate::risk::Place { folder: cwd.as_deref(), since: o.session_started, functions: Some(&functions) };
    if let Some(dir) = cwd.as_deref() {
        o.code_outside = crate::risk::scripts_outside(&written, &written_lang, dir);
        // The code given with --file, when it is what runs (code given in the arguments
        // goes first).
        if let Some(f) = o.file.as_deref().filter(|_| o.code.is_empty()).and_then(|f| std::path::absolute(f).ok()) {
            if crate::risk::is_outside(&f, dir) {
                o.code_outside.insert(0, f.display().to_string());
            }
        }
    }
    // With `on` nothing asks, so all of it is only noted, for `corral audit --noted`.
    let judged = if access == "balanced" || access == "on" { crate::risk::reasons_in(&written, &written_lang, place) } else { Vec::new() };
    if access == "on" {
        o.noted = judged.iter().map(|r| r.text.clone()).collect();
    }
    // Whether it can write, for the places outside the project (crate::elsewhere). With `ask`
    // you read each request yourself and its code isn't judged: here it is, only for this.
    let mut writes = crate::elsewhere::may_write(&judged)
        || access == "ask" && crate::elsewhere::may_write(&crate::risk::reasons_in(&written, &written_lang, place));
    o.models = judged.iter().filter(|r| r.kind == "models").flat_map(|r| r.what.iter().cloned()).collect();
    let found = if access == "balanced" { judged } else { Vec::new() };
    // Where the console is now, for the names of what it allows.
    let runs = crate::profile::Runs::at(cwd.as_deref().unwrap_or(Path::new("")));
    let (risky, noted): (Vec<&crate::risk::Reason>, Vec<&crate::risk::Reason>) = found.iter().partition(|r| r.asks);
    // What you allowed stops asking; what is new still does, and the popup names only it.
    let allows = if risky.is_empty() { Vec::new() } else { crate::profile::session_allows_at(&sdir, &runs) };
    let (mut asking, mut applied): (Vec<crate::risk::Reason>, Vec<String>) = (Vec::new(), Vec::new());
    let loaded = if risky.is_empty() { Vec::new() } else { crate::risk::grants_in_functions(&allows, &sdir, &written_lang, cwd.as_deref()) };
    for r in &risky {
        let (left, used) = crate::risk::still_asks(r, &allows, &loaded);
        asking.extend(left);
        applied.extend(used);
    }
    if access == "balanced" {
        o.risk = Some(risky.iter().map(|r| r.text.clone()).collect());
        o.noted = noted.iter().map(|r| r.text.clone()).collect();
        o.allowed = applied;
    }
    let why: Vec<String> = asking.iter().map(|r| r.text.clone()).collect();
    // `a` only when all it asks about can be allowed: never for one that also deletes.
    let offer = Offer::of(&sdir, asking.iter().map(|r| (r, &runs)));
    if access == "ask" || !why.is_empty() {
        o.asked = true;
        o.why = why.clone();
        decide(&mut o, &edir, &rid, &code, access, output_mode, &why, &offer);
    }

    if let Err(e) = console::wait_for_prompt(&pane, o.wait_idle, &o.lang, Some(&edir)) {
        not_run(&o, &code, access, output_mode, "console busy", 2, &e);
    }
    // A cell of the user's that ran while this request waited can have changed the
    // console's functions (a source() of the project's helpers): the request is judged
    // again with them as they are now, and what asks now that didn't asks before it runs.
    if access == "balanced" {
        let now = crate::risk::session_functions(&sdir);
        if now != functions {
            let place = crate::risk::Place { functions: Some(&now), ..place };
            let mut asking: Vec<crate::risk::Reason> = Vec::new();
            let judged = crate::risk::reasons_in(&written, &written_lang, place);
            let allows = if judged.iter().any(|r| r.asks) { crate::profile::session_allows_at(&sdir, &runs) } else { Vec::new() };
            let loaded = crate::risk::grants_in_functions(&allows, &sdir, &written_lang, cwd.as_deref());
            writes |= crate::elsewhere::may_write(&judged);
            for r in judged.iter().filter(|r| r.asks) {
                // In the log as found, with what the session's grants let through.
                if let Some(risk) = o.risk.as_mut().filter(|risk| !risk.contains(&r.text)) {
                    risk.push(r.text.clone());
                }
                let (left, used) = crate::risk::still_asks(r, &allows, &loaded);
                asking.extend(left);
                for g in used {
                    if !o.allowed.contains(&g) {
                        o.allowed.push(g);
                    }
                }
            }
            asking.retain(|r| !o.why.contains(&r.text));
            if !asking.is_empty() {
                let why: Vec<String> = asking.iter().map(|r| r.text.clone()).collect();
                let offer = Offer::of(&sdir, asking.iter().map(|r| (r, &runs)));
                o.asked = true;
                o.why.extend(why.iter().cloned());
                decide(&mut o, &edir, &format!("{rid}b"), &code, access, output_mode, &why, &offer);
                if let Err(e) = console::wait_for_prompt(&pane, o.wait_idle, &o.lang, Some(&edir)) {
                    not_run(&o, &code, access, output_mode, "console busy", 2, &e);
                }
            }
        }
    }
    // The same in the other modes, only to know whether it writes.
    if access != "balanced" && !writes {
        let now = crate::risk::session_functions(&sdir);
        if now != functions {
            let place = crate::risk::Place { functions: Some(&now), ..place };
            writes = crate::elsewhere::may_write(&crate::risk::reasons_in(&written, &written_lang, place));
        }
    }
    let ext = if o.lang == "python" { "py" } else { "R" };
    let body = if code.ends_with('\n') { code.clone() } else { format!("{code}\n") };
    // Not written, it can't run: recorded like any request that didn't (with a grant saved
    // for the session, if the user gave one, so the log explains later writes).
    if let Err(e) = std::fs::write(edir.join(format!("{rid}.{ext}")), body) {
        not_run(&o, &code, access, output_mode, "couldn't write the request", 1, &e.to_string());
    }
    // The console echoes the code as the terminal draws it, and control or invisible
    // characters can hide part of it there: then it also prints it written out.
    let shown: Vec<(String, bool)> = code.lines().map(|l| crate::term::visible(l, false)).collect();
    if shown.iter().any(|(_, h)| *h) {
        let text: String = shown.iter().map(|(l, _)| format!("{l}\n")).collect();
        std::fs::write(edir.join(format!("{rid}.shown")), text).map_err(|e| e.to_string())?;
    }
    // The request before this one may have outlived its corral eval, and its witness may be
    // listing what it wrote right now: after that, none of it can look like this one's.
    let (_recording, alone) = take_recording(&edir);
    // The project's files as the request finds them, to tell what it wrote (crate::files):
    // listed before the deadline is set, so the time it takes isn't taken from the request's.
    let since = SystemTime::now();
    let listed = cwd.as_deref().map(|c| (c.to_path_buf(), crate::files::list_in_session(&sdir, o.session_started, c, crate::files::BUDGET)));
    // And the places outside it that the session or the code names, when it can write.
    let elsewhere = cwd.as_deref().filter(|_| writes).and_then(|c| crate::elsewhere::before(&sdir, o.session_started, &written, &written_lang, c));
    // If the console only gets to it after the agent gave up, it must not run.
    let deadline = now() + o.timeout;
    std::fs::write(edir.join(format!("{rid}.deadline")), format!("{deadline}")).map_err(|e| e.to_string())?;
    let run = Run { sdir: &sdir, edir: &edir, rid: &rid, session: &session, listed, elsewhere, since, alone, deadline };
    let before = plots_json(&sid, "state");
    let started = SystemTime::now();
    let call = if o.lang == "python" { format!("_corral_eval(\"{rid}\")") } else { format!(".corral_eval(\"{rid}\")") };
    // Whoever runs the agent can kill this process while the code goes on in the console:
    // a copy stays to record how it ended.
    let mut witness = crate::witness::stay(&lock, |gave_up| see_it_end(&mut o, &code, access, output_mode, &run, gave_up));
    let mut recorded = || witness.take().into_iter().for_each(crate::witness::Witness::recorded);
    if let Err(e) = herdr::send_text(&pane, &format!("{call}\r")) {
        recorded();
        not_run(&o, &code, access, output_mode, "couldn't type in the console", 1, &e);
    }

    // Wait for the outcome: often a few milliseconds, so look often at first.
    let result_file = edir.join(format!("{rid}.json"));
    let out_file = edir.join(format!("{rid}.out"));
    let start = Instant::now();
    let end = start + Duration::from_secs_f64(o.timeout);
    // If R or Python dies on the way (it crashed, or was killed), say so at once
    // instead of waiting out the timeout for an answer that will never come.
    let pid = session.get("pid").num().map(|p| p as i64);
    let (mut checked, mut ended) = (Instant::now(), false);
    // Where the session goes while this runs: the code may move it into a stricter project.
    let mut seen_cwd: Option<PathBuf> = None;
    while !result_file.exists() && Instant::now() < end {
        let waited = start.elapsed();
        std::thread::sleep(Duration::from_millis(if waited < Duration::from_secs(2) { 5 } else if waited < Duration::from_secs(15) { 25 } else { 100 }));
        if checked.elapsed() > Duration::from_millis(250) {
            checked = Instant::now();
            if let Some(cwd) = crate::profile::live_cwd(&session) {
                seen_cwd = Some(cwd);
            }
            if pid.is_some_and(|p| !env::pid_alive(p)) && !result_file.exists() {
                ended = true;
                break;
            }
        }
    }
    let output = std::fs::read(&out_file).map(|b| String::from_utf8_lossy(&b).to_string()).unwrap_or_default();
    // The rules again, where the code left the session (or was last seen): a request that
    // moved into a stricter project gets that project's output now, not the next time, and
    // the session keeps the mark. Approval can't be asked after the fact; what goes back can.
    let after = crate::profile::session_rules_seen(&sdir, &session, seen_cwd.as_deref());
    o.sensitive |= after.sensitive;
    let tightened = crate::profile::stricter_output(output_mode, after.output) != output_mode;
    let output_mode = crate::profile::stricter_output(output_mode, after.output);
    if tightened {
        println!("{}", trf!("[corral] this request moved the session into a project whose profile is {}: you get what that profile allows, and so will every request to this session from now on.",
                            "[corral] esta petición llevó la sesión a un proyecto con perfil {}: recibes lo que ese perfil permite, y así será en cada petición a esta sesión desde ahora.",
                            crate::profile::shown(after.profile)));
    }
    if ended {
        if output_mode == "full" && !output.trim().is_empty() {
            println!("{}", clip_output(output.trim_end(), o.max_chars, Some(&out_file)));
        }
        let mut e = audit_entry(&o, &code, access, output_mode, "ran");
        e.set("status", "console ended".into());
        e.set("request", rid.as_str().into());
        audit::record(e);
        recorded();
        let lang = console::lang_name(&o.lang);
        let next = if env::config().get("checkpoints").str() == Some("off") {
            tr("its objects are gone, and the next request starts a new session", "sus objetos se perdieron, y la próxima petición abre una sesión nueva")
        } else {
            tr("the next session gets back the objects from its last checkpoint, not what this request changed",
               "la próxima sesión recupera los objetos de su último respaldo, no lo que cambió esta petición")
        };
        println!("\n{}", trf!("[corral] the {lang} console ended while running this (it crashed or was stopped); {next}",
                                "[corral] la consola de {lang} terminó mientras corría esto (se cayó o la detuvieron); {next}"));
        std::process::exit(1);
    }
    if !result_file.exists() {
        if output_mode == "full" {
            println!("{}", clip_output(&output, o.max_chars, Some(&out_file)));
        }
        let mut e = audit_entry(&o, &code, access, output_mode, "ran");
        e.set("status", "timeout".into());
        e.set("request", rid.as_str().into());
        audit::record(e);
        // It goes on in the console: its witness adds how it ended, in a line of its own.
        witness.take().into_iter().for_each(crate::witness::Witness::gave_up);
        let secs = o.timeout;
        if output_mode == "full" {
            let file = out_file.display();
            println!("\n{}", trf!("[corral] still running after {secs:.0} s; the full output will be in {file}",
                                    "[corral] sigue corriendo después de {secs:.0} s; la salida completa quedará en {file}"));
        } else {
            // Restricted output: that file holds the values the agent must not get.
            println!("\n{}", trf!("[corral] still running after {secs:.0} s; the user sees its output in the console",
                                    "[corral] sigue corriendo después de {secs:.0} s; el usuario ve su salida en la consola"));
        }
        std::process::exit(2);
    }
    let result = std::fs::read_to_string(&result_file).ok().and_then(|t| json::parse(&t).ok()).unwrap_or(Value::obj());
    let sql = sql_results(&result);
    // The project's files as the request left them, listed and hashed now: a review popup
    // can wait minutes for the user, and what they save meanwhile isn't the request's.
    let files = if result.get("status").str() == Some("expired") { Vec::new() } else { run.files() };
    let full_text = {
        let mut text = clip_output(output.trim_end(), o.max_chars, (output_mode == "full").then_some(out_file.as_path()));
        // R gives its warnings after the request, outside its output; Python shows them in
        // it, so there they would come twice.
        let after_output = if o.lang == "python" { &[][..] } else { result.get("warnings").arr() };
        for w in after_output {
            if let Some(w) = w.str() {
                text += &format!("\n{}", trf!("[corral] warning: {w}", "[corral] advertencia: {w}"));
            }
        }
        // Not cut with the output, and only in what the agent gets: your console shows
        // the query's rows as always.
        if !sql.is_empty() {
            text += &format!("\n{}", sql_lines(&sql));
        }
        text
    };
    let after = plots_json(&sid, "state");
    let new_plots = if after.is_null() {
        0
    } else {
        let (old, new) = (before.get("hsize").num().unwrap_or(0.0) as usize, after.get("hsize").num().unwrap_or(0.0) as usize);
        let changed = before.is_null() || before.get("upid") != after.get("upid");
        if new > old { new - old } else if changed && new > 0 { 1 } else { 0 }
    };
    // Whether the agent gets the result itself: always (full), never (structure), or
    // when the user says so after seeing it (review; nothing to see needs no question).
    // An SQL result's line is something to see, even when the code printed nothing: a
    // fingerprint can confirm a guessed value.
    let share = match output_mode {
        "structure" => false,
        "review" if !prints_something(&output, &code) && result.get("warnings").arr().is_empty() && new_plots == 0 && sql.is_empty() => true,
        "review" => review(&edir, &rid, &full_text, asked_lang(&o), new_plots),
        _ => true,
    };
    let restricted = !share;
    let shown = if restricted {
        let mut text = restricted_report(&sdir, started, &output, &result);
        if output_mode == "review" {
            text += &format!("\n{}", tr("[corral] the user kept this result to themselves; you got only its structure. Ask them what they found, or for what you need.",
                                         "[corral] el usuario se guardó este resultado; recibiste solo su estructura. Pregúntale qué encontró, o pídele lo que necesitas."));
        }
        text
    } else {
        full_text
    };
    println!("{shown}");
    let changes = data_changes(&result);
    let status = result.get("status").str().unwrap_or("ok").to_string();
    let mut entry = audit_entry(&o, &code, access, output_mode, "ran");
    entry.set("status", status.as_str().into());
    entry.set("request", rid.as_str().into());
    if let Some(changes) = &changes {
        entry.set("changes", changes.clone());
    }
    if status != "expired" {
        for (k, v) in files.into_iter().chain(runtime_facts(&result)) {
            entry.set(k, v);
        }
        for line in agent_notes(&o.noted, changes.as_ref(), &entry, restricted) {
            println!("{line}");
        }
    }
    entry.set("printed_chars", (output.chars().count() as f64).into());
    entry.set("returned_chars", (shown.chars().count() as f64).into());
    if output_mode == "review" {
        entry.set("shared", share.into());
    }
    // A fingerprint can confirm a guessed value, so it goes only where the values go.
    if share && !sql.is_empty() {
        entry.set("sql", sql_audit(&sql));
    }
    if result.get("status").str() == Some("expired") {
        audit::record(entry);
        recorded();
        println!("{}", tr("[corral] the request expired before it ran", "[corral] la petición venció antes de ejecutarse"));
        std::process::exit(2);
    }

    // New plots: saved as PNG for the agent, numbered as the user sees them
    // (with restricted output, only counted: the user sees them, the agent doesn't).
    let mut plots_shared = 0usize;
    if restricted && !after.is_null() {
        if new_plots > 0 {
            let n = new_plots;
            println!("{}", trf!("[corral] {n} new plot(s) for the user (ctrl+b f); not shared with the agent (restricted output)",
                                "[corral] {n} gráfico(s) nuevo(s) para el usuario (ctrl+b f); no se comparten con el agente (salida restringida)"));
        }
    } else if !after.is_null() {
        let old = before.get("hsize").num().unwrap_or(0.0) as usize;
        let new = after.get("hsize").num().unwrap_or(0.0) as usize;
        let changed = before.is_null() || before.get("upid") != after.get("upid");
        let indexes: Vec<usize> = if new > old { (old..new).collect() } else if changed && new > 0 { vec![new - 1] } else { Vec::new() };
        let mut current = plot_ids(&sid);
        let drawn: Vec<String> = indexes.iter().filter_map(|&i| current.get(i).cloned()).collect();
        let last_file = edir.join("last-plots.json");
        let mut removed = 0;
        if o.replace && !drawn.is_empty() {
            let previous: Vec<String> = env::read_json(&last_file).get("ids").arr().iter().filter_map(|v| v.str().map(String::from)).collect();
            let mut gone = Vec::new();
            for id in previous.iter().filter(|id| !drawn.contains(id)) {
                if let Some(k) = plot_ids(&sid).iter().position(|x| x == id) {
                    if plots_raw(&sid, "remove", &[("index", k.to_string())]).is_some() {
                        removed += 1;
                        gone.push(id.clone());
                    }
                }
            }
            if !gone.is_empty() {
                crate::mirador::forget_plots(&sid, &gone);
            }
            current = plot_ids(&sid);
        }
        if !drawn.is_empty() {
            env::write_json(&last_file, &obj(vec![("rid", rid.as_str().into()),
                                                  ("ids", Value::Arr(drawn.iter().map(|d| d.as_str().into()).collect()))]));
        }
        for id in &drawn {
            let number = current.iter().position(|x| x == id).map(|p| p + 1).unwrap_or(0);
            let png = edir.join(format!("{rid}-plot-{number}.png"));
            let params = [("id", id.clone()), ("width", "900".into()), ("height", "600".into()), ("renderer", "png".into())];
            if let Some((bytes, _)) = plots_raw(&sid, "plot", &params) {
                if std::fs::write(&png, bytes).is_ok() {
                    plots_shared += 1;
                    let shown = png.display();
                    println!("{}", trf!("[corral] plot {number} saved to {shown} (ctrl+b f to see it in herdr)",
                                        "[corral] gráfico {number} guardado en {shown} (ctrl+b f para verlo en herdr)"));
                }
            }
        }
        if removed > 0 {
            println!("{}", trf!("[corral] replaced {removed} plot(s) from the previous request; the user sees only the new version",
                                "[corral] reemplazó {removed} gráfico(s) de la petición anterior; el usuario ve solo la versión nueva"));
        }
    }
    entry.set("plots_shared", (plots_shared as f64).into());
    audit::record(entry);
    recorded();
    std::process::exit(if result.get("status").str() == Some("error") { 1 } else { 0 })
}

/// A request in the console, with what tells what it did once it ends.
struct Run<'a> {
    sdir: &'a Path,
    edir: &'a Path,
    rid: &'a str,
    session: &'a Value,
    /// The folder the console was in, and its files before the request.
    listed: Option<(PathBuf, Result<crate::files::Listing, String>)>,
    /// The same for the places outside the project, for a request that can write.
    elsewhere: Option<crate::elsewhere::Before>,
    /// When those were listed, and whether what the request before this one wrote was
    /// already listed by then.
    since: SystemTime,
    alone: bool,
    /// Until when the request could start.
    deadline: f64,
}

impl Run<'_> {
    fn file(&self, ext: &str) -> PathBuf {
        self.edir.join(format!("{}.{ext}", self.rid))
    }

    /// The files it wrote, changed or removed, as fields of its audit entry, with the
    /// requests of other consoles that could have written them too (`alongside`).
    fn files(&self) -> Vec<(&'static str, Value)> {
        let started = self.session.get("started").num();
        let mut facts = file_facts(self.sdir, started, self.listed.as_ref());
        if let Some(b) = &self.elsewhere {
            facts = with_elsewhere(facts, crate::elsewhere::changed(b, self.sdir, started));
        }
        if let Some((_, files)) = facts.iter().find(|(k, _)| *k == "files") {
            // A folder outside the project can be any other project's too.
            let outside = files.arr().iter().any(|f| f.get("path").str().is_some_and(|p| p.starts_with('/')));
            let root = self.listed.as_ref().map(|(d, _)| d.as_path()).filter(|_| !outside);
            let mut others = alongside(self.sdir.parent().unwrap_or(self.sdir), Some(self.sdir), root, self.since);
            others.extend(crate::jobs::alongside(None, root, self.since));
            if !self.alone {
                others.extend(request_before(self.edir, self.rid));
            }
            if !others.is_empty() {
                facts.push(("alongside", Value::Arr(others.into_iter().map(Value::from).collect())));
            }
        }
        facts
    }
}

/// The requests of the consoles in `sessions`, but the one in `mine`, that were running at
/// some moment since `since`, by their ids: what changed in the files meanwhile can be
/// theirs. Only the consoles in `root`'s project, or in a folder that holds it or that it
/// holds; without `root`, every one.
pub(crate) fn alongside(sessions: &Path, mine: Option<&Path>, root: Option<&Path>, since: SystemTime) -> Vec<String> {
    // Files' times come from a clock up to 10 ms behind.
    let since = since - Duration::from_millis(10);
    let time = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    let mut out = Vec::new();
    for other in std::fs::read_dir(sessions).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| Some(p.as_path()) != mine) {
        let meta = env::read_json(&other.join("meta.json"));
        let near = |k: &str| meta.get(k).str().map(Path::new).is_some_and(|d| root.is_none_or(|r| d.starts_with(r) || r.starts_with(d)));
        if !near("cwd") && !near("started_in") {
            continue;
        }
        let alive = meta.get("pid").num().is_some_and(|p| env::pid_alive(p as i64));
        for asked in std::fs::read_dir(other.join("eval")).into_iter().flatten().flatten().map(|e| e.path()) {
            // One the console never started has no output file.
            if asked.extension().is_none_or(|x| x != "deadline") || !asked.with_extension("out").exists() {
                continue;
            }
            let ended = match time(&asked.with_extension("json")) {
                None if alive => None,
                None => time(&asked.with_extension("out")),
                t => t,
            };
            if ended.is_none_or(|t| t >= since) {
                out.extend(asked.file_stem().map(|n| n.to_string_lossy().into_owned()));
            }
        }
    }
    out.sort();
    out
}

/// The lock a request holds from before its files are listed until its end is in the log,
/// its witness after its `corral eval`: taken once the one before lets it go. That takes a
/// moment, so one that is held longer isn't waited for; whether it was taken says if the
/// files of the one before can still look like this one's.
fn take_recording(edir: &Path) -> (Option<File>, bool) {
    let Ok(lock) = File::create(edir.join(".recording")) else { return (None, false) };
    let end = Instant::now() + Duration::from_secs(2);
    // SAFETY: flock on a file this process keeps open until it ends.
    while unsafe { flock(lock.as_raw_fd(), LOCK_EX | LOCK_NB) } != 0 {
        if Instant::now() > end {
            return (Some(lock), false);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    (Some(lock), true)
}

/// The request this console had before `rid`, if any.
fn request_before(edir: &Path, rid: &str) -> Option<String> {
    std::fs::read_dir(edir).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "deadline") && p.file_stem().is_some_and(|n| n != rid))
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
        .and_then(|p| p.file_stem().map(|n| n.to_string_lossy().into_owned()))
}

/// How the log already has a request, by its last line there: None when it has none.
fn status_in(log: &str, sid: Option<&str>, rid: &str) -> Option<String> {
    log.lines().rev().filter(|l| l.contains(rid)).filter_map(|l| json::parse(l).ok())
        .find(|e| e.get("request").str() == Some(rid) && e.get("session").str() == sid)
        .map(|e| e.get("status").str().unwrap_or("").to_string())
}

/// What a request's witness does (crate::witness) once its `corral eval` is gone: wait for
/// the code to end, however long it takes, and put in the log what the request's own line
/// would have had. `gave_up`: that line is already there, as a timeout; a `corral eval` that
/// was killed left none, so it's written first. The end goes in a line of its own
/// (`ended`), which crate::audit::joined reads with the request's.
fn see_it_end(o: &mut Opts, code: &str, access: &str, output_mode: &'static str, run: &Run, gave_up: bool) {
    let (result_file, out_file) = (run.file("json"), run.file("out"));
    let pid = run.session.get("pid").num().map(|p| p as i64);
    let line = |o: &Opts, output: &str| {
        let mut e = audit_entry(o, code, access, output, "ran");
        e.set("request", run.rid.into());
        e
    };
    // Killed right after it wrote its line, and before it could say so: the line is there.
    let there = if gave_up { None } else { status_in(&crate::turn::tail(&audit::file(), 4 << 20), o.session.as_deref(), run.rid) };
    if there.as_deref().is_some_and(|s| s != "timeout") {
        return;
    }
    let (mut told, mut seen_cwd, mut checked) = (gave_up || there.is_some(), None, None::<Instant>);
    // With its result already there, it may have reached the agent before corral eval ended.
    let unread = !result_file.exists();
    let start = Instant::now();
    let ended_as = loop {
        if result_file.exists() {
            break None;
        }
        if checked.is_none_or(|c| c.elapsed() > Duration::from_millis(250)) {
            checked = Some(Instant::now());
            seen_cwd = crate::profile::live_cwd(run.session).or(seen_cwd);
            if pid.is_some_and(|p| !env::pid_alive(p)) && !result_file.exists() {
                break Some("console ended");
            }
            // It didn't start before its deadline, so it never will: the console drops it.
            if now() > run.deadline + 5.0 && !out_file.exists() && !result_file.exists() {
                break Some("expired");
            }
        }
        if !told {
            let mut e = line(o, output_mode);
            e.set("status", "timeout".into());
            e.set("waiter", "gone".into());
            audit::record(e);
            told = true;
        }
        std::thread::sleep(Duration::from_millis(if start.elapsed() < Duration::from_secs(15) { 25 } else { 100 }));
    };
    // Corral's state was removed meanwhile (uninstalled): nothing is left to write it in.
    if !env::state_dir().is_dir() {
        return;
    }
    let after = crate::profile::session_rules_seen(run.sdir, run.session, seen_cwd.as_deref());
    o.sensitive |= after.sensitive;
    let whole = line(o, crate::profile::stricter_output(output_mode, after.output));
    let mut e = if told { end_line(&whole) } else { whole };
    let result = std::fs::read_to_string(&result_file).ok().and_then(|t| json::parse(&t).ok()).unwrap_or(Value::obj());
    let status = ended_as.unwrap_or_else(|| result.get("status").str().unwrap_or("ok"));
    e.set("status", status.into());
    if status != "expired" {
        if let Some(changes) = data_changes(&result) {
            e.set("changes", changes);
        }
        for (k, v) in run.files().into_iter().chain(runtime_facts(&result)) {
            e.set(k, v);
        }
        let printed = std::fs::read(&out_file).map(|b| String::from_utf8_lossy(&b).chars().count()).unwrap_or(0);
        e.set("printed_chars", (printed as f64).into());
        if !gave_up && unread {
            e.set("returned_chars", 0.0.into());
        }
    }
    audit::record(e);
}

/// The line of a request's end, from the line the request has: whose it is and under which
/// rules, not its code again.
pub(crate) fn end_line(whole: &Value) -> Value {
    let mut e = obj(vec![("decision", "ended".into())]);
    for k in ["lang", "console", "agent_pane", "workspace", "access", "output", "session", "session_started", "project", "sensitive", "request"] {
        if !whole.get(k).is_null() {
            e.set(k, whole.get(k).clone());
        }
    }
    e
}

/// What the agent hears after its request, besides its output: what Corral noted for the
/// user's review (files written, rows dropped, a model fitted), how the tables that were
/// there before changed shape, the project's files it wrote, what a `corral run` asked
/// databases, and random numbers drawn with no seed set. It would otherwise reach the user only in the audit log, and the agent's
/// summary would depend on its remembering each one. Only names, shapes and sizes, never
/// values, so restricted output gets it too.
/// `restricted`: the agent doesn't get the result's values, so not the checks' messages either.
pub(crate) fn agent_notes(noted: &[String], changes: Option<&Value>, entry: &Value, restricted: bool) -> Vec<String> {
    let mut out: Vec<String> = noted.iter()
        .map(|n| trf!("[corral] noted for the user's review: {n}", "[corral] anotado para la revisión del usuario: {n}"))
        .collect();
    if let Some(c) = changes {
        out.extend(audit::changes_for_agent(c).into_iter().map(|l| trf!("[corral] data: {l}", "[corral] datos: {l}")));
    }
    out.extend(audit::file_lines(entry).into_iter().map(|l| trf!("[corral] file: {l}", "[corral] archivo: {l}")));
    out.extend(crate::queries::lines(entry).into_iter().map(|l| trf!("[corral] database: {l}", "[corral] base de datos: {l}")));
    out.extend(audit::checks_for_agent(entry, restricted));
    if entry.get("random").str() == Some("unseeded") {
        out.push(tr("[corral] it drew random numbers with no seed set in this session: its result won't come out the same when run again",
                    "[corral] usó números aleatorios sin una semilla fijada en esta sesión: su resultado no saldrá igual al correrlo de nuevo").into());
    }
    out
}

/// The project's files the request wrote, changed or removed (crate::files), as fields of
/// its audit entry: `files` and the `folder` they are in, `files_more` past the first 50; or
/// `files_unmeasured` with why they couldn't be listed, so that it never reads as nothing:
/// "partial" when some folders in it couldn't be read, with how many (`folders_unread`,
/// not their names); "slow" when listing it took longer than files::BUDGET, in this request
/// or in one of the session's (`sdir`, started at `started`) in the last files::SLOW_FOR. `listed`: the folder and
/// its listing before the request; it is listed again here.
fn file_facts(sdir: &Path, started: Option<f64>, listed: Option<&(PathBuf, Result<crate::files::Listing, String>)>) -> Vec<(&'static str, Value)> {
    file_facts_in(sdir, started, listed, crate::files::BUDGET)
}

/// file_facts, with how long listing the folder again may take.
pub(crate) fn file_facts_in(sdir: &Path, started: Option<f64>, listed: Option<&(PathBuf, Result<crate::files::Listing, String>)>, budget: Duration) -> Vec<(&'static str, Value)> {
    let Some((root, before)) = listed else { return Vec::new() };
    let mut out = Vec::new();
    let measured = before.as_ref().map_err(String::clone).and_then(|b| {
        crate::files::list_in_session(sdir, started, root, budget).map(|a| (crate::files::changes(root, b, &a), crate::files::unread(b, &a)))
    });
    match measured {
        Ok(((items, more), unread)) => {
            if !items.is_empty() {
                out.push(("folder", root.to_string_lossy().as_ref().into()));
                out.push(("files", Value::Arr(items)));
            }
            if more > 0 {
                out.push(("files_more", (more as f64).into()));
            }
            if unread > 0 {
                out.push(("files_unmeasured", "partial".into()));
                out.push(("folders_unread", (unread as f64).into()));
            }
        }
        Err(why) => out.push(("files_unmeasured", why.into())),
    }
    out
}

/// file_facts, with what changed outside the project (crate::elsewhere): in the same
/// `files`, after the project's and each by its whole path, which is how the log tells them
/// apart; `outside_more`, how many more than the ones listed; `outside_unread`, how many of
/// those places or folders couldn't be read in time.
pub(crate) fn with_elsewhere(mut facts: Vec<(&'static str, Value)>, found: crate::elsewhere::Changed) -> Vec<(&'static str, Value)> {
    if !found.items.is_empty() {
        match facts.iter_mut().find(|(k, _)| *k == "files") {
            Some((_, Value::Arr(items))) => items.extend(found.items),
            _ => facts.push(("files", Value::Arr(found.items))),
        }
    }
    if found.more > 0 {
        facts.push(("outside_more", (found.more as f64).into()));
    }
    if found.unread > 0 {
        facts.push(("outside_unread", (found.unread as f64).into()));
    }
    facts
}

/// What the session measured while the request ran, checked again here since the file
/// comes from the session: the checks it ran, its warnings (at most 20, each up to 300 characters), whether
/// it drew random numbers with a seed set in the session or without one ("seeded",
/// "unseeded"), and the packages it saw loaded for the first time, with their versions
/// (and R's or Python's own, the first time), as "name version".
pub(crate) fn runtime_facts(result: &Value) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    let clip = |s: &str, n: usize| -> String {
        let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if one.chars().count() > n { one.chars().take(n - 1).collect::<String>() + "…" } else { one }
    };
    let warnings: Vec<Value> = result.get("warnings").arr().iter().filter_map(|w| w.str()).filter(|w| !w.trim().is_empty())
        .take(20).map(|w| clip(w, 300).into()).collect();
    if !warnings.is_empty() {
        out.push(("warnings", Value::Arr(warnings)));
    }
    if let Some(r @ ("seeded" | "unseeded")) = result.get("random").str() {
        out.push(("random", r.into()));
    }
    let (names, versions) = (result.get("loaded").get("name").arr(), result.get("loaded").get("version").arr());
    let fine = |s: &str, n: usize| !s.is_empty() && s.chars().count() <= n
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | ' '));
    if names.len() == versions.len() {
        let loaded: Vec<Value> = names.iter().zip(versions).take(500).filter_map(|(n, v)| {
            let (n, v) = (n.str()?, v.str()?);
            (fine(n, 100) && !n.contains(' ') && fine(v, 40)).then(|| format!("{n} {v}").into())
        }).collect();
        if !loaded.is_empty() {
            out.push(("loaded", Value::Arr(loaded)));
        }
    }
    // The checks it ran (stopifnot in R, assert in Python), in order: each one's label,
    // whether it held and, in R, what it said when it didn't. The session lists the first
    // 100 and the last that failed after them, and counts the rest (`checks_more`).
    let (labels, held, why) = (result.get("checks").get("label").arr(), result.get("checks").get("ok").arr(), result.get("checks").get("why").arr());
    if labels.len() == held.len() && (why.is_empty() || why.len() == labels.len()) {
        let checks: Vec<Value> = labels.iter().zip(held).enumerate().take(101).filter_map(|(i, (l, h))| {
            let ok = match h { Value::Bool(b) => *b, _ => return None };
            let label = l.str().filter(|l| !l.trim().is_empty())?;
            let mut c = obj(vec![("check", clip(label, 300).into()), ("ok", ok.into())]);
            if let Some(w) = why.get(i).and_then(|w| w.str()).filter(|w| !ok && !w.trim().is_empty()) {
                c.set("why", clip(w, 300).into());
            }
            Some(c)
        }).collect();
        if !checks.is_empty() {
            out.push(("checks", Value::Arr(checks)));
            let more = result.get("checks").get("more");
            let count = |k: &str| more.get(k).num().filter(|n| n.is_finite() && *n >= 0.0).map(f64::trunc).unwrap_or(0.0);
            if count("held") + count("failed") > 0.0 {
                out.push(("checks_more", obj(vec![("held", count("held").into()), ("failed", count("failed").into())])));
            }
        }
    }
    out
}

/// What the request changed in the data, as the console measured it (frame_shapes in
/// corral.R and corral_py.py), in columns: each data frame, matrix or table whose rows
/// or columns changed, that appeared or went away, or that was replaced in the same
/// shape. Kept in the audit log one object per change ({name, before, after}, each shape
/// [rows, columns] or null), checked again here since the file comes from the session:
/// a name of at most 200 characters and whole numbers, or nothing; at most 50.
fn data_changes(result: &Value) -> Option<Value> {
    let c = result.get("changes");
    let names = c.get("name").arr();
    let col = |k: &str| c.get(k).arr();
    let (rb, cb, ra, ca) = (col("rows_before"), col("cols_before"), col("rows_after"), col("cols_after"));
    if [rb.len(), cb.len(), ra.len(), ca.len()].iter().any(|&l| l != names.len()) {
        return None;
    }
    let whole = |v: &Value| v.num().filter(|x| x.is_finite() && *x >= 0.0 && x.fract() == 0.0);
    let shape = |r: &Value, k: &Value| -> Option<Value> {
        match (r.is_null(), k.is_null()) {
            (true, true) => Some(Value::Null),
            (false, false) => Some(Value::Arr(vec![whole(r)?.into(), whole(k)?.into()])),
            _ => None,
        }
    };
    let items: Vec<Value> = names.iter().enumerate().take(50).filter_map(|(i, n)| {
        let name = n.str().filter(|n| !n.is_empty() && n.chars().count() <= 200)?;
        let (before, after) = (shape(&rb[i], &cb[i])?, shape(&ra[i], &ca[i])?);
        (!before.is_null() || !after.is_null()).then(|| obj(vec![("name", name.into()), ("before", before), ("after", after)]))
    }).collect();
    (!items.is_empty()).then_some(Value::Arr(items))
}

/// An SQL result of the request, as the console noted it for the agent (sql_note in
/// corral.R and corral_py.py): its columns with the types a next query sees in the
/// session, and a fingerprint of its rows that doesn't depend on their order.
struct SqlResult {
    name: String,
    rows: u64,
    columns: Vec<(String, String)>,
    fingerprint: String,
}

/// The SQL results in the request's outcome, checked again here since the file comes
/// from the session: a name of at most 200 characters, a whole number of rows, a name
/// and a type for each column, and 16 hex digits; at most 20.
fn sql_results(result: &Value) -> Vec<SqlResult> {
    result.get("sql").arr().iter().take(20).filter_map(|r| {
        let name = r.get("name").str().filter(|n| !n.is_empty() && n.chars().count() <= 200)?;
        let rows = r.get("rows").num().filter(|x| x.is_finite() && *x >= 0.0 && x.fract() == 0.0)?;
        let fingerprint = r.get("fingerprint").str().filter(|f| f.len() == 16 && f.chars().all(|c| c.is_ascii_hexdigit()))?;
        let (names, types) = (r.get("columns").arr(), r.get("types").arr());
        if names.len() != types.len() {
            return None;
        }
        let columns = names.iter().zip(types).map(|(n, t)| Some((n.str()?.to_string(), t.str()?.to_string()))).collect::<Option<Vec<_>>>()?;
        Some(SqlResult { name: name.to_string(), rows: rows as u64, columns, fingerprint: fingerprint.to_string() })
    }).collect()
}

/// What the agent reads about each SQL result after the output: a line with its size,
/// its columns and their types (the first 30, a long type cut), and its fingerprint.
fn sql_lines(results: &[SqlResult]) -> String {
    results.iter().map(|r| {
        let n = r.columns.len();
        let mut cols = r.columns.iter().take(30).map(|(c, t)| {
            let t = if t.chars().count() > 40 { t.chars().take(39).collect::<String>() + "…" } else { t.clone() };
            crate::term::visible(&format!("{c} {t}"), true).0
        }).collect::<Vec<_>>().join(", ");
        if n > 30 {
            cols += &trf!(", … and {} more", ", … y {} más", n - 30);
        }
        let (name, fp) = (crate::term::visible(&r.name, true).0, &r.fingerprint);
        let rows = crate::i18n::thousands(r.rows);
        let rw = if r.rows == 1 { tr("row", "fila") } else { tr("rows", "filas") };
        let cw = if n == 1 { tr("column", "columna") } else { tr("columns", "columnas") };
        trf!("[corral] {name}: {rows} {rw} × {n} {cw} ({cols}); fingerprint {fp}",
             "[corral] {name}: {rows} {rw} × {n} {cw} ({cols}); huella {fp}")
    }).collect::<Vec<_>>().join("\n")
}

/// The SQL results as the audit log keeps them, for a check that runs the query again:
/// name, rows, columns and fingerprint.
fn sql_audit(results: &[SqlResult]) -> Value {
    Value::Arr(results.iter().map(|r| obj(vec![
        ("name", r.name.as_str().into()),
        ("rows", (r.rows as f64).into()),
        ("columns", (r.columns.len() as f64).into()),
        ("fingerprint", r.fingerprint.as_str().into()),
    ])).collect())
}

    /// A request is in the log by its own line, not another session's with the same id nor
    /// one that only mentions it; the last one says how it is.
    #[test]
    fn a_request_already_in_the_log_is_found() {
        let log = [r#"{"decision":"ran","session":"s1","request":"1-a","status":"timeout"}"#,
                   r#"{"decision":"ran","session":"s2","request":"1-a","status":"ok"}"#,
                   r#"{"decision":"ran","session":"s1","request":"2-b","status":"error","alongside":["3-c"]}"#].join("\n");
        assert_eq!(status_in(&log, Some("s1"), "1-a").as_deref(), Some("timeout"));
        assert_eq!(status_in(&log, Some("s1"), "2-b").as_deref(), Some("error"));
        assert_eq!(status_in(&log, Some("s1"), "3-c"), None);
    }

    /// Only requests of other consoles in the project that were running then can have
    /// written the same files: not one that had ended, one the console never started, nor
    /// another project's, unless a file is outside the project.
    #[test]
    fn other_consoles_requests_at_the_same_time_are_found() {
        let base = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-alongside-{}", std::process::id())));
        let session = |id: &str, cwd: &str, pid: u32| {
            std::fs::create_dir_all(base.0.join(id).join("eval")).unwrap();
            std::fs::write(base.0.join(id).join("meta.json"), format!(r#"{{"pid":{pid},"cwd":"{cwd}"}}"#)).unwrap();
        };
        let at = |secs: u64| SystemTime::now() - Duration::from_secs(secs);
        let file = |id: &str, name: &str, when: SystemTime| {
            let f = File::create(base.0.join(id).join("eval").join(name)).unwrap();
            f.set_modified(when).unwrap();
        };
        let me = std::process::id();
        session("mine", "/p", me);
        session("python", "/p/sub", me);
        session("gone", "/p", 0);
        session("far", "/q", me);
        for f in ["deadline", "out"] {
            file("mine", &format!("mine.{f}"), at(60));
            file("python", &format!("before.{f}"), at(300));
            file("python", &format!("during.{f}"), at(40));
            file("python", &format!("running.{f}"), at(90));
            file("gone", &format!("died.{f}"), at(200));
            file("far", &format!("far.{f}"), at(30));
        }
        file("python", "before.json", at(120));
        file("python", "during.json", at(35));
        file("python", "never.deadline", at(20));
        let mine = base.0.join("mine");
        assert_eq!(alongside(&base.0, Some(&mine), Some(Path::new("/p")), at(60)), ["during", "running"]);
        assert_eq!(alongside(&base.0, Some(&mine), None, at(60)), ["during", "far", "running"]);
        assert_eq!(request_before(&base.0.join("python/eval"), "never").as_deref(), Some("during"));
        assert_eq!(request_before(&mine.join("eval"), "mine"), None);
    }

#[cfg(test)]
mod tests {
    /// A request in a sensitive session says so in the audit log, so the review of the
    /// agent's turn (crate::turn) never sends its code out; others carry no such field.
    #[test]
    fn a_sensitive_session_s_requests_say_so() {
        let mut o = super::parse(&["head(d)".to_string()]);
        assert!(super::audit_entry(&o, "head(d)", "balanced", "full", "ran").get("sensitive").is_null());
        o.sensitive = true;
        assert_eq!(super::audit_entry(&o, "head(d)", "ask", "none", "ran").get("sensitive"), &json::Value::Bool(true));
    }

    /// What a request changed in the data goes to the audit log as the console measured
    /// it, checked: names and two whole numbers per shape, or nothing; anything else is left out.
    #[test]
    fn data_changes_are_kept_only_when_well_formed() {
        let result = json::parse(r#"{"status":"ok","changes":{
            "name":       ["sales", "fit_data", "tmp", "bad", "", "neither", "neg", "half"],
            "rows_before":[10000,   null,       500,   1.5,   1,  null,      -1,    1],
            "cols_before":[8,       null,       3,     2,     2,  null,      2,     null],
            "rows_after": [9412,    12,         null,  1,     1,  null,      1,     1],
            "cols_after": [8,       4,          null,  2,     2,  null,      2,     1]}}"#).unwrap();
        let kept = data_changes(&result).unwrap();
        let names: Vec<&str> = kept.arr().iter().filter_map(|c| c.get("name").str()).collect();
        assert_eq!(names, ["sales", "fit_data", "tmp"]);
        assert_eq!(kept.arr()[0].get("after").arr()[0].num(), Some(9412.0));
        assert_eq!(kept.arr()[0].get("before").arr()[1].num(), Some(8.0));
        assert!(kept.arr()[1].get("before").is_null() && kept.arr()[2].get("after").is_null());
        // Columns of different lengths: nothing is kept.
        let uneven = json::parse(r#"{"changes":{"name":["a","b"],"rows_before":[1],"cols_before":[1,1],"rows_after":[1,1],"cols_after":[1,1]}}"#).unwrap();
        assert!(data_changes(&uneven).is_none());
        assert!(data_changes(&json::parse(r#"{"status":"ok"}"#).unwrap()).is_none());
        assert!(data_changes(&json::parse(r#"{"status":"ok","changes":null}"#).unwrap()).is_none());
    }

    /// The SQL results the console noted reach the agent as one line each, after the output:
    /// rows, columns with their types and the fingerprint, checked like the rest of the file.
    #[test]
    fn sql_results_reach_the_agent_checked() {
        let result = json::parse(r#"{"status":"ok","sql":[
            {"name":"by_region","rows":4,"columns":["region","total"],"types":["VARCHAR","DOUBLE"],"fingerprint":"bef52eeabc8a4d78"},
            {"name":"one","rows":1,"columns":["n"],"types":["BIGINT"],"fingerprint":"0000000000000000"},
            {"name":"short","rows":1,"columns":["n"],"types":["BIGINT"],"fingerprint":"0000"},
            {"name":"half","rows":1.5,"columns":["n"],"types":["BIGINT"],"fingerprint":"0000000000000000"},
            {"name":"uneven","rows":1,"columns":["a","b"],"types":["INTEGER"],"fingerprint":"0000000000000000"},
            {"name":"","rows":1,"columns":["n"],"types":["BIGINT"],"fingerprint":"0000000000000000"},
            {"name":"odd","rows":2500211,"columns":["a\u001b[31m","f"],"types":["INTEGER","ENUM('a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j')"],"fingerprint":"DCC1CCDE50C93FE3"}]}"#).unwrap();
        let sql = sql_results(&result);
        let names: Vec<&str> = sql.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["by_region", "one", "odd"]);
        let lines = sql_lines(&sql);
        let lines: Vec<&str> = lines.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("[corral] by_region: 4 ") && lines[0].contains("(region VARCHAR, total DOUBLE)")
                && lines[0].ends_with(" bef52eeabc8a4d78"), "{}", lines[0]);
        assert!(lines[1].contains(&format!("1 {} × 1 {} (n BIGINT)", super::tr("row", "fila"), super::tr("column", "columna"))), "{}", lines[1]);
        // A column's escape sequence is shown, not run, and a long type is cut.
        assert!(lines[2].contains(&crate::i18n::thousands(2500211)) && !lines[2].contains('\x1b') && lines[2].contains("f ENUM('a', 'b', 'c', 'd', 'e', 'f', 'g',…"), "{}", lines[2]);
        let many = json::parse(&format!(r#"{{"sql":[{{"name":"wide","rows":0,"columns":[{}],"types":[{}],"fingerprint":"0000000000000000"}}]}}"#,
            (0..45).map(|i| format!("\"c{i}\"")).collect::<Vec<_>>().join(","), vec!["\"INTEGER\""; 45].join(","))).unwrap();
        let wide = sql_lines(&sql_results(&many));
        assert!(wide.contains("c29 INTEGER") && !wide.contains("c30 ") && wide.contains("15"), "{wide}");
        // The audit log keeps the size and the fingerprint, not the columns.
        let kept = sql_audit(&sql);
        assert_eq!(kept.arr()[0].get("fingerprint").str(), Some("bef52eeabc8a4d78"));
        assert_eq!(kept.arr()[2].get("rows").num(), Some(2500211.0));
        assert_eq!(kept.arr()[2].get("columns").num(), Some(2.0));
        assert!(sql_results(&json::parse(r#"{"status":"ok"}"#).unwrap()).is_empty());
    }

    /// After its output the agent hears what Corral noted for the user's review, and which
    /// tables that were there before gained or lost rows or columns, or went away: not the
    /// ones it made, nor those it changed in the same shape.
    #[test]
    fn the_agent_hears_what_was_noted_and_how_tables_changed() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let result = json::parse(r#"{"status":"ok","changes":{
            "name":       ["sales", "fit_data", "same", "tmp"],
            "rows_before":[10000,   null,       5,      500],
            "cols_before":[8,       null,       2,      3],
            "rows_after": [6200,    12,         5,      null],
            "cols_after": [8,       4,          2,      null]}}"#).unwrap();
        let noted = vec!["drops, invents or samples data, which can bias the analysis: drop_na".to_string(),
                         "fits a model or runs a statistical test: lm".to_string()];
        let lines = agent_notes(&noted, data_changes(&result).as_ref(), &Value::obj(), false);
        assert_eq!(lines, [
            p("[corral] noted for the user's review: drops, invents or samples data, which can bias the analysis: drop_na",
              "[corral] anotado para la revisión del usuario: drops, invents or samples data, which can bias the analysis: drop_na"),
            p("[corral] noted for the user's review: fits a model or runs a statistical test: lm",
              "[corral] anotado para la revisión del usuario: fits a model or runs a statistical test: lm"),
            p("[corral] data: sales: 10,000 → 6,200 rows (-3,800)", "[corral] datos: sales: 10.000 → 6.200 filas (-3.800)"),
            p("[corral] data: tmp: removed (it was 500 × 3)", "[corral] datos: tmp: eliminado (era 500 × 3)"),
        ]);
        // Nothing noted and nothing changed: nothing more than the output.
        assert!(agent_notes(&[], None, &Value::obj(), false).is_empty());
        // The files it wrote and an unseeded draw, from its audit entry.
        let entry = json::parse(r#"{"files":[{"path":"out/t1.csv","change":"new","size":12345}],"random":"unseeded"}"#).unwrap();
        let lines = agent_notes(&[], None, &entry, false);
        assert_eq!(lines[0], p("[corral] file: out/t1.csv: new, 13 KB", "[corral] archivo: out/t1.csv: nuevo, 13 KB"));
        assert!(lines[1].contains(p("no seed set in this session", "sin una semilla fijada en esta sesión").as_str()), "{lines:?}");
        assert_eq!(lines.len(), 2);
    }

    /// What the session measured goes to the audit log checked: warnings clipped to one
    /// line, the random marks it knows, and packages as "name version" when well formed.
    #[test]
    fn runtime_facts_are_kept_only_when_well_formed() {
        let long = "x".repeat(400);
        let result = json::parse(&format!(r#"{{"warnings":["NAs introduced
by coercion", "", "{long}"],
            "random":"unseeded",
            "loaded":{{"name":["R","dplyr","bad name","x;rm"],"version":["4.6.1","1.1.4","1.0","1"]}}}}"#)).unwrap();
        let facts: std::collections::BTreeMap<&str, Value> = runtime_facts(&result).into_iter().collect();
        let warnings = facts["warnings"].arr();
        assert_eq!(warnings[0].str(), Some("NAs introduced by coercion"));
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[1].str().unwrap().chars().count(), 300);
        assert_eq!(facts["random"].str(), Some("unseeded"));
        let loaded: Vec<&str> = facts["loaded"].arr().iter().filter_map(|v| v.str()).collect();
        assert_eq!(loaded, ["R 4.6.1", "dplyr 1.1.4"]);
        let odd = json::parse(r#"{"random":"maybe","loaded":{"name":["a"],"version":[]}}"#).unwrap();
        assert!(runtime_facts(&odd).is_empty());
        // Checks: a label and true or false each, R's message on a failed one; anything else left out.
        let checks = json::parse(r#"{"checks":{"label":["three rows","x > 0","",  "odd"],
                                                "ok":   [true,        false,  true, "yes"],
                                                "why":  ["",          "x > 0 is not TRUE", "", ""]}}"#).unwrap();
        let facts: std::collections::BTreeMap<&str, Value> = runtime_facts(&checks).into_iter().collect();
        let kept = facts["checks"].arr();
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].get("check").str(), Some("three rows"));
        assert!(kept[0].get("why").is_null(), "a check that held has no message");
        assert_eq!(kept[1].get("why").str(), Some("x > 0 is not TRUE"));
        let uneven = json::parse(r#"{"checks":{"label":["a","b"],"ok":[true]}}"#).unwrap();
        assert!(runtime_facts(&uneven).is_empty());
        // Past the first 100, the session counts them; a count that isn't one is left out.
        let more = json::parse(r#"{"checks":{"label":["a"],"ok":[false],"more":{"held":150,"failed":-2}}}"#).unwrap();
        let facts: std::collections::BTreeMap<&str, Value> = runtime_facts(&more).into_iter().collect();
        assert_eq!(facts["checks_more"].get("held").num(), Some(150.0));
        assert_eq!(facts["checks_more"].get("failed").num(), Some(0.0));
    }

    /// What changed outside the project goes after its own files; past the ones listed, each
    /// has its own count.
    #[test]
    fn files_outside_the_project_join_its_own() {
        let found = |items: Vec<&str>, more, unread| crate::elsewhere::Changed { items: items.into_iter().map(Value::from).collect(), more, unread };
        let inside = || vec![("folder", Value::from("/p")), ("files", Value::Arr(vec!["a.csv".into()])), ("files_more", 2.0.into())];
        let got: std::collections::BTreeMap<&str, Value> = super::with_elsewhere(inside(), found(vec!["/s/b.csv"], 3, 1)).into_iter().collect();
        assert_eq!(got["files"], Value::Arr(vec!["a.csv".into(), "/s/b.csv".into()]));
        assert_eq!((got["files_more"].num(), got["outside_more"].num(), got["outside_unread"].num()), (Some(2.0), Some(3.0), Some(1.0)));
        assert_eq!(super::with_elsewhere(inside(), found(vec![], 0, 0)), inside());
        assert_eq!(super::with_elsewhere(Vec::new(), found(vec!["/s/b.csv"], 0, 0)), [("files", Value::Arr(vec!["/s/b.csv".into()]))]);
    }

    /// A project's folder and a session's folder for a test, empty.
    fn folders(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("corral-eval-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (proj, session) = (base.join("proj"), base.join("session"));
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&session).unwrap();
        (proj, session)
    }

    /// The project's files are measured when file_facts runs, right after the request's
    /// result is read: what the user saves later, while a review popup waits, isn't in it,
    /// and a file the request wrote keeps the hash of what it wrote.
    #[test]
    fn file_facts_hold_the_folder_as_the_request_left_it() {
        let (d, session) = folders("files");
        let listed = (d.clone(), crate::files::list(&d, crate::files::BUDGET));
        std::fs::write(d.join("t1.csv"), "abc").unwrap();
        let facts = file_facts(&session, None, Some(&listed));
        // The user saves meanwhile: the request's file again, and one of their own.
        std::fs::write(d.join("t1.csv"), "edited").unwrap();
        std::fs::write(d.join("mine.txt"), "x").unwrap();
        let mut entry = Value::obj();
        for (k, v) in facts {
            entry.set(k, v);
        }
        assert_eq!(entry.get("folder").str(), d.to_str());
        let files = entry.get("files").arr();
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(files[0].get("path").str(), Some("t1.csv"));
        // sha256("abc")
        assert_eq!(files[0].get("sha256").str(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        // No folder to list: nothing. A listing that failed: why, never nothing.
        assert!(file_facts(&session, None, None).is_empty());
        let failed = (d.clone(), Err("too many files".to_string()));
        assert_eq!(file_facts(&session, None, Some(&failed)), [("files_unmeasured", Value::from("too many files"))]);
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }

    /// A folder too slow to list, before the request or after it, says so; once the session
    /// found it slow, it isn't listed again for the session's requests in the next minute.
    #[test]
    fn a_folder_too_slow_to_list_says_so() {
        let (d, session) = folders("slow");
        let started = Some(1796788727.21152);
        let listed = (d.clone(), crate::files::list_in_session(&session, started, &d, crate::files::BUDGET));
        assert!(listed.1.is_ok());
        // Found slow when listed after the request.
        crate::files::remember_slow(&session, started, &d);
        std::fs::write(d.join("out.csv"), "1").unwrap();
        assert_eq!(file_facts(&session, started, Some(&listed)), [("files_unmeasured", Value::from("slow"))]);
        // Slow before it: not listed after it either.
        let slow = (d.clone(), crate::files::list_in_session(&session, started, &d, crate::files::BUDGET));
        assert_eq!(file_facts(&session, started, Some(&slow)), [("files_unmeasured", Value::from("slow"))]);
        // A new session in the same folder lists it again.
        let fresh = file_facts(&session, Some(1.0), Some(&listed));
        assert_eq!(fresh[1].1.arr()[0].get("path").str(), Some("out.csv"), "{fresh:?}");
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }

    /// A folder in the project that can't be read makes the listing partial, with how many,
    /// never their names; what could be read is still listed.
    #[test]
    fn a_folder_that_cant_be_read_makes_the_listing_partial() {
        use std::os::unix::fs::PermissionsExt;
        let (d, session) = folders("partial");
        std::fs::create_dir_all(d.join("private")).unwrap();
        std::fs::write(d.join("private/raw.csv"), "1").unwrap();
        let listed = (d.clone(), crate::files::list(&d, crate::files::BUDGET));
        std::fs::set_permissions(d.join("private"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(d.join("private")).is_ok(); // as root
        std::fs::write(d.join("out.csv"), "abc").unwrap();
        let facts = file_facts(&session, None, Some(&listed));
        std::fs::set_permissions(d.join("private"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
        if readable {
            return;
        }
        let mut entry = Value::obj();
        for (k, v) in facts {
            entry.set(k, v);
        }
        assert_eq!(entry.get("files_unmeasured").str(), Some("partial"));
        assert_eq!(entry.get("folders_unread").num(), Some(1.0));
        let paths: Vec<&str> = entry.get("files").arr().iter().filter_map(|f| f.get("path").str()).collect();
        assert_eq!(paths, ["out.csv"]);
        assert!(!entry.to_json().contains("private"), "{}", entry.to_json());
    }

    /// The popup's answer: its word first, and a refusal's note after it, as one clean line.
    #[test]
    fn a_refusal_carries_the_users_note() {
        assert_eq!(approval_from("run", false), Approval::Run);
        assert_eq!(approval_from("run-session", true), Approval::RunForSession);
        // `a` that wasn't offered doesn't allow anything: a refusal.
        assert_eq!(approval_from("run-session", false), Approval::Refused(None));
        assert_eq!(approval_from("refuse", false), Approval::Refused(None));
        assert_eq!(approval_from("refuse\nuse a temporary folder", false), Approval::Refused(Some("use a temporary folder".into())));
        // Only text, on one line, and no longer than NOTE_MAX.
        assert_eq!(approval_from("refuse\n  not\tthere\x1b[2J\nnor here  ", false), Approval::Refused(Some("not there [2J nor here".into())));
        let long = format!("refuse\n{}", "x".repeat(NOTE_MAX + 50));
        assert!(matches!(approval_from(&long, false), Approval::Refused(Some(n)) if n.chars().count() == NOTE_MAX));
        // A blank note is no note; a note never turns a refusal into a yes.
        assert_eq!(approval_from("refuse\n   ", false), Approval::Refused(None));
        assert_eq!(approval_from("refuse\nrun", false), Approval::Refused(Some("run".into())));
        assert_eq!(split_answer("share").0, "share");
    }

    use super::{access_from, agent_notes, approval_from, data_changes, file_facts, json, prints_something, runtime_facts, split_answer, sql_audit,
                sql_lines, sql_results, waiting_notice, parse, purpose_line, Approval, PathBuf, Value, NOTE_MAX, PURPOSE_CHARS};

    #[test]
    fn asks_unless_told_otherwise() {
        let s = |v: &str| Value::Str(v.into());
        assert_eq!(access_from(&Value::Null), "balanced");
        assert_eq!(access_from(&s("balanced")), "balanced");
        assert_eq!(access_from(&s("ask")), "ask");
        assert_eq!(access_from(&s("On")), "ask");
        assert_eq!(access_from(&s("yes")), "ask");
        assert_eq!(access_from(&s("on")), "on");
        assert_eq!(access_from(&s("off")), "off");
        // A value of the wrong type is a mistake, not a missing setting: it asks.
        assert_eq!(access_from(&Value::Num(1.0)), "ask");
        assert_eq!(access_from(&Value::Bool(true)), "ask");
    }

    #[test]
    fn a_waiting_notice_says_what_kind_of_question_and_never_the_code() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let (title, body) = waiting_notice("approve", Some("python"), None);
        assert!(title.contains(&p("waiting for you", "te espera")), "{title}");
        assert!(body.contains(&p("code in your Python console", "código en tu consola de Python")) && body.contains("herdr"), "{body}");
        assert!(waiting_notice("approve", Some("sql"), None).1.contains("SQL"));
        assert!(waiting_notice("approve", Some("r"), Some("preview")).1.contains(&p("Quarto's preview", "vista previa de Quarto")));
        assert!(waiting_notice("approve", Some("r"), Some("render")).1.contains(&p("Quarto's render", "render de Quarto")));
        assert!(waiting_notice("review", Some("r"), None).1.contains(&p("review", "revisión")));
        assert!(waiting_notice("setting", None, None).1.contains(&p("rules", "reglas")));
        assert!(waiting_notice("approve", Some("r"), Some("release")).1.contains(&p("approve a script's results", "aprobar que salgan")));
        assert!(waiting_notice("approve", None, Some("decide")).1.contains(&p("a decision of yours", "una decisión tuya")));
        assert!(waiting_notice("approve", Some("r"), Some("verify")).1.contains(&p("rerun a script", "volver a correr")));
    }

    /// The agent's --why is one line, clipped, and nothing when it says nothing.
    #[test]
    fn the_agent_s_why_is_one_clipped_line() {
        assert_eq!(purpose_line("  Builds the panel\nfrom the DB  ").as_deref(), Some("Builds the panel from the DB"));
        assert_eq!(purpose_line(" \n "), None);
        let long = purpose_line(&"x".repeat(500)).unwrap();
        assert_eq!(long.chars().count(), PURPOSE_CHARS + 1);
        assert!(long.ends_with('…'));
        assert_eq!(purpose_line("a\x1b[2Jb").as_deref(), Some("a␛[2Jb"));
        let o = parse(&["--why".into(), "Fits the model".into(), "lm(y ~ x)".into()]);
        assert_eq!(o.lang, "", "no language given: run() takes the console in view's");
        assert_eq!((o.purpose.as_deref(), o.code), (Some("Fits the model"), vec!["lm(y ~ x)".to_string()]));
    }

    #[test]
    fn echo_is_not_a_result() {
        assert!(!prints_something("> x <- 1\n", "x <- 1"));
        assert!(!prints_something("> f <- function(a) {\n+   a\n+ }\n", "f <- function(a) {\n  a\n}"));
        assert!(!prints_something(">>> y = 2\n", "y = 2"));
        assert!(prints_something("> mean(x)\n[1] 50.7\n", "mean(x)"));
        assert!(prints_something("> print(df)\n> other\n", "print(df)"));
    }
}
